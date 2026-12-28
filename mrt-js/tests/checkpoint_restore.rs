//! The persistent checkpoint through the runtime entry point (mrt_js::checkpoint): the fixture
//! saved by one process and restored by fresh ones, admission refusals, publication faults and
//! rejected images, a page script's closures, scopes and weak collections (the realm walk), and
//! native reflectors, Attrs, factories, events, exceptions and listener lists, and collections,
//! declarations, form, scroll, sheet and sessionStorage state, event handlers, and ranges,
//! traversal, selection and XML queries, on a page without the bridge and on one with it (this
//! process acting as the bridge's driver). Linux only; tasks 3b5d3, c4a7e, 7669b, 797f5, ed86e,
//! 4d3d8, c280b, 0f662, 994bc and 67c73; module scripts, task 1db3e.
#[cfg(target_os = "linux")]
mod linux {
    use mrt_js::Page;
    use mrt_js::checkpoint::{self, Config, Error, Fault};
    use mrt_js::mrt_style::mrt_dom::{Dom, DocumentParser};
    use serde_json::{Value, json};
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    /// (task 05aad) The JSON body of the image at `path`, whose digest line must match it; (task
    /// ef234) of a binary image, the JSON image with its content (`binary::json_body`).
    fn read_image(path: impl AsRef<Path>) -> Value {
        let bytes = std::fs::read(path).unwrap();
        if checkpoint::binary::is_binary(&bytes) {
            return serde_json::from_slice(&checkpoint::binary::json_body(&bytes).expect("binary image readable")).unwrap();
        }
        serde_json::from_slice(checkpoint::unseal(&bytes).expect("image digest")).unwrap()
    }

    /// Whether this run saves JSON images (format 35): CHECKPOINT_JSON, set for a whole run or for a
    /// child by [`binary_cycles`]. Binary images (task ef234) otherwise.
    fn json_images() -> bool {
        std::env::var_os("CHECKPOINT_JSON").is_some()
    }

    /// (task 05aad) Write `image` at `path` as a save would, sealed: a changed image written so is
    /// refused by the check its change is about, not by the digest. (task ef234) As a binary image,
    /// as saves write, unless the run saves JSON or the change leaves no binary form (another format
    /// or version, an arena that is not base64): then as a JSON image of format 35.
    fn write_image(path: impl AsRef<Path>, image: &Value) {
        let version = image["version"].as_u64();
        if !json_images()
            && image["format"] == checkpoint::FORMAT
            && (version == Some(checkpoint::FORMAT_VERSION) || version == Some(checkpoint::binary::BINARY_VERSION as u64))
            && let Some(bytes) = checkpoint::binary::convert_json_body(&serde_json::to_vec(image).unwrap())
        {
            std::fs::write(path, bytes).unwrap();
            return;
        }
        let mut image = image.clone();
        if version == Some(checkpoint::binary::BINARY_VERSION as u64) {
            image["version"] = json!(checkpoint::FORMAT_VERSION);
        }
        std::fs::write(path, checkpoint::seal(&serde_json::to_vec(&image).unwrap())).unwrap();
    }

    const FACTORY: &str = include_str!("checkpoint/factory.js");
    const SCRIPT: &str = include_str!("checkpoint/script.js");
    const BUILTINS: &str = include_str!("checkpoint/builtins.js");
    const PLAIN: &str = include_str!("checkpoint/plain.js");
    const UNICODE: &str = include_str!("checkpoint/unicode.js");
    const FORMS: &str = include_str!("checkpoint/forms.js");
    const NATIVES: &str = include_str!("checkpoint/natives.js");
    /// The natives fixture's document.
    const NATIVES_HTML: &str = "<!doctype html><body><div id='host' data-removed='was here' title='t' lang='en'>host</div>\
         <p id='para'>para</p><p id='plain'>plain</p><form><input required></form>\
         <select><option>one</option></select></body>";
    const HANDLERS: &str = include_str!("checkpoint/handlers.js");
    /// The handlers fixture's document: elements with event handler content attributes, a form whose
    /// control's handler sees the form, and an element for IDL handlers.
    const HANDLERS_HTML: &str = "<!doctype html><body><div id='idl'>idl</div>\
         <div id='compiled' onclick=\"handlers.log.push('compiled:' + event.type + ':' + id)\">compiled</div>\
         <form><input id='scoped' title='scoped title' onchange=\"handlers.log.push('scoped:' + elements.length + ':' + title)\"></form>\
         <div id='raw' onmouseover=\"handlers.log.push('raw:' + event.type)\">raw</div><div id='late'>late</div>\
         <div id='hidden' onmouseout=\"handlers.log.push('hidden ran')\">hidden</div></body>";
    const COLLECTIONS: &str = include_str!("checkpoint/collections.js");
    /// The collections fixture's document: a list with items, a form with controls and a label, a
    /// scrolling box, and elements document.all names twice.
    const COLLECTIONS_HTML: &str = "<!doctype html><html><head><style>#box { overflow: auto; height: 40px; width: 100px }\
         #box p { height: 400px }</style></head><body style='height: 3000px'>\
         <ul id='list' class='box items' title='list'><li class='item'>a</li><li class='item'>b</li><li>c</li></ul>\
         <form><input name='field' id='text' value='default'><label for='text'>Text</label>\
         <input type='checkbox' id='check'><textarea id='area'>default text</textarea>\
         <select id='pick'><option>one</option><option>two</option><option>three</option></select></form>\
         <div id='box'><p>scrolled</p></div><a id='twin' name='x'>1</a><img name='twin'><output id='out'>first</output>\
         <form id='shop' onsubmit='return false'><input type='range' id='range' name='r'>\
         <input type='image' id='image' src='data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7' style='width: 30px; height: 20px'><input type='file' id='file'></form>\
         <button id='button'></button><p id='pop' popover='manual'></p><dialog id='dialog'><div popover><button></button></div><div popover></div></dialog></body></html>";
    const QUERIES: &str = include_str!("checkpoint/queries.js");
    /// The queries fixture's document: a list of three items with an attribute.
    const QUERIES_HTML: &str = "<!doctype html><body><ul id='list' title='the list'><li id='a'>alpha</li><li id='b'>beta</li>\
         <li id='c'>gamma</li></ul></body>";
    const SCHEDULED: &str = include_str!("checkpoint/scheduled.js");
    const SCHEDULED_CHECK: &str = include_str!("checkpoint/scheduled_check.js");
    const SCHEDULED_TIMERS: &str = include_str!("checkpoint/scheduled_timers.js");
    /// The scheduled fixture's document (task e39c6): an element for listeners.
    const SCHEDULED_HTML: &str = "<!doctype html><body><div id='box'>box</div><x-counter id='parsed' n='1'></x-counter>\
         <x-never id='never'></x-never></body>";
    const FRAMES: &str = include_str!("checkpoint/frames.js");
    const FRAMES_CHECK: &str = include_str!("checkpoint/frames_check.js");
    const WORKERS: &str = include_str!("checkpoint/workers.js");
    const WORKERS_CHECK: &str = include_str!("checkpoint/workers_check.js");
    /// The remote frames fixture (task 64af4): a frame of another site, whose document the test's
    /// driver runs nowhere: it answers frameOpen with REMOTE_ID, and the test hands over the frame's
    /// load and messages (each message's data an envelope of bridge.js's codec, REMOTE_ANSWER(n)).
    const REMOTE: &str = include_str!("checkpoint/remote.js");
    const REMOTE_ID: u64 = 7;
    /// The root window the remote frames fixture runs (task 64af4): a frame of another runtime's page,
    /// of this runtime's site, opened here by the driver under ROOT_ID. It counts its embedder's
    /// messages and answers each with the count, through its `parent`.
    const ROOT_ID: u64 = 9;
    const ROOT_OPEN: &str = "{ kind: 'open', frame: 9, html: \"<p>root</p><script>var got = 0; const up = parent;\
         addEventListener('message', e => { got++; up.postMessage({ root: got, ask: e.data.ask, same: e.source === up }, '*'); });<\\/script>\",\
         origin: 'http://localhost:8000', secure: false, isolated: false, width: 320, height: 200, url: 'http://localhost:8000/root.html', name: 'rooty' }";
    /// The other-origin frames fixture (task 64af4): its setup, and the document the test's driver
    /// gives its same-site frame of another origin (frameContext).
    const XORIGIN: &str = include_str!("checkpoint/xorigin.js");
    const ALPHA_URL: &str = "http://localhost:8001/alpha.html";
    const ALPHA_HTML: &str = "<!doctype html><p>alpha</p><script>var count = 0, seen = []; const up = parent;\
         addEventListener('message', e => { seen.push(e.data); e.source.postMessage('alpha:' + (++count) + ':' + (up === e.source) + ':' + e.origin, e.origin); });</script>";
    /// The frames fixture's document (task 5da5c): its frames are made by script.
    const FRAMES_HTML: &str = "<!doctype html><body><h1>frames</h1></body>";
    /// The history fixture's document and scripts (task 0f663).
    const HISTORY_HTML: &str = "<!doctype html><base href=\"?base\"><body><h1>history</h1><p id=frag>fragment</p><p id=fourth>fourth</p></body>";
    const HISTORY: &str = include_str!("checkpoint/history.js");
    const HISTORY_CHECK: &str = include_str!("checkpoint/history_check.js");
    /// The history fixture's earlier document, an entry the driver gives its first load (env.navigation)
    /// The interfaces fixture's scripts (task b7da4).
    const INTERFACES: &str = include_str!("checkpoint/interfaces.js");
    const INTERFACES_CHECK: &str = include_str!("checkpoint/interfaces_check.js");
    /// The changed built-ins fixture's scripts (task 15e1b).
    const PATCHED: &str = include_str!("checkpoint/patched.js");
    const PATCHED_CHECK: &str = include_str!("checkpoint/patched_check.js");
    /// The clicks fixture's scripts and document (task 7d843): an image button that submits its form
    /// into a frame, and a label with its checkbox.
    const CLICKS: &str = include_str!("checkpoint/clicks.js");
    const CLICKS_CHECK: &str = include_str!("checkpoint/clicks_check.js");
    const CLICKS_HTML: &str = "<!doctype html><body><form id='order' action='/answer.html' target='answer'>\
         <input type='image' id='buy' name='at' style='width: 30px; height: 20px' \
         src='data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7'><input id='item' name='item' value='0'></form>\
         <label id='label' for='box'>box</label><input type='checkbox' id='box'></body>";
    /// The observers fixture's scripts (task 80601).
    const OBSERVERS: &str = include_str!("checkpoint/observers.js");
    const OBSERVERS_CHECK: &str = include_str!("checkpoint/observers_check.js");
    /// The animations fixture's scripts (task 7858b).
    const ANIMATIONS: &str = include_str!("checkpoint/animations.js");
    const ANIMATIONS_CHECK: &str = include_str!("checkpoint/animations_check.js");
    /// The streams fixture's scripts (task 3ccb9).
    const STREAMS: &str = include_str!("checkpoint/streams.js");
    const STREAMS_CHECK: &str = include_str!("checkpoint/streams_check.js");
    const HISTORY_EARLIER: &str = "http://localhost:8000/earlier.html";
    /// The modules fixture (task 1db3e): its setup and check, and the module files the test's driver
    /// serves under MODULES_URL while the source page loads (a restore fetches none).
    const MODULES: &str = include_str!("checkpoint/modules.js");
    const MODULES_CHECK: &str = include_str!("checkpoint/modules_check.js");
    const MODULES_URL: &str = "http://localhost:8000/modules/";
    const MODULE_FILES: &[(&str, &str, &str)] = &[
        ("a.js", "text/javascript", include_str!("checkpoint/modules/a.js")),
        ("b.js", "text/javascript", include_str!("checkpoint/modules/b.js")),
        ("c.js", "text/javascript", include_str!("checkpoint/modules/c.js")),
        ("d.js", "text/javascript", include_str!("checkpoint/modules/d.js")),
        ("classic.js", "text/javascript", include_str!("checkpoint/modules/classic.js")),
        ("data.json", "application/json", include_str!("checkpoint/modules/data.json")),
    ];
    /// The browser environment the test's driver gives a bridge page (mrt-api --default-env's secure
    /// entry, with live fetch jobs).
    const ENV: &str = include_str!("checkpoint/env.json");
    const BRIDGE_URL: &str = "http://localhost:8000/natives.html";
    const PROFILE: &str = "checkpoint-test-profile";
    /// The partition the test's pages and its API service use (task 7cf87): the bridge URL's site,
    /// as its own top-level site.
    const SITE: &str = "http://localhost";
    const PARTITION: &str = "http://localhost^http://localhost";

    /// The embedder's side of the entry point: this test's profile.
    /// (task ef234) A save writes the binary image, or under CHECKPOINT_JSON the JSON one.
    fn config(fault: Fault) -> Config {
        Config { profile: PROFILE.into(), partition: PARTITION.into(), fault, json: json_images(), check_encoder: true }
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

    /// The built-ins fixture (task a6bb2): views, dates, regular expressions, errors, wrappers,
    /// symbols, BigInts, settled promises, bound functions, proxies and const bindings
    /// (builtins.js), saved after the unhandled rejection's event ran.
    fn builtins_fixture() -> Page {
        let mut page = prepared(Dom::parse("<!doctype html><body><p>built-ins fixture</p></body>"));
        assert!(page.eval(BUILTINS, "builtins.js"));
        assert!(page.eval(UNICODE, "unicode.js"));
        // (task 602f2) the forms saved since 602f2
        assert!(page.eval(FORMS, "forms.js"));
        run_due(&mut page);
        page
    }

    /// (task 1868e) The plain-data fixture (plain.js): plain objects and arrays in every form, with
    /// nothing that depends on the clock.
    fn plain_fixture() -> Page {
        let mut page = prepared(Dom::parse("<!doctype html><body><p>plain fixture</p></body>"));
        // (document.all, from the test aid: this page has no bridge)
        assert!(page.checkpoint_fixture_members());
        assert!(page.eval(PLAIN, "plain.js"));
        verify_plain(&mut page);
        page
    }

    /// A page's `plain` is what makePlain() makes.
    fn verify_plain(page: &mut Page) {
        assert!(page.eval("plainCheck(plain, makePlain());", "checkpoint-plain-verify"), "plain fixture differs");
    }

    /// (task 1868e) The plain-data fixture across two fresh-process restores, the second from the
    /// restored page's own save, and saved again with every object read through the Debugger.
    fn plain_cycles(dir: &Path, run: &dyn Fn(&str, &Path, Option<&Path>) -> String, restored: &dyn Fn(String) -> [usize; 4]) {
        let plain = dir.join("plain.json");
        let plain_next = dir.join("plain-next.json");
        let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(&run("capture-plain", &plain, None)).unwrap();
        restored(run("restore", &plain, Some(&plain_next)));
        restored(run("restore", &plain_next, None));
        let image = read_image(&plain);
        assert!(image["graph"]["shapes"].as_array().is_some_and(|s| !s.is_empty()), "no shapes");
        println!("fresh-process plain-data checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
        same_graph_through_debugger("capture-plain", &plain);
    }

    /// (task c39cc) The plain-data and built-ins fixtures through binary images: saved by a fresh
    /// process, each restores twice (the second from the restored page's own binary save); the
    /// binary image holds what the same fixture's JSON image does. Then damaged and changed binary
    /// images are refused for the reasons the JSON image's checks give. (task ef234) Each child is
    /// told its format, whatever this run's: binary, the default, or JSON (CHECKPOINT_JSON).
    fn binary_cycles(dir: &Path, restored: &dyn Fn(String) -> [usize; 4]) {
        use checkpoint::binary;
        let child = |json: bool, mode: &str, path: &Path, recapture: Option<&Path>| {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([OsStr::new(mode), path.as_os_str()]).args(recapture);
            if json {
                command.env("CHECKPOINT_JSON", "1");
            } else {
                command.env_remove("CHECKPOINT_JSON");
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{:?}", output);
            String::from_utf8(output.stdout).unwrap()
        };
        let run_binary = |mode: &str, path: &Path, recapture: Option<&Path>| child(false, mode, path, recapture);
        let run = |mode: &str, path: &Path, recapture: Option<&Path>| child(true, mode, path, recapture);
        // (task c9ec5) encode.js's corner cases (each binary save here checks it against binary.rs too)
        assert_eq!(run_binary("encoder", dir, None).trim(), "ok");
        println!("encode.js wrote binary.rs's graph sections");
        let as_json = |path: &Path| -> Value {
            let bytes = std::fs::read(path).unwrap();
            assert!(binary::is_binary(&bytes), "{} is not a binary image", path.display());
            serde_json::from_slice(&binary::json_body(&bytes).expect("binary image readable")).unwrap()
        };
        for mode in ["capture-plain", "capture-builtins"] {
            let (json_path, first, next) = (dir.join("binary.json"), dir.join("binary.bin"), dir.join("binary-next.bin"));
            let [records, bytes, ..]: [usize; 4] = serde_json::from_str(&run_binary(mode, &first, None)).unwrap();
            restored(run_binary("restore", &first, Some(&next)));
            restored(run_binary("restore", &next, None));
            as_json(&next);
            let [_, json_bytes, ..]: [usize; 4] = serde_json::from_str(&run(mode, &json_path, None)).unwrap();
            // The same image through the codec: the JSON image, made binary and read back.
            let json_image = read_image(&json_path);
            assert_eq!(json_image["version"], checkpoint::FORMAT_VERSION, "{mode}: not a JSON image");
            let body = serde_json::to_vec(&json_image).unwrap();
            let there = binary::convert_json_body(&body).expect("convertible");
            let mut back: Value = serde_json::from_slice(&binary::json_body(&there).unwrap()).unwrap();
            back["version"] = json_image["version"].clone();
            assert!(back == json_image, "{mode}: the JSON image changed through the binary form");
            // The page saved binary by another process: the same content, but for the built-ins
            // fixture's event time stamps (the ms since its load, which depends on the machine's load).
            let (mut a, mut b) = (json_image, as_json(&first));
            for image in [&mut a, &mut b] {
                image["graph"]["clock"] = Value::Null;
                image.as_object_mut().unwrap().remove("version");
            }
            if mode == "capture-builtins" {
                for image in [&mut a, &mut b] {
                    let shapes = image["graph"]["shapes"].clone();
                    for record in image["graph"]["records"].as_array_mut().unwrap() {
                        let Some(shape) = record["shape"].as_u64() else { continue };
                        let names = shapes[shape as usize][2].as_array().unwrap();
                        if let Some(at) = names.iter().position(|n| n == "timeStamp") {
                            record["data"][at] = Value::Null;
                        }
                    }
                }
            }
            if a != b {
                let (x, y) = (a.to_string(), b.to_string());
                let at = x.bytes().zip(y.bytes()).position(|(p, q)| p != q).unwrap_or(x.len().min(y.len()));
                let near = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(80)..(at + 80).min(s.len())]).into_owned();
                panic!("{mode}: the binary image differs from the JSON one at {at}: {} / {}", near(&x), near(&y));
            }
            println!("{mode}: binary image passed two restore cycles and holds the JSON image's content ({records} records, {bytes} bytes; JSON {json_bytes})");
        }
        // The plain fixture's binary image, damaged or changed.
        run_binary("capture-plain", &dir.join("binary.bin"), None);
        let image = std::fs::read(dir.join("binary.bin")).unwrap();
        let changed = dir.join("binary-changed.bin");
        let refused = |bytes: &[u8]| -> String {
            std::fs::write(&changed, bytes).unwrap();
            run("restore", &changed, None).trim().to_string()
        };
        // (a flip in the magic makes it an image without a JSON digest line)
        for at in [0, 8, 40, 41, image.len() / 2, image.len() - 1] {
            let mut flipped = image.clone();
            flipped[at] ^= 0x10;
            assert_eq!(refused(&flipped), "corrupt image", "bit at {at}");
        }
        assert_eq!(refused(&image[..image.len() - 1]), "corrupt image");
        assert_eq!(refused(&[&image[..], b"\0"].concat()), "corrupt image");
        assert_eq!(refused(&image[..binary::SEAL_BYTES]), "corrupt image");
        // sealed again: the header's checks behind the digest
        let body = binary::unseal(&image).unwrap().to_vec();
        let resealed = |body: &[u8]| [binary::seal(body), body.to_vec()].concat();
        for (at, why) in [(0, "incompatible format"), (4, "incompatible type registry"), (10, "incompatible build")] {
            let mut v = body.clone();
            v[at] ^= 1;
            assert_eq!(refused(&resealed(&v)), why);
        }
        assert_eq!(refused(&resealed(&body[..body.len() - 1])), "invalid image");
        let json: Value = serde_json::from_slice(&binary::json_body(&image).unwrap()).unwrap();
        let converted = |change: &dyn Fn(&mut Value)| -> String {
            let mut json = json.clone();
            change(&mut json);
            refused(&binary::convert_json_body(&serde_json::to_vec(&json).unwrap()).expect("convertible"))
        };
        assert!(converted(&|_| {}).starts_with('['), "a converted image restores");
        assert_eq!(converted(&|j| j["profile"] = json!("other")), "other profile");
        assert_eq!(converted(&|j| j["partition"] = json!("other")), "other partition");
        // a reference past the records (refused by the decoder, or carried as JSON past u32 and refused
        // by the validator), a value more than the shape's names, a shape that does not exist
        let count = json["graph"]["records"].as_array().unwrap().len();
        let shaped = json["graph"]["records"].as_array().unwrap().iter().position(|r| r["shape"].is_u64()).unwrap();
        assert_eq!(converted(&|j| j["graph"]["records"][shaped]["data"][0] = json!(["r", count])), "invalid graph");
        assert_eq!(converted(&|j| j["graph"]["records"][shaped]["data"][0] = json!(["r", u32::MAX as u64 + 1])), "invalid graph");
        assert_eq!(converted(&|j| j["graph"]["records"][shaped]["data"].as_array_mut().unwrap().push(json!(["u"]))), "invalid graph");
        assert_eq!(converted(&|j| j["graph"]["records"][shaped]["shape"] = json!(9999)), "invalid graph");
        assert_eq!(converted(&|j| j["arena"] = json!("AAAA")), "invalid DOM arena");
        println!("damaged and changed binary images were refused");
    }

    /// (task c9ec5) encode.js's graph section is binary.rs's, byte for byte, for graphs with every
    /// form the JSON route gives its own reading: keys in UTF-8 order (a surrogate pair against
    /// U+E000 and up), integers past 2^53, i64 and u64, -0, non-finite numbers, holes, undefined,
    /// functions and toJSON, tagged values and records just outside their binary forms, a shapes table
    /// that is not one; and a lone surrogate anywhere is refused.
    fn encoder_cases(page: &mut Page) {
        let cases = [
            "({ records: [] })",
            "({})",
            "[]",
            "({ records: 5, shapes: [] })",
            r#"({ b: 1, a: [1, , undefined, () => 1, NaN, -0, Infinity], "\u{e000}": 1, "😀": 2, "é": 3, "10": 4, "9": 5, u: undefined, f() {} })"#,
            // (task 6faff) keys with no surrogate, sorted by the engine's sort; toJSON with an index key
            r#"({ b: 1, "\u{e000}": 2, "é": 3, "10": 4, "9": 5, B: 6, "": 7, x: [{ c: 1, a: 2 }, { toJSON(k) { return k + typeof k; } }] })"#,
            r#"({ shapes: [[["z"], true, ["a"]]], records: [{ type: 3, shape: 0, data: [["n", 1], { toJSON(k) { return ["s", k + typeof k]; } }] }] })"#,
            "({ n: [2 ** 53, 2 ** 53 + 2, 2 ** 60, -(2 ** 60), 2 ** 63, -(2 ** 63), 2 ** 64, 1e21 - 65536, 1e21, 1.5, -1.5e-300, 5e-324] })",
            "({ d: new Date(0), j: { toJSON(k) { return [k, 1]; } } })",
            r#"({ shapes: [[["r", 1], true, ["a", "b"]], [["z"], false, []]], records: [
                { type: 3, shape: 0, data: [["n", 1], ["n", -0.5], ["n", "-0"], ["n", "NaN"], ["n", "Infinity"], ["n", "-Infinity"], ["n", "x"]] },
                { type: 3, shape: 1, realm: 2, data: [["s", "é😀"], ["S", "d800"], ["N", "123"], ["b", true], ["b", false], ["u"], ["z"]] },
                { type: 3, shape: 1, data: [["r", 0], ["y", 1], ["r", -1], ["r", 1.5], ["r", 2 ** 32], ["y", "x"], ["s", 1], ["b", 1], ["x", true], ["é", 1], ["u", 1], ["n", null], ["n", NaN], ["n", [1]], ["n", {}], undefined, , null, 7, "s"] },
                { type: 3, shape: 2, data: [] },
                { type: 3, shape: 0, realm: 0, data: [] },
                { type: 3, shape: 0, realm: null, data: [] },
                { type: -1, shape: 0, data: [] },
                { type: 2 ** 32, shape: 0, data: [] },
                { type: 3, shape: 0, data: [], extra: 1 },
                { type: 3, shape: 0, data: [], elements: [] },
                { type: 3, shape: 0, data: [], realm: undefined, f() {} },
                { type: 3, shape: 0, data: 5 },
                { type: 4, proto: ["r", 0], extensible: true, props: [["length", "d", ["n", 2], 2], ["x", "d", ["s", "y"], 7]], elements: [["n", 1], , ["u"]] },
                { type: 4, realm: 3, proto: ["z"], extensible: false, props: [], elements: [] },
                { type: 4, proto: ["z"], extensible: false, props: [["x", "a", ["n", 1], 7]], elements: [] },
                { type: 4, proto: ["z"], extensible: false, props: [["x", "d", ["n", 1], 256]], elements: [] },
                { type: 4, proto: ["z"], extensible: false, props: [["x", "d", ["n", 1]]], elements: [] },
                { type: 4, proto: ["z"], extensible: 1, props: [], elements: [] },
                { type: 4, proto: ["z"], extensible: false, props: [], elements: [], data: [] },
                { type: 4, proto: ["z"], extensible: false, props: [], elements: [], other: 1 },
                { type: 4, extensible: false, props: [], elements: [] },
                { type: 5, bindings: [["a", ["n", 1]]], strict: true },
                null, undefined, [1, 2], 7, "text",
              ], clock: 12.5, runtime: [["k", ["s", "v"]]] })"#,
            r#"({ shapes: [[["r", 1], 1, ["a"]]], records: [{ type: 3, shape: 0, data: [] }] })"#,
            r#"({ shapes: [[["r", 1], true, ["a", 1]]], records: [] })"#,
            r#"({ shapes: 7, records: [{ type: 3, shape: 0, data: [] }] })"#,
        ];
        for case in cases {
            if let Err(why) = checkpoint::check_encoder(page, case) {
                panic!("encoder case {case}: {why}");
            }
        }
        for case in [r#"({ "\ud800": 1 })"#, r#"({ a: "x\udc00" })"#, r#"({ shapes: [[["z"], true, ["\ud800"]]] })"#, r#"({ records: [{ type: 3, shape: 0, data: [["s", "\udbff"]] }], shapes: [[["z"], true, ["a"]]] })"#] {
            assert_eq!(checkpoint::check_encoder(page, case), Err("lone surrogate in a key, name or source".into()), "{case}");
        }
        assert!(checkpoint::check_encoder(page, "({ a: 1n })").is_err(), "a BigInt is refused");
    }

    /// (task 1868e) The fixture `mode` saved at `path` saves the same graph in a fresh process that
    /// reads every object through the Debugger (Fault::DebuggerReads): plainObjectData's plain objects
    /// and arrays are the records the Debugger's reads make. (In a fresh process: the built-ins
    /// fixture, saved twice in a row in one process, is refused the second time as a cross-realm
    /// reference, with or without plainObjectData.)
    fn same_graph_through_debugger(mode: &str, path: &Path) {
        let other = path.with_extension("debugger");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([OsStr::new(mode), other.as_os_str()])
            .env("CHECKPOINT_DEBUGGER_READS", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        let (mut native, mut debugger) = (read_image(path), read_image(&other));
        let _ = std::fs::remove_file(&other);
        for image in [&mut native, &mut debugger] {
            image["graph"]["clock"] = Value::Null;
        }
        let records = native["graph"]["records"].as_array().map_or(0, Vec::len);
        if native["graph"] != debugger["graph"] {
            let (a, b) = (native["graph"].to_string(), debugger["graph"].to_string());
            let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let near = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(80)..(at + 80).min(s.len())]).into_owned();
            panic!("{mode}: graphs differ at {at}: {} / {}", near(&a), near(&b));
        }
        println!("{mode}: the same graph read through the Debugger ({records} records)");
    }

    /// The fault a fixture's save runs with: Fault::DebuggerReads under CHECKPOINT_DEBUGGER_READS.
    fn fixture_fault() -> Fault {
        if std::env::var_os("CHECKPOINT_DEBUGGER_READS").is_some() { Fault::DebuggerReads } else { Fault::None }
    }

    /// (task d1db6) The built-ins fixture's image holds RangeError, which the engine made itself after
    /// the baseline, as made, with the page's change to its prototype.
    fn engine_made_class(path: &Path) {
        let image = read_image(path);
        assert!(image["bootstrap"]["made"]["RangeError"].is_string(), "RangeError not made: {}", image["bootstrap"]["made"]);
        let builtins = image["graph"]["builtins"].as_array().unwrap();
        assert!(builtins.iter().any(|b| b["path"] == json!(["RangeError", "prototype"])), "no change of RangeError.prototype");
    }

    /// Run the page's queued tasks, and those they queue, until none is due within 100 ms.
    ///
    /// (task 17325) The 100 ms count from the page's clock at each step, not from the start: on a busy
    /// machine one frame's load can take seconds, and a fixed end would leave the next one queued.
    fn run_queued(page: &mut Page) {
        for _ in 0..100 {
            let next = page.eval_number("__mrt.nextTimerTime()", "driver");
            let now = page.eval_number("__mrt.clockNow()", "driver");
            if next < 0.0 || next > now + 100.0 {
                return;
            }
            page.run_timers_stepwise(next.ceil() as u32, 1);
        }
        panic!("the page still queues tasks after 100");
    }

    /// Run the page's timers that are due (the rejection events' tasks).
    fn run_due(page: &mut Page) {
        let next = page.eval_number("__mrt.nextTimerTime()", "driver");
        if next >= 0.0 {
            page.run_timers_stepwise(next as u32 + 1, 16);
        }
    }

    /// Check the built-ins fixture's state on a restored page. Each call bumps the const scope's
    /// `free` binding and records it in `builtins.free`, so a recapture carries on from there.
    fn verify_builtins(page: &mut Page) {
        assert!(page.eval(
            r#"{
              const b = builtins;
              const fail = what => { throw Error("built-ins fixture: " + what); };
              // (task 0dc13) a shaped object's values and a dense array's elements of every kind
              const m = b.mixed, l = b.mixedList;
              if (!("u" in m) || m.u !== undefined || m.z !== null || m.t !== true || m.f !== false || m.n !== 1.5 || m.big !== 2 ** 60 ||
                  !Object.is(m.neg, -0) || !Number.isNaN(m.nan) || m.inf !== -Infinity || m.s !== "\u00e9\u2028\"" || m.empty !== "" ||
                  m.surrogate !== "a\ud800" || m.n12 !== 12n || m.sym !== Symbol.iterator || m.reg !== Symbol.for("app.key") ||
                  m.fn !== Math.max || m.self !== m) fail("shaped object values");
              const d = Object.getOwnPropertyDescriptor(m, "n");
              if (!d.writable || !d.enumerable || !d.configurable || Object.getPrototypeOf(m) !== Object.prototype) fail("shaped object properties");
              if (!Array.isArray(l) || l.length !== 17 || !Object.keys(m).every((k, i) => Object.is(l[i], m[k]))) fail("array elements");
              if (b.bytes !== bytes || b.halves.buffer !== bytes.buffer || b.view.buffer !== bytes.buffer) fail("shared buffer");
              if (b.bytes.join() !== "1,2,3,4,5,6,7,8" || b.halves.length !== 2 || b.halves.byteOffset !== 2 || b.halves[0] !== (3 | 4 << 8)) fail("typed arrays");
              if (b.view.byteOffset !== 4 || b.view.byteLength !== 4 || b.view.getUint8(0) !== 5) fail("DataView");
              if (b.bytes.label !== "expando on a view" || Object.keys(b.bytes).length !== 9) fail("view expando");
              // (task d1db6) a class the engine made itself, changed through its error
              if (!(b.engineError instanceof RangeError) || RangeError.prototype.late !== 7 || new RangeError("x").late !== 7) fail("engine-made class");
              if (b.wide[1] !== -5n || b.wide[0] !== 0n) fail("BigInt64Array");
              if (!b.gone.detached || b.goneView.length !== 0 || b.moved.byteLength !== 8 || b.moved.detached) fail("detached buffer");
              if (b.when.getTime() !== Date.UTC(2026, 11, 13, 1, 2, 3, 4) || !Number.isNaN(b.never.getTime())) fail("Date");
              if (b.pattern.source !== "a(b+)" || b.pattern.flags !== "gi" || b.pattern.lastIndex !== 3) fail("RegExp");
              if (!b.sticky.test("x/y7") || b.sticky.lastIndex !== 4 || b.sticky.flags !== "uy") fail("sticky RegExp");
              b.sticky.lastIndex = 0;
              if (!(b.failure instanceof TypeError) || b.failure.message !== "bad input" || b.failure.cause !== bytes || b.failure.code !== 7) fail("Error");
              if (String(b.failure) !== "TypeError: bad input") fail("Error string");
              if ("fileName" in b.plain || !Object.hasOwn(b.plain, "lineNumber") || !(b.plain instanceof Error)) fail("Error properties");
              const [n, s, f, sym, big] = b.boxes;
              if (!Object.is(n.valueOf(), -0) || s.valueOf() !== "hey" || s.length !== 3 || s[1] !== "e" || s.extra !== "on a String") fail("Number or String object");
              if (f.valueOf() !== false || typeof f !== "object" || sym.valueOf() !== Symbol.iterator || big.valueOf() !== 12n) fail("wrappers");
              if (b.unique !== unique || typeof unique !== "symbol" || unique.description !== "unique" || b.anonymous.description !== undefined) fail("unique symbols");
              if (b.registered !== Symbol.for("app.key")) fail("registered symbol");
              if (b.keyed[unique] !== "by unique" || b.keyed.plain !== unique || String(b.keyed) !== "[object Keyed]" || b.keyed[Symbol.for("app.key")] !== 2) fail("symbol keys");
              if (b.keyed[b.anonymous] !== "hidden" || Object.getOwnPropertyDescriptor(b.keyed, b.anonymous).enumerable) fail("symbol key attributes");
              if (b.huge !== 123456789012345678901234567890n || b.negative !== -42n) fail("BigInt");
              if (b.weakSymbols.get(unique) !== "weak by symbol") fail("symbol weak key");
              if (b.fulfilled.note !== "expando on a promise" || !(b.fulfilled instanceof Promise)) fail("promise object");
              if (b.rejections.length !== 1 || b.rejections[0] !== "not handled") fail("rejection events " + b.rejections);
              const [self, one, two] = b.boundTwice();
              if (self !== b.keyed || one !== 1 || two !== 2 || b.boundTwice.name !== "bound bound " || b.bound.length !== 1) fail("bound functions");
              if (b.trapped.magic !== 42 || b.trapped.real !== 1 || b.callable() !== "called" || typeof b.callable !== "function") fail("proxies");
              let threw = false;
              try { b.revoked.x; } catch { threw = true; }
              if (!threw || typeof b.revoked !== "object") fail("revoked proxy");
              if (b.boundProxy() !== "called") fail("bound proxy");
              if (b.holder.fixed().n !== 1 || b.holder.fixed() !== b.holder.fixed()) fail("const binding value");
              threw = false;
              try { b.holder.assign(); } catch (error) { threw = error instanceof TypeError; }
              if (!threw) fail("const binding is not const");
              threw = false;
              try { (0, eval)("limit = 4"); } catch (error) { threw = error instanceof TypeError; }
              if (!threw || limit !== 3 || note !== "lexical") fail("global const");
              // classes (stage 2)
              const count = Derived.count;
              if (!(b.instance instanceof Derived) || !(b.instance instanceof Base) || Object.getPrototypeOf(Derived) !== Base) fail("class chain");
              if (b.instance.describe() !== "derived/base 4" || b.loneMethod !== Derived.prototype.describe) fail("derived method and super");
              if (b.instance.double !== 8 || b.instance.extra !== "field" || b.instance[tag]() !== "tagged" || [...b.instance].join() !== "4") fail("members");
              const made = Derived.create(3);
              if (!(made instanceof Derived) || made.describe() !== "derived/base 3" || made.extra !== "field" || Derived.count !== count + 1) fail("static super and construction");
              if (count < 11 || Derived.name !== "Derived" || typeof Base !== "function" || new b.unnamedClass().hello() !== "anonymous") fail("class values");
              let classThrew = false;
              try { Derived(); } catch (error) { classThrew = error instanceof TypeError; }
              if (!classThrew) fail("class called without new");
              if (b.child.greet() !== "child+parent" || b.child.loud !== "PARENT" || b.literalComputed.computed() !== 1) fail("object-literal methods");
              if (document.createElement("x-builtin").made !== true) fail("custom element class");
              // closures of methods and classes, arrow functions using `this` (task ad7a0)
              const c = b.counter;
              if (!(c instanceof Counter) || c.bump() !== c.count || c.reset() !== c || c.count !== 2) fail("field and constructor closures");
              const watched = b.watcher().split(":");
              if (watched[0] !== "w" || Number(watched[1]) < 2 || watched[2] !== "2") fail("method closure " + watched);
              const [sum, adderThis] = (0, b.adder)(3);
              if (sum !== 5 || adderThis !== undefined) fail("accessor closure");
              const fresh = b.maker();
              if (!(fresh instanceof Counter) || fresh.count !== 5 || Counter.fromBase() !== 100 + Counter.made) fail("static closures");
              const total = b.literalClosure();
              if (total % 10 !== 1 || total < 11 || (0, b.sloppyInLiteral)() !== globalThis) fail("object-literal method closures");
              if (b.orphans[0].call({ k: 1 }, 4) !== 9 || b.orphans[1]() !== 1 || b.twinMethod() !== "second") fail("members of classes not held");
              if (b.twins[0] === b.twins[1] || new b.twins[0]().who() !== "twin" || b.twins[1].prototype.who === b.twins[0].prototype.who) fail("classes made from one text");
              let early = false;
              try { b.early(); } catch (error) { early = error instanceof ReferenceError; }
              if (!early) fail("binding not initialized");
              // weak references, resizable buffers, revoke functions and iterators (task ad7a0)
              if (b.weak.deref() !== b.weakTarget || b.weakSymbol.deref() !== unique) fail("WeakRef");
              const g = b.growable;
              if (!g.resizable || g.maxByteLength !== 8 || g.byteLength !== 3) fail("resizable buffer");
              if (b.tracking.length !== 2 || b.tracking[1] !== 11 || b.fixedPart.length !== 0) fail("views over a resizable buffer");
              let outside = false;
              try { b.beyond.getUint8(0); } catch (error) { outside = error instanceof TypeError; }
              if (!outside) fail("DataView out of bounds");
              g.resize(8);
              if (b.tracking.length !== 7 || b.fixedPart.length !== 1 || b.fixedPart[0] !== 11 || b.beyond.byteLength !== 2) fail("views after growing");
              g.resize(3);
              if (b.revocable.proxy.inside !== 1) fail("revocable proxy");
              b.spent();
              // (each check takes the next item: it follows the one the last check took, across restores)
              const [index, item] = b.entries.next().value;
              const letter = b.letters.next().value;
              const key = b.overTyped.next().value;
              if (index !== item || index !== (b.lastIndex ?? 0) + 1 || b.finished.next().done !== true) fail("array iterators " + index);
              if (letter !== (b.lastLetter ? String.fromCharCode(b.lastLetter.charCodeAt(0) + 1) : "a")) fail("string iterator " + letter);
              if (key !== (b.lastKey ?? 0) + 1) fail("iterator over a typed array " + key);
              Object.assign(b, { lastIndex: index, lastLetter: letter, lastKey: key });
              // private elements (task ad7a0, stage 3)
              const a = b.account, sv = b.savings;
              const sumOf = list => list.reduce((x, y) => x + y, 0);
              if (a.deposit(1) !== "ann:" + sumOf(a.history())) fail("private fields and accessor");
              if (!(sv instanceof Savings) || sv.label !== "savings" || sv.interest() !== "bob:" + sumOf(sv.history())) fail("derived private fields");
              if (Account.count() !== 2 || Account.registry().get("ready") !== true || !Account.has(a) || !Account.has(sv) || Account.has({})) fail("static private fields and brands");
              if (b.branded.reveal() !== "branded") fail("private method brand");
              // computed class field keys (task ad7a0)
              const k = new Keyed();
              if (k.dynamic !== 1 || k[fieldSymbol] !== "by symbol" || k.hidden !== 2 || Keyed.static !== "static value" || keyCalls !== 2) fail("computed field keys");
              if (b.keyedInstance.dynamic !== 1 || b.keyedInstance.hidden !== 2 || Object.keys(Keyed).join() !== "static") fail("instance of a class with computed field keys");
              const free = b.holder.bump();
              if (b.free !== undefined && free !== b.free + 1) fail("let beside const " + free);
              b.free = free;
            }"#,
            "checkpoint-builtins-verify",
        ));
        // closures, classes and methods in a script with non-ASCII text (task 10e9a; unicode.js):
        // each counter goes on from the last check's value
        assert!(page.eval(
            r#"{
              const b = builtins;
              const fail = what => { throw Error("built-ins fixture, non-ASCII script: " + what); };
              const step = (read, pattern, what) => {
                const first = read().match(pattern), second = read().match(pattern);
                if (!first || !second || Number(second[1]) !== Number(first[1]) + 1) fail(what);
              };
              if (b.late.word !== "h\u00e9llo \u{1F600}") fail("string");
              step(() => String(b.late.next()), /^(\d+)$/, "closure before the text");
              step(() => b.greet("zo\u00eb"), /^\u00a1hola, zo\u00eb! \u{1F44B} (\d+)$/u, "arrow closure");
              step(() => b.tally(), /^\u00fc\u00b7(\d+)$/, "function closure");
              const Cafe = b.cafeClass;
              if (!(b["caf\u00e9"] instanceof Cafe) || Cafe.menu !== "\u2615 \u4e2d\u6587" || b["caf\u00e9"].owner !== "zo\u00eb") fail("class");
              step(() => b["caf\u00e9"].serve(), /^(\d+) \u00d7 caf\u00e9$/, "method closure");
              step(() => b.serve.call(b["caf\u00e9"], "x"), /^(\d+) \u00d7 x$/, "method held apart");
              if (Number(b["caf\u00e9"].serve().split(" ")[0]) !== b["caf\u00e9"].served) fail("private field");
              step(() => b.pourer(), /^(\d+) \u00d7 th\u00e9$/, "closure over an instance");
              if (b.literal() !== "\u2192 na\u00efve") fail("object-literal method closure");
            }"#,
            "checkpoint-builtins-verify",
        ));
        // the forms saved since task 602f2 (forms.js)
        assert!(page.eval(
            r#"{
              const f = forms;
              const fail = what => { throw Error("built-ins fixture, forms: " + what); };
              const step = (read, what) => {
                const first = read(), second = read();
                if (second !== first + 1) fail(what);
              };
              if (f.lone !== "chunk\ud83d" || f.lone.length !== 6 || f.loneMap.get("k") !== "\udc00tail") fail("lone surrogates");
              step(f.cafe, "non-ASCII binding in a closure");
              step(f.bumpNaive, "non-ASCII global let");
              if (naïve !== f.bumpNaive() - 1) fail("non-ASCII global let by name");
              if (f.buffer.tag !== "expando" || f.buffer.byteLength !== 4 || new Uint8Array(f.buffer)[0] !== 9) fail("buffer expando");
              if (Object.getPrototypeOf(f.protoBuffer) !== f.bufferProto || f.protoBuffer.kind !== "custom") fail("buffer prototype");
              if (Object.isExtensible(f.sealedBuffer) || ArrayBuffer.prototype.slice.call(f.sealedBuffer).byteLength !== 3) fail("sealed buffer");
              // (a global let in its dead zone, added to the image by dead_zone_image: a script that threw
              // before it would refuse the source page as script-error)
              if (f.deadExpected) {
                let dead = false;
                try { notYet; } catch (e) { dead = e instanceof ReferenceError; }
                if (!dead) fail("global let in its dead zone");
              }
              if (Reflect.get(f.eventProxy, "type", f.event) !== "x" || Object.getPrototypeOf(f.eventProxy) !== Event.prototype || f.boundToEvent("!") !== "x!" || !(f.event instanceof Event)) fail("proxy and bound function over an Event");
              if (!(f.number instanceof Intl.NumberFormat) || f.number.format(1234.5) !== f.numberText || f.number.label !== "expando") fail("NumberFormat");
              if (f.date.format(0) !== f.dateText || f.plural.select(2) !== "two" || f.collator.compare("a", "A") !== 0) fail("Intl objects");
              if (f.locale.toString() !== f.localeText || !(f.locale instanceof Intl.Locale)) fail("Locale");
              if (Array.from(f.segmenter.segment("hi there"), s => s.segment).join("|") !== "hi| |there") fail("Segmenter");
              if (typeof Temporal === "object" &&
                  [f.instant, f.zoned, f.duration, f.monthDay].map(t => t.toString()).join() !== f.temporalText) fail("Temporal objects");
              const o = f.options.opts;
              if (o.size !== 2 || o.first !== "t" || o.quoted !== 4 || o.label !== "L" || o.extra !== "E") fail("constructor with patterns");
              if (f.sub.more !== 5 || f.sub.opts.label !== "sub" || f.sub.opts.size !== 1 || !(f.sub instanceof Options)) fail("derived constructor with a default");
              if (f.effects !== f.effectsAtSave) fail("a stamping default ran: " + f.effects);
              const fresh = new Options();
              if (fresh.opts.size !== f.effects - 2 || f.effects !== f.effectsAtSave + 3) fail("constructor defaults after restore");
              f.effects = f.effectsAtSave;
              // (task 3180d) arguments objects held by closures
              const toTag = o => Object.prototype.toString.call(o);
              const sa = f.sloppyArgs();
              if (toTag(sa) !== "[object Arguments]" || sa.length !== 3 || sa[0] !== 1 || sa[1] !== "two" || sa[2].three !== 3 ||
                  sa.extra !== "x" || [...sa].length !== 3 || typeof sa.callee !== "function" || Array.isArray(sa)) fail("mapped arguments object");
              const st = f.strictArgs(), thrower = Object.getOwnPropertyDescriptor(st, "callee");
              if (toTag(st) !== "[object Arguments]" || st.length !== 2 || st[1] !== "q" || [...st].join() !== "p,q" ||
                  !thrower || thrower.get !== thrower.set || thrower.configurable) fail("unmapped arguments object");
              let threw = false;
              try { st.callee; } catch (e) { threw = e instanceof TypeError; }
              if (!threw) fail("unmapped arguments object's callee");
              if (f.debounced() !== 15 || f.debounce.call({ base: 1 }, 4, 5)() !== 10) fail("debounce over arguments");
              if (f.namesArguments() !== "kept") fail("closure of a call naming arguments");
              step(f.sloppyName, "sloppy binding named with a strict reserved word");
              // (task 935e0) scopes holding bindings their objects do not
              step(f.unaliased, "function scope with bindings no closure reads");
              step(f.blockClosure, "block scope with a class no closure reads");
              step(f.inSuspended, "closure in a scope a suspended frame never made");
              if (typeof f.BlockLost !== "function" || f.BlockLost.name !== "BlockLost") fail("class of a block");
            }"#,
            "checkpoint-builtins-verify",
        ));
    }

    /// Check the promises of the built-ins fixture: they settle as saved, and no second
    /// unhandledrejection event comes after the restore.
    /// Settle the built-ins fixture's pending promises (task 06b7b) on a restored page. The first
    /// restore (`first`) checks none settled, resolves the held promise and checks its chain ran in
    /// order; the others stay pending for the recapture. The last restore settles the rest: rejects
    /// the promise a reaction and a follower wait on, calls the spent resolve (nothing happens) and
    /// the thenable's live one, defines the awaited custom element, and checks the forever-pending
    /// one still is.
    fn verify_pending_promises(page: &mut Page, first: bool) {
        let settle = if first {
            r#"{
              const p = builtins.pending;
              if (p.log.length) throw Error("pending promises settled before " + p.log);
              p.resolve(3);
              p.reject("late");
              p.chain.then(v => p.log.push("chain " + v));
              p.caught.then(v => p.log.push("caught " + v));
            }"#
        } else {
            r#"{
              const p = builtins.pending;
              if (p.log.join() !== "then 3,then2 6,caught 3,chain undefined") throw Error("pending promises: first restore " + p.log);
              p.log.length = 0;
              p.spentResolve(5);
              p.rejectSecond("no");
              p.follower.then(() => p.log.push("wrong follower"), e => p.log.push("follower " + e));
              p.adopt("adopted");
              p.adopted.then(v => p.log.push(v));
              customElements.define("x-later", class XLater extends HTMLElement {});
              Promise.race([p.forever, Promise.resolve("still pending")]).then(v => p.log.push(v));
            }"#
        };
        assert!(page.eval(settle, "checkpoint-pending-promises"));
        let expected = if first { "then 3,then2 6,caught 3,chain undefined" } else { "rejected no,adopted,defined XLater,follower no,still pending" };
        let check = format!(
            r#"if (builtins.pending.log.join() !== "{expected}") throw Error("pending promises: " + builtins.pending.log);"#
        );
        assert!(page.eval(&check, "checkpoint-pending-promises"));
        // (task 602f2) forms.js's: pending through the first restore and its recapture; the last
        // resolves the promise with a dropped `then` and the one the bound function over an Event
        // reacts to, and reads the promises settled with native objects
        let forms = if first {
            r#"if (forms.log.length) throw Error("forms promises settled before " + forms.log);"#
        } else {
            r#"forms.resolveDropped("one");
               forms.resolveWaiting("?");
               forms.waitingThen.then(v => forms.log.push("waiting " + v));
               forms.fulfilledNative.then(v => forms.log.push("event " + (v === forms.event)));
               forms.rejectedNative.catch(e => forms.log.push(e.name + " " + (e instanceof DOMException)));"#
        };
        assert!(page.eval(forms, "checkpoint-pending-promises"));
        let expected = if first { "" } else { "dropped one,event true,AbortError true,waiting x?" };
        let check = format!(r#"if (forms.log.join() !== "{expected}") throw Error("forms promises: " + forms.log);"#);
        assert!(page.eval(&check, "checkpoint-pending-promises"));
    }

    fn verify_builtin_promises(page: &mut Page) {
        assert!(page.eval(
            r#"builtins.results = [];
               builtins.fulfilled.then(v => builtins.results.push(v.ok));
               builtins.handled.catch(e => builtins.results.push(e === builtins.failure));
               builtins.thenable.then(v => builtins.results.push(v === builtins.thenTarget));"#,
            "checkpoint-builtins-promises",
        ));
        run_due(page);
        assert!(page.eval(
            r#"if (builtins.results.join() !== "1,true,true" || builtins.rejections.length !== 1) {
                 throw Error("built-ins fixture: settled promises " + builtins.results + " " + builtins.rejections);
               }
               delete builtins.results;"#,
            "checkpoint-builtins-promises",
        ));
    }

    /// The natives fixture: native objects of each class task 4d3d8 saves (natives.js).
    fn natives_fixture() -> Page {
        let mut page = prepared(Dom::parse(NATIVES_HTML));
        assert!(page.checkpoint_fixture_members());
        assert!(page.eval(NATIVES, "natives.js"));
        page
    }

    /// The natives fixture on a page with the bridge (task c280b), opted in right after the bridge
    /// loaded, its document loaded as an embedder finishes a load. It uses the page's own Attr
    /// factories and interfaces: no test aid. Its bridge requests go to the parent (`run_driven`).
    fn bridge_natives_fixture() -> Page {
        let mut page = Page::new(Dom::parse(NATIVES_HTML));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval(NATIVES, "natives.js"));
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        page
    }

    /// The handlers fixture (task 994bc), on a page without the bridge or with it (`run_driven`), its
    /// document loaded as an embedder finishes a load.
    fn handlers_fixture(bridge: bool) -> Page {
        let mut page = Page::new(Dom::parse(HANDLERS_HTML));
        if bridge {
            page.enable_bridge();
            assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        }
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval(HANDLERS, "handlers.js"));
        if bridge {
            assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        }
        page
    }

    /// Check the handlers fixture on a page: the values and identity of the handlers, and the order in
    /// which dispatch runs them among the listeners. The uncompiled content attribute handlers compile
    /// at their first dispatch here. With `last` (the last check of a page), also clear handlers with
    /// null and set them again: a handler set again after null moves after the listeners.
    fn verify_handlers(page: &mut Page, last: bool) {
        assert!(page.eval(
            &format!(
                r#"{{
              const fail = what => {{ throw Error("handlers fixture: " + what); }};
              const h = handlers, log = h.log;
              const get = (el, name) => h.bridged ? el[name] : __mrt.handlerGet(el, name);
              const byId = id => document.getElementById(id);
              if (h.expected !== "compiled:click:compiled" + (h.bridged ? ",scoped:1:scoped title" : "")) fail("setup " + h.expected);
              if (get(byId("compiled"), "onclick") !== h.compiledFn || h.compiledFn.note !== "compiled expando" ||
                  h.compiledFn.name !== "onclick" || typeof h.compiledFn !== "function") fail("compiled handler identity");
              log.length = 0;
              byId("compiled").dispatchEvent(new Event("click"));
              byId("raw").dispatchEvent(new Event("mouseover"));
              byId("late").dispatchEvent(new Event("focus"));
              let expected = "compiled:click:compiled,raw:mouseover,listener:mouseover,listener:focus,late:focus";
              if (h.bridged) {{
                const idl = byId("idl");
                if (idl.onclick !== h.onIdl || idl.onkeydown !== h.after || idl.onkeyup !== h.after) fail("IDL handler values");
                if (byId("scoped").onchange !== h.scopedFn) fail("scoped handler identity " + byId("scoped").onchange + " / " + h.scopedFn);
                if (byId("hidden").onmouseout !== null) fail("null handler " + byId("hidden").onmouseout);
                idl.dispatchEvent(new Event("click"));
                idl.dispatchEvent(new Event("keydown"));
                idl.dispatchEvent(new Event("keyup"));
                dispatchEvent(new Event("click"));
                dispatchEvent(new Event("wheel", {{ cancelable: true }}));
                byId("scoped").dispatchEvent(new Event("change"));
                byId("hidden").dispatchEvent(new Event("mouseout"));
                expected += ",listener:click,idl:click,after:click,listener:keydown,after:keydown,after:keyup,listener:keyup" +
                  ",window:click,listener:click,wheel:false,scoped:1:scoped title";
              }}
              if (log.join() !== expected) fail("order: " + log.join() + " vs " + expected);
              if ({last}) {{
                // null removes a handler's place; set again, it comes after the listeners
                const raw = byId("raw");
                if (h.bridged) {{
                  const idl = byId("idl");
                  idl.onclick = null;
                  log.length = 0;
                  idl.dispatchEvent(new Event("click"));
                  if (log.join() !== "listener:click,after:click") fail("cleared: " + log.join());
                  idl.onclick = h.onIdl;
                  raw.onmouseover = null;
                  raw.onmouseover = h.onIdl;
                }} else {{
                  raw.removeAttribute("onmouseover");
                  raw.setAttribute("onmouseover", "handlers.log.push('idl:' + event.type)");
                }}
                log.length = 0;
                if (h.bridged) byId("idl").dispatchEvent(new Event("click"));
                raw.dispatchEvent(new Event("mouseover"));
                const again = (h.bridged ? "listener:click,after:click,idl:click," : "") + "listener:mouseover,idl:mouseover";
                if (log.join() !== again) fail("set again: " + log.join() + " vs " + again);
              }}
            }}"#
            ),
            "checkpoint-handlers-verify",
        ));
    }

    /// The queries fixture (task 67c73), on a page without the bridge or with it (`run_driven`), its
    /// document loaded as an embedder finishes a load.
    fn queries_fixture(bridge: bool) -> Page {
        let mut page = Page::new(Dom::parse(QUERIES_HTML));
        if bridge {
            page.enable_bridge();
            assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        }
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(bridge || page.checkpoint_fixture_members());
        assert!(page.eval(QUERIES, "queries.js"));
        if bridge {
            assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
            run_queued(&mut page);
        }
        page
    }

    /// Check the queries fixture on a page: range boundaries (one in a detached text node, one at an
    /// Attr), the static range, the iterator's and walkers' positions and filters, XPath expressions
    /// (their resolver not called again), results and their invalidation state, and with the bridge
    /// the window's Selection and the XSLTProcessor's parameters and transform. Read only: a DOM change
    /// invalidates an iterator result. With `last` (the last check of a page), also change the DOM and
    /// check that the ranges, the iterator and the iterator result follow.
    fn verify_queries(page: &mut Page, last: bool) {
        let bridged = page.eval_number("queries.bridged ? 1 : 0", "checkpoint-kind") == 1.0;
        assert!(bridged || page.checkpoint_fixture_members());
        assert!(page.eval(
            &format!(
                r#"{{
              const fail = what => {{ throw Error("queries fixture: " + what); }};
              const q = queries;
              const aid = q.bridged ? null : checkpointFixtureMember;
              delete globalThis.checkpointFixtureMember;
              const member = (object, iface, name) => aid && !(name in object) ? aid(iface, name)[0] : null;
              const call = (object, iface, name, ...args) => {{ const f = member(object, iface, name); return f ? f.apply(object, args) : object[name](...args); }};
              const [a, b, c] = ["a", "b", "c"].map(id => document.getElementById(id));
              const list = document.getElementById("list");
              // ranges
              const r = q.range;
              if (r.startContainer !== a.firstChild || r.startOffset !== 2 || r.endContainer !== c.firstChild || r.endOffset !== 3 ||
                  r.note !== "range expando" || r.commonAncestorContainer !== list) fail("range boundaries");
              if (String(r) !== "phabetagam") fail("range text " + r);
              const d = q.detached, text = d.startContainer;
              if (String(d) !== "etached" || text !== d.endContainer || text.nodeType !== 3 || text.parentNode.localName !== "p" ||
                  text.isConnected) fail("detached range");
              if (q.attrRange.startContainer !== q.attr || !q.attrRange.collapsed || q.attr.ownerElement !== list ||
                  call(list, "Element", "getAttributeNode", "title") !== q.attr) fail("Attr range");
              const s = q.staticRange;
              if (s.startContainer !== b.firstChild || s.startOffset !== 1 || s.endContainer !== list || s.endOffset !== 3 ||
                  s.note !== "static expando" || s.collapsed) fail("static range");
              // traversal (moved and moved back)
              const it = q.iterator;
              if (it.root !== list || it.referenceNode !== c || it.pointerBeforeReferenceNode || it.filter !== q.filter ||
                  it.whatToShow !== 1) fail("iterator state");
              if (it.previousNode() !== c || it.previousNode() !== a || it.nextNode() !== a || it.nextNode() !== c ||
                  it.referenceNode !== c || it.pointerBeforeReferenceNode) fail("iterator traversal");
              const w = q.walker;
              if (w.currentNode !== b || w.root !== list || w.note !== "walker expando" || w.filter !== null || w.whatToShow !== 1) fail("walker state");
              if (w.nextSibling() !== c || w.previousSibling() !== b) fail("walker traversal");
              const tw = q.textWalker;
              if (tw.currentNode !== a.firstChild || typeof tw.filter !== "function" || tw.nextNode() !== b.firstChild) fail("text walker");
              tw.currentNode = a.firstChild;
              // XPath
              if (q.expression.evaluate(document, 1).numberValue !== 4) fail("expression");
              if (q.asked.length !== q.askedBefore || q.askedBefore < 1) fail("resolver called again");
              if (q.evaluatorExpression.evaluate(document, 2).stringValue !== "alpha" || q.evaluator.note !== "evaluator expando" ||
                  q.evaluator.evaluate("count(//li)", document, null, 1, null).numberValue !== 3) fail("evaluator");
              if (q.invalidated.invalidIteratorState !== true) fail("invalidated result");
              try {{
                q.invalidated.iterateNext();
                fail("iterateNext of an invalid result");
              }} catch (e) {{
                if (e.name !== "InvalidStateError") throw e;
              }}
              if (q.iterating.invalidIteratorState || q.iterating.note !== "result expando" || q.iterating.resultType !== 5) fail("iterator result");
              if (q.snapshot.snapshotLength !== 3 || q.snapshot.snapshotItem(1) !== b) fail("snapshot");
              const id = q.attrSnapshot.snapshotItem(0);
              if (q.attrSnapshot.snapshotLength !== 3 || id.value !== "a" || id.ownerElement !== a ||
                  call(a, "Element", "getAttributeNode", "id") !== id) fail("Attr snapshot");
              if (q.number.numberValue !== 3 || q.string.stringValue !== "gamma" || q.boolean.booleanValue !== true) fail("value results");
              if (q.bridged) {{
                const sel = getSelection();
                if (sel !== q.selection || sel.type !== "Range" || sel.anchorNode !== a.firstChild || sel.anchorOffset !== 1 ||
                    sel.focusNode !== c.firstChild || sel.focusOffset !== 2 || sel.rangeCount !== 1) fail("selection");
                if (sel.getRangeAt(0) !== q.selectionRange || q.selectionRange.startOffset !== 1 || q.selectionRange.endContainer !== c.firstChild) fail("selection range");
                const p = q.processor;
                if (p.note !== "processor expando" || p.getParameter(null, "greeting") !== "hello") fail("XSLT parameter");
                const items = p.getParameter("", "items");
                if (items.length !== 2 || items[0] !== a || items[1] !== b) fail("XSLT sequence parameter");
                if (p.getParameter("", "snap").snapshotLength !== 3) fail("XSLT result parameter");
                const out = p.transformToDocument(q.stylesheet).documentElement.textContent;
                if (out !== q.transformed || out !== "hello:2:3") fail("XSLT transform " + out);
              }}
              if ({last}) {{
                // (before any change, which invalidates the iterator result)
                if (q.iterating.iterateNext() !== b) fail("iterator result position");
                // live boundaries follow the DOM
                a.firstChild.insertData(0, "xx");
                if (r.startOffset !== 4 || String(r) !== "phabetagam") fail("live range after insertData");
                if (q.bridged && q.selectionRange.startOffset !== 3) fail("selection range after insertData");
                a.firstChild.deleteData(0, 2);
                text.insertData(0, "X");
                if (d.startOffset !== 2 || d.endOffset !== 9 || String(d) !== "etached") fail("detached range after insertData");
                text.deleteData(0, 1);
                // the iterator result is invalidated, and the iterator's reference moves on removal
                const li = document.createElement("li");
                list.appendChild(li);
                if (!q.iterating.invalidIteratorState || q.expression.evaluate(document, 1).numberValue !== 5) fail("XPath after a change");
                li.remove();
                list.removeChild(c);
                if (it.referenceNode !== b.firstChild || it.pointerBeforeReferenceNode || r.endContainer !== list || r.endOffset !== 2) {{
                  fail("iterator and range after a removal");
                }}
                list.appendChild(c);
              }}
            }}"#
            ),
            "checkpoint-queries-verify",
        ));
    }

    /// The scheduled fixture (task e39c6), on a page without the bridge or with it (`run_driven`), its
    /// document loaded as an embedder finishes a load.
    fn scheduled_fixture(bridge: bool) -> Page {
        let mut page = Page::new(Dom::parse(SCHEDULED_HTML));
        if bridge {
            page.enable_bridge();
            assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        }
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval(SCHEDULED, "scheduled.js"));
        if bridge {
            assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
            run_queued(&mut page);
        }
        // (the timers once the load's have run)
        assert!(page.eval("scheduled.arm();", "scheduled.js"));
        page
    }

    /// The frames fixture (task 5da5c) on a bridge page (`run_driven`): its document loaded, then the
    /// frames made by frames.js loaded (their navigations run on the page's timers), then armed.
    fn frames_fixture() -> Page {
        let mut page = Page::new(Dom::parse(FRAMES_HTML));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(FRAMES, "frames.js"));
        run_queued(&mut page);
        assert!(page.eval("framesFixture.arm();", "frames.js"));
        // (the window message with the port, then the messages: their delivery waits for the save)
        run_queued(&mut page);
        assert!(page.eval("framesFixture.post();", "frames.js"));
        // (task e991ef19) a message from another thread on its way to the first of the two ports, whose
        // own message is not delivered yet; then the clock past the timer set with them
        assert!(page.eval(
            "{ const port = framesFixture.ordered[0].port1, [message] = JSON.parse(__mrt.portState(port)[2]);\
             __mrt.queueAt(__mrt.portMessageTask(port, JSON.stringify(message)), __mrt.clockNow());\
             __mrt.setClock(__mrt.clockNow() + 1000); }",
            "driver"
        ));
        page
    }

    /// Hand page `page` a message of the remote frame, as the driver does: `data` the frame's message.
    fn remote_message(page: &mut Page, message: &str) {
        let script = format!(
            "{{ const now = performance.now(); __mrt.takeStep({{ ok: {{ messages: [{message}].map(m => Object.assign({{ from: {REMOTE_ID}, origin: 'http://other.test', time: now }}, m)) }} }}); }}"
        );
        assert!(page.eval(&script, "driver"), "takeStep threw");
    }

    /// The remote frames fixture (task 64af4) on a bridge page (`run_driven`): its frame opened in
    /// another runtime and loaded, one exchange with it, then the frame's next message handed over and
    /// not delivered at the save.
    fn remote_fixture() -> Page {
        let mut page = Page::new(Dom::parse(FRAMES_HTML));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(REMOTE, "remote.js"));
        run_queued(&mut page);
        remote_message(&mut page, "{ kind: 'load' }");
        run_queued(&mut page);
        assert!(page.eval("remote.arm(); remote.check(); remote.ask(1);", "remote.js"));
        remote_message(&mut page, &format!("{{ data: {} }}", remote_answer(1)));
        // the root window opened, and asked once
        remote_message(&mut page, ROOT_OPEN);
        run_queued(&mut page);
        remote_message(&mut page, &root_ask(1));
        run_queued(&mut page);
        // a message over the channel, then a message each for the page, the root window and the
        // channel's port, not arrived at the save
        remote_message(&mut page, &port_message(1));
        run_queued(&mut page);
        remote_message(&mut page, &format!("{{ data: {} }}", remote_answer(2)));
        remote_message(&mut page, &root_ask(2));
        remote_message(&mut page, &port_message(2));
        page
    }

    /// The frame's message `n` over the channel's port it has, for the port the page keeps (framePort).
    fn port_message(n: u32) -> String {
        format!("{{ kind: 'framePort', id: remote.portId(), message: {{ d: ['o', 0, {{ viaPort: {n} }}], t: [] }} }}")
    }

    /// The root window's embedder's message `n`.
    fn root_ask(n: u32) -> String {
        format!("{{ from: 'parent', to: {ROOT_ID}, origin: 'http://localhost:8000', data: {{ d: ['o', 0, {{ ask: {n} }}], t: [] }} }}")
    }

    /// The envelope of the remote frame's answer `n` (bridge.js's codec, as frameMessage carries it).
    fn remote_answer(n: u32) -> String {
        format!("{{ d: ['o', 0, {{ answer: {n} }}], t: [] }}")
    }

    /// Check the remote frames fixture (task 64af4); with `last`, the message waiting at the save
    /// delivered once, then one more exchange.
    fn verify_remote(page: &mut Page, last: bool) {
        assert!(page.eval("remote.check();", "checkpoint-remote-verify"), "remote check failed");
        if !last {
            return;
        }
        run_queued(page);
        assert!(page.eval("remote.ask(3);", "checkpoint-remote-verify"));
        remote_message(page, &format!("{{ data: {} }}", remote_answer(3)));
        remote_message(page, &root_ask(3));
        assert!(page.eval("remote.channel.port1.postMessage({ back: 3 });", "checkpoint-remote-verify"));
        remote_message(page, &port_message(3));
        run_queued(page);
        assert_eq!(page.eval_string("remote.log.join('|')", "checkpoint-remote-verify"), REMOTE_LOG);
        // the frame navigates (its runtime is closed, another opened, its WindowProxy kept), then is
        // removed (closed again): the driver's log shows both
        assert!(page.eval("document.getElementById('far').src = 'http://other.test/next.html';", "checkpoint-remote-verify"));
        run_queued(page);
        assert_eq!(page.eval_string("String(document.getElementById('far').contentWindow === remote.held)", "checkpoint-remote-verify"), "true");
        assert!(page.eval("document.getElementById('far').remove();", "checkpoint-remote-verify"));
    }
    /// What the remote frames fixture's page received after three exchanges.
    const REMOTE_LOG: &str = "load|from far {\"answer\":1} http://other.test true|port {\"viaPort\":1}|\
         from far {\"answer\":2} http://other.test true|port {\"viaPort\":2}|from far {\"answer\":3} http://other.test true|port {\"viaPort\":3}";

    /// The other-origin frames fixture (task 64af4) on a bridge page (`run_driven`): its frames loaded
    /// and armed, one exchange with each, then a message to each not delivered at the save.
    fn xorigin_fixture() -> Page {
        let mut page = Page::new(Dom::parse(FRAMES_HTML));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(XORIGIN, "xorigin.js"));
        run_queued(&mut page);
        assert!(page.eval("xorigin.arm(); xorigin.check(); xorigin.ask(1);", "xorigin.js"));
        run_queued(&mut page);
        assert!(page.eval("xorigin.ask(2);", "xorigin.js"));
        page
    }

    /// Check the other-origin frames fixture (task 64af4): the views' identity, origin checks and named
    /// access; with `last`, the messages waiting at the save delivered once, then one more exchange, then
    /// the data: frame removed and another added.
    fn verify_xorigin(page: &mut Page, last: bool) {
        assert!(page.eval("xorigin.check();", "checkpoint-xorigin-verify"), "xorigin check failed");
        if !last {
            return;
        }
        run_queued(page);
        assert!(page.eval("xorigin.ask(3);", "checkpoint-xorigin-verify"));
        run_queued(page);
        assert_eq!(page.eval_string("xorigin.log.join('|')", "checkpoint-xorigin-verify"), XORIGIN_LOG);
        // (task f73cc) then remove the data: frame: its window closes, and no load event follows. A new
        // data: frame still loads: one load event of its own, and the page's load state is as it was
        assert!(page.eval("xorigin.replaceOpaque();", "checkpoint-xorigin-verify"));
        run_queued(page);
        assert_eq!(page.eval_string("xorigin.replaced()", "checkpoint-xorigin-verify"), r#"[["new"],true,false,2,"complete"]"#);
    }
    /// What the other-origin frames fixture's page received after three exchanges.
    const XORIGIN_LOG: &str = "from alpha alpha:1:true:http://localhost:8000 http://localhost:8001|from opaque opaque:1 null|\
         from alpha alpha:2:true:http://localhost:8000 http://localhost:8001|from opaque opaque:1,2 null|\
         from alpha alpha:3:true:http://localhost:8000 http://localhost:8001|from opaque opaque:1,2,3 null";

    /// The workers fixture (task 355af) on a bridge page (`run_driven`): its document loaded, then
    /// workers.js run, its worker's first message received, and one exchange with it.
    fn workers_fixture() -> Page {
        let mut page = Page::new(Dom::parse("<!doctype html><body><h1>workers</h1></body>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(WORKERS, "workers.js"));
        assert!(page.eval("workersFixture.bumps = 0;", "workers.js"));
        wait_for(&mut page, "workersFixture.log.length === 1");
        assert_eq!(page.eval_string("workersFixture.log.join()", "workers.js"), r#"{"ready":true}"#);
        exchange_worker(&mut page, 2);
        exchange_shared(&mut page, &["a", "b"], 2);
        exchange_nested(&mut page);
        // Messages in flight at the save (stage 2): the worker answered a message and the page has
        // not run the task delivering the answer; a message to the worker waits for its task.
        assert!(page.eval("{ const fx = workersFixture; fx.log.length = 0; fx.expected += 1; fx.bumps++; fx.bump(1); }", "workers.js"));
        // (one task at a time until the page's queue holds the task delivering the answer: the page has
        // no timers of its own here, and a worker's task is not one of its timers)
        for _ in 0..8 {
            if page.eval_number("__mrt.shared.timers.size", "driver") == 1.0 {
                break;
            }
            let next = page.eval_number("__mrt.nextTimerTime()", "driver");
            page.run_timers_stepwise(next as u32 + 1, 1);
        }
        assert_eq!(page.eval_number("__mrt.shared.timers.size", "driver"), 1.0, "the answer's task");
        assert_eq!(page.eval_number("workersFixture.log.length", "workers.js"), 0.0, "delivered before the save");
        assert!(page.eval("{ const fx = workersFixture; fx.inFlight = [fx.expected, fx.bumps]; fx.expected += 5; fx.bumps++; fx.bump(5); }", "workers.js"));
        // a message on the port whose other end is the worker's: its task waits in the worker
        assert!(page.eval("workersFixture.channel.port1.postMessage('in flight');", "workers.js"));
        page
    }

    /// The workers fixture's shared worker: each client named in `clients` posts on its port and gets
    /// the echo with the shared worker's count of connections.
    fn exchange_shared(page: &mut Page, clients: &[&str], connections: u32) {
        let posts: String = clients.iter().map(|c| format!("workersFixture.shared{}.port.postMessage('{c}');", c.to_uppercase())).collect();
        assert!(page.eval(&format!("workersFixture.sharedLog.length = 0; {posts}"), "checkpoint-workers-verify"));
        wait_for(page, &format!("workersFixture.sharedLog.length === {}", clients.len()));
        let mut want: Vec<String> = clients.iter().map(|c| format!("{c}:{{\"echo\":\"{c}\",\"connections\":{connections}}}")).collect();
        want.sort();
        assert_eq!(page.eval_string("workersFixture.sharedLog.slice().sort().join('|')", "checkpoint-workers-verify"), want.join("|"));
    }

    /// The workers fixture's nested worker: a message to the parent goes to its child and back, both
    /// counting the rounds so far.
    fn exchange_nested(page: &mut Page) {
        assert!(page.eval("{ const fx = workersFixture; fx.nestedLog.length = 0; fx.nestedRounds++; fx.parent.postMessage('r'); }", "checkpoint-workers-verify"));
        wait_for(page, "workersFixture.nestedLog.length === 1");
        assert_eq!(
            page.eval_string(
                "{ const fx = workersFixture, n = fx.nestedRounds; const want = JSON.stringify({ fromChild: 'r:' + n, got: n }); fx.nestedLog[0] === want ? 'ok' : fx.nestedLog[0] + ' != ' + want }",
                "checkpoint-workers-verify"
            ),
            "ok"
        );
    }

    /// The workers fixture's port to its worker: what the page posts on it comes back from the worker,
    /// with the worker's count.
    fn exchange_port(page: &mut Page) {
        assert!(page.eval("{ const fx = workersFixture; fx.portLog.length = 0; fx.channel.port1.postMessage('ping'); }", "checkpoint-workers-verify"));
        wait_for(page, "workersFixture.portLog.length === 1");
        assert_eq!(page.eval_string("workersFixture.portLog[0]", "checkpoint-workers-verify"),
            page.eval_string("JSON.stringify({ echo: 'ping', count: workersFixture.expected })", "checkpoint-workers-verify"));
    }

    /// Run the page's tasks, its workers' among them, until `condition` holds (at most 32 rounds).
    fn wait_for(page: &mut Page, condition: &str) {
        for _ in 0..32 {
            if page.eval_number(&format!("({condition}) ? 1 : 0"), "driver") == 1.0 {
                return;
            }
            run_due(page);
        }
        panic!("not reached: {condition}");
    }

    /// Ask the workers fixture's worker to add `n`, and check its answer: the sum of all it was asked
    /// so far, every op it saw, its global's object and its name.
    fn exchange_worker(page: &mut Page, n: u32) {
        assert!(page.eval(
            &format!("{{ const fx = workersFixture; fx.log.length = 0; fx.expected += {n}; fx.bumps++; fx.bump({n}); }}"),
            "checkpoint-workers-verify"
        ));
        wait_for(page, "workersFixture.log.length === 1");
        assert_eq!(
            page.eval_string(
                "{ const fx = workersFixture; const want = JSON.stringify({ count: fx.expected, seen: Array(fx.bumps).fill('bump').join(), \
                   label: 'kept', name: 'fixture' }); fx.log[0] === want ? 'ok' : fx.log[0] + ' != ' + want }",
                "checkpoint-workers-verify"
            ),
            "ok"
        );
    }

    /// Check the workers fixture on a page (workers_check.js), then one exchange with its worker.
    /// With `last` (the last check of a page), also start a new worker, which gets the next id and port
    /// tag and runs, and terminate the fixture's.
    fn verify_workers(page: &mut Page, last: bool) {
        assert!(page.eval(WORKERS_CHECK, "checkpoint-workers-verify"), "workers check failed");
        // (the messages in flight at the first save: each delivered once, the worker's answer first)
        if page.eval_number("workersFixture.inFlight ? 1 : 0", "checkpoint-workers-verify") == 1.0 {
            wait_for(page, "workersFixture.log.length === 2");
            for _ in 0..4 {
                run_due(page);
            }
            // (and the message on the port to the worker: its echo, once. A port's messages and the
            // worker's are of different task sources, whose order HTML leaves open: the echo has the
            // count before the worker's message or after it)
            wait_for(page, "workersFixture.portLog.length === 1");
            assert_eq!(
                page.eval_string(
                    "{ const fx = workersFixture, d = JSON.parse(fx.portLog[0]); d.echo === 'in flight' && (d.count === fx.inFlight[0] || d.count === fx.expected) ? 'ok' : fx.portLog[0] }",
                    "checkpoint-workers-verify"
                ),
                "ok"
            );
            assert_eq!(
                page.eval_string(
                    "{ const fx = workersFixture, [count, bumps] = fx.inFlight; const answer = (c, b) => JSON.stringify({ count: c, \
                       seen: Array(b).fill('bump').join(), label: 'kept', name: 'fixture' }); \
                     const want = [answer(count, bumps), answer(fx.expected, fx.bumps)].join('|'); \
                     const got = fx.log.join('|'); delete fx.inFlight; got === want ? 'ok' : got + ' != ' + want }",
                    "checkpoint-workers-verify"
                ),
                "ok"
            );
        }
        exchange_worker(page, 3);
        exchange_port(page);
        exchange_shared(page, &["a", "b"], 2);
        exchange_nested(page);
        if !last {
            return;
        }
        // a new client of the shared worker connects to the restored one, by its URL and name
        assert!(page.eval("workersFixture.sharedC = workersFixture.connect('c');", "checkpoint-workers-verify"));
        // (c first: its connection and a's port message are of different task sources)
        exchange_shared(page, &["c"], 3);
        exchange_shared(page, &["a"], 3);
        assert!(page.eval(
            "{ const fx = workersFixture; fx.fresh = []; fx.extra = new Worker('data:text/javascript,postMessage(self.name)', { name: 'extra' }); \
               fx.extra.onmessage = e => fx.fresh.push(e.data); }",
            "checkpoint-workers-verify"
        ));
        wait_for(page, "workersFixture.fresh.length === 1");
        assert_eq!(page.eval_string("workersFixture.fresh.join()", "checkpoint-workers-verify"), "extra");
        assert!(page.eval("workersFixture.worker.terminate(); workersFixture.log.length = 0; workersFixture.bump(1);", "checkpoint-workers-verify"));
        for _ in 0..4 {
            run_due(page);
        }
        assert_eq!(page.eval_number("workersFixture.log.length", "checkpoint-workers-verify"), 0.0, "terminated worker answered");
    }

    /// The modules fixture (task 1db3e) on a bridge page (`run_driven`, whose driver serves its
    /// modules): its document loaded, then its module scripts inserted and their tasks run (the
    /// external graph, the inline module, a.js's dynamic import).
    fn modules_fixture() -> Page {
        let mut page = Page::new(Dom::parse("<!doctype html><head></head><body><h1>modules</h1></body>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(MODULES, "modules.js"));
        for _ in 0..8 {
            if page.eval_number("typeof modA === 'object' && modA.dyn && typeof inlineFn === 'function' && typeof classicTwin === 'function' ? 1 : 0", "driver") == 1.0 {
                break;
            }
            run_due(&mut page);
        }
        page
    }

    /// Check the modules fixture on a page (modules_check.js), then run the task of its imports
    /// again and check they gave the same modules.
    fn verify_modules(page: &mut Page) {
        assert!(page.eval(MODULES_CHECK, "checkpoint-modules-verify"), "modules check failed");
        for _ in 0..8 {
            if page.eval_number("modA.again === null ? 0 : 1", "checkpoint-modules-verify") == 1.0 {
                break;
            }
            run_due(page);
        }
        assert_eq!(page.eval_string("String(modA.again)", "checkpoint-modules-verify"), "true", "imports after the check");
    }

    /// The history fixture (task 0f663) on a bridge page in the HTTP viewer's environment (`run_driven`
    /// with an image named history*): its document loaded, then history.js run.
    fn history_fixture() -> Page {
        let mut page = Page::new(Dom::parse(HISTORY_HTML));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(HISTORY, "history.js"));
        // (the hashchange the fragment navigation queued fires before the save)
        run_queued(&mut page);
        assert!(page.eval("historyFixture.log.length = 0;", "history.js"));
        page
    }

    /// Check the history fixture on a page (history_check.js). With `last` (the last check of a page),
    /// also send the viewer a snapshot (its `history` op is the parent's to check), go back twice,
    /// forward by two and back (popstate with each entry's state, hashchange), then back to the earlier document,
    /// a navigation the driver is asked for with the page's entries (`navigate`, refused here).
    fn verify_history(page: &mut Page, last: bool) {
        assert!(page.eval(HISTORY_CHECK, "checkpoint-history-verify"), "history check failed");
        // (task 355af) the operator's frame policy script is installed in this process, by its bridge
        assert_eq!(page.eval_string("JSON.stringify(__mrt.framePolicySetupError)", "checkpoint-history-verify"), "\"\"", "frame policy");
        if !last {
            return;
        }
        assert!(page.eval("__mrt.mirrorSnapshot(1);", "checkpoint-history-verify"));
        let step = |page: &mut Page, script: &str| {
            assert!(page.eval(script, "checkpoint-history-verify"), "{script}");
            run_queued(page);
        };
        step(page, "history.back();");
        step(page, "history.back();");
        step(page, "history.go(2);");
        step(page, "history.back();");
        let log = page.eval_string("historyFixture.log.join('|') + '|' + location.href + '|' + history.length", "checkpoint-history-verify");
        assert_eq!(
            log,
            "pop null true pushed?x=1#frag|hash pushed?x=1#fourth > pushed?x=1#frag|\
             pop {\"n\":1,\"list\":[1,\"two\"],\"nested\":{\"ok\":true}} true pushed?x=1|hash pushed?x=1#frag > pushed?x=1|\
             pop {\"n\":4} true pushed?x=1#fourth|hash pushed?x=1 > pushed?x=1#fourth|\
             pop null true pushed?x=1#frag|hash pushed?x=1#fourth > pushed?x=1#frag|http://localhost:8000/pushed?x=1#frag|5"
        );
        // (task ca4e1c66) the same traversals, as the Navigation API told them
        assert_eq!(page.eval_string("historyFixture.nav.log.join('|')", "checkpoint-history-verify"),
            "traverse to 2|from 3|success|traverse to 1|from 2|success|traverse to 3|from 1|success|traverse to 2|from 3|success");
        assert!(page.eval("if (historyFixture.nav.event.destination.key !== navigation.currentEntry.key) throw Error('destination');", "checkpoint-history-verify"));
        step(page, "history.go(-3);");
        assert_eq!(page.eval_string("location.href", "checkpoint-history-verify"), "http://localhost:8000/pushed?x=1#frag");
    }

    /// The interfaces fixture (task b7da4) on a bridge page (`run_driven`): its document loaded, then
    /// interfaces.js run.
    fn interfaces_fixture() -> Page {
        let mut page = Page::new(Dom::new());
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        // (task 4b303: by the page's parser, whose controls have state keys)
        page.begin_parse(DocumentParser::new("<!doctype html><body><h1>interfaces</h1><div id=kept><form name=kept><input id=kept-text><input id=kept-pw type=password>\
            <input id=kept-hidden type=hidden><button id=kept-button disabled></button></form><select id=kept-select><option>1<option>2</select></div></body>"));
        while page.parse_step() {}
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(INTERFACES, "interfaces.js"));
        // (the reader's read and its events)
        for _ in 0..8 {
            // (task 9f3f1: and the image whose size the image cache keeps)
            if page.eval_number("interfacesFixture.readerLog.length === 2 && interfacesFixture.cachedImage.naturalWidth === 3 && \
                interfacesFixture.runtimeLog.lock === 'held' ? 2 : 0", "driver") == 2.0 {
                break;
            }
            run_due(&mut page);
        }
        page
    }

    /// Check the interfaces fixture on a page (interfaces_check.js). With `last` (the last check of a
    /// page), also read the request's and the response's bodies.
    fn verify_interfaces(page: &mut Page, last: bool) {
        assert!(page.eval(&format!("{{ const checkLast = {last};\n{INTERFACES_CHECK}\n}}"), "checkpoint-interfaces-verify"), "interfaces check failed");
        if !last {
            return;
        }
        // (task ef234) Until the reader's last step too: the count includes the permission and
        // geolocation answers, due by wall time, which can make it before the reader's load and
        // loadend have run (seen in 3c5e4, 6284c, and every full run with CHECKPOINT_JSON in ef234).
        for _ in 0..32 {
            // (and the runtime's tasks pending at the save: task 750b8)
            if page.eval_number("typeof interfacesFixture.bodies === 'string' && interfacesFixture.runtimeLog.length >= 34 && \
                interfacesFixture.runtimeLog.some(e => String(e).startsWith('reader loadend')) ? 1 : 0",
                "checkpoint-interfaces-verify") == 1.0
            {
                break;
            }
            run_due(page);
        }
        assert_eq!(page.eval_string("String(interfacesFixture.bodies)", "checkpoint-interfaces-verify"), "payload true pending 12 a=1");
        // (task 9f3f1) the interfaces check's append, once the fixture's own append ended
        assert!(page.eval("if (interfacesFixture.checkAppend) interfacesFixture.checkAppend();", "checkpoint-interfaces-verify"), "SourceBuffer append");
        // (task 9f3f1) the focused element, and the image cache: an image of the loaded URL has its
        // size at once
        assert_eq!(page.eval_string("String(document.activeElement === interfacesFixture.runtimeLog.focused)", "checkpoint-interfaces-verify"), "true");
        assert_eq!(page.eval_string("{ const i = new Image(); i.src = interfacesFixture.cachedImage.src; i.complete + ' ' + i.naturalWidth; }",
            "checkpoint-interfaces-verify"), "true 3");
        // (task 750b8) the runtime's tasks pending at the save ran once each, in their order. (task
        // 30f05) The permission and geolocation answers are due 1 ms after their calls on the page's
        // clock, which follows wall time, so where they fall among the others varies: they are
        // checked in their own order.
        const ANSWERS: &str = "/^(permission|estimate|persist|notification|position|watch|cleared)/";
        assert_eq!(page.eval_string(&format!("interfacesFixture.runtimeLog.filter(e => !{ANSWERS}.test(e)).join()"), "checkpoint-interfaces-verify"),
            "close true rv,fullscreenerror true true,pointerlockerror,addtrack true TrackEvent,hashchange HashChangeEvent true,decodingInfo boolean,toBlob null,\
             toggle closed closed ToggleEvent,popover toggle closed open true,select true,selectionchange 02,storage runtime null 1 true true,javascript,module true,frame load srcdoc,sourcebuffer updatestart true,reader loadstart 0/6,databases db@1,\
             written load written complete,image error true true,locks query 0 0,javascript link,sourcebuffer update false,sourcebuffer updateend false,reader progress 6/6,\
             blob text abc,reader load 6/6,reader loadend 6/6 h\u{e9}llo 2");
        assert_eq!(page.eval_string(&format!("interfacesFixture.runtimeLog.filter(e => {ANSWERS}.test(e)).join()"), "checkpoint-interfaces-verify"),
            "permission geolocation prompt true,estimate 1000 10,persist true,notification callback denied,notification denied,position 1.5 1000 true,watch 2.5");
    }

    /// The changed built-ins fixture (task 15e1b) on a bridge page (`run_driven`): its document loaded
    /// and its load's tasks run, then patched.js.
    fn patched_fixture() -> Page {
        let mut page = Page::new(Dom::parse("<!doctype html><body><h1>patched</h1></body>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        for _ in 0..4 {
            run_due(&mut page);
        }
        assert!(page.eval(PATCHED, "patched.js"));
        page
    }

    /// Check the changed built-ins fixture on a page (patched_check.js).
    fn verify_patched(page: &mut Page) {
        assert!(page.eval(PATCHED_CHECK, "checkpoint-patched-verify"), "patched check failed");
    }

    /// The observers fixture (task 80601) on a bridge page (`run_driven`): its document loaded and its
    /// load's tasks run, then observers.js run through its phases (see the script), whose work stays
    /// pending until the last check.
    fn observers_fixture() -> Page {
        let mut page = Page::new(Dom::parse("<!doctype html><body><h1>observers</h1></body>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        for _ in 0..4 {
            run_due(&mut page);
        }
        assert!(page.eval(OBSERVERS, "observers.js"));
        wait_for(&mut page, "observersFixture.phaseA()");
        assert!(page.eval("observersFixture.phaseB();", "observers.js"));
        // (one task at a time, until the tick queued io2's delivery)
        let queued = "[...__mrt.shared.timers.values()].some(t => t.callback && t.callback.name === 'intersectionDelivery')";
        for _ in 0..8 {
            if page.eval_number(&format!("({queued}) ? 1 : 0"), "driver") == 1.0 {
                break;
            }
            let next = page.eval_number("__mrt.nextTimerTime()", "driver");
            page.run_timers_stepwise(next as u32 + 1, 1);
        }
        assert_eq!(page.eval_number(&format!("({queued}) ? 1 : 0"), "driver"), 1.0, "io2's delivery not queued");
        assert!(page.eval("observersFixture.phaseC();", "observers.js"));
        page
    }

    /// Check the observers fixture on a page (observers_check.js). With `last` (the last check of a
    /// page), also run the page's tasks and the clock past the timeouts, and check what ran.
    fn verify_observers(page: &mut Page, last: bool) {
        assert!(page.eval(&format!("{{ const checkLast = {last};\n{OBSERVERS_CHECK}\n}}"), "checkpoint-observers-verify"), "observers check failed");
        if !last {
            return;
        }
        assert_eq!(page.eval_number("observersFixture.beforeRun() ? 1 : 0", "checkpoint-observers-verify"), 1.0, "observers beforeRun");
        wait_for(page, "observersFixture.log.length >= 3 && observersFixture.seen.length >= 5 && observersFixture.tasks.length >= 5");
        // (past the far timeout, which its request's run cancelled)
        page.run_timers_stepwise(31_000, 500);
        assert_eq!(page.eval_number("observersFixture.finish() ? 1 : 0", "checkpoint-observers-verify"), 1.0, "observers finish");
        wait_for(page, "observersFixture.seen.length >= 6");
        for _ in 0..4 {
            run_due(page);
        }
        assert_eq!(page.eval_number("observersFixture.resized() ? 1 : 0", "checkpoint-observers-verify"), 1.0, "observers resized");
        let (width, height) = mrt_js::viewport();
        page.resize_viewport(600, height);
        wait_for(page, "observersFixture.media.length >= 1");
        assert_eq!(page.eval_number("observersFixture.narrowed() ? 1 : 0", "checkpoint-observers-verify"), 1.0, "observers narrowed");
        page.resize_viewport(width, height);
    }

    /// The animations fixture (task 7858b) on a bridge page: its document loaded and its load's tasks
    /// run, then animations.js, whose finish and cancel events stay queued until the last check.
    fn animations_fixture() -> Page {
        let mut page = Page::new(Dom::parse("<!doctype html><body><h1>animations</h1></body>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        for _ in 0..4 {
            run_due(&mut page);
        }
        assert!(page.eval(ANIMATIONS, "animations.js"));
        page
    }

    /// Check the animations fixture on a page (animations_check.js). With `last` (the last check of a
    /// page), also run the page's clock past the running animation's end: the queued events fire
    /// once, then the running one finishes once at its saved end, and the dropped one leaves the
    /// animations in effect.
    fn verify_animations(page: &mut Page, last: bool) {
        assert!(page.eval(&format!("{{\n{ANIMATIONS_CHECK}\n}}"), "checkpoint-animations-verify"), "animations check failed");
        if !last {
            return;
        }
        // (task 602f2: the first finished promise of the cancelled animation, rejected with its
        // DOMException, was saved)
        assert!(page.eval(
            "animationsFixture.firstFinished.catch(e => animationsFixture.log.push('first:' + e.name + (e instanceof DOMException ? '' : '?')));",
            "checkpoint-animations-verify"
        ));
        let now = page.eval_number("performance.now()", "driver") as u32;
        page.run_timers_stepwise(now + 11_000, 100);
        assert_eq!(
            page.eval_string(
                "{ const fx = animationsFixture; JSON.stringify([fx.log, fx.running.playState, fx.running.currentTime, \
                   document.getAnimations().map(a => a.id), fx.paused.currentTime, fx.idle.playState]) }",
                "checkpoint-animations-verify"
            ),
            r#"[["finished:finished","cancelled:rejected:AbortError","first:AbortError","finished:finish:100:true","cancelled:oncancel:cancel","running:finished:true","running:dropped:true","running:onfinish:10000"],"finished",10000,["running","paused","finished"],500,"idle"]"#
        );
    }

    /// The streams fixture (task 3ccb9) on a bridge page: its document loaded and its load's tasks run,
    /// then streams.js.
    fn streams_fixture() -> Page {
        let mut page = Page::new(Dom::parse("<!doctype html><body><h1>streams</h1></body>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        for _ in 0..4 {
            run_due(&mut page);
        }
        assert!(page.eval(STREAMS, "streams.js"));
        run_due(&mut page);
        page
    }

    /// Check the streams fixture on a page (streams_check.js). With `last` (the last check of a page),
    /// also read every stream on (finish()): the queued chunks, the pending read, the writes and the
    /// transforms go on from where they were.
    fn verify_streams(page: &mut Page, last: bool) {
        assert!(page.eval(&format!("{{\n{STREAMS_CHECK}\n}}"), "checkpoint-streams-verify"), "streams check failed");
        if !last {
            return;
        }
        assert!(page.eval("streamsFixture.finish();", "checkpoint-streams-verify"));
        wait_for(page, "streamsFixture.done");
        assert_eq!(
            page.eval_string("JSON.stringify([streamsFixture.log, streamsFixture.out])", "checkpoint-streams-verify"),
            r#"[["w2 done","read:x:false","closed","writer closed"],["idle:a","idle:bb:pull|pull|pull","idle:pull|pull|pull|cancel:bye","written:w1|w2|w3|<close>","t:ONE","t:TWO","t:END","t:done=true","dec:€","enc:97","enc:240.159.152.128","body:hello body","body:done=true","response2:second","blob:blob","bytes:1.2.3.4.5:16","errored:boom","pull:p1","pull:p2","start:after start","s1 done","slow:s1|s2|<close>","st:t1!","tee1:z","tee2:x|y|z","it:2","it:done=true","wait:late:false","wait:stop:true","from:f2","fromAsync:async","piped:q1|q2|<close>","through:H2","bodyText:part","requestText:part","requestCopy:xy","requestClone:xy:true","bodyForm:true:a,1|b,é","inflated:hello hello hello"]]"#
        );
    }

    /// Check the frames fixture on a page (frames_check.js). With `last` (the last check of a page),
    /// also move the page's clock to the frame's timeout, navigate the srcdoc frame to another
    /// document and remove the blank frame: the frame's window stays the same object with its new
    /// document, and the removed frame's window is closed.
    fn verify_frames(page: &mut Page, last: bool) {
        // (task 4d7ea) a machine as slow as CHECKPOINT_FRAMES_DELAY_MS says, before each check
        if let Ok(ms) = std::env::var("CHECKPOINT_FRAMES_DELAY_MS") {
            std::thread::sleep(std::time::Duration::from_millis(ms.parse().expect("CHECKPOINT_FRAMES_DELAY_MS")));
        }
        assert!(page.eval(FRAMES_CHECK, "checkpoint-frames-verify"), "frames check failed");
        // (task 355af) the removed frame's window: closed, not among the frames, its realm's function runs
        assert_eq!(
            page.eval_string(
                "{ const fx = framesFixture; JSON.stringify([fx.gone.closed, frames.length, fx.gone !== frames[0] && fx.gone !== frames[1], fx.goneFn(), \
                   fx.goneFn instanceof Function]) }",
                "checkpoint-frames-verify"
            ),
            "[true,2,true,7,false]"
        );
        if !last {
            return;
        }
        // the started port's message, delivered once (its task was queued at the save)
        // (task 355af) the window messages waiting at the saves, each once, in order, before the port's
        wait_for(page, "framesFixture.log.includes('p1:hello')");
        let logs = "framesFixture.log.join() + '|' + frames[0].eval('state.seen.join()')";
        let frame_seen = r#"frame:click,msg:{"greet":"top","list":[1,"two"]}:true:true"#;
        assert_eq!(
            page.eval_string(logs, "checkpoint-frames-verify"),
            format!("win-self:true,win-up:true,p1:hello|{frame_seen}")
        );
        // then the frame's timeout, still due 10 minutes after the frame set it: the clock is moved
        // there, not waited for
        // (the first animation frame of the windows, saved before it, comes before that)
        run_queued(page);
        // (task e991ef19) the two ports' messages in the order they were posted, before the timer that
        // came due since; the message from another thread is taken before the timer, and delivered by
        // a task queued then, after it
        assert_eq!(page.eval_string("framesFixture.order.join()", "checkpoint-frames-verify"), "b:first,a:second,timer,a:second");
        let due = page.eval_number("__mrt.nextTimerTime()", "driver");
        let set = |i: u32| format!("framesFixture.timerSet[{i}] + 600000");
        let (from, to) = (page.eval_number(&set(0), "driver"), page.eval_number(&set(1), "driver"));
        assert!(from - 1.0 <= due && due <= to + 1.0, "the frame's timer is due at {due}, not {from} to {to}");
        assert!(page.eval(&format!("__mrt.setClock({due});"), "driver"));
        run_due(page);
        assert_eq!(
            page.eval_string(logs, "checkpoint-frames-verify"),
            format!("win-self:true,win-up:true,p1:hello,frame timer|{frame_seen}")
        );
        // the waiting port started gets its three messages in order; a message back reaches the frame's port
        assert!(page.eval(
            "{ const fx = framesFixture; fx.log.length = 0; frames[0].eval('state.seen.length = 0');\
             fx.waiting.port1.onmessage = e => fx.log.push('w:' + (e.data instanceof FileList ? \
               [e.data.length, e.data[0].name, e.data[0].size, e.data[0].type, e.data[0].lastModified].join('/') : JSON.stringify(e.data))); fx.channel.port1.postMessage('back'); }",
            "checkpoint-frames-verify"
        ));
        run_queued(page);
        assert_eq!(
            page.eval_string("framesFixture.log.join() + '|' + frames[0].eval('state.seen.join()')", "checkpoint-frames-verify"),
            r#"w:"w1",w:{"n":2},w:1/one.txt/3/text/plain/5|port:back"#
        );
        assert!(page.eval(
            "framesFixture.before = frames[0]; document.getElementById('inner').srcdoc = '<p id=q>second</p>';",
            "checkpoint-frames-verify"
        ));
        run_queued(page);
        let after = page.eval_string(
            "{ const fx = framesFixture, inner = document.getElementById('inner');\
             JSON.stringify([frames[0] === fx.before, inner.contentDocument.getElementById('q').textContent, fx.next() === fx.expected++,\
               (document.getElementById('blank').remove(), fx.held.closed), frames.length, inner.contentWindow.document.URL]) }",
            "checkpoint-frames-verify",
        );
        assert_eq!(after, r#"[true,"second",true,true,1,"about:srcdoc"]"#);
    }

    /// Check the scheduled fixture on a page (scheduled_check.js); with `last` (the last check of a
    /// page) also abort its signals and check the abort steps, then run the page's timers for 2.5 s
    /// of its clock and check their order (scheduled_timers.js).
    fn verify_scheduled(page: &mut Page, last: bool) {
        assert!(page.eval(&format!("{{ const checkLast = {last};\n{SCHEDULED_CHECK}\n}}"), "checkpoint-scheduled-verify"));
        if last {
            let now = page.eval_number("performance.now()", "driver") as u32;
            page.run_timers_stepwise(now + 2500, 100);
            assert!(page.eval(SCHEDULED_TIMERS, "checkpoint-scheduled-timers"));
        }
    }

    /// The collections fixture (task 0f662), on a page without the bridge or with it (`run_driven`),
    /// its document loaded as an embedder finishes a load.
    fn collections_fixture(bridge: bool) -> Page {
        let mut page = Page::new(Dom::parse(COLLECTIONS_HTML));
        if bridge {
            page.enable_bridge();
            assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        }
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(bridge || page.checkpoint_fixture_members());
        assert!(page.eval(COLLECTIONS, "collections.js"));
        if bridge {
            assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
            // the events the fixture's changes queued (selection, scroll) fire before the save
            run_queued(&mut page);
        }
        page
    }

    /// The clicks fixture (task 7d843) on a bridge page: its clicks made, and the form's answer loaded.
    fn clicks_fixture() -> Page {
        // (the bridge URL's own origin, which a reloaded frame's new window has: task d9459)
        let global = mrt_js::GlobalOptions { origin: "http://localhost:8000".into(), ..mrt_js::GlobalOptions::localhost() };
        let mut page = Page::with_global(Dom::parse(CLICKS_HTML), &global);
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL), "bridge.js threw");
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(CLICKS, "clicks.js"));
        wait_for(&mut page, "clicksFixture.answered()");
        load_answers(&mut page);
        // (the frames' new documents have a first animation frame to come, for their pagereveal events)
        run_queued(&mut page);
        page
    }

    /// Load the clicks fixture's three POST answers (task d9459), with the history entries they are for.
    fn load_answers(page: &mut Page) {
        for (script, loads) in [
            ("fx.load(['redirected', 'rewritten', 'stale'])", true),
            ("fx.replaceState('rewritten', null); fx.replaceState('stale', { n: 1 })", false),
            ("fx.load(['stale'])", true),
        ] {
            assert!(page.eval(&format!("{{ const fx = clicksFixture; {script}; }}"), "clicks-answers"), "{script}");
            if loads {
                wait_for(page, "clicksFixture.loaded()");
            }
        }
    }

    /// Check the clicks fixture on a page: the frame's document, the kept events dispatched again, and
    /// another submission from the image button's last point.
    fn verify_clicks(page: &mut Page) {
        assert!(page.eval(CLICKS_CHECK, "checkpoint-clicks-verify"), "clicks check failed");
        wait_for(page, "clicksFixture.answered()");
        // (task d9459) each POST answer is reloaded as its frame's state says, then loaded again
        assert!(page.eval("clicksFixture.reload()", "clicks-reload"), "clicks reload");
        wait_for(page, "clicksFixture.loaded()");
        load_answers(page);
    }

    /// Check the collections fixture on a page: [SameObject] identity and expandos, live lists that
    /// follow a DOM change (made and undone here), the static snapshot that does not, the maps and
    /// declarations over the restored DOM, and a list only its expando keeps.
    fn verify_collections(page: &mut Page) {
        let bridged = page.eval_number("lists.bridged ? 1 : 0", "checkpoint-kind") == 1.0;
        assert!(bridged || page.checkpoint_fixture_members());
        assert!(page.eval(
            r#"{
              const fail = what => { throw Error("collections fixture: " + what); };
              const aid = lists.bridged ? null : checkpointFixtureMember;
              delete globalThis.checkpointFixtureMember;
              const member = (object, iface, name) => aid && !(name in object) ? aid(iface, name)[0] : null;
              const get = (object, iface, name) => { const f = member(object, iface, name); return f ? f.call(object) : object[name]; };
              const call = (object, iface, name, ...args) => { const f = member(object, iface, name); return f ? f.apply(object, args) : object[name](...args); };
              const list = document.getElementById("list");
              const e = lists.expected;
              if (list.childNodes !== lists.childNodes || lists.childNodes.note !== "childNodes expando" ||
                  !(lists.childNodes instanceof NodeList)) fail("childNodes identity");
              if (list.children !== lists.children || !(lists.children instanceof HTMLCollection)) fail("children identity");
              if (document.getElementsByTagName("li") !== lists.byTag || document.getElementsByClassName("item") !== lists.byClass ||
                  call(document, "Document", "getElementsByName", "field") !== lists.byName || get(document, "Document", "forms") !== lists.forms ||
                  call(document, "Document", "getElementsByTagNameNS", "http://www.w3.org/1999/xhtml", "li") !== lists.byTagNS) fail("getElementsBy* identity");
              if (document.body.children.note !== "kept by expando") fail("preserved list");
              if (lists.byClass.custom() !== "custom 2" || Object.getPrototypeOf(lists.byClass) !== lists.proto) fail("list prototype");
              // live lists follow the DOM; the snapshot does not
              const li = document.createElement("li");
              li.className = "item";
              list.appendChild(li);
              if (lists.childNodes.length !== e.items + 1 || lists.byTag.length !== e.li + 1 || lists.byClass.length !== 3 ||
                  lists.byTagNS.length !== e.li + 1 || lists.children[e.items] !== li || lists.all.length !== e.all + 1) fail("live lists");
              if (lists.snapshot.length !== e.snapshot || lists.snapshot.note !== "snapshot expando" ||
                  !(lists.snapshot instanceof NodeList) || lists.snapshot[0] !== list.firstChild) fail("static list");
              li.remove();
              if (lists.childNodes.length !== e.items || lists.byTag.length !== e.li) fail("live lists after removal");
              if (lists.byName.length !== 1 || lists.byName[0].id !== "text" || lists.forms.length !== 2) fail("byName or forms");
              // token list, dataset, attributes, document.all, declarations
              if (list.classList !== lists.classList || !lists.classList.contains("box") || lists.classList.length !== 2) fail("classList");
              lists.classList.add("added");
              if (list.className !== "box items added") fail("classList write");
              lists.classList.remove("added");
              if (get(list, "HTMLElement", "dataset") !== lists.dataset || lists.dataset.saved !== "yes" || lists.dataset.note !== "dataset expando") fail("dataset");
              {
                const svg = document.getElementById("svg-dataset");
                if (get(svg, "SVGElement", "dataset") !== lists.svgDataset || lists.svgDataset.appSection !== "mail" ||
                    svg.getAttribute("data-app-section") !== "mail" || lists.svgDataset.note !== "svg dataset expando") fail("svg dataset");
              }
              if (get(list, "Element", "attributes") !== lists.attributes || lists.attributes.getNamedItem("title").value !== "list") fail("attributes");
              if (get(document, "Document", "all") !== lists.all || typeof lists.all !== "undefined" || lists.all.length !== e.all || lists.all.twin.length !== 2) fail("document.all");
              if (lists.named.length !== 2 || lists.named[1].localName !== "img") fail("document.all named list");
              if (list.style !== lists.style || lists.style.color !== "rgb(255, 0, 0)") fail("inline style");
              if (lists.computed.color !== "rgb(255, 0, 0)" || lists.computed.display !== "block") fail("computed style");
              lists.style.color = "rgb(0, 0, 255)";
              if (lists.computed.color !== "rgb(0, 0, 255)") fail("computed style is live");
              lists.style.color = "rgb(255, 0, 0)";
              if (lists.bridged) {
                const form = document.querySelector("form");
                if (form.elements !== lists.elements || lists.elements.note !== "elements expando" ||
                    !(lists.elements instanceof HTMLFormControlsCollection) || lists.elements.length !== 4 ||
                    lists.elements.namedItem("field") !== document.getElementById("text")) fail("form.elements");
                const select = document.querySelector("select");
                if (select.options !== lists.options || !(lists.options instanceof HTMLOptionsCollection) || lists.options.length !== 3) fail("select.options");
                if (document.getElementById("text").labels !== lists.labels || lists.labels.length !== 1) fail("labels");
                if (document.styleSheets !== lists.sheets || lists.sheets.length !== 1) fail("styleSheets");
                if (lists.attr.childNodes !== lists.attrChildren || lists.attrChildren.length !== 0) fail("Attr childNodes");
                // form state outside the DOM, and the arena's form bits that :checked and :invalid match
                const text = document.getElementById("text"), check = document.getElementById("check");
                if (text.value !== "typed value" || text.selectionStart !== 2 || text.selectionEnd !== 5) fail("input value " + text.value);
                if (text.validationMessage !== "custom error" || !text.validity.customError || document.querySelector("input:invalid") !== text) fail("custom validity");
                if (!check.checked || document.querySelector("input:checked") !== check) fail("checkedness");
                if (document.getElementById("area").value !== "typed\ntext") fail("textarea value");
                const output = document.getElementById("out"), image = document.getElementById("image");
                const shop = [...new FormData(document.getElementById("shop"), image)].join();
                if (shop !== "r,60,x,7,y,9") fail("range value and click point " + shop);
                const file = document.getElementById("file");
                if (file.files !== lists.files || file.webkitEntries !== lists.entries || !(lists.files instanceof FileList) ||
                    lists.files.length !== 0 || lists.files.item(0) !== null) fail("file lists ");
                file.files = lists.files;
                if (file.files !== lists.files) fail("a restored FileList set");
                // (setting files makes a new webkitEntries, as in Firefox)
                lists.entries = file.webkitEntries;
                const button = document.getElementById("button"), pop = document.getElementById("pop");
                if (button.popoverTargetElement !== pop || button.commandForElement !== output) fail("button targets");
                if (pop.togglePopover() !== false || pop.togglePopover() !== true) fail("open popover");
                // (task 56a13) a modal dialog, and in it an open popover that opened another one, which closes with it
                const { dialog, outer, inner } = lists.shown, order = [];
                if (!dialog.matches(":modal") || !outer.matches(":popover-open") || !inner.matches(":popover-open")) fail("shown elements");
                for (const el of [outer, inner]) el.onbeforetoggle = e => order.push((el === inner ? "inner " : "outer ") + e.newState);
                outer.hidePopover();
                if (order.join() !== "inner closed,outer closed" || outer.matches(":popover-open")) fail("nested popovers " + order);
                for (const el of [outer, inner]) el.onbeforetoggle = null;
                // (task 35e9f) the page beside the dialog is inert, a close request reaches the dialog and
                // the CloseWatcher, and the dialog gives the focus back
                const { watcher } = lists, asked = [];
                button.focus();
                if (document.activeElement === button) fail("the focus beside a modal dialog");
                for (const el of [dialog, watcher]) el.oncancel = e => { e.preventDefault(); asked.push(e.cancelable, e.target === el); };
                dialog.requestClose();
                watcher.requestClose();
                if (asked.join() !== "true,true,true,true" || !dialog.open || !(watcher instanceof CloseWatcher)) fail("close requests " + asked);
                for (const el of [dialog, watcher]) el.oncancel = null;
                dialog.close();
                if (dialog.matches(":modal") || document.activeElement !== button) fail("the focus after a modal dialog");
                dialog.showModal();
                try { dialog.showPopover(); fail("a modal dialog as a popover"); } catch (e) { if (e.name !== "NotSupportedError") throw e; }
                outer.showPopover();
                inner.showPopover({ source: outer.firstChild });
                // (task 7b792) the files of an input, and a DataTransfer whose lists are still live
                const { picked, transfer, transferItem } = lists, pickedForm = document.createElement("form");
                pickedForm.append(picked);
                const sent = new FormData(pickedForm).getAll("picked");
                if (picked.value !== "C:\\fakepath\\one.txt" || picked.validity.valueMissing || sent.length !== 1 || sent[0] !== picked.files[0] ||
                    sent[0].name !== "one.txt" || sent[0].size !== 3 || sent[0].lastModified !== 5) fail("an input's files");
                if (picked.files !== transfer.files || transfer.files.length !== 2 || !(transfer instanceof DataTransfer) || transfer.items.length !== 3 ||
                    transfer.items[1] !== transferItem || transferItem.getAsFile() !== sent[0] || transfer.types !== lists.transferTypes ||
                    transfer.types.join() !== "text/plain,Files" || transfer.getData("text") !== "carried") fail("DataTransfer");
                const deep = lists.folderFile;
                if (deep.webkitRelativePath !== "docs/deep.bin" || deep.name !== "deep.bin" || deep.size !== 2 || deep.lastModified !== 5 ||
                    sent[0].webkitRelativePath !== "") fail("webkitRelativePath");
                const { entry, entryReader, dropped, droppedEntry } = lists;
                if (!(entry instanceof FileSystemFileEntry) || !(entry instanceof FileSystemEntry) || entry.fullPath !== "/one.txt" || entry.filesystem.root.fullPath !== "/" ||
                    !(entryReader instanceof FileSystemDirectoryReader) || !entry.filesystem.name) fail("a FileSystemEntry");
                if (dropped.webkitEntries.length !== 1 || dropped.webkitEntries[0] !== droppedEntry || droppedEntry.fullPath !== "/docs" || !droppedEntry.isDirectory ||
                    dropped.files.length !== 1 || dropped.files[0].name !== "docs") fail("webkitEntries");
                const { pasted, typed } = lists;
                if (!(pasted instanceof ClipboardEvent) || pasted.clipboardData.getData("text") !== "pasted" || pasted.clipboardData.effectAllowed !== "uninitialized" ||
                    typed.dataTransfer !== transfer || new ClipboardEvent("x", { dataType: "a", data: "b" }).clipboardData.getData("a") !== "b") fail("ClipboardEvent");
                const { clip, clipboard } = lists;
                if (clip && (!(clip instanceof ClipboardItem) || clip.types.join() !== "text/plain,image/png" || clip.presentationStyle !== "inline" ||
                    clipboard !== navigator.clipboard || !(clipboard instanceof Clipboard))) fail("ClipboardItem");
                // (the checks run again on a page saved after them, so they leave everything as it was)
                const added = transfer.items.add(new File([], "three.txt"));
                if (picked.files.length !== 3 || picked.files[2] !== added.getAsFile() || new FormData(pickedForm).getAll("picked").length !== 1) fail("a restored DataTransfer changed");
                transfer.items.remove(3);
                if (picked.files.length !== 2 || 2 in picked.files || transfer.items.length !== 3) fail("a restored DataTransfer changed back");
                lists.transferTypes = transfer.types;
                const copy = picked.cloneNode();
                if (copy.files.length !== 1 || copy.files[0] !== sent[0]) fail("a copy's files");
                copy.value = "";
                if (copy.files.length !== 0 || !copy.validity.valueMissing || picked.validity.valueMissing) fail("an input's files dropped");
                picked.remove();
                if (output.value !== "now" || output.defaultValue !== "first") fail("output value " + output.value + " " + output.defaultValue);
                if (select.selectedIndex !== 2 || select.value !== "three" || lists.options.selectedIndex !== 2 ||
                    document.querySelector("option:checked").textContent !== "three") fail("selectedness");
                // sheet identity and the rule script added
                if (document.querySelector("style").sheet !== lists.sheet || lists.sheet.note !== "sheet expando" || lists.sheets[0] !== lists.sheet) fail("sheet identity");
                if (getComputedStyle(document.querySelector("li")).marginLeft !== "7px") fail("inserted rule");
                // scrolling
                const box = document.getElementById("box");
                if (scrollY !== 120 || document.documentElement.scrollTop !== 120 || box.scrollTop !== 30) fail("scroll offsets " + scrollY + " " + box.scrollTop);
                if (box.firstElementChild.getBoundingClientRect().top - box.getBoundingClientRect().top !== e.boxChildTop ||
                    list.getBoundingClientRect().top !== e.listTop) fail("scrolled layout");
                // sessionStorage
                if (sessionStorage.length !== 2 || sessionStorage.getItem("saved") !== "session value" ||
                    sessionStorage.getItem("unicode") !== "\u00e9\u4e2d\ud83d\ude00" || sessionStorage.key(0) !== "saved") fail("sessionStorage");
              }
            }"#,
            "checkpoint-collections-verify",
        ));
        // (the toggle events of the popovers hidden and shown again)
        run_queued(page);
    }

    /// The driver's reply to a bridge request: the environment, a live fetch job that never ends, a
    /// WebSocket that opens with no events, and null for anything else.
    fn driver_reply(request: &Value, env: &Value) -> Value {
        const PIXEL_URL: &str = "http://localhost:8000/pixel.png";
        match (request["op"].as_str(), request["call"].as_str()) {
            (Some("env"), _) => json!({ "ok": env }),
            // (task 64af4) the other-origin frames fixture's same-site frame, and its data: frame
            (Some("frameOpen"), _) => json!({ "ok": { "id": REMOTE_ID } }),
            (Some("site"), _) if request["url"].as_str().is_some_and(|url| url.starts_with("http://localhost:")) => json!({ "ok": "http://localhost" }),
            (Some("frameContext"), _) if request["url"] == ALPHA_URL => json!({ "ok": { "ctx": "mrt-ctx-0", "url": ALPHA_URL,
                "body": ALPHA_HTML, "type": "text/html", "origin": "http://localhost:8001", "secure": false, "isolated": false } }),
            (Some("fetch"), None) if request["url"].as_str().is_some_and(|url| url.starts_with("data:text/html,")) => {
                let body = &request["url"].as_str().unwrap()["data:text/html,".len()..];
                json!({ "ok": { "status": 200, "url": request["url"], "headers": [["content-type", "text/html"]], "body": body } })
            }
            // (task 7d843) the clicks fixture's form answers, documents in its frames; (task d9459) those
            // to a POST have an id, and one came after a redirect
            (Some("fetch"), Some("start")) if request["url"].as_str().is_some_and(|url| url.starts_with("http://localhost:8000/answer.html?")) => {
                let mut ok = json!({ "status": 200, "url": request["url"], "referrer": "http://localhost:8000/",
                    "headers": [["content-type", "text/html"]], "body": "<p>answer</p>", "ms": 0 });
                if request["method"] == "POST" {
                    ok["postedAnswer"] = json!("7");
                    ok["redirected"] = json!(request["url"].as_str().unwrap().ends_with("?redirected"));
                }
                json!({ "ok": ok })
            }
            (Some("fetch"), Some("start" | "poll")) => json!({ "ok": { "job": 1 } }),
            (Some("ws"), Some("open")) => json!({ "ok": { "id": 1, "url": request["url"], "events": [] } }),
            (Some("ws"), Some("poll")) => json!({ "ok": {} }),
            (Some("webgl"), _) => json!({ "ok": { "result": true } }),
            // (task cdad1) a media type Firefox plays, for the interfaces fixture's SourceBuffer
            (Some("mediaType"), _) => json!({ "ok": [true, "probably"] }),
            // (task 9f3f1) localStorage, empty, whose writes succeed (the interfaces fixture's storage
            // event), and a 3 x 2 image (its image cache)
            (Some("storage"), Some("items")) => json!({ "ok": [] }),
            (Some("storage"), Some("setItem")) => json!({ "ok": true }),
            // (task 30f05) Firefox's permission answers: a query's state, a position, the storage
            // estimate, persisted and persist, and the notification permission asked for
            (Some("idb"), Some("databases")) => json!({ "ok": { "value": [{ "name": "db", "version": 1 }], "ms": 0 } }),
            (Some("permissions"), Some("query")) => json!({ "ok": { "value": { "name": request["desc"]["name"], "state": "prompt" }, "ms": 0 } }),
            (Some("permissions"), Some("geolocation")) => json!({ "ok": { "value": { "position": { "timestamp": 1000,
                "coords": { "latitude": 1.5, "longitude": 2.5, "accuracy": 10 } } }, "ms": 0 } }),
            (Some("permissions"), Some("estimate")) => json!({ "ok": { "value": { "quota": 1000, "usage": 10 }, "ms": 0 } }),
            (Some("permissions"), Some("persisted" | "persist")) => json!({ "ok": { "value": true, "ms": 0 } }),
            (Some("permissions"), Some("requestNotification")) => json!({ "ok": { "value": "denied", "ms": 0 } }),
            // (task 30f05) an image whose answer takes 50 ms: still loading at a refusal case's save
            (Some("image"), _) if request["url"] == "http://localhost:8000/slow.png" => json!({ "ok": { "ok": true, "width": 5, "height": 4, "ms": 50 } }),
            (Some("image"), _) if request["url"] == PIXEL_URL => json!({ "ok": { "ok": true, "width": 3, "height": 2, "ms": 0 } }),
            _ => json!({ "ok": null }),
        }
    }

    /// The driver's reply to a fetch of the modules fixture's files (task 1db3e): the file while a
    /// source page loads, a failed fetch (null) on a restore, which must fetch none; no live job for
    /// a prefetch (the bridge then fetches the module itself); None for any other request.
    fn module_reply(request: &Value, mode: &str) -> Option<Value> {
        let name = request["url"].as_str()?.strip_prefix(MODULES_URL)?;
        if request["op"] != "fetch" {
            return None;
        }
        if request.get("call").is_some() {
            return Some(json!({ "ok": null }));
        }
        let file = MODULE_FILES.iter().find(|(file, ..)| *file == name).filter(|_| mode.starts_with("capture"));
        Some(match file {
            Some((_, content_type, body)) => json!({ "ok": { "status": 200, "url": request["url"],
                "headers": [["content-type", content_type]], "body": body } }),
            None => json!({ "ok": null }),
        })
    }

    /// Run this test in `mode` as a child whose bridge talks to this process, which answers as the
    /// launcher's driver does: a request on the child's stdout, the reply on its stdin. Returns the
    /// child's other output lines.
    fn run_driven(mode: &str, path: &Path, recapture: Option<&Path>) -> String {
        run_served(mode, path, recapture, None)
    }

    /// An API service process (mrt-api, task 7cf87) on a profile store directory, which the driver
    /// forwards the page's profile-backed calls to, as the launcher does: each request with the
    /// partition (`site`, `top`) of the runtime that made it. `API_BIN` names the binary (default:
    /// mrt-api/target/release/mrt-api, built with `cargo build --release` in mrt-api).
    pub struct Api {
        child: std::process::Child,
        input: std::process::ChildStdin,
        output: std::io::BufReader<std::process::ChildStdout>,
        pub site: String,
        pub top: String,
        /// Every forwarded request, in order: its op and call.
        pub log: Vec<String>,
    }

    /// The ops the API service answers for the page in these tests: its profile data and keys.
    const API_OPS: &[&str] = &["idb", "crypto", "storage", "cookie", "permissions", "checkpointKeys"];

    impl Api {
        pub fn start(store: &Path, site: &str, top: &str) -> Api {
            use std::process::Stdio;
            let bin = std::env::var_os("API_BIN").map(PathBuf::from).unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../mrt-api/target/release/mrt-api")
            });
            let mut child = Command::new(&bin)
                .env("API_STORE", store)
                .env_remove("API_PROFILE")
                .env_remove("API_FETCH_SOCKET")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap_or_else(|e| panic!("mrt-api at {bin:?} (build it in mrt-api, or set API_BIN): {e}"));
            let input = child.stdin.take().unwrap();
            let output = std::io::BufReader::new(child.stdout.take().unwrap());
            Api { child, input, output, site: site.into(), top: top.into(), log: vec![] }
        }

        /// The service's reply to `request`, or None when its op is not the service's.
        fn call(&mut self, request: &Value) -> Option<Value> {
            use std::io::{BufRead, Write};
            let op = request["op"].as_str()?;
            if !API_OPS.contains(&op) {
                return None;
            }
            let call = if op == "cookie" {
                if request.get("value").is_some() { "set" } else { "get" }
            } else {
                request["call"].as_str().unwrap_or("")
            };
            self.log.push(format!("{op} {call}"));
            let mut request = request.clone();
            request["site"] = json!(self.site);
            request["top"] = json!(self.top);
            writeln!(self.input, "{request}").and_then(|()| self.input.flush()).unwrap();
            let mut line = String::new();
            self.output.read_line(&mut line).unwrap();
            Some(serde_json::from_str(&line).unwrap())
        }

        /// End the process, as a restart of the API service does.
        pub fn stop(mut self) {
            drop(self.input);
            let _ = self.child.wait();
        }
    }

    /// `run_driven` with the page's profile-backed calls answered by `api` (task 7cf87).
    fn run_served(mode: &str, path: &Path, recapture: Option<&Path>, api: Option<&mut Api>) -> String {
        run_logged(mode, path, recapture, api).0
    }

    /// The environment the driver gives a child's bridge: ENV, or for the history fixture (an image
    /// named history*, task 0f663) the HTTP viewer's, and on its first load (`capture`) an earlier
    /// document's entry in env.navigation. A restore gets no env.navigation: its history is the image's.
    fn driver_env(mode: &str, path: &Path) -> Value {
        let mut env: Value = serde_json::from_str(ENV).unwrap();
        if mode == "refuse-viewer-services" {
            env["httpViewer"] = json!(true);
        }
        if path.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with("history")) {
            env["httpViewer"] = json!(true);
            // (task 355af) with the operator's frame policy script installed: its realm is the
            // process's, which the restored process makes again from its own configuration
            env["framePolicyScript"] = json!("let decisions = 0; function decide(facts) { decisions++; return 'load'; }");
            if mode.starts_with("capture") {
                env["navigation"] = json!({ "referrer": "", "type": 0, "history": { "entries": [HISTORY_EARLIER, BRIDGE_URL], "index": 1 } });
            }
        }
        env
    }

    /// `run_served`, also returning the bridge's `navigate` and `mirror` requests in order: what the
    /// driver and the viewer learn of the page's session history (task 0f663).
    fn run_logged(mode: &str, path: &Path, recapture: Option<&Path>, mut api: Option<&mut Api>) -> (String, Vec<Value>) {
        use std::io::{BufRead, BufReader, Write};
        use std::process::Stdio;
        let env = driver_env(mode, path);
        let mut logged = Vec::new();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([OsStr::new(mode), path.as_os_str()])
            .args(recapture)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = String::new();
        let mut requests = 0;
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if line.starts_with("{\"op\"") {
                requests += 1;
                let request: Value = serde_json::from_str(&line).unwrap();
                let socket = (mode.contains("services") && request["op"] == "ws" && request["call"] == "open").then(|| {
                    json!({"ok":{"id":1, "url":request["url"], "events":[{"type":"open","ms":0}]}})
                });
                let reply = api.as_deref_mut().and_then(|api| api.call(&request)).or(socket).or_else(|| module_reply(&request, mode))
                    .unwrap_or_else(|| driver_reply(&request, &env));
                if std::env::var_os("DEBUG_REQ").is_some() && request["op"] == "frameMessage" { eprintln!("REQ {line}"); }
                if matches!(request["op"].as_str(), Some("navigate" | "mirror" | "frameMessage" | "frameOpen" | "frameClose" | "framePort" | "ws")) {
                    logged.push(request);
                }
                writeln!(input, "{reply}").and_then(|()| input.flush()).unwrap();
            } else {
                output.push_str(&line);
                output.push('\n');
            }
        }
        let status = child.wait().unwrap();
        assert!(status.success(), "{mode}: {status:?}\n{output}");
        assert!(requests > 0, "{mode}: the bridge asked the driver nothing\n{output}");
        (output, logged)
    }

    fn capture_services(path: &Path) {
        let mut page = Page::new(Dom::parse("<!doctype html><p>checkpoint services</p>"));
        page.enable_bridge();
        assert!(page.load_bridge(BRIDGE_URL));
        checkpoint::prepare(&mut page).unwrap();
        assert!(page.eval("__mrt.parsingDone(); __mrt.domContentLoaded(); __mrt.documentLoaded(() => {});", "driver"));
        assert!(page.eval(r#"
          var services = { closes: [] };
          function databaseClosed(event) { services.dbClosed = event.isTrusted; }
          {
            const open = indexedDB.open("checkpoint-services", 1);
            open.onupgradeneeded = () => open.result.createObjectStore("items");
            open.onsuccess = () => {
              services.db = open.result;
              services.db.onclose = databaseClosed;
            };
          }
          crypto.subtle.importKey("raw", new Uint8Array([1,2,3,4]), {name:"HMAC",hash:"SHA-256"}, false, ["sign"])
            .then(key => { services.key = key; });
          localStorage.setItem("checkpoint", "saved");
          document.cookie = "checkpoint=saved; path=/";
          services.ws = new WebSocket("ws://localhost:8000/socket");
          services.ws.onclose = event => {
            services.closes.push([event.code, event.wasClean, event.isTrusted, event.target === services.ws, services.ws.readyState]);
            services.reconnected = new WebSocket(services.ws.url);
          };
        "#, "services.js"));
        for _ in 0..100 {
            if page.eval_number("services.db && services.key && services.ws.readyState === 1 ? 1 : 0", "driver") == 1.0 {
                assert!(page.eval(r#"
                  {
                    let blocked = false;
                    try { __mrt.checkpointKeyState(services.key); } catch (e) { blocked = e instanceof TypeError; }
                    if (!blocked || typeof __mrtBridge !== "undefined" || typeof __mrtCheckpointBridge !== "undefined") {
                      throw Error("page accessed checkpoint storage");
                    }
                  }
                "#, "services-access-check.js"));
                let report = checkpoint::save(&mut page, path, &config(Fault::None)).expect("services save");
                assert_eq!(page.eval_number("services.ws.readyState", "driver"), 1.0);
                assert!(page.eval("indexedDB.open('checkpoint-services')", "services-busy-check.js"));
                let busy_image = path.with_extension("busy");
                let error = checkpoint::save(&mut page, &busy_image, &config(Fault::None)).unwrap_err();
                assert!(error.reason().contains("IndexedDB"), "{error:?}");
                assert!(!busy_image.exists());
                assert_eq!(page.eval_number("services.ws.readyState", "driver"), 1.0);
                println!("{}", report.records);
                return;
            }
            run_due(&mut page);
        }
        panic!("services did not initialize: {:?}", page.console());
    }

    fn restore_services(path: &Path, database_deleted: bool) {
        let mut page = match checkpoint::restore(path, &config(Fault::None)) {
            Ok(page) => page,
            Err(error) => { println!("{}", error.reason()); return; }
        };
        assert!(page.eval(r#"
          if (services.ws.readyState !== WebSocket.CLOSED || services.closes.length) throw Error("socket before delivery");
          if (services.key.extractable || services.key.usages.join() !== "sign") throw Error("key attributes");
          if (services.db.name !== "checkpoint-services" || services.db.version !== 1 ||
              !services.db.objectStoreNames.contains("items")) throw Error("database metadata");
          if (localStorage.getItem("checkpoint") !== "saved" || !document.cookie.includes("checkpoint=saved")) throw Error("profile writes");
          crypto.subtle.exportKey("raw", services.key).then(
            () => { services.exportDenied = false; },
            error => { services.exportDenied = error.name === "InvalidAccessError"; });
          crypto.subtle.sign("HMAC", services.key, new Uint8Array([8]))
            .then(bytes => { services.signed = bytes.byteLength; });
        "#, "services-check.js"));
        for _ in 0..30 {
            if page.eval_number("services.signed === 32 && services.reconnected?.readyState === WebSocket.OPEN ? 1 : 0", "driver") == 1.0 { break; }
            run_due(&mut page);
        }
        run_due(&mut page);
        assert!(page.eval(r#"
          if (services.signed !== 32 || services.exportDenied !== true || services.reconnected?.readyState !== WebSocket.OPEN ||
              JSON.stringify(services.closes) !== '[[1001,false,true,true,3]]') throw Error("socket reconnect or key operation");
        "#, "services-check.js"));
        let database_check = if database_deleted {
            r#"
              if (services.dbClosed !== true) throw Error("missing database close");
              try { services.db.transaction("items"); } catch (error) {
                if (error.name === "InvalidStateError") services.dbUnusable = true;
              }
              if (!services.dbUnusable) throw Error("missing database still usable");
            "#
        } else {
            r#"if (services.dbClosed || services.db.transaction("items").mode !== "readonly") throw Error("database handle");"#
        };
        assert!(page.eval(database_check, "database-check.js"));
        drop(page);
        println!("services restored");
    }

    fn refuse_viewer_services(path: &Path) {
        for (script, refusal) in [
            ("var context = document.createElement('canvas').getContext('webgl'); if (!context) throw Error('WebGL setup');",
             "live WebGL context"),
            ("var audio = new Audio('example.ogg'); audio.play();",
             "active viewer media link"),
        ] {
            let mut page = Page::new(Dom::parse("<!doctype html><p>viewer service</p>"));
            page.enable_bridge();
            assert!(page.load_bridge(BRIDGE_URL));
            checkpoint::prepare(&mut page).unwrap();
            assert!(page.eval(script, "viewer-service.js"));
            let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
            assert!(error.reason().contains(refusal), "{error:?}");
            assert!(!path.exists());
        }
    }

    fn services_roundtrip(directory: &Path) {
        let image = directory.join("services.json");
        let store = directory.join("services-store");
        let mut api = Api::start(&store, SITE, SITE);
        let (saved, calls) = run_logged("capture-bridge-services", &image, None, Some(&mut api));
        assert!(saved.trim().parse::<usize>().is_ok(), "{saved}");
        assert_eq!(calls.iter().filter(|r| r["op"] == "ws" && r["call"] == "open").count(), 1);
        let image_data: Value = read_image(&image);
        let records = image_data["graph"]["records"].as_array().unwrap();
        assert_eq!(records.iter().filter(|r| r["service"][0] == "key").count(), 1);
        assert!(!image_data.to_string().contains("\"material\""));
        let result = run_served("restore-bridge-services", &image, None, Some(&mut api));
        assert_eq!(result.trim(), "services restored");
        api.stop();
        let mut api = Api::start(&store, SITE, SITE);
        let (result, calls) = run_logged("restore-bridge-services", &image, None, Some(&mut api));
        assert_eq!(result.trim(), "services restored");
        assert_eq!(calls.iter().filter(|r| r["op"] == "ws" && r["call"] == "open").count(), 1);
        assert_eq!(api.log.iter().filter(|c| *c == "idb reopen").count(), 1, "{:?}", api.log);
        assert!(api.log.iter().any(|c| c == "checkpointKeys take"), "{:?}", api.log);
        assert!(!api.log.iter().any(|c| matches!(c.as_str(), "storage setItem" | "cookie set" | "idb open" | "checkpointKeys keep")));
        let bad_image = directory.join("services-bad-key.json");
        let key_record = records.iter().position(|r| r["service"][0] == "key").unwrap();
        for (field, bad_value) in [(1, json!("0".repeat(32))), (3, json!(true))] {
            let mut bad_key = image_data.clone();
            bad_key["graph"]["records"][key_record]["service"][field] = bad_value;
            write_image(&bad_image, &bad_key);
            let before = api.log.len();
            let output = run_served("restore-bridge-services", &bad_image, None, Some(&mut api));
            assert_eq!(output.trim(), "invalid graph");
            assert_eq!(&api.log[before..], &["checkpointKeys take"]);
        }
        api.stop();

        let mut api = Api::start(&store, SITE, SITE);
        let deletion = api.call(&json!({
            "op": "idb", "call": "deleteDatabase", "name": "checkpoint-services",
            "origin": "http://localhost:8000", "client": "test-deletion",
        })).unwrap();
        assert_eq!(deletion["ok"]["value"]["state"]["kind"], "success", "{deletion}");
        let result = run_served("restore-bridge-services-deleted-db", &image, None, Some(&mut api));
        assert_eq!(result.trim(), "services restored");
        api.stop();
        run_served("refuse-viewer-services", &directory.join("viewer-service.json"), None, None);
        println!("external services restored after separate runtime and API restarts");
    }

    /// Check the natives fixture on a page: identity, own properties, native state and listener
    /// behavior, the once listeners included (they run at the first check after setup). With
    /// `remove`, then remove listeners with their original callbacks (the last check of a page).
    /// A bridge page (`bridged`) is checked with its own members, no test aid, and also for its
    /// load state and clock.
    fn verify_natives(page: &mut Page, remove: bool) {
        let bridged = page.eval_number("bridged ? 1 : 0", "checkpoint-kind") == 1.0;
        assert!(bridged || page.checkpoint_fixture_members());
        assert!(page.eval(
            &format!(
                r#"{{
              const fail = what => {{ throw Error("natives fixture: " + what); }};
              const member = (iface, name) => bridged ? globalThis[iface].prototype[name] : checkpointFixtureMember(iface, name)[0];
              const getAttributeNode = member("Element", "getAttributeNode");
              const compare = member("Node", "compareDocumentPosition");
              delete globalThis.checkpointFixtureMember;
              if (bridged) {{
                // the document's load state and the page's clock, which the runtime keeps
                if (document.readyState !== "complete") fail("readyState " + document.readyState);
                if (!(performance.now() >= natives.savedNow)) fail("clock went back: " + performance.now() + " < " + natives.savedNow);
                // the Attr factories and members are the page's own
                if (document.createAttribute("x").name !== "x" || !(detached instanceof Attr)) fail("Attr factory");
                if (document.querySelector("input").validity.valueMissing !== natives.validity.valueMissing) fail("validity getter");
                // a JS-written EventTarget keeps its brand: the members' receiver checks accept it
                EventTarget.prototype.addEventListener.call(natives.target, "unused", natives.onPing);
                EventTarget.prototype.removeEventListener.call(natives.target, "unused", natives.onPing);
              }}
              const host = document.getElementById("host");
              // Attrs
              if (detached.value !== "kept while detached" || detached.name !== "data-detached" ||
                  detached.ownerElement !== null || detached.ownerDocument !== document || detached.note !== "detached expando") fail("detached Attr");
              if (removed.value !== "was here" || removed.ownerElement !== null || host.hasAttribute("data-removed")) fail("removed Attr");
              if (compare.call(detached, removed) !== natives.expected.order) fail("Attr order");
              if (natives.lang !== getAttributeNode.call(host, "lang") || natives.lang.ownerElement !== host || natives.lang.value !== "en") fail("attached Attr identity");
              if (getAttributeNode.call(host, "title").note !== "attached expando") fail("preserved Attr");
              if (host.getAttributeNames().join() !== "id,title,lang") fail("attributes " + host.getAttributeNames());
              // Reflectors
              if (select !== document.querySelector("select") || select.note !== "select expando" || !(select instanceof HTMLSelectElement)) fail("legacy reflector");
              if (document.querySelector("form").note !== "form expando") fail("legacy form reflector");
              const para = document.getElementById("para");
              if (Object.getPrototypeOf(para) !== natives.paraProto || para.custom() !== "custom para" || para.note !== "para expando" || !(para instanceof HTMLParagraphElement)) fail("reflector prototype");
              if (natives.plain !== document.getElementById("plain") || natives.plain.textContent !== "plain") fail("reached reflector");
              // Factories
              if (document.implementation !== natives.implementation || natives.implementation.note !== "implementation expando") fail("DOMImplementation");
              if (natives.implementation.createHTMLDocument("made").querySelector("title").textContent !== "made") fail("DOMImplementation behavior");
              if (!(natives.parser instanceof DOMParser) || natives.parser.note !== "parser expando") fail("DOMParser");
              if (natives.parser.parseFromString("<b>x</b>", "text/html").body.firstChild.localName !== "b") fail("DOMParser behavior");
              if (new XMLSerializer().serializeToString(natives.plain) !== natives.serializer.serializeToString(natives.plain) ||
                  natives.serializer.serializeToString(natives.plain) !== '<p xmlns="http://www.w3.org/1999/xhtml" id="plain">plain</p>') fail("XMLSerializer");
              if (!(natives.validity instanceof ValidityState) || natives.validity.valueMissing !== true || natives.validity.valid !== false) fail("ValidityState");
              // Events and their parts
              const ev = natives.event;
              if (!(ev instanceof CustomEvent) || ev.type !== "saved" || ev.detail.n !== 1 || !ev.bubbles || !ev.cancelable ||
                  ev.target !== document.body || ev.isTrusted !== false || ev.eventPhase !== 0) fail("CustomEvent");
              if (!Object.getOwnPropertyDescriptor(ev, "isTrusted").get) fail("isTrusted accessor");
              if (!(natives.mouse instanceof MouseEvent) || natives.mouse.clientX !== 5 || natives.mouse.button !== 1 || natives.mouse.note !== "event expando") fail("MouseEvent");
              const motion = natives.motion;
              if (motion.interval !== 16 || motion.acceleration !== natives.acceleration || natives.acceleration.y !== 2 ||
                  motion.rotationRate.alpha !== 4 || motion.rotationRate.beta !== null) fail("DeviceMotionEvent");
              // Exceptions
              const ex = natives.exception;
              if (!(ex instanceof DOMException) || ex.name !== "NotFoundError" || ex.code !== 8 || ex.message !== "saved message") fail("DOMException");
              if (!(natives.quota instanceof QuotaExceededError) || natives.quota.quota !== 10 || natives.quota.requested !== 20) fail("QuotaExceededError");
              if (natives.thrown.name !== "InvalidCharacterError" || !(natives.thrown instanceof DOMException)) fail("thrown DOMException");
              // Listeners: order, flags, once, the window's, a legacy reflector's
              const log = natives.log;
              log.length = 0;
              natives.target.dispatchEvent(new CustomEvent("ping", {{ detail: 1 }}));
              natives.target.dispatchEvent(new CustomEvent("ping", {{ detail: 2 }}));
              natives.target.dispatchEvent(new CustomEvent("pong", {{ detail: 3 }}));
              natives.target.dispatchEvent(new CustomEvent("gone", {{ detail: 4 }}));
              host.dispatchEvent(new Event("poke"));
              select.dispatchEvent(new Event("change"));
              dispatchEvent(new CustomEvent("checkpoint-window", {{ detail: 5 }}));
              dispatchEvent(new CustomEvent("checkpoint-window", {{ detail: 6 }}));
              // The once listeners run on the first dispatch after setup only; the flag is page state.
              const expected = (natives.onceFired ? "ping:1,ping:2" : "ping:1,object:ping,ping:2") +
                ",ping:3,node:poke:2,node:poke:2,node:change:2,window:checkpoint-window" +
                (natives.onceFired ? "" : ",ping:5") + ",window:checkpoint-window";
              if (log.join() !== expected) fail("listeners: " + log.join() + " vs " + expected);
              natives.onceFired = true;
              if (!(natives.target instanceof EventTarget) || natives.target.kind !== "channel" || natives.target.label !== "target") fail("EventTarget");
              if ({remove}) {{
                natives.target.removeEventListener("ping", natives.onPing);
                host.removeEventListener("poke", natives.onNode, true);
                removeEventListener("checkpoint-window", natives.onWindow);
                log.length = 0;
                natives.target.dispatchEvent(new CustomEvent("ping", {{ detail: 7 }}));
                host.dispatchEvent(new Event("poke"));
                dispatchEvent(new Event("checkpoint-window"));
                if (log.join() !== "node:poke:2") fail("removal with the original callback: " + log.join());
              }}
            }}"#
            ),
            "checkpoint-natives-verify",
        ));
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
        // (a page's timer is saved since task e39c6; a task of the runtime's own is not)
        assert!(page.eval("globalThis.checkpointTimer = __mrt.queueTimeout(() => {}, 60000, true);", "driver"));
        let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
        assert_eq!(error, Error::Ineligible("unsupported JS state: task the driver queued (a closure of the driver's, which it queues again itself)".into()));
        assert_published(path, &published, "an ineligible save");
        assert!(page.eval("__mrt.cancelTask(checkpointTimer); delete globalThis.checkpointTimer;", "driver"));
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
            // JS state the realm walk cannot save yet, reached from a global (task a5339 since 602f2)
            ("checkpointRoot.held = (() => { const k = 'a'; return new (class { #s = 1; constructor({ [k]: a } = {}) {} })(); })();",
             "unsupported JS state: class with private elements whose constructor has a computed key in a parameter pattern (task a5339)"),
            ("checkpointRoot.held = (() => { const C = class { m() { return super.x; } }; const m = C.prototype.m; \
              delete C.prototype.m; checkpointRoot.c = C; return m; })();",
             "unsupported JS state: method using super taken out of its class"),
            // (refused for good, task 602f2)
            ("checkpointRoot.held = new (class { #p = 1; m() { return () => this.#p; } })().m();",
             "unsupported JS state: closure using its class's private names"),
            ("checkpointRoot.held = (() => { const o = {}; class C { #x = 1; static make() { return new C(); } } \
              const c = C.make(); Object.setPrototypeOf(c, o); return c; })();",
             "unsupported JS state: private field or method of a class not on its prototype chain (task a5339)"),
            // (refused for good, task ad7a0)
            ("checkpointRoot.held = (function () { return () => arguments; })();",
             "unsupported JS state: arrow function using arguments, super, new.target or eval inside a function or method"),
            // (refused for good, task 3180d: its elements share slots with the parameters)
            ("checkpointRoot.held = (function (a) { return arguments; })(1);", "unsupported JS state: arguments object of a call with parameters"),
            ("checkpointRoot.held = (function () { delete arguments.callee; return arguments; })();",
             "unsupported JS state: arguments object without its callee"),
            ("{ let arguments = 1; checkpointRoot.held = () => arguments; }",
             "unsupported JS state: binding named arguments outside a function"),
            ("checkpointRoot.held = (function () { var let = 1; return function () { return let; }; })();",
             "unsupported JS state: binding name let"),
            ("var held = { m() { return () => super.x; } }.m();",
             "unsupported JS state: arrow function using arguments, super, new.target or eval inside a function or method"),
            // (task 06b7b) suspended frames, which the pinned engine cannot make again (task 5a535), and
            // pending promises a saved reaction does not settle
            ("checkpointRoot.held = (function* () { yield 1; })();", "unsupported JS state: suspended Generator (task 5a535)"),
            ("checkpointRoot.held = (async () => { await new Promise(() => {}); })();",
             "unsupported JS state: async function in flight (task 5a535)"),
            ("checkpointRoot.held = new Promise(() => {}); Promise.all([checkpointRoot.held]);",
             "unsupported JS state: Promise reaction made by Promise.all, finally or the runtime"),
            ("checkpointRoot.held = Promise.resolve(new Proxy({}, {}));", "unsupported JS state: Promise fulfilled with a proxy"),
            // (task 602f2: a proxy over an Event is made after the native objects; refused for good when
            // a native object takes it)
            ("checkpointRoot.held = new MutationObserver(function () {}.bind(new Event('x')));",
             "unsupported JS state: native object holding a Proxy, bound function or Promise that holds a native object"),
            // (refused for good, task 602f2)
            ("checkpointRoot.held = new WebAssembly.Memory({ initial: 1 });", "unsupported JS state: WebAssembly.Memory"),
            ("checkpointRoot['a\\ud83d'] = 1;", "unsupported JS state: lone surrogate in a key, name or source"),
            // (refused for good, task ad7a0)
            ("checkpointRoot.held = new FinalizationRegistry(() => {});", "unsupported JS state: FinalizationRegistry"),
            ("checkpointRoot.held = new Map().keys();", "unsupported JS state: Map Iterator"),
            ("checkpointRoot.held = [1].values().map(x => x);", "unsupported JS state: suspended Iterator Helper (task 5a535)"),
            // (task 1db3e) module scripts that did not run to their end
            ("__mrtModuleScript('data:text/javascript,export%20let%20e%20%3D%201%3B%20throw%201', null);",
             "unsupported JS state: module script that threw"),
            ("__mrtModuleScript('data:text/javascript,await%20new%20Promise(()%20%3D%3E%20%7B%7D)', null);",
             "unsupported JS state: module awaiting at its top level (task 5a535)"),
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

    /// What a bridge page cannot be saved with yet, each set up on its own bridge fixture page: live
    /// connections and loads (task 7cf87), objects of interfaces written in JS and the runtime's state
    /// no rule covers (task 30f05 since 9f3f1), a compression codec holding input (for good), a page copied into its tab (task f995c). Each save is refused by name before anything
    /// is written. Run as a driven child; prints the reasons.
    fn refuse_bridge(path: &Path) {
        let published = std::fs::read(path).ok();
        let cases = [
            // (task 9f3f1) a load queued while a document is still loading: a frame's, whose inline script
            // inserted a module script (the frame's load task run first); a Web Locks request (the
            // client id of a global whose locks are all released is saved)
            ("const f = document.createElement('iframe'); f.srcdoc = '<script>const s = document.createElement(\"script\"); s.type = \"module\"; \
              s.textContent = \"1\"; document.head.append(s);</' + 'script>'; document.body.append(f); __mrt.runNextTimer(1e9);",
             "document still loading (Firefox keeps a loading page out of the bfcache)"),
            ("navigator.locks.request('a', () => {});", "Web Locks lock held or requested (Firefox keeps a page with a lock out of the bfcache)"),
            // (task 30f05) a lock request waiting behind another one's held lock: live requests,
            // refused for good
            ("navigator.locks.request('b', () => new Promise(() => {})); navigator.locks.request('b', () => {});",
             "Web Locks lock held or requested (Firefox keeps a page with a lock out of the bfcache)"),
            // (task 30f05) an image still loading, a decode() waiting for it: a load in flight
            ("const i = new Image(); i.src = 'http://localhost:8000/slow.png'; natives.held = i.decode();", "image, module, preload or request still loading"),
            // (task 30f05) a closure the driver queued
            ("__mrt.queueTimeout(() => {}, 1000);", "task the driver queued (a closure of the driver's, which it queues again itself)"),
            ("fetch('http://localhost:8000/data.json');", "image, module, preload or request still loading"),
            ("navigator.sendBeacon('/beacon', 'x');", "in-flight network request"),
            ("const x = new XMLHttpRequest(); x.open('GET', '/x'); x.send();", "image, module, preload or request still loading"),
            // (task 7d843) a form's submission a frame still loads
            ("const f = document.createElement('iframe'); f.name = 'into'; const form = document.createElement('form'); form.target = 'into'; \
              form.action = 'http://localhost:8000/never'; document.body.append(f, form); form.submit(); for (let i = 0; i < 5; i++) __mrt.runNextTimer(1e9);",
             "in-flight form submission"),
            ("natives.held = new XMLHttpRequest();", "XMLHttpRequest (its request and response stay with the process that made it)"),
            ("natives.held = new BroadcastChannel('b');", "BroadcastChannel (other documents may post to it meanwhile)"),
            // (task 11b1a: a stream's closures are saved as steps) a stream read by `for await`: the
            // async function's frame (task 5a535)
            (
                "natives.held = new ReadableStream(); (async () => { for await (const c of natives.held) {} })();",
                "async function in flight (task 5a535)",
            ),
            // (the window's Location and History are saved as paths, task 0f663; an expando on one is a changed
            // built-in, saved since task 15e1b)
            // (task 23270) a page copied into its tab: the mirror's state (task f995c, parked); the
            // adopted-sheets lists its flush reads are saved
            ("__mrt.mirrorStart(); __mrt.mirrorFlush(true);", "page mirrored into its tab (task f995c)"),
            // (task 750b8) a `then`'s result whose promise is gone is saved; one a combinator or a
            // resolving function the walk did not reach could settle is not (kept alive here by a
            // runtime slot, which the runtime check would refuse later): the heap search finds the
            // combinator's input and saves it, refused for its reaction (602f2)
            (
                "const i = new Promise(() => {}); __mrt.shared.probeHold = i; natives.held = Promise.all([i]);",
                "unsupported JS state: Promise reaction made by Promise.all, finally or the runtime",
            ),
            (
                "natives.held = Promise.resolve().then(() => ({ then(res) { __mrt.shared.probeHold = res; } }));",
                "pending Promise settled outside the page: a resolving function not saved (task 23270)",
            ),
            // a scheduler.yield continuation (task 80601 saves postTask tasks, task 750b8 those whose
            // promise the page sees)
            ("scheduler.postTask(async () => { await scheduler.yield(); }); __mrt.runNextTimer(1e9);", "(task 5a535)"),
            // a compression stream whose codec took input it has not flushed (task 11b1a saves the others):
            // refused for good, zlib's state cannot be saved
            (
                "natives.held = new CompressionStream('gzip'); natives.held.writable.getWriter().write(new Uint8Array([1]));",
                "CompressionStream or DecompressionStream with input not flushed (its codec's state cannot be saved)",
            ),
            // a port sent to a window, its message not delivered yet (task 5da5c; saved without the port
            // since task 355af)
            ("const c = new MessageChannel(); natives.held = c; postMessage('x', '*', [c.port2]);", "window message carrying a port (task 355af)"),
            // an XSLT stylesheet whose next compile would load another (task 67c73)
            (
                "const ns = 'http://www.w3.org/1999/XSL/Transform'; const xsl = new DOMParser().parseFromString(\
                 \"<xsl:stylesheet version='1.0' xmlns:xsl='\" + ns + \"'><xsl:template match='/'><out/></xsl:template></xsl:stylesheet>\", \
                 'application/xml'); natives.held = new XSLTProcessor(); natives.held.importStylesheet(xsl); \
                 xsl.documentElement.prepend(xsl.createElementNS(ns, 'xsl:import'));",
                "XSLTProcessor whose stylesheet imports or includes another (its next compile would load them again)",
            ),
        ];
        for (setup, expected) in cases {
            let mut page = bridge_natives_fixture();
            assert!(page.eval(setup, "checkpoint-unsupported"), "{setup}");
            let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
            assert!(matches!(error, Error::Ineligible(_)), "{setup}: {error:?}");
            assert!(error.reason().contains(expected), "{setup}: {}", error.reason());
            assert_published(path, &published, setup);
            println!("refused: {}", error.reason());
        }
    }

    /// Pages with workers whose state cannot be saved yet (task 355af): each save is refused, nothing
    /// is published, and the page and its workers go on as before: the fixture's worker still answers
    /// with its state (the shared pause's rollback).
    fn refuse_workers(path: &Path) {
        let published = std::fs::read(path).ok();
        let url = |text: &str| format!("'data:text/javascript,' + encodeURIComponent({})", json!(text));
        // (a worker the fixture starts, waited for until it says it is ready)
        let other = |text: &str, options: &str| {
            format!("{{ const fx = workersFixture; fx.otherLog = []; fx.other = new Worker({}, {options}); \
                     fx.other.onmessage = e => fx.otherLog.push(e.data); }}", url(text))
        };
        let cases: Vec<(String, Option<&str>, &str)> = vec![
            // another worker holding what a worker cannot be saved with (its own refusal, by name)
            (other("self.held = new BroadcastChannel('b'); postMessage(1);", "{}"), Some("workersFixture.otherLog.length === 1"), "worker: unsupported JS state: BroadcastChannel"),
            // a module worker, a shared worker, a nested worker
            (other("postMessage(1);", "{ type: 'module' }"), Some("workersFixture.otherLog.length === 1"), "module worker (task 355af)"),
            // a SharedWorker whose connection the shared worker has not taken yet
            (format!("workersFixture.shared = new SharedWorker({});", url("")), None, "worker: message for a worker whose script has not run (task 355af)"),

            // a port whose other end went to a worker that ended since
            (other("onmessage = e => { self.kept = e.ports[0]; postMessage(1); };", "{}") +
             " { const c = new MessageChannel(); workersFixture.port = c.port1; workersFixture.other.postMessage(0, [c.port2]); }",
             Some("workersFixture.otherLog.length === 1 && (workersFixture.other.terminate(), true)"), "port of a worker that ended (task 355af)"),
        ];
        for (setup, wait, expected) in cases {
            let mut page = workers_fixture();
            assert!(page.eval(&setup, "checkpoint-unsupported"), "{setup}");
            if let Some(condition) = wait {
                wait_for(&mut page, condition);
                for _ in 0..2 {
                    run_due(&mut page);
                }
            }
            let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
            assert!(matches!(error, Error::Ineligible(_)), "{setup}: {error:?}");
            assert!(error.reason().contains(expected), "{setup}: {}", error.reason());
            assert_published(path, &published, &setup);
            println!("refused: {}", error.reason());
            // the source and its worker go on: a message posted before the save is answered once, and
            // the next exchange sees the worker's state
            // (the fixture's messages in flight at the save are delivered first)
            wait_for(&mut page, "workersFixture.log.length === 2");
            assert!(page.eval("delete workersFixture.inFlight;", "checkpoint-unsupported"));
            exchange_worker(&mut page, 4);
        }
    }

    fn save(page: &mut Page, path: &Path) -> [usize; 4] {
        checkpoint::save(page, path, &config(Fault::None)).expect("checkpoint save");
        page.checkpoint_fixture_addresses().expect("source addresses")
    }

    fn restore(path: &Path, recapture: Option<&Path>) -> Result<[usize; 4], String> {
        let result = checkpoint::restore(path, &config(Fault::None));
        // (task f65c5) whichever way the image was read, nothing of it stays mapped, restored or refused
        mapping_released(path);
        let result = match result {
            Ok(mut page) => {
                // (task f65c5) read the way MRT_CHECKPOINT_INPUT asked
                let arm = checkpoint::input::Arm::from_env();
                let input = checkpoint::restore_phases().iter().find(|p| p.0 == "open_input").map(|p| p.1);
                let expected = match arm {
                    checkpoint::input::Arm::Buffered => 0.0,
                    checkpoint::input::Arm::Mapped => 1.0,
                    checkpoint::input::Arm::MappedFail => 2.0,
                };
                assert_eq!(input, Some(expected), "open_input for {arm:?}");
                // (task bde1e) a warmup thread exactly when one was asked for and the file mapped,
                // and what it did listed when the input was released
                let phases = checkpoint::restore_phases();
                let note = |name: &str| phases.iter().find(|p| p.0 == name).map(|p| p.1);
                let warm = arm == checkpoint::input::Arm::Mapped && checkpoint::input::Warmup::from_env() == checkpoint::input::Warmup::Thread;
                assert_eq!(note("open_warm"), Some(warm as u8 as f64), "open_warm for {arm:?}");
                if warm {
                    let (pages, total) = (note("warm_pages").unwrap(), note("warm_total").unwrap());
                    assert!(pages <= total && total >= 1.0 && note("warm_end_ms").unwrap() >= note("warm_start_ms").unwrap(), "{phases:?}");
                } else {
                    assert_eq!(note("warm_pages"), None);
                }
                // (task 6284c) a binary image's graph reaches restore.js with no JSON written or
                // parsed; a JSON image's through one of each
                // (task ef234) and so do its workers' graphs, on their own threads: one of each per
                // worker for a JSON image
                // (read after the check: the fixtures' runtime tasks are due by the page's clock, which
                // follows wall time)
                let (uses, phases) = (checkpoint::loader_json_uses(), checkpoint::restore_phases());
                let addresses = verify_restored(&mut page, recapture);
                let binary = checkpoint::binary::is_binary(&std::fs::read(path).unwrap());
                let workers = read_image(path)["workers"].as_array().map_or(0, Vec::len);
                let expected = if binary { (0, 0) } else { (1 + workers, 1 + workers) };
                assert_eq!(uses, expected, "loader JSON of {}", path.display());
                assert_eq!(phases.iter().any(|p| p.0 == "graph_build"), binary, "{phases:?}");
                Ok(addresses)
            }
            Err(error) => Err(error.reason()),
        };
        mrt_js::shutdown();
        result
    }

    /// (task f65c5) Fail if this process still maps the file at `path`.
    fn mapping_released(path: &Path) {
        let name = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let held: Vec<&str> = maps.lines().filter(|l| l.contains(name.to_str().unwrap())).collect();
        assert!(held.is_empty(), "{} still mapped: {held:?}", path.display());
        // (task bde1e) and no warmup thread outlives its mapping
        assert_eq!(warm_threads(), 0, "a warmup thread is left after reading {}", path.display());
    }

    /// (task bde1e) This process's running warmup threads (input.rs names them `checkpoint-warm`).
    ///
    /// (task de73068a) A thread that is exiting does not count: join returns while the kernel is still
    /// ending the thread, so /proc can list a joined thread for some milliseconds more. The kernel
    /// sets PF_EXITING before it wakes the joiner, so a joined thread always has it. Waiting for
    /// the thread to go instead would miss a thread nobody joined, which soon ends by itself.
    fn warm_threads() -> usize {
        const PF_EXITING: u32 = 0x4;
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("stat")).ok())
            .filter(|stat| {
                // "tid (name) state ppid pgrp session tty tpgid flags ..."; a name may hold ") "
                let (head, tail) = stat.rsplit_once(") ").unwrap();
                let flags: u32 = tail.split(' ').nth(6).unwrap().parse().unwrap();
                head.ends_with("(checkpoint-warm") && flags & PF_EXITING == 0
            })
            .count()
    }

    /// (task de73068a) [`warm_threads`] counts a warmup thread that runs, and never one that was joined.
    fn warm_threads_counted() {
        let start = |body: Box<dyn FnOnce() + Send>| std::thread::Builder::new().name("checkpoint-warm".into()).spawn(body).unwrap();
        let (running, wait_running) = std::sync::mpsc::channel();
        let (release, wait_release) = std::sync::mpsc::channel::<()>();
        let left = start(Box::new(move || {
            running.send(()).unwrap();
            let _ = wait_release.recv();
        }));
        wait_running.recv().unwrap();
        assert_eq!(warm_threads(), 1, "a running warmup thread is not counted");
        drop(release);
        left.join().unwrap();
        // often enough that /proc still lists some of them after the join
        for _ in 0..1000 {
            start(Box::new(|| {})).join().unwrap();
            assert_eq!(warm_threads(), 0, "a joined warmup thread is counted");
        }
    }

    /// (task bde1e) The warmup thread, in this process, on files in the target directory (a disk
    /// whose page cache can be dropped; /tmp is a tmpfs here): with the file dropped from the page
    /// cache, nothing of a mapping is resident until read; the thread reads each page once, the
    /// partial last one included, and leaves all of them resident; a thread stopped at once, or
    /// dropped with its mapping, is joined and leaves nothing mapped.
    fn warmup_reads() {
        use checkpoint::input::{self, Arm, Input, Warmup};
        use std::os::fd::AsRawFd;
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("warmup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = TestDir(dir);
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
        // drop the file's pages from the page cache (it was synced, so they are clean)
        let evict = |path: &Path| {
            let f = std::fs::File::open(path).unwrap();
            f.sync_all().unwrap();
            assert_eq!(unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) }, 0);
        };
        // the mapping's pages in the page cache
        let resident = |input: &Input| {
            let mut v = vec![0u8; input.len().div_ceil(page)];
            assert_eq!(unsafe { libc::mincore(input.as_ptr() as *mut libc::c_void, input.len(), v.as_mut_ptr()) }, 0);
            v.iter().filter(|&&b| b & 1 == 1).count()
        };
        let path = dir.0.join("warm.bin");
        let bytes: Vec<u8> = (0..5 * page + 123).map(|i| (i * 7 % 251) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let total = bytes.len().div_ceil(page);
        // without warmup, nothing is read until the bytes are
        evict(&path);
        let mut cold = input::read_with(&path, Arm::Mapped, Warmup::Off).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!cold.warming() && cold.stop_warmup().is_none());
        assert_eq!(resident(&cold), 0, "pages resident with no reader: the page cache was not dropped");
        drop(cold);
        // with it, the thread reads each page, without anyone else touching the mapping
        evict(&path);
        let mut warm = input::read_with(&path, Arm::Mapped, Warmup::Thread).unwrap();
        assert!(warm.warming());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while resident(&warm) < total && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        let done = warm.stop_warmup().unwrap();
        assert_eq!((done.pages, done.total, resident(&warm)), (total, total, total), "{done:?}");
        assert!(done.start_ms <= done.end_ms && !warm.warming() && warm.stop_warmup().is_none(), "{done:?}");
        assert!(*warm == *bytes);
        drop(warm);
        mapping_released(&path);
        // a buffered read has nothing to warm
        let buffered = input::read_with(&path, Arm::Buffered, Warmup::Thread).unwrap();
        assert!(buffered.kind() == 0 && !buffered.warming() && warm_threads() == 0);
        // a large image's thread stopped as soon as it starts (the restore refusing it at once), and
        // one dropped with its mapping: joined, nothing left mapped
        let large = dir.0.join("warm-large.bin");
        std::fs::write(&large, vec![1u8; checkpoint::MAX_IMAGE_BYTES as usize]).unwrap();
        evict(&large);
        let mut early = input::read_with(&large, Arm::Mapped, Warmup::Thread).unwrap();
        let stopped = early.stop_warmup().unwrap();
        assert!(stopped.pages <= stopped.total && stopped.total == checkpoint::MAX_IMAGE_BYTES as usize / page, "{stopped:?}");
        drop(early);
        mapping_released(&large);
        evict(&large);
        drop(input::read_with(&large, Arm::Mapped, Warmup::Thread).unwrap());
        mapping_released(&large);
        println!(
            "warmup read {total} of {total} pages ({} bytes, last partial) of a file out of the page cache; \
             stopped at once it had read {} of {} pages, waited {:.2} ms",
            bytes.len(), stopped.pages, stopped.total, stopped.wait_ms
        );
    }

    /// (task f65c5) The two ways a restore reads an image (input.rs), against each other, in this
    /// process (no engine), then the plain fixture restored and refused through each in fresh
    /// processes. CHECKPOINT_ONLY=input runs only this part.
    fn input_arms(dir: &Path, run: &dyn Fn(&str, &Path, Option<&Path>) -> String, restored: &dyn Fn(String) -> [usize; 4]) {
        use checkpoint::input::{self, Arm, Input};
        let reason = |r: Result<Input, Error>| r.err().map(|e| e.reason()).unwrap_or_default();
        let image = dir.join("input.bin");
        let [records, ..]: [usize; 4] = serde_json::from_str(&run("capture-plain", &image, None)).unwrap();
        let bytes = std::fs::read(&image).unwrap();
        let maps = || std::fs::read_to_string("/proc/self/maps").unwrap();
        let mapped_here = |path: &Path| maps().lines().any(|l| l.ends_with(std::fs::canonicalize(path).unwrap().to_str().unwrap()));
        // the same bytes both ways; the mapping lives as long as the input and no longer
        let buffered = input::read(&image, Arm::Buffered).unwrap();
        let mapped = input::read(&image, Arm::Mapped).unwrap();
        assert_eq!((buffered.kind(), mapped.kind()), (0, 1));
        assert!(*buffered == *bytes && *mapped == *bytes);
        assert!(mapped_here(&image));
        drop(mapped);
        assert!(!mapped_here(&image), "mapping left after drop");
        // a failed mapping, and a file that cannot be mapped (a FIFO), read into a buffer instead
        let failed = input::read(&image, Arm::MappedFail).unwrap();
        assert!(failed.kind() == 2 && *failed == *bytes && !mapped_here(&image));
        let fifo = dir.join("input.fifo");
        assert!(Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let writer = {
            let (fifo, bytes) = (fifo.clone(), bytes.clone());
            std::thread::spawn(move || std::fs::write(fifo, bytes).unwrap())
        };
        let piped = input::read(&fifo, Arm::Mapped).unwrap();
        writer.join().unwrap();
        assert!(piped.kind() == 2 && *piped == *bytes);
        // empty, and past the limit (refused before mapping, a sparse file read by neither arm)
        let empty = dir.join("input-empty.bin");
        std::fs::write(&empty, b"").unwrap();
        assert!(input::read(&empty, Arm::Mapped).unwrap().is_empty());
        let large = dir.join("input-large.bin");
        std::fs::File::create(&large).unwrap().set_len(checkpoint::MAX_IMAGE_BYTES + 1).unwrap();
        assert_eq!(reason(input::read(&large, Arm::Mapped)), "image too large");
        assert_eq!(reason(input::read(&large, Arm::Buffered)), "image too large");
        assert_eq!(reason(input::read(&dir.join("missing.bin"), Arm::Mapped)), "open failed");
        // An atomic replacement (a save publishing: a new file renamed over the path) while the image
        // is mapped: the mapping keeps the image it opened, unchanged; the next read gets the new one.
        let held = input::read(&image, Arm::Mapped).unwrap();
        let replacement = checkpoint::temporary(&image);
        let mut other = bytes.clone();
        other[bytes.len() / 2] ^= 1;
        std::fs::write(&replacement, &other).unwrap();
        std::fs::rename(&replacement, &image).unwrap();
        assert!(*held == *bytes && !held.changed(), "the mapped image changed under a rename");
        assert!(*input::read(&image, Arm::Mapped).unwrap() == *other);
        drop(held);
        assert!(!maps().lines().any(|l| l.contains("/input.bin")), "the replaced image is still mapped");
        // A change in place (not how images are published) is seen after the read.
        std::fs::write(&image, &bytes).unwrap();
        let held = input::read(&image, Arm::Mapped).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        {
            use std::io::{Seek, Write};
            let mut f = std::fs::OpenOptions::new().write(true).open(&image).unwrap();
            f.seek(std::io::SeekFrom::Start(0)).unwrap();
            f.write_all(&bytes[..1]).unwrap();
        }
        assert!(held.changed(), "an in-place write went unseen");
        drop(held);
        std::fs::write(&image, &bytes).unwrap();
        println!("input arms read the same bytes; fallback, limits, replacement and cleanup checked");
        warm_threads_counted();
        warmup_reads();

        // In fresh processes: the same image restored through each arm (each child asserts the arm it
        // used and that nothing stays mapped), the page then saved again: the same content each way.
        // (task bde1e) `mmap+thread`: mapped, its pages read ahead by the warmup thread
        let child = |arm: &str, mode: &str, path: &Path, recapture: Option<&Path>| {
            let (input, warmup) = arm.split_once('+').unwrap_or((arm, "off"));
            let output = Command::new(std::env::current_exe().unwrap())
                .args([OsStr::new(mode), path.as_os_str()])
                .args(recapture)
                .env("MRT_CHECKPOINT_INPUT", input)
                .env("MRT_CHECKPOINT_WARMUP", warmup)
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            String::from_utf8(output.stdout).unwrap()
        };
        let content = |path: &Path| {
            let mut image = read_image(path);
            image["graph"]["clock"] = Value::Null;
            image
        };
        let arms = ["buffered", "mmap", "mmap-fail", "mmap+thread", "buffered+thread"];
        let mut saved = Vec::new();
        for arm in arms {
            let next = dir.join(format!("input-{arm}.bin"));
            restored(child(arm, "restore", &image, Some(&next)));
            restored(child(arm, "restore", &next, None));
            saved.push(content(&next));
        }
        assert!(saved.iter().all(|s| *s == saved[0]), "the arms restored different pages");
        // the damaged images, refused for the same reason through each arm
        let invalid = dir.join("input-invalid.bin");
        let mut flipped = bytes.clone();
        flipped[bytes.len() / 3] ^= 4;
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("empty", Vec::new()),
            ("truncated", bytes[..bytes.len() - 1].to_vec()),
            ("seal only", bytes[..checkpoint::SEAL_BYTES].to_vec()),
            ("trailing", [&bytes[..], b"\0"].concat()),
            ("flipped", flipped),
        ];
        for (name, case) in &cases {
            std::fs::write(&invalid, case).unwrap();
            for arm in arms {
                assert_eq!(child(arm, "restore", &invalid, None).trim(), "corrupt image", "{name} through {arm}");
            }
        }
        std::fs::File::create(&invalid).unwrap().set_len(checkpoint::MAX_IMAGE_BYTES + 1).unwrap();
        for arm in arms {
            assert_eq!(child(arm, "restore", &invalid, None).trim(), "image too large", "oversized through {arm}");
        }
        println!("plain fixture ({records} records) restored alike and refused alike through the buffered, mapped, fallback, mapped with warmup and buffered with warmup reads");
    }

    /// Check a restored page, after GC too, and return its addresses. With `recapture`, save the
    /// restored page there after one click.
    fn verify_restored(page: &mut Page, recapture: Option<&Path>) -> [usize; 4] {
        if page.eval_number("typeof remote === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_remote(page, false);
            page.checkpoint_census(true).expect("minor GC census");
            page.shrink_gc();
            verify_remote(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("remote recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof xorigin === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_xorigin(page, false);
            page.checkpoint_census(true).expect("minor GC census");
            page.shrink_gc();
            verify_xorigin(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("xorigin recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof handlers === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_handlers(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_handlers(page, false);
            page.shrink_gc();
            verify_handlers(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("handlers recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof scheduled === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_scheduled(page, false);
            // The census runs a minor collection (counting the page's pending timers); the shrinking
            // full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_scheduled(page, false);
            page.shrink_gc();
            verify_scheduled(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("scheduled recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof modA === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_modules(page);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_modules(page);
            page.shrink_gc();
            verify_modules(page);
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("modules recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof workersFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_workers(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_workers(page, false);
            page.shrink_gc();
            verify_workers(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("workers recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof framesFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_frames(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_frames(page, false);
            page.shrink_gc();
            verify_frames(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("frames recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof patched === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_patched(page);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            page.shrink_gc();
            verify_patched(page);
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("patched recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof observersFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_observers(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_observers(page, false);
            page.shrink_gc();
            verify_observers(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("observers recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof animationsFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_animations(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_animations(page, false);
            page.shrink_gc();
            verify_animations(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("animations recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof streamsFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_streams(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_streams(page, false);
            page.shrink_gc();
            verify_streams(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("streams recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof interfacesFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_interfaces(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_census(true).expect("minor GC census");
            verify_interfaces(page, false);
            page.shrink_gc();
            verify_interfaces(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("interfaces recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof historyFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            if page.eval_number("historyFixture.waits ? 1 : 0", "checkpoint-kind") == 1.0 {
                run_queued(page);
                return [0; 4];
            }
            verify_history(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_history(page, false);
            page.shrink_gc();
            verify_history(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("history recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof queries === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_queries(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_queries(page, false);
            page.shrink_gc();
            verify_queries(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("queries recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof clicksFixture === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_clicks(page);
            // (the documents it loaded in frames have a first animation frame to come)
            run_queued(page);
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_clicks(page);
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("clicks recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof lists === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_collections(page);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_collections(page);
            page.shrink_gc();
            verify_collections(page);
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("collections recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof plainCheck === 'function' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_plain(page);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            page.shrink_gc();
            verify_plain(page);
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("plain recapture");
            }
            return [0; 4];
        }
        if page.eval_number("typeof natives === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_natives(page, false);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_natives(page, false);
            page.shrink_gc();
            verify_natives(page, recapture.is_none());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("natives recapture");
            }
            return [page.eval_number("natives.log.length", "checkpoint-natives") as usize, 0, 0, 0];
        }
        if page.eval_number("typeof builtins === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            verify_builtins(page);
            // (a restored error has no stack: it is not saved)
            assert!(page.eval("if (builtins.failure.stack !== '') throw Error('restored error stack');", "checkpoint-builtins-verify"));
            verify_builtin_promises(page);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_builtins(page);
            page.shrink_gc();
            verify_builtins(page);
            // (task 06b7b) the pending promises, after the minor and compacting collections
            verify_pending_promises(page, recapture.is_some());
            if let Some(path) = recapture {
                checkpoint::save(page, path, &config(Fault::None)).expect("built-ins recapture");
            }
            return [0; 4];
        }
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
        assert_eq!(descriptors, 47, "the native state audit's descriptor count changed");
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

    /// (task 602f2) A global `let` left in its dead zone, restored and saved again. Only a script that
    /// threw before its declaration leaves one, and the runtime refuses such a page (`script-error`),
    /// so the built-ins image gets one added: `notYet`, with `forms.deadExpected` for the check. Its
    /// restore declares it uninitialized, the restored page saves it again, and that image restores.
    fn dead_zone_cycles(dir: &Path, builtins: &Path, run: &dyn Fn(&str, &Path, Option<&Path>) -> String, restored: &dyn Fn(String) -> [usize; 4]) {
        let mut image: Value = read_image(builtins);
        image["graph"]["lexicals"].as_array_mut().unwrap().push(json!(["notYet", null, "uninitialized"]));
        // (task 55c8e: `forms` may be a shaped object; it then gets a shape of its own, one name more)
        let shapes = image["graph"]["shapes"].clone();
        let named = |r: &Value| match r["shape"].as_u64() {
            Some(shape) => shapes[shape as usize][2].as_array().is_some_and(|n| n.iter().any(|n| n == "lone")),
            None => r["props"].as_array().is_some_and(|p| p.iter().any(|p| p[0] == "lone")),
        };
        let forms = image["graph"]["records"].as_array().unwrap().iter().position(named).unwrap();
        if let Some(shape) = image["graph"]["records"][forms]["shape"].as_u64() {
            let mut own = shapes[shape as usize].clone();
            own[2].as_array_mut().unwrap().push(json!("deadExpected"));
            let shapes = image["graph"]["shapes"].as_array_mut().unwrap();
            shapes.push(own);
            let id = shapes.len() - 1;
            image["graph"]["records"][forms]["shape"] = json!(id);
            image["graph"]["records"][forms]["data"].as_array_mut().unwrap().push(json!(["b", true]));
        } else {
            image["graph"]["records"][forms]["props"].as_array_mut().unwrap().push(json!(["deadExpected", "d", ["b", true], 7]));
        }
        let first = dir.join("dead-zone.json");
        let next = dir.join("dead-zone-next.json");
        write_image(&first, &image);
        restored(run("restore", &first, Some(&next)));
        let saved: Value = read_image(&next);
        assert!(saved["graph"]["lexicals"].as_array().unwrap().contains(&json!(["notYet", null, "uninitialized"])), "dead zone saved again");
        restored(run("restore", &next, None));
        // (an uninitialized binding with a value, or of another kind, is refused)
        let mut valued = image.clone();
        let lexicals = valued["graph"]["lexicals"].as_array_mut().unwrap();
        *lexicals.last_mut().unwrap() = json!(["notYet", ["n", 1], "uninitialized"]);
        write_image(&first, &valued);
        assert_eq!(run("restore", &first, None).trim(), "invalid graph");
        println!("a global let in its dead zone passed two restore cycles");
    }

    /// (task 55c8e) `image` with its shaped objects in the full form, [name, "d", value, 7]
    /// properties, which the loader takes as well: for the cases that change a plain object's
    /// properties.
    fn unshaped(image: &Value) -> Value {
        let mut image = image.clone();
        let shapes = image["graph"]["shapes"].clone();
        for record in image["graph"]["records"].as_array_mut().unwrap() {
            let Some(shape) = record.get("shape").and_then(Value::as_u64) else { continue };
            let shape = &shapes[shape as usize];
            let record = record.as_object_mut().unwrap();
            let data = record.remove("data").unwrap();
            record.remove("shape");
            record.insert("proto".into(), shape[0].clone());
            record.insert("extensible".into(), shape[1].clone());
            let names = shape[2].as_array().unwrap();
            record.insert("props".into(), names.iter().zip(data.as_array().unwrap()).map(|(n, v)| json!([n, "d", v, 7])).collect());
        }
        image
    }

    /// `image` with one field of record `id` replaced.
    fn tampered_at(image: &Value, id: usize, field: &str, value: Value) -> Value {
        let mut image = image.clone();
        image["graph"]["records"][id][field] = value;
        image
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
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("services") {
            services_roundtrip(&dir.0);
            return;
        }

        let run = |mode: &str, path: &Path, recapture: Option<&Path>| {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([OsStr::new(mode), path.as_os_str()])
                .args(recapture)
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            String::from_utf8(output.stdout).unwrap()
        };
        // A restore child prints the restored addresses, or the reason it refused the image, and
        // exits normally either way: a restore that must succeed is checked with `restored`.
        let restored = |output: String| -> [usize; 4] {
            serde_json::from_str(&output).unwrap_or_else(|_| panic!("restore failed: {}", output.trim()))
        };
        // (task 30f05) the scheduled fixture's part as a closure: CHECKPOINT_ONLY=scheduled runs only it
        let scheduled_cycles = || {
            // Scheduled work, observers, abort graphs and blobs (task e39c6) across two fresh-process
            // restores, on a page without the bridge and on one with it.
            for bridged in [false, true] {
                let first = dir.0.join(format!("scheduled-{bridged}.json"));
                let next = dir.0.join(format!("scheduled-{bridged}-next.json"));
                let child = |mode: &str, path: &Path, recapture: Option<&Path>| {
                    if bridged { run_driven(mode, path, recapture) } else { run(mode, path, recapture) }
                };
                let line = child(if bridged { "capture-bridge-scheduled" } else { "capture-scheduled" }, &first, None);
                let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
                let restored = child("restore", &first, Some(&next));
                assert!(restored.trim().starts_with('['), "{restored}");
                let restored = child("restore", &next, None);
                assert!(restored.trim().starts_with('['), "{restored}");
                let image: Value = read_image(&first);
                let records = image["graph"]["records"].as_array().unwrap();
                let count = |kind: u16| records.iter().filter(|r| r["type"] == kind).count();
                use checkpoint::types::*;
                assert_eq!([ABORT_SIGNAL, ABORT_CONTROLLER].map(count), [8, 4], "abort records");
                let timers = image["graph"]["timers"]["list"].as_array().unwrap();
                let kinds = |kind: &str| timers.iter().filter(|t| t[1]["kind"] == kind).count();
                assert_eq!(["function", "string", "frame", "native"].map(kinds), [5, 1, 1, 1], "timers");
                // (task 30f05) the inserted module script's run: prelude.js's task without the bridge,
                // bridge.js's with it
                assert_eq!(["moduleRun", "insertedModule"].map(kinds), if bridged { [0, 1] } else { [1, 0] }, "module script run");
                assert_eq!([MUTATION_OBSERVER, MUTATION_RECORD].map(count), [2, 2], "observer records");
                let ce = &image["graph"]["customElements"];
                assert_eq!((ce["definitions"].as_array().unwrap().len(), ce["elements"].as_array().unwrap().len()), (1, 2), "custom elements");
                // with the bridge: four Blobs and the two live blob: URLs (not the revoked one)
                let urls = image["graph"]["blobURLs"].as_array().unwrap();
                assert_eq!((count(BLOB), urls.len()), if bridged { (4, 2) } else { (0, 0) }, "blobs");
                println!("fresh-process scheduled checkpoint (bridge: {bridged}) passed two restore cycles ({saved} records, {bytes} bytes)");
                if bridged {
                    continue;
                }
                // Changed abort records are refused.
                let signal = records.iter().position(|r| r["type"] == ABORT_SIGNAL && !r["followers"].as_array().unwrap().is_empty()).unwrap();
                let controller = records.iter().position(|r| r["type"] == ABORT_CONTROLLER).unwrap();
                let changed = |pointer: &str, value: Value| {
                    let mut image = image.clone();
                    *image.pointer_mut(pointer).unwrap() = value;
                    let path = dir.0.join("scheduled-changed.json");
                    write_image(&path, &image);
                    let line = run("restore", &path, None);
                    assert!(!line.trim().starts_with('['), "{pointer}: {line}");
                    line.trim().to_string()
                };
                let at = |id: usize, field: &str| format!("/graph/records/{id}/{field}");
                // a reason on a signal not aborted, a lazy reason on one not aborted
                assert_eq!(changed(&at(signal, "reason"), json!(["s", "x"])), "invalid graph");
                assert_eq!(changed(&at(signal, "lazy"), json!(true)), "invalid graph");
                // a follower that is no listener entry, one listed twice, sources on an independent signal
                assert_eq!(changed(&at(signal, "followers"), json!([[signal, 1]])), "invalid graph");
                let follower = records[signal]["followers"][0].clone();
                assert_eq!(changed(&at(signal, "followers"), json!([follower, follower])), "invalid graph");
                assert_eq!(changed(&at(signal, "sources"), json!([signal])), "invalid graph");
                // a controller over a record that is no signal; an entry the follower names that is not there
                assert_eq!(changed(&at(controller, "signal"), json!(controller)), "invalid graph");
                assert_eq!(changed(&at(signal, "followers"), json!([[follower[0], 999]])), "invalid graph");
                // timers: an id not below the clock's next, one out of order, a string with a callback, a
                // browser timeout whose signal is aborted or that repeats, an unknown kind
                let next = image["graph"]["timers"]["next"].as_u64().unwrap();
                let index = |kind: &str| timers.iter().position(|t| t[1]["kind"] == kind).unwrap();
                let timer = |i: usize, field: &str| format!("/graph/timers/list/{i}/{field}");
                assert_eq!(changed(&format!("/graph/timers/list/{}/0", timers.len() - 1), json!(next)), "invalid graph");
                assert_eq!(changed("/graph/timers/list/1/0", timers[0][0].clone()), "invalid graph");
                assert_eq!(changed(&timer(index("string"), "1/callback"), json!(["r", signal])), "invalid graph");
                let timed = timers[index("native")][1]["signal"].as_u64().unwrap() as usize;
                assert_eq!(changed(&at(timed, "aborted"), json!(true)), "invalid graph");
                assert_eq!(changed(&timer(index("native"), "1/every"), json!(10)), "invalid graph");
                assert_eq!(changed(&timer(index("frame"), "1/kind"), json!("idle")), "invalid graph");
                // (task 30f05) an inserted module script's run of no node, or of two
                assert_eq!(changed(&timer(index("moduleRun"), "1/moduleRun/0"), json!(["u"])), "invalid graph");
                let module = timers[index("moduleRun")][1]["moduleRun"][0].clone();
                assert_eq!(changed(&timer(index("moduleRun"), "1/moduleRun"), json!([module, module])), "invalid graph");
                // observers: one left out of the creation order, a registration twice on a node, one with
                // no kind of mutation; a record of an unknown type
                let observer = records.iter().position(|r| r["type"] == MUTATION_OBSERVER && r["receivers"].as_array().unwrap().len() == 2).unwrap();
                let record = records.iter().position(|r| r["type"] == MUTATION_RECORD).unwrap();
                assert_eq!(changed("/graph/observers", json!([observer])), "invalid graph");
                let receiver = records[observer]["receivers"][0].clone();
                assert_eq!(changed(&at(observer, "receivers"), json!([receiver, receiver])), "invalid graph");
                assert_eq!(changed(&at(observer, "receivers/0"), json!([receiver[0], false, false, false, false, false, false, true, []])), "invalid graph");
                assert_eq!(changed(&at(record, "slots/0"), json!(["s", "load"])), "invalid graph");
                // custom elements: a name defined twice, an element of no definition, an element whose state
                // is not custom (node 1, the document), a constructor that is no object
                let definition = image["graph"]["customElements"]["definitions"][0].clone();
                assert_eq!(changed("/graph/customElements/definitions", json!([definition, definition])), "invalid graph");
                assert_eq!(changed("/graph/customElements/elements/0/1", json!(1)), "invalid graph");
                assert_eq!(changed("/graph/customElements/elements", json!([[1, 0]])), "invalid graph");
                assert_eq!(changed("/graph/customElements/definitions/0/1", json!(["s", "f"])), "invalid graph");
                // blob: URLs: one of another origin than its URL says, a byte out of range, a URL twice
                let url = json!(["blob:http://localhost:8000/x", [104, 105], "text/plain", "http://localhost:8000"]);
                assert_eq!(changed("/graph/blobURLs", json!([["blob:http://other/x", [1], "", "http://localhost:8000"]])), "invalid graph");
                assert_eq!(changed("/graph/blobURLs", json!([["blob:http://localhost:8000/x", [256], "", "http://localhost:8000"]])), "invalid graph");
                assert_eq!(changed("/graph/blobURLs", json!([url, url])), "invalid graph");
                // (task b34d8) a File's URL with a name that is no string, or without its date
                assert_eq!(changed("/graph/blobURLs", json!([["blob:http://localhost:8000/x", [1], "", "http://localhost:8000", 1, 5]])), "invalid graph");
                assert_eq!(changed("/graph/blobURLs", json!([["blob:http://localhost:8000/x", [1], "", "http://localhost:8000", "a.txt"]])), "invalid graph");
            }
        };
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("scheduled") {
            scheduled_cycles();
            return;
        }
        // Same-origin frames (task 5da5c) across two fresh-process restores, on a bridge page.
        // (task 4d7ea) A closure, as the scheduled part above: CHECKPOINT_ONLY=frames runs only it.
        let frames_cycles = || {
            let first = dir.0.join("frames.json");
            let next = dir.0.join("frames-next.json");
            // (task e991ef19) the page without a save first: a restore must keep its order
            assert_eq!(run_driven("check-bridge-frames", &first, None).trim(), "[0,0,0,0]");
            let line = run_driven("capture-bridge-frames", &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            let restored = run_driven("restore", &first, Some(&next));
            assert!(restored.trim().starts_with('['), "{restored}");
            let restored = run_driven("restore", &next, None);
            assert!(restored.trim().starts_with('['), "{restored}");
            let image: Value = read_image(&first);
            let windows = image["windows"].as_array().unwrap();
            let frames = image["graph"]["frames"].as_array().unwrap();
            assert_eq!((windows.len(), frames.len()), (3, 3), "frame windows");
            // (task 355af) the removed frame's window, closed
            assert_eq!(windows.iter().map(|w| w["closed"] == true).collect::<Vec<_>>(), [false, false, true], "closed window");
            assert_eq!((frames[0]["url"].as_str(), frames[0]["name"].as_str()), (Some("about:srcdoc"), Some("renamed")));
            let records = image["graph"]["records"].as_array().unwrap();
            let in_realm = |realm: u64| records.iter().filter(|r| r["realm"] == realm).count();
            assert!(in_realm(1) > 0 && in_realm(2) > 0, "records of the frames' realms");
            let timers = image["graph"]["timers"]["list"].as_array().unwrap();
            assert_eq!(timers.iter().filter(|t| t[1]["realm"] == 1 && t[1]["kind"] == "function").count(), 1, "the frame's timer");
            // (task 355af) the three window messages waiting, one to the frame
            let messages: Vec<&Value> = timers.iter().filter(|t| t[1]["kind"] == "windowMessage").collect();
            assert_eq!((messages.len(), messages.iter().filter(|t| t[1]["realm"] == 1).count()), (3, 1), "window messages");
            // eight live ports, one in the frame's realm, and the page's port2 shipped to the frame (its
            // channel keeps the dead object); four channels; the started ports' messages queued
            let ports: Vec<&Value> = records.iter().filter(|r| r.get("port").is_some()).collect();
            assert_eq!(ports.len(), 9, "ports");
            assert_eq!(ports.iter().filter(|r| r["port"][4] == true).count(), 1, "shipped port");
            assert_eq!(ports.iter().filter(|r| r["realm"] == 1).count(), 1, "the frame's port");
            assert_eq!(records.iter().filter(|r| r.get("channel").is_some()).count(), 4, "channels");
            assert!(ports.iter().any(|r| r["port"][3] == true && r["port"][2].as_str().unwrap().contains("hello")), "queued message");
            // (task e991ef19) the three deliveries waiting, each a timer with its place in the queue: the
            // two ports' in the order of the posts, which is not the order of their records
            let mut deliveries: Vec<&Value> = timers.iter().filter(|t| t[1]["kind"] == "portDelivery").collect();
            deliveries.sort_by_key(|t| t[1]["order"].as_u64());
            let to: Vec<usize> = deliveries.iter().map(|t| t[1]["port"].as_u64().unwrap() as usize).collect();
            let text = |id: usize| records[id]["port"][2].as_str().unwrap();
            assert!(to.len() == 3 && text(to[0]).contains("hello") && text(to[1]).contains("first") && text(to[2]).contains("second"), "deliveries");
            assert!(to[1] > to[2], "the ports' records are in the order of the posts too: {to:?}");
            println!("fresh-process frames checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // Changed frame windows and realms are refused.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                // (a field the record may not have yet: set on its holder)
                let (holder, key) = pointer.rsplit_once('/').unwrap();
                match image.pointer_mut(holder).unwrap() {
                    Value::Object(map) => {
                        map.insert(key.to_string(), value);
                    }
                    other => other[key.parse::<usize>().unwrap()] = value,
                }
                let path = dir.0.join("frames-changed.json");
                write_image(&path, &image);
                // (an image refused before the bridge loads asks the driver nothing)
                let early = pointer.starts_with("/graph") || pointer == "/windows" || pointer.ends_with("/closed");
                let line = if early { run("restore", &path, None) } else { run_driven("restore", &path, None) };
                assert!(!line.trim().starts_with('['), "{pointer}: {line}");
                line.lines().last().unwrap_or_default().trim().to_string()
            };
            let function = records.iter().position(|r| r["type"] == checkpoint::types::FUNCTION && r["realm"] == 1).unwrap();
            let page_object = records.iter().position(|r| r["type"] == checkpoint::types::OBJECT && r.get("realm").is_none()).unwrap();
            // a realm past the frames, an explicit page realm, a frame function's scope of the page's realm
            assert_eq!(changed(&format!("/graph/records/{page_object}/realm"), json!(4)), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{page_object}/realm"), json!(0)), "invalid graph");
            if !records[function]["env"].is_null() {
                let env = records[function]["env"].as_u64().unwrap();
                assert_eq!(changed(&format!("/graph/records/{env}/realm"), Value::Null), "invalid graph");
            }
            // a path into a frame that is not there; a window list that does not match the frames
            assert_eq!(changed("/graph/globals", json!([["x", "d", ["i", ["%Window%"], 4], 7]])), "invalid graph");
            assert_eq!(changed("/windows", json!([windows[0]])), "invalid image");
            // a frame window whose frame is not a frame element, or whose document is not a document
            let doc = windows[0]["doc"].clone();
            assert_eq!(changed("/windows/0/frame", doc.clone()), "invalid frame window");
            assert_eq!(changed("/windows/1/initialDoc", windows[0]["frame"].clone()), "invalid frame window");
            // ports: two live ports with one id, a port state on an unbranded object, messages that are not
            // a JSON array, a channel end that is no port
            let live: Vec<usize> = records.iter().enumerate().filter(|(_, r)| r.get("port").is_some() && r["port"][4] == false).map(|(i, _)| i).collect();
            let channel = records.iter().position(|r| r.get("channel").is_some()).unwrap();
            assert_eq!(changed(&format!("/graph/records/{}/port/0", live[1]), records[live[0]]["port"][0].clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{page_object}/port"), records[live[0]]["port"].clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{}/port/2", live[0]), json!("{}")), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{channel}/channel/0"), json!(["r", page_object])), "invalid graph");
            // (task 355af) a window message whose caller is no window, or whose envelope is no object
            let message = timers.iter().position(|t| t[1]["kind"] == "windowMessage").unwrap();
            assert_eq!(changed(&format!("/graph/timers/list/{message}/1/caller"), json!(["i", ["%Object.prototype%"]])), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{message}/1/message"), json!("\"x\"")), "invalid graph");
            // (task e991ef19) a delivery for an object that is no port, for a port not started, and two
            // for one port
            let delivery = timers.iter().position(|t| t[1]["kind"] == "portDelivery" && t[1]["port"] == to[0]).unwrap();
            let stopped = *live.iter().find(|&&id| records[id]["port"][3] == false && text(id) != "[]").unwrap();
            for port in [page_object, stopped, to[1]] {
                assert_eq!(changed(&format!("/graph/timers/list/{delivery}/1/port"), json!(port)), "invalid graph");
            }
            // (task 355af) a window's closed flag that is no boolean
            assert_eq!(changed("/windows/2/closed", json!(1)), "invalid image");
            // the frames swapped: each window's bootstrap hash is checked against the window made
            assert_eq!(changed("/windows/0/base", json!("0000000000000000")), "incompatible bootstrap");
        };
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("frames") {
            frames_cycles();
            return;
        }
        // (task 602f2) CHECKPOINT_ONLY=refusals runs only the bridge and worker refusal cases, the
        // last part.
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("refusals") {
            let bridge = dir.0.join("bridge.json");
            print!("{}", run_driven("refuse-bridge", &bridge, None));
            println!("unsupported bridge state was refused");
            print!("{}", run_driven("refuse-workers", &bridge, None));
            println!("unsupported worker state was refused, and the source and its workers went on");
            return;
        }
        // (task f65c5) CHECKPOINT_ONLY=input runs only the input arms' part; the full run includes it.
        input_arms(&dir.0, &run, &restored);
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("input") {
            return;
        }
        // (task c39cc) CHECKPOINT_ONLY=binary runs only the binary image's cycles and refusals.
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("binary") {
            binary_cycles(&dir.0, &restored);
            return;
        }
        // (task 602f2) CHECKPOINT_ONLY=builtins runs only the built-ins fixture's two restore cycles.
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("builtins") {
            let builtins = dir.0.join("builtins.json");
            let builtins_next = dir.0.join("builtins-next.json");
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(&run("capture-builtins", &builtins, None)).unwrap();
            restored(run("restore", &builtins, Some(&builtins_next)));
            restored(run("restore", &builtins_next, None));
            plain_cycles(&dir.0, &run, &restored);
            binary_cycles(&dir.0, &restored);
            println!("fresh-process built-ins checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            engine_made_class(&builtins);
            dead_zone_cycles(&dir.0, &builtins, &run, &restored);
            return;
        }
        // (task cdad1) CHECKPOINT_ONLY=interfaces runs only the interfaces fixture's part, skipping the
        // observers, animations, streams, remote and cross-origin parts before it.
        let interfaces_only = std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("interfaces");
        // The built-ins a page changed (task 15e1b) across two fresh-process restores, on a bridge page;
        // changes the loader cannot apply are refused. CHECKPOINT_ONLY=patched runs only this part.
        if !interfaces_only {
            let first = dir.0.join("patched.json");
            let next = dir.0.join("patched-next.json");
            let line = run_driven("capture-bridge-patched", &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("patched capture: {line}"));
            restored(run_driven("restore", &first, Some(&next)));
            restored(run_driven("restore", &next, None));
            println!("fresh-process changed built-ins checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            let image: Value = read_image(&first);
            let builtins = image["graph"]["builtins"].as_array().unwrap();
            let paths: Vec<String> = builtins.iter().map(|b| b["path"].to_string()).collect();
            for expected in [r#"["Math"]"#, r#"["Function","prototype"]"#, r#"["Function","prototype","toString"]"#, r#"["Array","prototype"]"#,
                r#"["String","prototype"]"#, r#"["Reflect"]"#, r#"["%Location%"]"#, r#"["%History%"]"#, r#"["%Window%"]"#,
                // (task b9d00) interfaces the page made after its baseline: a lazy name, an HTML element
                // interface, a lazy group's
                r#"["CSSStyleProperties","prototype"]"#, r#"["HTMLDialogElement","prototype"]"#, r#"["Range","prototype"]"#,
                // (task d1db6) changed before they were named: an interface made through an object of
                // it, an object made once
                r#"["TreeWalker","prototype"]"#, r#"["%made.scheduler%"]"#] {
                assert!(paths.iter().any(|p| p == expected), "no change of {expected}: {paths:?}");
            }
            // (task d1db6) each recorded as made, so the loader compares records, not whole hashes
            for name in ["TreeWalker", "CSSStyleProperties", "%made.scheduler%"] {
                assert!(image["bootstrap"]["made"][name].is_string(), "{name} not made: {}", image["bootstrap"]["made"]);
            }
            // The image with the change of `path` edited by `edit`, written to `first`.
            let edited = |path: Value, edit: &dyn Fn(&mut serde_json::Map<String, Value>)| {
                let mut image = image.clone();
                let i = builtins.iter().position(|b| b["path"] == path).unwrap();
                edit(image["graph"]["builtins"][i].as_object_mut().unwrap());
                write_image(&first, &image);
            };
            // (refused by the loader's check, before the page asks its driver anything)
            let changed = |path: Value, edit: &dyn Fn(&mut serde_json::Map<String, Value>)| {
                edited(path, edit);
                run("restore", &first, None).trim().to_string()
            };
            // a path the fresh page does not have (refused by restore.js, after the bridge loaded)
            edited(json!(["Math"]), &|c| { c.insert("path".into(), json!(["Math", "nothing"])); });
            assert_eq!(run_driven("restore", &first, None).trim(), "invalid graph");
            // a change of an object without its extensibility, a window change with a prototype, a name
            // both deleted and defined
            assert_eq!(changed(json!(["Math"]), &|c| { c.remove("extensible"); }), "invalid graph");
            assert_eq!(changed(json!(["%Window%"]), &|c| { c.insert("proto".into(), json!(["z"])); }), "invalid graph");
            assert_eq!(changed(json!(["%Window%"]), &|c| {
                let defined = c["props"][0][0].clone();
                c.insert("deleted".into(), json!([defined]));
            }), "invalid graph");
            // (task b9d00) a name listed as made that is not among the names made since (refused as the
            // image is read), and a name made after the baseline whose state as made differs from the
            // fresh window's (refused by the loader's check, after the bridge loaded)
            for (name, driven) in [("Math", false), ("Range", true)] {
                let mut tampered = image.clone();
                tampered["bootstrap"]["made"][name] = json!("0000000000000000");
                write_image(&first, &tampered);
                let line = if driven { run_driven("restore", &first, None) } else { run("restore", &first, None) };
                assert_eq!(line.trim(), "incompatible bootstrap", "made {name}");
            }
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("patched") {
            return;
        }
        // Clicks whose events the page keeps and a form submitted into a frame (task 7d843) across two
        // fresh-process restores, on a bridge page. CHECKPOINT_ONLY=clicks runs only this part.
        if !interfaces_only {
            let (first, next) = (dir.0.join("clicks.json"), dir.0.join("clicks-next.json"));
            let line = run_driven("capture-bridge-clicks", &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("clicks capture: {line}"));
            restored(run_driven("restore", &first, Some(&next)));
            restored(run_driven("restore", &next, None));
            println!("fresh-process clicks checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("clicks") {
            return;
        }
        // The runtime's observers, idle callbacks and scheduler tasks (task 80601) across two
        // fresh-process restores, on a bridge page. CHECKPOINT_ONLY=observers runs only this part.
        if !interfaces_only {
            let first = dir.0.join("observers.json");
            let next = dir.0.join("observers-next.json");
            let line = run_driven("capture-bridge-observers", &first, None);
            let [saved, bytes, ..]: [usize; 4] =
                serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("observers capture: {line}"));
            restored(run_driven("restore", &first, Some(&next)));
            restored(run_driven("restore", &next, None));
            println!("fresh-process observers checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // An idle request's task is refused when changed: no handle, a repeating one.
            let image: Value = read_image(&first);
            let list = image["graph"]["timers"]["list"].as_array().unwrap();
            let idle = list.iter().position(|t| t[1]["kind"] == "idle").expect("an idle request's task");
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let path = dir.0.join("observers-changed.json");
                write_image(&path, &image);
                run("restore", &path, None).trim().to_string()
            };
            assert_eq!(changed(&format!("/graph/timers/list/{idle}/1/handle"), json!(0)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{idle}/1/every"), json!(10)), "invalid graph");
            // The observers each document registered (ro1, ro2, ro3; io1, io2) and io2's pending
            // delivery; refused when changed: another realm, an observer listed twice, a list of none,
            // a delivery given a callback.
            let graph = &image["graph"];
            assert_eq!(graph["resizeObservers"][0][1].as_array().map(Vec::len), Some(3), "{}", graph["resizeObservers"]);
            assert_eq!(graph["intersectionObservers"][0][1].as_array().map(Vec::len), Some(2), "{}", graph["intersectionObservers"]);
            assert_eq!(graph["mediaQueries"][0][1].as_array().map(Vec::len), Some(1), "{}", graph["mediaQueries"]);
            let delivery = list.iter().position(|t| t[1]["kind"] == "intersections").expect("an intersection delivery");
            let first_io = graph["intersectionObservers"][0][1][0].clone();
            // the postTask tasks: nine queued (one delayed, three with a promise the page sees);
            // refused when changed: an order past the loop's next, an unknown priority, a delayed
            // task's timer pointing at a dispatched task, (task 750b8) a promise two tasks give, a
            // promise of another kind
            let web = graph["webTasks"]["list"].as_array().unwrap();
            assert_eq!(web.len(), 9, "{}", graph["webTasks"]);
            let seen: Vec<usize> = web.iter().enumerate().filter(|(_, t)| !t[6].is_null()).map(|(i, _)| i).collect();
            assert_eq!(seen.len(), 3, "{}", graph["webTasks"]);
            let delay = list.iter().position(|t| t[1]["kind"] == "webTaskDelay").expect("a delayed task's timer");
            let dispatched = web.iter().position(|t| t[3] == true).unwrap();
            assert_eq!(changed("/graph/webTasks/list/0/1", json!(graph["webTasks"]["order"].as_u64().unwrap() + 1)), "invalid graph");
            assert_eq!(changed("/graph/webTasks/list/0/2", json!("urgent")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{delay}/1/task"), json!(dispatched)), "invalid graph");
            assert_eq!(changed(&format!("/graph/webTasks/list/{}/6", seen[1]), web[seen[0]][6].clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/webTasks/list/{}/6", seen[0]), web[seen[0]][4].clone()), "invalid graph");
            // the compression streams: two records with their format and direction; refused when
            // changed: an unknown format, a brand beside it
            let records = image["graph"]["records"].as_array().unwrap();
            let codecs: Vec<usize> = records.iter().enumerate().filter(|(_, r)| r.get("compression").is_some()).map(|(i, _)| i).collect();
            assert_eq!(codecs.len(), 2, "compression records");
            assert_eq!(changed(&format!("/graph/records/{}/compression/0", codecs[0]), json!(4)), "invalid graph");
            let mut image2 = image.clone();
            image2["graph"]["records"][codecs[0]]["brand"] = json!(["i", ["Object", "prototype"]]);
            let path = dir.0.join("observers-changed.json");
            write_image(&path, &image2);
            assert_eq!(run("restore", &path, None).trim(), "invalid graph");
            assert_eq!(changed("/graph/resizeObservers/0/0", json!(1)), "invalid graph");
            assert_eq!(changed("/graph/intersectionObservers/0/1", json!([first_io, first_io])), "invalid graph");
            assert_eq!(changed("/graph/intersectionObservers/0/1", json!([])), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{delivery}/1/callback"), json!(["r", 0])), "invalid graph");
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("observers") {
            return;
        }
        // The runtime's animations (task 7858b) across two fresh-process restores, on a bridge page.
        // CHECKPOINT_ONLY=animations runs only this part.
        if !interfaces_only {
            let first = dir.0.join("animations.json");
            let next = dir.0.join("animations-next.json");
            let line = run_driven("capture-bridge-animations", &first, None);
            let [saved, bytes, ..]: [usize; 4] =
                serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("animations capture: {line}"));
            restored(run_driven("restore", &first, Some(&next)));
            restored(run_driven("restore", &next, None));
            println!("fresh-process animations checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // The animations in effect (running, paused, finished, dropped), the running one's finish
            // task and the two events' tasks; refused when changed: an animation listed twice, a
            // finish task or an event's task over no object, an unknown event type, a cancel event
            // with an init, a finish task repeating.
            let image: Value = read_image(&first);
            let graph = &image["graph"];
            let list = graph["timers"]["list"].as_array().unwrap();
            assert_eq!(graph["animations"].as_array().map(Vec::len), Some(4), "{}", graph["animations"]);
            let finish = list.iter().position(|t| t[1]["kind"] == "animationFinish").expect("a finish task");
            let kinds: Vec<&str> = list.iter().filter_map(|t| t[1]["kind"].as_str()).collect();
            assert_eq!(kinds.iter().filter(|&&k| k == "animationFinish").count(), 2, "{kinds:?}");
            let event = |ty: &str| list.iter().position(|t| t[1]["kind"] == "animationEvent" && t[1]["type"] == ty).expect(ty);
            let (finished, cancel) = (event("finish"), event("cancel"));
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let path = dir.0.join("animations-changed.json");
                write_image(&path, &image);
                run("restore", &path, None).trim().to_string()
            };
            let first_animation = graph["animations"][0].clone();
            assert_eq!(changed("/graph/animations/1", first_animation), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{finish}/1/animation"), json!(1u64 << 40)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{finish}/1/every"), json!(10)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{finished}/1/type"), json!("remove")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{cancel}/1/init"), json!([0, 0])), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{finished}/1/init"), json!(["x", 0])), "invalid graph");
            // (task 602f2) the running animation's `then` whose result the script dropped: a reaction
            // with no promise, which only a `then` may be
            let records = graph["records"].as_array().unwrap();
            let (promise, at) = records
                .iter()
                .enumerate()
                .find_map(|(i, r)| {
                    r["reactions"].as_array().and_then(|rs| rs.iter().position(|r| r[0] == "then" && r[3].is_null())).map(|at| (i, at))
                })
                .expect("a reaction with no promise");
            assert_eq!(changed(&format!("/graph/records/{promise}/reactions/{at}"), json!(["follows", null, null, null])), "invalid graph");
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("animations") {
            return;
        }
        // The runtime's streams (task 3ccb9) across two fresh-process restores, on a bridge page.
        // CHECKPOINT_ONLY=streams runs only this part.
        if !interfaces_only {
            let first = dir.0.join("streams.json");
            let next = dir.0.join("streams-next.json");
            let line = run_driven("capture-bridge-streams", &first, None);
            let [saved, bytes, ..]: [usize; 4] =
                serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("streams capture: {line}"));
            restored(run_driven("restore", &first, Some(&next)));
            restored(run_driven("restore", &next, None));
            println!("fresh-process streams checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // (task 11b1a) What was in flight is steps (STREAM_STEP records) of the kinds the fixture
            // left waiting, and the compression streams the page read point at their TransformStreams.
            // Refused when changed: an unknown kind, a compression stream over itself or a branded object.
            let image: Value = read_image(&first);
            let records = image["graph"]["records"].as_array().unwrap();
            let step = json!(checkpoint::types::STREAM_STEP);
            let kinds: Vec<&str> = records.iter().filter(|r| r["type"] == step).filter_map(|r| r["kind"].as_str()).collect();
            for kind in ["readableStarted", "pulled", "written", "transformFailed", "teePull", "teeChunk", "iteratorNext", "iteratorRead",
                "fromPull", "fromNext", "pipeStep", "pipeChunk", "pipeDone", "bodyChunk", "bodyAs"] {
                assert!(kinds.contains(&kind), "no {kind} step in {kinds:?}");
            }
            let codecs: Vec<usize> = records.iter().enumerate()
                .filter(|(_, r)| r["compression"].as_array().is_some_and(|c| c.len() == 3)).map(|(i, _)| i).collect();
            assert_eq!(codecs.len(), 2, "compression records over their streams");
            let first_step = records.iter().position(|r| r["type"] == step).unwrap();
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let path = dir.0.join("streams-changed.json");
                write_image(&path, &image);
                run("restore", &path, None).trim().to_string()
            };
            assert_eq!(changed(&format!("/graph/records/{first_step}/kind"), json!("eval")), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{first_step}/args"), json!({})), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{}/compression/2", codecs[0]), json!(codecs[0])), "invalid graph");
            let branded = records.iter().position(|r| r.get("brand").is_some()).unwrap();
            assert_eq!(changed(&format!("/graph/records/{}/compression/2", codecs[0]), json!(branded)), "invalid graph");
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("streams") {
            return;
        }
        // A frame whose document runs in another runtime (task 64af4) across two fresh-process
        // restores. CHECKPOINT_ONLY=remote runs only this part.
        if !interfaces_only {
            let first = dir.0.join("remote.json");
            let next = dir.0.join("remote-next.json");
            let (line, source_sent) = run_logged("capture-bridge-remote", &first, None, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            let (restored, _) = run_logged("restore", &first, Some(&next), None);
            assert!(restored.trim().starts_with('['), "{restored}");
            let (restored, sent) = run_logged("restore", &next, None, None);
            assert!(restored.trim().starts_with('['), "{restored}");
            // the source opened the frame once and posted to it once; the last restore opened none
            // and posted its message to the same frame
            let ops = |log: &[Value], op: &str| log.iter().filter(|r| r["op"] == op).cloned().collect::<Vec<_>>();
            assert_eq!(ops(&source_sent, "frameOpen").len(), 1, "frame opened once");
            let summary = |log: &[Value]| -> Vec<String> {
                ops(log, "frameMessage").iter().map(|m| format!("{}/{}:{}", m["to"], m["frame"], m["data"]["d"])).collect()
            };
            // the page's message to its frame; the root window's answer to its embedder
            assert_eq!(summary(&source_sent), [r#"7/null:"take""#, r#"7/null:["o",0,{"n":1}]"#, r#""parent"/9:["o",0,{"ask":1,"root":1,"same":true}]"#]);
            // the page's message over the channel after the last restore, to the frame's port
            let ported: Vec<String> = ops(&sent, "framePort").iter().map(|m| format!("{}", m["message"]["d"][2])).collect();
            assert_eq!(ported, [r#"{"back":3}"#], "port messages after the restore");
            // a restore opens no frame: the last one opened only the frame's next document, after it
            // closed the restored one; then its removal closed that one
            let opened: Vec<String> = ops(&sent, "frameOpen").iter().map(|r| r["url"].as_str().unwrap().to_string()).collect();
            assert_eq!(opened, ["http://other.test/next.html"], "frames opened after the restore");
            let closed: Vec<Option<u64>> = ops(&sent, "frameClose").iter().map(|r| r["to"].as_u64()).collect();
            assert_eq!(closed, [Some(REMOTE_ID), Some(REMOTE_ID)], "frames closed after the restore");
            // after the last restore: the root window's answer to the message waiting at the save, then
            // the page's and the root window's next ones, the root window's count going on
            assert_eq!(summary(&sent), [r#""parent"/9:["o",0,{"ask":2,"root":2,"same":true}]"#, r#"7/null:["o",0,{"n":3}]"#,
                r#""parent"/9:["o",0,{"ask":3,"root":3,"same":true}]"#]);
            let posted = ops(&sent, "frameMessage");
            assert_eq!(posted[1]["targetOrigin"].as_str(), Some("http://other.test"));
            let image: Value = read_image(&first);
            let roots = image["graph"]["rootWindows"].as_array().unwrap();
            assert_eq!(roots.len(), 1, "root windows");
            assert_eq!((roots[0][0].as_u64(), roots[0][2].as_str()), (Some(ROOT_ID), Some("mrt-frame-9")));
            let root = &image["windows"][roots[0][1].as_u64().unwrap() as usize - 1];
            assert_eq!((root["frame"].as_u64(), &root["viewport"]), (Some(0), &json!([320, 200])), "root window");
            let remote = image["graph"]["remoteFrames"].as_array().unwrap();
            assert_eq!(remote.len(), 1, "remote frames");
            assert_eq!((remote[0][0].as_u64(), remote[0][3].as_u64()), (Some(REMOTE_ID), Some(0)), "remote frame");
            let records = image["graph"]["records"].as_array().unwrap();
            // the page's proxy of its frame's window, and the root window's of its embedder
            let mut windows: Vec<(Value, u64)> = records.iter().filter(|r| r["type"] == checkpoint::types::REMOTE_WINDOW)
                .map(|r| (r["target"].clone(), r["realm"].as_u64().unwrap_or(0))).collect();
            windows.sort_by_key(|w| w.1);
            assert_eq!(windows, [(json!(REMOTE_ID), 0), (json!("parent"), roots[0][1].as_u64().unwrap())], "remote window proxies");
            // the frame's answer handed over before the save, not arrived yet
            let timers = image["graph"]["timers"]["list"].as_array().unwrap();
            let messages: Vec<&Value> = timers.iter().filter(|t| t[1]["kind"] == "frameMessage").collect();
            assert_eq!(messages.len(), 2, "frame messages");
            let ported: Vec<&Value> = timers.iter().filter(|t| t[1]["kind"] == "framePort").collect();
            assert_eq!(ported.len(), 1, "port messages of another runtime");
            assert_eq!(image["graph"]["remotePorts"].as_array().map(Vec::len), Some(1), "ports of another runtime");
            assert!(messages.iter().all(|m| m[1]["arrived"] == false));
            println!("fresh-process remote frame checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // Changed remote frames are refused.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let path = dir.0.join("remote-changed.json");
                write_image(&path, &image);
                // (refused before the bridge loads: it asks the driver nothing)
                let line = run("restore", &path, None);
                line.lines().last().unwrap_or_default().trim().to_string()
            };
            let frame = remote[0].clone();
            let window = records.iter().position(|r| r["type"] == checkpoint::types::REMOTE_WINDOW && r["target"] == REMOTE_ID).unwrap();
            let object = records.iter().position(|r| r["type"] == checkpoint::types::OBJECT).unwrap();
            // the same frame twice, a frame element that is no node, a realm past the windows, a size
            assert_eq!(changed("/graph/remoteFrames", json!([frame, frame])), "invalid graph");
            assert_eq!(changed("/graph/remoteFrames/0/1", json!(["r", object])), "invalid graph");
            assert_eq!(changed("/graph/remoteFrames/0/3", json!(99)), "invalid graph");
            assert_eq!(changed("/graph/remoteFrames/0/2", json!([-1, 0, false])), "invalid graph");
            // a proxy of no frame id, and a message that is no object
            assert_eq!(changed(&format!("/graph/records/{window}/target"), json!("top")), "invalid graph");
            // (task c12f87a6) the frame's Location: of an object that is no window, of itself, of another window's
            // proxy; and a number that no window has, on the proxy of a frame and on the embedder's
            let location = records.iter().position(|r| r["type"] == checkpoint::types::CROSS_ORIGIN_LOCATION).unwrap();
            assert_eq!(records[location]["window"], json!(window), "the location's window");
            assert_eq!(changed(&format!("/graph/records/{location}/window"), json!(object)), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{location}/window"), json!(location)), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{location}"),
                json!({"type": checkpoint::types::CROSS_ORIGIN_LOCATION, "window": window, "realm": 1})), "invalid graph");
            let numbered = |target: Value, number: Value| changed(&format!("/graph/records/{window}"),
                json!({"type": checkpoint::types::REMOTE_WINDOW, "target": target, "number": number}));
            assert_eq!(numbered(json!(REMOTE_ID), json!(0)), "invalid graph");
            assert_eq!(numbered(json!(REMOTE_ID), json!("1")), "invalid graph");
            assert_eq!(numbered(json!("parent"), json!(1)), "invalid graph");
            // a root window listed twice, of the page's realm, with no viewport
            let root = roots[0].clone();
            assert_eq!(changed("/graph/rootWindows", json!([root, root])), "invalid graph");
            assert_eq!(changed("/graph/rootWindows/0/1", json!(0)), "invalid graph");
            let realm = roots[0][1].as_u64().unwrap() - 1;
            assert_eq!(changed(&format!("/windows/{realm}/viewport"), Value::Null), "invalid image");
            // a root window not listed, or a frame's window listed as one
            assert_eq!(changed("/graph/rootWindows", json!([])), "invalid image");
            assert_eq!(changed("/graph/rootWindows/0/1", json!(realm)), "invalid image");
            let message = timers.iter().position(|t| t[1]["kind"] == "frameMessage").unwrap();
            assert_eq!(changed(&format!("/graph/timers/list/{message}/1/message"), json!("[1]")), "invalid graph");
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("remote") {
            return;
        }
        // Frames of other origins in this runtime (task 64af4) across two fresh-process restores.
        // CHECKPOINT_ONLY=xorigin runs only this part.
        if !interfaces_only {
            let first = dir.0.join("xorigin.json");
            let next = dir.0.join("xorigin-next.json");
            let line = run_driven("capture-bridge-xorigin", &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            let restored = run_driven("restore", &first, Some(&next));
            assert!(restored.trim().starts_with('['), "{restored}");
            let restored = run_driven("restore", &next, None);
            assert!(restored.trim().starts_with('['), "{restored}");
            let image: Value = read_image(&first);
            // the frames' initial windows, closed when their documents of other origins came, then
            // those windows: of their own origins, with no WindowProxy of their own, in their frames'
            // places
            let windows = image["windows"].as_array().unwrap();
            let summary: Vec<(bool, bool, &str, u64)> = windows.iter()
                .map(|w| (w["closed"] == true, w["proxy"] == true, w["origin"].as_str().unwrap(), w["creation"].as_u64().unwrap()))
                .collect();
            assert_eq!(summary[2..], [(false, false, "http://localhost:8001", 1), (false, false, "null", 2)], "other-origin windows");
            assert!(summary[..2].iter().all(|w| w.0 && w.1), "initial windows");
            let records = image["graph"]["records"].as_array().unwrap();
            // four views: the page's of each frame, each frame's of the page
            let views: Vec<(u64, u64)> = records.iter().filter(|r| r["type"] == checkpoint::types::CROSS_ORIGIN_VIEW)
                .map(|r| (r["realm"].as_u64().unwrap_or(0), r["target"].as_u64().unwrap())).collect();
            assert_eq!(views.len(), 4, "views");
            for pair in [(0, 3), (0, 4), (3, 0), (4, 0)] {
                assert!(views.contains(&pair), "view {pair:?}");
            }
            // (task c12f87a6) the Locations of the two that the page holds
            let locations: Vec<u64> = records.iter().filter(|r| r["type"] == checkpoint::types::CROSS_ORIGIN_LOCATION)
                .map(|r| records[r["window"].as_u64().unwrap() as usize]["target"].as_u64().unwrap()).collect();
            assert_eq!(locations, [3, 4], "locations of views");
            // the two messages not delivered at the save, one in each frame
            let timers = image["graph"]["timers"]["list"].as_array().unwrap();
            let mut messages: Vec<u64> = timers.iter().filter(|t| t[1]["kind"] == "windowMessage").map(|t| t[1]["realm"].as_u64().unwrap()).collect();
            messages.sort();
            assert_eq!(messages, [3, 4], "window messages");
            println!("fresh-process other-origin frames checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // Changed views and windows are refused.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let path = dir.0.join("xorigin-changed.json");
                write_image(&path, &image);
                // (refused before the bridge loads: it asks the driver nothing)
                let line = run("restore", &path, None);
                line.lines().last().unwrap_or_default().trim().to_string()
            };
            let view = records.iter().position(|r| r["type"] == checkpoint::types::CROSS_ORIGIN_VIEW && r["realm"] == 3).unwrap();
            // a view of its own window, of a realm past the image's, of no realm
            assert_eq!(changed(&format!("/graph/records/{view}/target"), json!(3)), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{view}/target"), json!(5)), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{view}/target"), json!("0")), "invalid graph");
            // a window with no creation number, or none for its WindowProxy
            assert_eq!(changed("/windows/2/creation", json!(0)), "invalid image");
            assert_eq!(changed("/windows/2/proxy", Value::Null), "invalid image");
        }
        if std::env::var("CHECKPOINT_ONLY").as_deref() == Ok("xorigin") {
            return;
        }
        // The runtime's interfaces written in JS (task b7da4) across two fresh-process restores, on a
        // bridge page: groups made on first use, made again by the loader.
        {
            let first = dir.0.join("interfaces.json");
            let next = dir.0.join("interfaces-next.json");
            let line = run_driven("capture-bridge-interfaces", &first, None);
            let [saved, bytes, ..]: [usize; 4] =
                serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("interfaces capture: {line}"));
            restored(run_driven("restore", &first, Some(&next)));
            restored(run_driven("restore", &next, None));
            let image: Value = read_image(&first);
            let lazy = image["bootstrap"]["lazy"].as_array().unwrap();
            for name in ["ReadableStream", "TextEncoder", "SubtleCrypto", "IDBFactory", "TaskController", "Animation"] {
                assert!(lazy.contains(&json!(name)), "{name} not in the image's lazy names: {lazy:?}");
            }
            println!("fresh-process interfaces checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // (task 750b8) the runtime's tasks: events, a promise settled, a callback called
            let kinds: Vec<&str> = image["graph"]["timers"]["list"].as_array().unwrap().iter().filter_map(|t| t[1]["kind"].as_str()).collect();
            // (task 3c5e4) and two details toggles (the first dropped by the second click), a popover's (task 56a13), a
            // select event, a selectionchange, two FileReader steps (the aborted reader's doing
            // nothing), a Blob read's hop and an image's error
            // (task 9f3f1) and a storage event at the frame's window, a javascript: URL's navigation (and
            // task 0ae2a, a clicked javascript: link's), an
            // inserted module script's run and a frame's srcdoc load, a SourceBuffer's updatestart and the
            // end of its append
            // (task 30f05) and indexedDB.databases()'s answer and a Web Locks query's, each a settle task,
            // a written frame document's load events (and that frame's window's storage event), and seven
            // permission and geolocation answers (a cleared watch's among them)
            // (task 56a13) and before the others the toggles of a dialog that was opened and closed
            assert_eq!(kinds, ["webTaskDelay", "toggle", "toggle", "event", "event", "event", "event", "event", "settle", "call", "toggle", "toggle", "toggle", "event", "selectionchange",
                "storage", "storage", "navigate", "navigate", "insertedModule", "frameLoad", "event", "sourceBufferAppend", "readerStep", "readerStep", "blobRead", "settle",
                "writtenLoad", "permission", "permission", "permission", "permission", "permission", "permission", "permission", "image", "settle"], "{}", image["graph"]["timers"]);
            // (task 9f3f1) the focused element, a node record, and the image cache's entry
            assert!(image["graph"]["focus"][0][0] == "r" && image["graph"]["focus"][1].as_u64() > Some(0), "{}", image["graph"]["focus"]);
            // The tables of the interfaces' objects ("objects" rules): the points' and the reader's.
            let tables = image["graph"]["tables"].as_array().unwrap();
            let at = |name: &str| tables.iter().position(|t| t[0] == name).unwrap_or_else(|| panic!("no table {name}: {tables:?}"));
            let (points, readers) = (at("bridge.js shared.domPoints"), at("bridge.js fileReaderStates"));
            assert_eq!(tables[points][2].as_array().unwrap().len(), 5, "the point and the quad's four (copies): {}", tables[points]);
            // (and task 3c5e4's reading one and aborted one)
            assert_eq!(tables[readers][2].as_array().unwrap().len(), 4, "four readers: {}", tables[readers]);
            // (task 3c5e4) the image elements' states, one per <img> that set a src
            let images = at("bridge.js imageStates");
            assert!(!tables[images][2].as_array().unwrap().is_empty(), "{}", tables[images]);
            let cache = at("bridge.js imageCache");
            assert_eq!(tables[cache][2], json!([["http://localhost:8000/pixel.png", "d", [["width", ["n", 3]], ["height", ["n", 2]]]]]));
            // (task cdad1) the objects the window made once since its baseline, listed for the loader
            // to make; the performance entries as a "list", in the order they were made
            for name in ["%made.crypto.subtle%", "%made.scheduler%", "%made.navigator.locks%", "%made.trustedTypes%"] {
                assert!(lazy.contains(&json!(name)), "{name} not in the image's lazy names: {lazy:?}");
            }
            // a postTask task following its TaskSignal: the signal's record as its priority
            let web = image["graph"]["webTasks"]["list"].as_array().unwrap();
            assert!(web.len() == 1 && web[0][2].is_array() && web[0][2] == web[0][5], "{web:?}");
            for name in ["bridge.js shared.taskSignalData", "bridge.js shared.taskControllers"] {
                at(name);
            }
            // a MediaSource's blob: URL, a "named" table
            let urls = at("bridge.js objectURLs");
            assert_eq!(tables[urls][2].as_array().unwrap().len(), 1, "{}", tables[urls]);
            let entries = at("bridge.js userEntries");
            assert_eq!(tables[entries][2].as_array().unwrap().len(), 3, "two marks and a measure: {}", tables[entries]);
            // Changed tables are refused before the page is made: a name no rule has, a strong table, a
            // "nodes" table's name (its keys must be nodes), a value's property given a path.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let path = dir.0.join("interfaces-changed.json");
                write_image(&path, &image);
                run("restore", &path, None).trim().to_string()
            };
            assert_eq!(changed(&format!("/graph/tables/{points}/0"), json!("bridge.js shared.domPointz")), "invalid graph");
            assert_eq!(changed(&format!("/graph/tables/{points}/1"), json!("Map")), "invalid graph");
            assert_eq!(changed(&format!("/graph/tables/{points}/0"), json!("bridge.js inputValues")), "invalid graph");
            assert_eq!(changed(&format!("/graph/tables/{points}/2/0/2/0/1"), json!(["i", ["Object"]])), "invalid graph");
            // (task cdad1) a "list" that is not a Set, or whose entry is not a record
            assert_eq!(changed(&format!("/graph/tables/{entries}/1"), json!("WeakSet")), "invalid graph");
            // a "named" table's key that is not a string, or a value that is not a record
            assert_eq!(changed(&format!("/graph/tables/{urls}/2/0/0"), json!(1)), "invalid graph");
            assert_eq!(changed(&format!("/graph/tables/{urls}/2/0/2"), json!("x")), "invalid graph");
            assert_eq!(changed(&format!("/graph/tables/{entries}/2/0/0"), json!("x")), "invalid graph");
            // (task 750b8) a runtime task changed: an event of another interface, an init key given
            // twice, a settle task's function that is no resolving function, a call task's callback
            // that is no object
            let timer = |kind: &str| image["graph"]["timers"]["list"].as_array().unwrap().iter().position(|t| t[1]["kind"] == kind).unwrap();
            let (event, settle, call) = (timer("event") + 1, timer("settle"), timer("call"));
            assert_eq!(changed(&format!("/graph/timers/list/{event}/1/event/3"), json!("CustomEvent")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{event}/1/event/2"), json!([["bubbles", ["b", true]], ["bubbles", ["b", false]]])), "invalid graph");
            let call_callback = image["graph"]["timers"]["list"][call][1]["call"][0].clone();
            assert_eq!(changed(&format!("/graph/timers/list/{settle}/1/settle/0"), call_callback.clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{call}/1/call/0"), json!(["n", 1])), "invalid graph");
            // (task 3c5e4) an image task of another event or of no element, a toggle to another state, a
            // selectionchange of no element
            let (img, toggle, selection) = (timer("image"), timer("toggle"), timer("selectionchange"));
            assert_eq!(changed(&format!("/graph/timers/list/{img}/1/image/2"), json!("abort")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{img}/1/image/0"), call_callback.clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{toggle}/1/toggle/2"), json!("half")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{selection}/1/selectionchange/0"), call_callback.clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{toggle}/1/toggle/3"), json!(0)), "invalid graph");
            // (task 56a13) of another kind of element, or opened by what is no node
            assert_eq!(changed(&format!("/graph/timers/list/{toggle}/1/toggle/4"), json!("summary")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{toggle}/1/toggle/5"), call_callback.clone()), "invalid graph");
            // a FileReader step of no read or of another name, a Blob read of another member, of a hop past
            // the second, or settling with a function that is no resolving function
            let (step, read) = (timer("readerStep"), timer("blobRead"));
            assert_eq!(changed(&format!("/graph/timers/list/{step}/1/readerStep/1"), json!(-1)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{step}/1/readerStep/2"), json!("middle")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{read}/1/blobRead/1"), json!("json")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{read}/1/blobRead/3"), json!(2)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{read}/1/blobRead/2"), call_callback.clone()), "invalid graph");
            // (task 9f3f1) a storage event with no url or a number for a value, a navigation holding a
            // record, a focus on a record that is no node, an image cache entry holding a record
            let (storage, navigate) = (timer("storage"), timer("navigate"));
            assert_eq!(changed(&format!("/graph/timers/list/{storage}/1/storage/3"), json!(null)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{storage}/1/storage/1"), json!(1)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{navigate}/1/navigate/0/1"), call_callback.clone()), "invalid graph");
            // a module script's run of no node, a frame's load with a number for its HTML or no url
            let (module, frame) = (timer("insertedModule"), timer("frameLoad"));
            assert_eq!(changed(&format!("/graph/timers/list/{module}/1/insertedModule/0"), call_callback.clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{frame}/1/frameLoad/1"), json!(1)), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{frame}/1/frameLoad/2"), json!(null)), "invalid graph");
            // a SourceBuffer append's end whose token is no record, or of a node
            let append = timer("sourceBufferAppend");
            assert_eq!(changed(&format!("/graph/timers/list/{append}/1/sourceBufferAppend/1"), json!(["n", 1])), "invalid graph");
            let node = image["graph"]["timers"]["list"][module][1]["insertedModule"][0].clone();
            assert_eq!(changed(&format!("/graph/timers/list/{append}/1/sourceBufferAppend/0"), node), "invalid graph");
            // (task 30f05) a permission answer of no known call site, one whose answer is no object or
            // is nested five levels deep, or with four values of the page's side
            let permission = timer("permission");
            assert_eq!(changed(&format!("/graph/timers/list/{permission}/1/permission/0"), json!("camera")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{permission}/1/permission/1"), json!("granted")), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{permission}/1/permission/1"), json!({ "a": { "b": { "c": { "d": { "e": 1 } } } } })), "invalid graph");
            assert_eq!(changed(&format!("/graph/timers/list/{permission}/1/permission/2"), json!([["u"], ["u"], ["u"], ["u"]])), "invalid graph");
            assert_eq!(changed("/graph/focus/0", call_callback.clone()), "invalid graph");
            assert_eq!(changed("/graph/focus", json!([["z"], -1])), "invalid graph");
            assert_eq!(changed(&format!("/graph/tables/{cache}/2/0/2/0/1"), call_callback), "invalid graph");
        }
        // (task d7ad9) A location and a history traversal of the page's window that wait for their tasks: the
        // restored page makes the traversal alone, as the page itself would have.
        {
            let path = dir.0.join("history-waits.json");
            run_logged("capture-bridge-history-waits", &path, None, None);
            let image: Value = read_image(&path);
            let waiting = image["graph"]["timers"]["list"].as_array().unwrap().iter().filter(|t| t[1]["kind"] == "navigate").count();
            assert_eq!(waiting, 2, "{}", image["graph"]["timers"]);
            let (_, logged) = run_logged("restore", &path, None, None);
            let asked: Vec<_> = logged.iter().filter(|r| r["op"] == "navigate").map(|r| (&r["url"], &r["traverse"])).collect();
            assert_eq!(asked, [(&json!(HISTORY_EARLIER), &json!(0))], "{logged:?}");
        }
        if interfaces_only {
            return;
        }
        // Module scripts (task 1db3e) across two fresh-process restores, on a bridge page.
        {
            let first = dir.0.join("modules.json");
            let next = dir.0.join("modules-next.json");
            let line = run_driven("capture-bridge-modules", &first, None);
            let [saved, bytes, ..]: [usize; 4] =
                serde_json::from_str(line.trim()).unwrap_or_else(|_| panic!("modules capture: {line}"));
            let restored = run_driven("restore", &first, Some(&next));
            assert!(restored.trim().starts_with('['), "{restored}");
            let restored = run_driven("restore", &next, None);
            assert!(restored.trim().starts_with('['), "{restored}");
            let image: Value = read_image(&first);
            let modules = image["graph"]["modules"].as_array().unwrap();
            let by_url = |name: &str| modules.iter().position(|m| m["url"] == format!("{MODULES_URL}{name}")).unwrap();
            assert_eq!(modules.len(), 6, "modules: {modules:?}");
            assert_eq!(modules.iter().filter(|m| m["inline"] == true).count(), 1, "the inline module");
            for name in ["a.js", "b.js", "c.js"] {
                assert!(modules[by_url(name)]["scope"].is_u64(), "{name}'s scope");
            }
            assert!(modules[by_url("d.js")]["scope"].is_null() && modules[by_url("d.js")]["values"].as_array().unwrap().len() == 2);
            assert_eq!(modules[by_url("data.json")]["type"], "json");
            // (task 913bb8e1) the credentials mode of a.js's script, which d.js's import() took over, saved again
            // after a restore; the inline script has none
            for image in [&image, &read_image(&next)] {
                for module in image["graph"]["modules"].as_array().unwrap() {
                    let url = module["url"].as_str().unwrap();
                    if module["inline"] == true || url.ends_with("/a.js") || url.ends_with("/d.js") {
                        assert_eq!(module["withCredentials"], module["inline"] == false, "{url}");
                    }
                }
            }
            // (task 5d91cf8c) what the import() calls of the classic scripts' functions use, saved again after a restore
            for image in [&image, &read_image(&next)] {
                let count = |base: &str, with_credentials: bool| {
                    let fetch = json!([base, with_credentials]);
                    image["graph"]["records"].as_array().unwrap().iter().filter(|r| r["fetch"] == fetch).count()
                };
                assert_eq!(count(&format!("{MODULES_URL}classic.js"), true), 6, "the external script's functions");
                assert_eq!(count(BRIDGE_URL, false), 1, "the inline script's function");
            }
            println!("fresh-process modules checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
            // Changed modules are refused before the page is made.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                // (a field the entry may not have: set on its holder)
                let (holder, key) = pointer.rsplit_once('/').unwrap();
                match image.pointer_mut(holder).unwrap() {
                    Value::Object(map) => {
                        map.insert(key.to_string(), value);
                    }
                    other => other[key.parse::<usize>().unwrap()] = value,
                }
                let path = dir.0.join("modules-changed.json");
                write_image(&path, &image);
                run("restore", &path, None).trim().to_string()
            };
            let a = by_url("a.js");
            let scope = modules[a]["scope"].as_u64().unwrap();
            // a namespace of no module, a scope given to another module, an import local that is a
            // binding of the scope, a loader name as an import, an exported local the scope lacks, a
            // second module with the same URL, values beside a scope, a failed inline module
            assert_eq!(changed("/graph/globals", json!([["x", "d", ["m", 99], 7]])), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{}/scope", by_url("b.js")), json!(scope)), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{a}/imports/0/0"), json!("hits")), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{a}/imports/0/0"), json!("$mrtCheckpointX")), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{a}/exports/0/1"), json!("absent")), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{}/url", by_url("b.js")), modules[a]["url"].clone()), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{a}/values"), json!([])), "invalid graph");
            assert_eq!(changed(&format!("/graph/modules/{}/state", by_url("d.js")), json!("parse")), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{scope}/module"), json!(by_url("d.js"))), "invalid graph");
        }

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
        let image: Value = read_image(&checkpoint);
        let rejects = |image: &Value, expected: &str| {
            write_image(&invalid, image);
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
        rejects(&changed("/partition", json!("http://localhost^http://example.com")), "other partition");
        let records = image["graph"]["records"].as_array().unwrap();
        let typed = |kind: u16| records.iter().position(|record| record["type"] == kind).unwrap();
        let object = typed(checkpoint::types::OBJECT);
        // (task 55c8e) a plain object's values are its shape's "data"
        let values = if records[object].get("shape").is_some() { "data/0" } else { "props/0/2" };
        rejects(&changed(&format!("/graph/records/{object}/{values}"), json!(["r", 99999])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{object}/{values}"), json!(["q", 1])), "invalid graph");
        // (task 55c8e) A shaped object: a value per name of its shape, a shape that exists, no
        // properties of its own beside them, names unique, and only on a plain object.
        let shaped = records.iter().position(|record| record.get("shape").is_some()).expect("a shaped object");
        let shape = records[shaped]["shape"].as_u64().unwrap() as usize;
        let shapes = image["graph"]["shapes"].as_array().unwrap();
        let data = records[shaped]["data"].as_array().unwrap();
        assert!(!data.is_empty());
        rejects(&changed(&format!("/graph/records/{shaped}/data"), json!(data[1..])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{shaped}/data"), json!([data.clone(), vec![json!(["u"])]].concat())), "invalid graph");
        rejects(&changed(&format!("/graph/records/{shaped}/shape"), json!(shapes.len())), "invalid graph");
        // (task 0dc13: the loader reads a list's values compactly, and anything else as it is)
        rejects(&changed(&format!("/graph/records/{shaped}/data"), json!({ "0": ["u"] })), "invalid graph");
        rejects(&changed(&format!("/graph/records/{shaped}/data/0"), json!(["n", 1, 2])), "invalid graph");
        let mut own = image.clone();
        own["graph"]["records"][shaped]["props"] = json!([]);
        rejects(&own, "invalid graph");
        let names = shapes[shape][2].as_array().unwrap();
        rejects(&changed(&format!("/graph/shapes/{shape}/2"), json!([names.clone(), vec![names[0].clone()]].concat())), "invalid graph");
        rejects(&changed(&format!("/graph/shapes/{shape}/0"), json!(["d"])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{shaped}/type"), json!(checkpoint::types::ARRAY)), "invalid graph");
        let mut shapeless = image.clone();
        shapeless["graph"].as_object_mut().unwrap().remove("shapes");
        rejects(&shapeless, "invalid graph");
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
        // (the bare type: full records past the bound would pass the image's own limit first)
        let many = vec![json!({"type": 1}); checkpoint::MAX_RECORDS + 1];
        rejects(&changed("/graph/records", json!(many)), "invalid graph");
        let buffer = typed(checkpoint::types::ARRAY_BUFFER);
        let big = vec![0; checkpoint::MAX_BUFFER_BYTES + 1];
        rejects(&changed(&format!("/graph/records/{buffer}/bytes"), json!(big)), "invalid graph");
        rejects(&changed("/arena", json!(vec![0; 64])), "invalid DOM arena");
        // (task 55c8e) base64 text: not a multiple of four, padding inside, non-zero padded bits
        rejects(&changed("/arena", json!("AAAAA")), "invalid DOM arena");
        rejects(&changed("/arena", json!("AA==AAAA")), "invalid DOM arena");
        rejects(&changed("/arena", json!("AB==")), "invalid DOM arena");
        std::fs::write(&invalid, checkpoint::seal(b"{")).unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "invalid image");
        // (task 05aad) the digest line: a changed byte of the body or of the digest, a body without
        // its line, an empty or truncated image are refused before the body is parsed
        // (task ef234: on the JSON image of the same content; the binary image's digest is
        // binary_cycles')
        let sealed = std::fs::read(&checkpoint).unwrap();
        let sealed = match checkpoint::binary::json_body(&sealed) {
            Some(body) => checkpoint::seal(&body).into_iter().chain(body).collect(),
            None => sealed,
        };
        let corrupt = |bytes: &[u8]| {
            std::fs::write(&invalid, bytes).unwrap();
            assert_eq!(run("restore", &invalid, None).trim(), "corrupt image");
        };
        let body = &sealed[checkpoint::SEAL_BYTES..];
        let mut flipped = sealed.clone();
        // a bit of a character inside the body: still well-formed JSON, of another page
        let at = checkpoint::SEAL_BYTES + body.iter().position(|&b| b == b'"').unwrap() + 1;
        flipped[at] ^= 1;
        corrupt(&flipped);
        let mut flipped = sealed.clone();
        flipped[checkpoint::SEAL_PREFIX.len()] ^= 1;
        corrupt(&flipped);
        corrupt(body);
        corrupt(b"");
        corrupt(&sealed[..checkpoint::SEAL_BYTES]);
        corrupt(&sealed[..sealed.len() - 1]);
        std::fs::write(&invalid, b"{").unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "corrupt image");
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

        let image: Value = read_image(&checkpoint);
        let changed = |pointer: &str, value: Value| {
            let mut image = image.clone();
            *image.pointer_mut(pointer).unwrap() = value;
            image
        };
        // The listener list record: typed target and callback, flags, rising IDs within nextId.
        let records = image["graph"]["records"].as_array().unwrap();
        let typed = |kind: u16| records.iter().position(|record| record["type"] == kind).unwrap();
        let list = typed(checkpoint::types::LISTENER);
        let object = typed(checkpoint::types::OBJECT);
        let at = |field: &str| format!("/graph/records/{list}/{field}");
        rejects(&changed(&at("target"), json!(["r", object])), "invalid graph");
        rejects(&changed(&at("entries/0/1"), json!(["s", "not a callback"])), "invalid graph");
        rejects(&changed(&at("entries/0/2"), json!(4)), "invalid graph");
        rejects(&changed(&at("entries/0/3"), json!(records[list]["nextId"].as_u64().unwrap() + 1)), "invalid graph");
        rejects(&changed(&at("entries"), json!([])), "invalid graph");
        // A node record: a node ID outside the arena, or the other kind of reflector.
        let node = typed(checkpoint::types::NODE);
        rejects(&changed(&format!("/graph/records/{node}/node"), json!(99999)), "invalid graph");
        rejects(&changed(&format!("/graph/records/{node}/legacy"), json!(true)), "invalid graph");
        rejects(&changed(&format!("/graph/records/{node}/proto"), json!(["q"])), "invalid graph");
        // ["d"] (a native maker's prototype) is no prototype of a JS object.
        // (task 55c8e: a shaped object's is its shape's)
        let proto = match records[object]["shape"].as_u64() {
            Some(shape) => format!("/graph/shapes/{shape}/0"),
            None => format!("/graph/records/{object}/proto"),
        };
        rejects(&changed(&proto, json!(["d"])), "invalid graph");
        rejects(&changed("/arena", json!(null)), "invalid DOM arena");
        // (a header that is no arena's: its first four characters, three bytes, zero)
        let mut arena = image.clone();
        arena["arena"] = json!(format!("AAAA{}", &image["arena"].as_str().unwrap()[4..]));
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
        restored(run("restore", &checkpoint, Some(&next)));
        println!("an interrupted save left the published checkpoint restorable");

        // Unsupported native and JS state is refused before anything is written.
        print!("{}", run("refuse", &checkpoint, None));
        assert_eq!(std::fs::read(&checkpoint).unwrap(), published);
        println!("unsupported state was refused and left the published checkpoint");

        // Failed saves leave the source usable; its next save publishes the state it reached.
        run("capture-dom-retry", &checkpoint, None);
        assert_ne!(std::fs::read(&checkpoint).unwrap(), published);
        assert!(!checkpoint::temporary(&checkpoint).exists());
        restored(run("restore", &checkpoint, None));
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
        let image: Value = read_image(&script);
        let lazy = image["bootstrap"]["lazy"].as_array().unwrap();
        assert!(lazy.iter().any(|name| name == "HTMLButtonElement") && lazy.iter().any(|name| name == "Intl"), "{lazy:?}");
        // (task b9d00) the interface was recorded as made: its hash then is what the loader checks
        let made = image["bootstrap"]["made"].as_object().unwrap();
        assert!(made.contains_key("HTMLButtonElement"), "{made:?}");
        let mut changed = image.clone();
        changed["bootstrap"]["made"]["HTMLButtonElement"] = json!("0000000000000000");
        rejects(&changed, "incompatible bootstrap");
        // and a name made without such a record is checked by its hash
        if let Some(name) = lazy.iter().filter_map(Value::as_str).find(|name| !made.contains_key(*name)) {
            let mut changed = image.clone();
            changed["bootstrap"]["hashes"][name] = json!("0000000000000000");
            rejects(&changed, "incompatible bootstrap");
        }
        let records = image["graph"]["records"].as_array().unwrap();
        let changed = |pointer: &str, value: Value| {
            let mut changed = image.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            changed
        };
        // (task 55c8e) A dense array's elements ([1, 2] here; the list with holes keeps its
        // properties): its length is their count, more or fewer is
        // refused, and no other property may be an index.
        let dense = records.iter().position(|record| record.get("elements").is_some()).expect("a dense array");
        let elements = records[dense]["elements"].as_array().unwrap();
        let length = records[dense]["props"].as_array().unwrap().iter().position(|p| p[0] == "length").unwrap();
        rejects(&changed(&format!("/graph/records/{dense}/props/{length}/2"), json!(["n", elements.len() + 1])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{dense}/props/{length}/2"), json!(["n", elements.len() - 1])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{dense}/elements"), json!(elements[1..])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{dense}/elements"), json!("12")), "invalid graph");
        rejects(&changed(&format!("/graph/records/{dense}/elements/0"), json!(["s", 7])), "invalid graph");
        let mut index = image.clone();
        index["graph"]["records"][dense]["props"].as_array_mut().unwrap().push(json!([elements.len().to_string(), "d", ["u"], 7]));
        rejects(&index, "invalid graph");
        rejects(&changed(&format!("/graph/records/{dense}/type"), json!(checkpoint::types::OBJECT)), "invalid graph");
        println!(
            "fresh-process script checkpoint passed two restore cycles ({} records, {} bytes)",
            image["graph"]["records"].as_array().unwrap().len(),
            std::fs::metadata(&script).unwrap().len()
        );

        // JS built-ins and function forms (task a6bb2) across two fresh-process restores, the second
        // from the restored page's own save.
        let builtins = dir.0.join("builtins.json");
        let builtins_next = dir.0.join("builtins-next.json");
        let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(&run("capture-builtins", &builtins, None)).unwrap();
        restored(run("restore", &builtins, Some(&builtins_next)));
        restored(run("restore", &builtins_next, None));
        println!("fresh-process built-ins checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
        plain_cycles(&dir.0, &run, &restored);
        binary_cycles(&dir.0, &restored);
        engine_made_class(&builtins);
        dead_zone_cycles(&dir.0, &builtins, &run, &restored);
        // (task a6bb2) a class text or a method key whose evaluation would run code, a member index
        // past its class's members, a const binding without a value: refused before anything runs
        let image: Value = read_image(&builtins);
        let records = image["graph"]["records"].as_array().unwrap();
        let class = records
            .iter()
            .position(|r| r["type"] == checkpoint::types::CLASS && r["source"].as_str().is_some_and(|t| t.starts_with("class Derived extends null")))
            .unwrap();
        let tampered = |field: &str, value: Value| {
            let mut image = image.clone();
            image["graph"]["records"][class][field] = value;
            image
        };
        let source = records[class]["source"].as_str().unwrap();
        rejects(&tampered("source", json!(source.replacen("extends null", "extends (globalThis.ran = 1, Object)", 1))), "invalid function source");
        rejects(&tampered("source", json!(source.replacen("static count;", "static count = (globalThis.ran = 1);", 1))), "invalid function source");
        rejects(&tampered("source", json!(source.replacen("static {}", "static { globalThis.ran = 1; }", 1))), "invalid function source");
        let mut members = records[class]["members"].clone();
        members[0][2] = json!("renamed");
        rejects(&tampered("members", members), "invalid function source");
        let method = records.iter().position(|r| r["method"][1].as_str().is_some_and(|k| k.starts_with("$mrtCheckpointKey"))).unwrap();
        let mut forged = image.clone();
        let text = records[method]["source"].as_str().unwrap();
        let key = records[method]["method"][1].as_str().unwrap();
        forged["graph"]["records"][method]["source"] = json!(text.replacen(&format!("[\"{key}\"]"), &format!("[(globalThis.ran = \"{key}\")]"), 1));
        rejects(&forged, "invalid function source");
        let member = records.iter().position(|r| r["type"] == checkpoint::types::MEMBER).unwrap();
        let mut past = image.clone();
        past["graph"]["records"][member]["index"] = json!(1000);
        rejects(&past, "invalid graph");
        // (task ad7a0) a class the loader constructs must keep its stamping guards, and only a class
        // with private elements may be saved as one
        let account = records
            .iter()
            .position(|r| r["type"] == checkpoint::types::CLASS && r["source"].as_str().is_some_and(|t| t.starts_with("class Account")))
            .unwrap();
        let guarded = records[account]["source"].as_str().unwrap();
        for (from, to) in [
            ("if (globalThis.$mrtCheckpointStamping) return;", ""),
            ("globalThis.$mrtCheckpointStamping ? void 0 : (0)", "(globalThis.ran = 1)"),
            (" o.#balance = v[0];", " o.#balance = (globalThis.ran = 1);"),
        ] {
            assert!(guarded.contains(from), "{from}");
            let mut unguarded = image.clone();
            unguarded["graph"]["records"][account]["source"] = json!(guarded.replacen(from, to, 1));
            rejects(&unguarded, "invalid function source");
        }
        let mut constructed = image.clone();
        constructed["graph"]["records"][class]["derived"] = json!(true);
        constructed["graph"]["records"][class]["statics"] = json!([]);
        constructed["graph"]["records"][class]["stampArgs"] = json!([]);
        rejects(&constructed, "invalid function source");
        // (task 602f2) a class's stamping arguments are those its constructor's parameters take; an
        // Intl kind or option, a Temporal text, a lone-surrogate string and a dropped `then` are checked
        let options = records
            .iter()
            .position(|r| r["type"] == checkpoint::types::CLASS && r["source"].as_str().is_some_and(|t| t.starts_with("class Options")))
            .unwrap();
        assert_eq!(records[options]["stampArgs"], json!([{ "size": 0, "tags": [0], "quoted key": 0 }, 0, 0]));
        let mut stamping = image.clone();
        stamping["graph"]["records"][options]["stampArgs"] = json!([{ "size": 0 }, 0, 0]);
        rejects(&stamping, "invalid function source");
        stamping["graph"]["records"][options]["stampArgs"] = json!([1, 0, 0]);
        rejects(&stamping, "invalid graph");
        let intl = records.iter().position(|r| r["type"] == checkpoint::types::INTL && r["kind"] == "NumberFormat").unwrap();
        rejects(&tampered_at(&image, intl, "kind", json!("Function")), "invalid graph");
        rejects(&tampered_at(&image, intl, "options", json!({ "style": { "x": 1 } })), "invalid graph");
        rejects(&tampered_at(&image, intl, "locale", json!("de\"); globalThis.ran = 1; (\"")), "invalid graph");
        if let Some(temporal) = records.iter().position(|r| r["type"] == checkpoint::types::TEMPORAL) {
            rejects(&tampered_at(&image, temporal, "text", json!("2026-01-01\"); globalThis.ran = (1")), "invalid graph");
        }
        let image = unshaped(&image);
        let records = image["graph"]["records"].as_array().unwrap();
        let lone = records
            .iter()
            .position(|r| r["props"].as_array().is_some_and(|p| p.iter().any(|p| p[0] == "lone" && p[2][0] == "S")))
            .unwrap();
        let at = records[lone]["props"].as_array().unwrap().iter().position(|p| p[0] == "lone").unwrap();
        let mut surrogate = image.clone();
        surrogate["graph"]["records"][lone]["props"][at][2] = json!(["S", "d83"]);
        rejects(&surrogate, "invalid graph");
        println!("tampered class and method texts were rejected");

        // Native reflectors, Attrs, factories, events, exceptions and listener lists across two
        // fresh-process restores, the second from the restored page's own save.
        let natives = dir.0.join("natives.json");
        let natives_next = dir.0.join("natives-next.json");
        let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(&run("capture-natives", &natives, None)).unwrap();
        restored(run("restore", &natives, Some(&natives_next)));
        restored(run("restore", &natives_next, None));
        let image: Value = read_image(&natives);
        let records_of = |kind: u16| {
            image["graph"]["records"].as_array().unwrap().iter().filter(|record| record["type"] == kind).count()
        };
        for (kind, count) in [
            (checkpoint::types::ATTR, 4),
            (checkpoint::types::DOM_IMPLEMENTATION, 1),
            (checkpoint::types::DOM_PARSER, 1),
            (checkpoint::types::XML_SERIALIZER, 1),
            (checkpoint::types::VALIDITY_STATE, 1),
            (checkpoint::types::EVENT_TARGET, 1),
            (checkpoint::types::EVENT, 3),
            (checkpoint::types::DEVICE_PART, 3),
            (checkpoint::types::DOM_EXCEPTION, 3),
            (checkpoint::types::LISTENER, 4),
        ] {
            assert_eq!(records_of(kind), count, "records of type {kind}");
        }
        let lazy = image["bootstrap"]["lazy"].as_array().unwrap();
        assert!(lazy.iter().any(|name| name == "XMLSerializer") && lazy.iter().any(|name| name == "DeviceMotionEvent"), "{lazy:?}");
        let changed = |pointer: &str, value: Value| {
            let mut image = image.clone();
            *image.pointer_mut(pointer).unwrap() = value;
            image
        };
        let records = image["graph"]["records"].as_array().unwrap();
        let first = |kind: u16| records.iter().position(|record| record["type"] == kind).unwrap();
        let object = first(checkpoint::types::OBJECT);
        let attr = first(checkpoint::types::ATTR);
        let element = records.iter().position(|r| r["type"] == checkpoint::types::ATTR && !r["element"].is_null()).unwrap();
        let event = first(checkpoint::types::EVENT);
        let exception = records
            .iter()
            .position(|r| r["type"] == checkpoint::types::DOM_EXCEPTION && r.get("quota").is_none())
            .unwrap();
        let field = |record: usize, name: &str| format!("/graph/records/{record}/{name}");
        // An Attr is attached or detached, never both; only an attached one is preserved.
        let mut both = changed(&field(element, "document"), records[element]["element"].clone());
        both["graph"]["records"][element]["preserved"] = json!(false);
        rejects(&both, "invalid graph");
        rejects(&changed(&field(attr, "element"), json!(object)), "invalid graph");
        rejects(&changed(&field(attr, "local"), json!(7)), "invalid graph");
        // An attached Attr whose attribute the arena does not have.
        rejects(&changed(&field(element, "local"), json!("absent")), "invalid graph");
        // An event's state is its own object record.
        rejects(&changed(&field(event, "record"), json!(attr)), "invalid graph");
        rejects(&changed(&field(event, "iface"), json!(0)), "invalid graph");
        // A quota without its requested size.
        let mut quota = image.clone();
        quota["graph"]["records"][exception]["quota"] = json!(1);
        rejects(&quota, "invalid graph");
        rejects(&changed(&field(first(checkpoint::types::DEVICE_PART), "values"), json!([1, 2])), "invalid graph");
        rejects(&changed(&field(first(checkpoint::types::VALIDITY_STATE), "element"), json!(object)), "invalid graph");
        println!("fresh-process natives checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");

        // Lists, element maps and declarations across two fresh-process restores, on a page without
        // the bridge and on one with it (task 0f662).
        let collections = dir.0.join("collections.json");
        let collections_next = dir.0.join("collections-next.json");
        let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(&run("capture-collections", &collections, None)).unwrap();
        restored(run("restore", &collections, Some(&collections_next)));
        restored(run("restore", &collections_next, None));
        println!("fresh-process collections checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
        // Changed list records, runtime tables, sessionStorage and Host state are refused.
        let image: Value = read_image(&collections);
        let records = image["graph"]["records"].as_array().unwrap();
        let find = |make: &str| records.iter().position(|r| r["make"] == make).unwrap();
        let (keyed, query_like, static_list, computed) = (find("keyed"), find("arena"), find("static"), find("computed"));
        let node = records.iter().position(|r| r["type"] == checkpoint::types::NODE).unwrap();
        let object = records.iter().position(|r| r["type"] == checkpoint::types::OBJECT).unwrap();
        let changed = |pointer: &str, value: Value| {
            let mut image = image.clone();
            *image.pointer_mut(pointer).unwrap() = value;
            image
        };
        let at = |id: usize, field: &str| format!("/graph/records/{id}/{field}");
        rejects(&changed(&at(keyed, "make"), json!("eval")), "invalid graph");
        rejects(&changed(&at(keyed, "node"), json!(object)), "invalid graph");
        rejects(&changed(&at(keyed, "key"), json!(null)), "invalid graph");
        rejects(&changed(&at(query_like, "list"), json!([99, 0, "", true, null])), "invalid graph");
        rejects(&changed(&at(static_list, "items"), json!([["r", 99999]])), "invalid graph");
        rejects(&changed(&at(static_list, "preserved"), json!(true)), "invalid graph");
        rejects(&changed(&at(computed, "pseudo"), json!(7)), "invalid graph");
        // a keyed list whose key the runtime would make as another class
        rejects(&changed(&at(keyed, "key"), json!("attributes")), "invalid graph");
        // a query list whose key names no getter
        let mut query = image.clone();
        query["graph"]["records"][keyed]["make"] = json!("query");
        query["graph"]["records"][keyed]["list"] = json!(null);
        query["graph"]["records"][keyed]["key"] = json!("noSuchGetter");
        rejects(&query, "invalid graph");
        let table = |name: &str, entry: Value| changed("/graph/tables", json!([[name, "WeakMap", [entry]]]));
        rejects(&table("bridge.js pageURL", json!([node, "v", ["s", "x"]])), "invalid graph");
        rejects(&table("bridge.js inputValues", json!([object, "v", ["s", "x"]])), "invalid graph");
        rejects(&table("bridge.js inputValues", json!([node, "o", [["x", ["r", object]]]])), "invalid graph");
        // (a page without the bridge has no such table)
        rejects(&table("bridge.js inputValues", json!([node, "v", ["s", "x"]])), "incompatible runtime state");
        rejects(&changed("/graph/session", json!([["http://a", [["k", 1]]]])), "invalid graph");
        rejects(&changed("/graph/session", json!([["http://a", []], ["http://a", []]])), "invalid graph");
        rejects(&changed("/host/elementScroll", json!([[999999, 0, 0]])), "invalid host state");
        rejects(&changed("/host/rootScroll", json!([0])), "invalid host state");
        rejects(&changed("/host/linkSheets", json!([[node, 5]])), "invalid host state");
        let collections = dir.0.join("bridge-collections.json");
        let collections_next = dir.0.join("bridge-collections-next.json");
        let [saved, bytes, ..]: [usize; 4] =
            serde_json::from_str(run_driven("capture-bridge-collections", &collections, None).trim()).unwrap();
        assert!(run_driven("restore", &collections, Some(&collections_next)).trim().starts_with('['));
        assert!(run_driven("restore", &collections_next, None).trim().starts_with('['));
        println!("fresh-process bridge collections checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");

        // The natives fixture on a page with the bridge, without test aids, across two fresh-process
        // restores that load the bridge again; this process is the bridge's driver (task c280b).
        let bridge = dir.0.join("bridge.json");
        let bridge_next = dir.0.join("bridge-next.json");
        let [saved, bytes, ..]: [usize; 4] =
            serde_json::from_str(run_driven("capture-bridge-natives", &bridge, None).trim()).unwrap();
        assert!(run_driven("restore", &bridge, Some(&bridge_next)).trim().starts_with('['));
        assert!(run_driven("restore", &bridge_next, None).trim().starts_with('['));
        // Task 7cf87: the same page with its profile calls answered by an API service on a profile
        // store, restored by a fresh runtime while that service runs, and by another after the
        // service was restarted on the same store. A restore sends the service nothing that changes
        // the profile.
        let store = dir.0.join("api-store");
        let served = dir.0.join("served.json");
        let mut api = Api::start(&store, SITE, SITE);
        run_served("capture-bridge-natives", &served, None, Some(&mut api));
        let saved_calls = api.log.len();
        assert!(run_served("restore", &served, None, Some(&mut api)).trim().starts_with('['));
        api.stop();
        let mut api = Api::start(&store, SITE, SITE);
        assert!(run_served("restore", &served, None, Some(&mut api)).trim().starts_with('['));
        assert!(api.log.iter().all(|call| !call.ends_with(" setItem") && !call.starts_with("idb ")), "{:?}", api.log);
        api.stop();
        println!("bridge page restored by fresh runtimes and a restarted API service ({saved_calls} calls at the save)");
        services_roundtrip(&dir.0);
        let image: Value = read_image(&bridge);
        assert_eq!(image["bridge"], BRIDGE_URL);
        assert_eq!(image["partition"], PARTITION);
        let runtime = image["graph"]["runtime"].as_array().unwrap();
        assert!(runtime.iter().any(|pair| pair[0].as_str().unwrap().ends_with(" readyState") && pair[1] == "complete"), "{runtime:?}");
        assert!(image["graph"]["clock"].as_f64().is_some());
        let records = image["graph"]["records"].as_array().unwrap();
        let branded = records.iter().position(|record| record.get("brand").is_some()).expect("a branded EventTarget");
        assert!(records.iter().any(|record| record["type"] == checkpoint::types::LISTENER && record["target"] == json!(["r", branded])));
        let changed = |pointer: &str, value: Value| {
            let mut image = image.clone();
            *image.pointer_mut(pointer).unwrap() = value;
            image
        };
        // A saved runtime binding must be one a save rule names, and a primitive.
        let key = runtime[0][0].as_str().unwrap();
        rejects(&changed("/graph/runtime/0/0", json!(key.replace(" readyState", " pageURL").replace(" loadArmed", " pageURL").replace(" loadFired", " pageURL"))), "invalid graph");
        rejects(&changed("/graph/runtime/0/1", json!({ "x": 1 })), "invalid graph");
        rejects(&changed("/graph/clock", json!(-1)), "invalid graph");
        rejects(&changed("/bridge", json!(7)), "invalid image");
        // A plain object's listener list only on a branded object; a brand is an object.
        let plain = records.iter().position(|record| record["type"] == checkpoint::types::OBJECT && record.get("brand").is_none()).unwrap();
        let list = records.iter().position(|record| record["target"] == json!(["r", branded])).unwrap();
        rejects(&changed(&format!("/graph/records/{list}/target"), json!(["r", plain])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{branded}/brand"), json!(["s", "x"])), "invalid graph");
        println!("fresh-process bridge natives checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");

        // Event handlers (task 994bc) across two fresh-process restores, on a page without the bridge
        // (content attributes only) and on one with it. The first image has handlers not compiled
        // yet; the second, saved after the checks, has them compiled.
        for bridged in [false, true] {
            let first = dir.0.join(format!("handlers-{bridged}.json"));
            let next = dir.0.join(format!("handlers-{bridged}-next.json"));
            let child = |mode: &str, path: &Path, recapture: Option<&Path>| {
                if bridged { run_driven(mode, path, recapture) } else { run(mode, path, recapture) }
            };
            let restore_run = |path: &Path, recapture: Option<&Path>| child("restore", path, recapture);
            let line = child(if bridged { "capture-bridge-handlers" } else { "capture-handlers" }, &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            assert!(restore_run(&first, Some(&next)).trim().starts_with('['));
            assert!(restore_run(&next, None).trim().starts_with('['));
            let image: Value = read_image(&first);
            let records = image["graph"]["records"].as_array().unwrap();
            let handlers = image["graph"]["handlers"].as_array().unwrap();
            let kinds = |kind: &str| handlers.iter().flat_map(|h| h[1].as_array().unwrap()).filter(|e| e[1] == kind).count();
            let compiled = records.iter().filter(|r| r["type"] == checkpoint::types::HANDLER_FUNCTION).count();
            let places = records
                .iter()
                .filter(|r| r["type"] == checkpoint::types::LISTENER)
                .flat_map(|r| r["entries"].as_array().unwrap())
                .filter(|e| e[2].as_u64().unwrap() & 4 != 0)
                .count();
            // raw: raw and late; compiled: compiled (and scoped); places: raw, late and compiled
            // (and idl's three, the window's two, scoped)
            assert_eq!((kinds("raw"), compiled, places), if bridged { (2, 2, 9) } else { (2, 1, 3) }, "{handlers:?}");
            if bridged {
                assert!(handlers.iter().any(|h| h[0] == json!(["i", ["%Window%"]])));
                assert!(handlers.iter().flat_map(|h| h[1].as_array().unwrap()).any(|e| e[0] == "onmouseout" && e[2] == json!(["z"])));
            }
            let next_image: Value = read_image(&next);
            assert_eq!(next_image["graph"]["handlers"].as_array().unwrap().iter().flat_map(|h| h[1].as_array().unwrap()).filter(|e| e[1] == "raw").count(), 0);
            println!("fresh-process handlers checkpoint (bridge: {bridged}) passed two restore cycles ({saved} records, {bytes} bytes)");
            if bridged {
                continue;
            }
            // Changed handler tables, handler records and handler places are refused.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                image
            };
            let plain = records.iter().position(|r| r["type"] == checkpoint::types::OBJECT && r.get("brand").is_none()).unwrap();
            let function = records.iter().position(|r| r["type"] == checkpoint::types::HANDLER_FUNCTION).unwrap();
            let raw = handlers.iter().position(|h| h[1].as_array().unwrap().iter().any(|e| e[1] == "raw")).unwrap();
            let entry = handlers[raw][1].as_array().unwrap().iter().position(|e| e[1] == "raw").unwrap();
            let at = format!("/graph/handlers/{raw}");
            rejects(&changed(&format!("{at}/0"), json!(["r", plain])), "invalid graph");
            rejects(&changed(&format!("{at}/1/{entry}/0"), json!("click")), "invalid graph");
            rejects(&changed(&format!("{at}/1/{entry}/0"), json!("on-click")), "invalid graph");
            rejects(&changed(&format!("{at}/1/{entry}/2/1"), json!(plain)), "invalid graph");
            rejects(&changed(&format!("{at}/1/{entry}/1"), json!("eval")), "invalid graph");
            rejects(&changed(&format!("{at}/1/{entry}"), json!(["onclick", "v", ["s", "code"]])), "invalid graph");
            let mut twice = image.clone();
            let copy = twice["graph"]["handlers"][raw].clone();
            twice["graph"]["handlers"].as_array_mut().unwrap().push(copy);
            rejects(&twice, "invalid graph");
            let field = |name: &str| format!("/graph/records/{function}/{name}");
            rejects(&changed(&field("args"), json!(["a"])), "invalid graph");
            rejects(&changed(&field("element"), json!(plain)), "invalid graph");
            rejects(&changed(&field("scope"), json!([])), "invalid graph");
            rejects(&changed(&field("name"), json!("click")), "invalid graph");
            // a body that does not compile
            rejects(&changed(&field("body"), json!("}")), "invalid graph");
            let list = records
                .iter()
                .position(|r| r["type"] == checkpoint::types::LISTENER && r["entries"].as_array().unwrap().iter().any(|e| e[2] == 4))
                .unwrap();
            let place = records[list]["entries"].as_array().unwrap().iter().position(|e| e[2] == 4).unwrap();
            let entry = format!("/graph/records/{list}/entries/{place}");
            rejects(&changed(&format!("{entry}/1"), json!(["r", function])), "invalid graph");
            rejects(&changed(&format!("{entry}/2"), json!(6)), "invalid graph");
            rejects(&changed(&format!("{entry}/4"), json!(true)), "invalid graph");
            let mut doubled = image.clone();
            let entries = doubled["graph"]["records"][list]["entries"].as_array_mut().unwrap();
            let mut copy = entries[place].clone();
            copy[3] = json!(records[list]["nextId"].as_u64().unwrap());
            if entries.last().unwrap()[3] != copy[3] {
                entries.push(copy);
                rejects(&doubled, "invalid graph");
            }
        }

        // Session history (task 0f663) across two fresh-process restores, on a bridge page in the HTTP
        // viewer's environment. The source's driver gave it an earlier document's entry; the restores'
        // give none, and the page still has it: the image's history wins. After the last restore the
        // viewer's snapshot and the driver's navigate request carry the restored history.
        {
            let first = dir.0.join("history.json");
            let next = dir.0.join("history-next.json");
            let (line, _) = run_logged("capture-bridge-history", &first, None, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            let (restored, logged) = run_logged("restore", &first, Some(&next), None);
            assert!(restored.trim().starts_with('['), "{restored}");
            assert!(logged.is_empty(), "{logged:?}");
            let (restored, logged) = run_logged("restore", &next, None, None);
            assert!(restored.trim().starts_with('['), "{restored}");
            let pushed = "http://localhost:8000/pushed?x=1";
            let entries = json!([HISTORY_EARLIER, BRIDGE_URL, pushed, format!("{pushed}#frag"), format!("{pushed}#fourth")]);
            // the snapshot: the URL, then the history op [index, count, acknowledged viewer task]
            let ops = logged[0]["ops"].as_array().unwrap();
            assert!(ops.contains(&json!(["u", format!("{pushed}#fourth")])), "{ops:?}");
            assert!(ops.contains(&json!(["history", 4, 5, 0])), "{ops:?}");
            let navigate = logged.iter().find(|r| r["op"] == "navigate").expect("navigate request");
            assert_eq!((&navigate["url"], &navigate["traverse"]), (&json!(HISTORY_EARLIER), &json!(0)), "{navigate}");
            let sent = &navigate["history"];
            assert_eq!((&sent["entries"], &sent["index"], &sent["own"]), (&entries, &json!(3), &json!([false, true, true, true, true])), "{navigate}");
            // (the states as pushState and replaceState got them, not as the page changed them)
            let states = &sent["states"];
            assert!(states[0].is_null() && states[1].is_null() && states[3].is_null(), "{navigate}");
            assert_eq!((&states[2][2]["n"], &states[4]), (&json!(1), &json!(["o", 0, { "n": 4 }])), "{navigate}");
            // (the offsets each entry was left at: none for the earlier document's; the second entry's is
            // the image's, as the page was not at that entry after the restore)
            assert_eq!(sent["scrolls"], json!([null, [0, 0], [0, 0], [0, 0], [0, 0]]), "{navigate}");
            let image: Value = read_image(&first);
            let history = &image["graph"]["history"];
            assert_eq!((&history["url"], &history["index"], &history["scrollRestoration"]),
                (&json!(format!("{pushed}#fourth")), &json!(4), &json!("manual")));
            // A changed history is refused: by the image check before the page exists, or (an entry of
            // another origin) by the restored bridge's restoreHistory before any page code runs.
            let rejects = |pointer: &str, value: Value, bridged: bool| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                let invalid = dir.0.join("history-invalid.json");
                write_image(&invalid, &image);
                let line = if bridged { run_driven("restore", &invalid, None) } else { run("restore", &invalid, None) };
                assert_eq!(line.trim(), "invalid graph", "{pointer}");
            };
            rejects("/graph/history/index", json!(5), false);
            rejects("/graph/history/url", json!("http://localhost:8000/elsewhere"), false);
            rejects("/graph/history/scrollRestoration", json!("smooth"), false);
            rejects("/graph/history/entries/4/3", json!(true), false);
            // (task d9459) a mark that is no boolean
            rejects("/graph/history/entries/4/4", json!(1), false);
            // (task ca4e1c66) a key that is no string, and a navigation state that is no JSON
            rejects("/graph/history/entries/4/5", json!(1), false);
            rejects("/graph/history/entries/4/7", json!("{"), false);
            // (task b7b43553) an earlier document of a frame on an entry of this one, and one that is no JSON
            rejects("/graph/history/entries/4/8", json!("http://localhost:8000 {}"), false);
            rejects("/graph/history/entries/0/8", json!("http://localhost:8000 {"), false);
            rejects("/graph/history/entries/1/2", json!([0]), false);
            rejects("/graph/history/entries/2/1", json!(1), false);
            rejects("/graph/history/entries/2/1", json!("{"), false);
            rejects("/graph/history/entries/4/1", Value::Null, false);
            rejects("/graph/history/made", json!(["r", 1u64 << 40]), false);
            rejects("/graph/history/entries/2/0", json!("http://example.com/pushed"), true);
            println!("fresh-process history checkpoint passed two restore cycles ({saved} records, {bytes} bytes)");
        }

        // Dedicated workers (task 355af) across two fresh-process restores, on a bridge page.
        {
            let first = dir.0.join("workers.json");
            let next = dir.0.join("workers-next.json");
            let line = run_driven("capture-bridge-workers", &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            let restored = run_driven("restore", &first, Some(&next));
            assert!(restored.trim().starts_with('['), "{restored}");
            let restored = run_driven("restore", &next, None);
            assert!(restored.trim().starts_with('['), "{restored}");
            let image: Value = read_image(&first);
            let workers = image["workers"].as_array().unwrap();
            assert_eq!((workers.len(), image["workerIds"].as_u64()), (4, Some(6)), "live workers and ids");
            assert_eq!(image["graph"]["nestedWorkers"].as_array().map(Vec::len), Some(1), "the nested worker");
            assert_eq!(workers.iter().flat_map(|w| w["graph"]["records"].as_array().unwrap()).filter(|r| r.get("nestedWorker").is_some()).count(), 1,
                "the parent worker's Worker");
            assert_eq!(workers.iter().filter(|w| w["shared"] == true).count(), 1, "the shared worker");
            let records = image["graph"]["records"].as_array().unwrap();
            assert_eq!(records.iter().filter(|r| r.get("sharedWorker").is_some()).count(), 2, "SharedWorker records");
            let held: Vec<&Value> = records.iter().filter(|r| r.get("worker").is_some()).collect();
            assert_eq!(held.len(), 4, "Worker records");
            assert_eq!(held.iter().filter(|r| r["worker"][1] == true).count(), 1, "terminated Worker");
            assert!(!workers[0]["graph"]["records"].as_array().unwrap().is_empty(), "the worker's records");
            println!("fresh-process workers checkpoint passed two restore cycles ({saved} records, {bytes} bytes, {} worker records)",
                workers[0]["graph"]["records"].as_array().unwrap().len());
            // Changed workers are refused before or while the page is made; a restore that fails
            // makes no page and leaves no worker running.
            // (`driven`: refused after the page's bridge loaded, by a worker's thread)
            let changed = |pointer: &str, value: Value, driven: bool| {
                let mut image = image.clone();
                let (holder, key) = pointer.rsplit_once('/').unwrap();
                match image.pointer_mut(holder).unwrap() {
                    Value::Object(map) => {
                        map.insert(key.to_string(), value);
                    }
                    other => other[key.parse::<usize>().unwrap()] = value,
                }
                let path = dir.0.join("workers-changed.json");
                write_image(&path, &image);
                let line = if driven { run_driven("restore", &path, None) } else { run("restore", &path, None) };
                assert!(!line.trim().starts_with('['), "{pointer}: {line}");
                line.lines().last().unwrap_or_default().trim().to_string()
            };
            let live = records.iter().position(|r| r.get("worker").is_some() && r["worker"][1] == false).unwrap();
            let other = records.iter().position(|r| r.get("worker").is_some() && r["worker"][1] == true).unwrap();
            // a live Worker of an id past the list, two live Workers of one worker, a Worker record that
            // is a port too
            assert_eq!(changed(&format!("/graph/records/{live}/worker/0"), json!(6), false), "invalid worker");
            assert_eq!(changed(&format!("/graph/records/{other}/worker"), records[live]["worker"].clone(), false), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{live}/port"), json!(["p9", "p8", "[]", false, false, false]), false), "invalid graph");
            // a worker id past the list, ids out of order, a config that is no object, a worker graph
            // holding a Worker (nested workers are not saved)
            assert_eq!(changed("/workerIds", json!(0), false), "invalid worker");
            assert_eq!(changed("/workers/0/id", json!(6), false), "invalid worker");
            assert_eq!(changed("/workers", json!([workers[0], workers[0]]), false), "invalid worker");
            assert_eq!(changed("/workers/0/config", json!("[]"), false), "invalid worker");
            let worker_object = workers[0]["graph"]["records"].as_array().unwrap().iter()
                .position(|r| r["type"] == checkpoint::types::OBJECT && r.get("port").is_none()).unwrap();
            let mut nested = workers[0]["graph"]["records"][worker_object].clone();
            nested["brand"] = records[live]["brand"].clone();
            nested["worker"] = json!([0, false, "w9"]);
            assert_eq!(changed(&format!("/workers/0/graph/records/{worker_object}"), nested, false), "invalid worker");
            // messages in flight (stage 2): one for a Worker given to an object that is none, one to a
            // worker whose envelope is no object
            let timers = image["graph"]["timers"]["list"].as_array().unwrap();
            assert_eq!(timers.iter().filter(|t| t[1]["kind"] == "workerItem").count(), 1, "the worker's answer on its way");
            assert_eq!(workers[0]["graph"]["timers"]["list"].as_array().unwrap().iter().filter(|t| t[1]["kind"] == "workerMessage").count(), 1,
                "the message to the worker on its way");
            let plain = records.iter().position(|r| r["type"] == checkpoint::types::OBJECT && r.get("worker").is_none()).unwrap();
            assert_eq!(changed("/graph/timers/list/0/1/worker", json!(plain), false), "invalid graph");
            assert_eq!(changed("/workers/0/graph/timers/list/0/1/message", json!("[1]"), false), "invalid graph");
            // ports into the worker (stage 3): a route to no worker id, a port message for an object
            // that is no port
            let routes = image["graph"]["portRoutes"].as_array().unwrap();
            assert!(routes.iter().any(|r| r[1] == 0), "a port in the worker: {routes:?}");
            assert_eq!(changed("/graph/portRoutes/0/1", json!("worker"), false), "invalid graph");
            let worker_timers = workers[0]["graph"]["timers"]["list"].as_array().unwrap();
            let port_message = worker_timers.iter().position(|t| t[1]["kind"] == "portMessage").expect("the port message on its way");
            assert_eq!(changed(&format!("/workers/0/graph/timers/list/{port_message}/1/port"), json!(worker_object), false), "invalid graph");
            // a SharedWorker whose port is no port, or whose shared worker id is past the list
            let shared = records.iter().position(|r| r.get("sharedWorker").is_some()).unwrap();
            let no_port = records.iter().position(|r| r["type"] == checkpoint::types::OBJECT && r.get("port").is_none()).unwrap();
            assert_eq!(changed(&format!("/graph/records/{shared}/sharedWorker/0"), json!(no_port), false), "invalid graph");
            assert_eq!(changed(&format!("/graph/records/{shared}/sharedWorker/2"), json!(6), false), "invalid worker");
            // the hub's nested worker listed twice
            let nested = image["graph"]["nestedWorkers"][0].clone();
            assert_eq!(changed("/graph/nestedWorkers", json!([nested, nested]), false), "invalid graph");
            // a worker's bootstrap that is not the one its new global makes
            assert_eq!(changed("/workers/0/bootstrap/base", json!("0000000000000000"), true), "invalid worker");
        }

        frames_cycles();

        scheduled_cycles();

        // Ranges, traversal, selection and XML queries (task 67c73) across two fresh-process restores,
        // on a page without the bridge and on one with it (the window's Selection and XSLT).
        for bridged in [false, true] {
            let first = dir.0.join(format!("queries-{bridged}.json"));
            let next = dir.0.join(format!("queries-{bridged}-next.json"));
            let child = |mode: &str, path: &Path, recapture: Option<&Path>| {
                if bridged { run_driven(mode, path, recapture) } else { run(mode, path, recapture) }
            };
            let line = child(if bridged { "capture-bridge-queries" } else { "capture-queries" }, &first, None);
            let [saved, bytes, ..]: [usize; 4] = serde_json::from_str(line.trim()).unwrap();
            assert!(child("restore", &first, Some(&next)).trim().starts_with('['));
            assert!(child("restore", &next, None).trim().starts_with('['));
            let image: Value = read_image(&first);
            let records = image["graph"]["records"].as_array().unwrap();
            let count = |kind: u16| records.iter().filter(|r| r["type"] == kind).count();
            use checkpoint::types::*;
            assert_eq!(
                [RANGE, STATIC_RANGE, NODE_ITERATOR, TREE_WALKER, XPATH_EVALUATOR, XPATH_EXPRESSION, XPATH_RESULT, XSLT_PROCESSOR].map(count),
                if bridged { [4, 1, 1, 2, 1, 2, 8, 1] } else { [3, 1, 1, 2, 1, 2, 7, 0] },
                "records"
            );
            // the detached text node is a node ID only: no reflector kept it
            assert!(records.iter().any(|r| r["type"] == RANGE && r["start"][0] == "n" && r["end"] == r["start"]), "detached range");
            assert_eq!(image["graph"]["selection"].is_object(), bridged);
            println!("fresh-process queries checkpoint (bridge: {bridged}) passed two restore cycles ({saved} records, {bytes} bytes)");
            if bridged {
                continue;
            }
            // Changed range, traversal and query records are refused.
            let changed = |pointer: &str, value: Value| {
                let mut image = image.clone();
                *image.pointer_mut(pointer).unwrap() = value;
                image
            };
            let first_of = |kind: u16| records.iter().position(|r| r["type"] == kind).unwrap();
            let object = records.iter().position(|r| r["type"] == OBJECT).unwrap();
            let node = first_of(NODE);
            let at = |id: usize, field: &str| format!("/graph/records/{id}/{field}");
            let range = records.iter().position(|r| r["type"] == RANGE && r["start"][0] == "n" && r["end"] != r["start"]).unwrap();
            rejects(&changed(&at(range, "start"), json!(["n", 999999])), "invalid graph");
            rejects(&changed(&at(range, "start"), json!(["r", object])), "invalid graph");
            rejects(&changed(&at(range, "start"), json!(["s", "x"])), "invalid graph");
            // an offset past the node's length, and a start after the end
            rejects(&changed(&at(range, "startOffset"), json!(99)), "invalid graph");
            let mut swapped = image.clone();
            let record = &mut swapped["graph"]["records"][range];
            let (start, start_offset) = (record["start"].clone(), record["startOffset"].clone());
            record["start"] = record["end"].clone();
            record["startOffset"] = record["endOffset"].clone();
            record["end"] = start;
            record["endOffset"] = start_offset;
            rejects(&swapped, "invalid graph");
            rejects(&changed(&at(first_of(STATIC_RANGE), "start"), json!(object)), "invalid graph");
            let iterator = first_of(NODE_ITERATOR);
            rejects(&changed(&at(iterator, "reference"), json!(999999)), "invalid graph");
            // a reference outside the root
            rejects(&changed(&at(iterator, "reference"), json!(1)), "invalid graph");
            rejects(&changed(&at(iterator, "filter"), json!(["s", "x"])), "invalid graph");
            rejects(&changed(&at(first_of(TREE_WALKER), "current"), json!(["r", object])), "invalid graph");
            let expression = records.iter().position(|r| r["type"] == XPATH_EXPRESSION && r["namespaces"].is_array()).unwrap();
            // a source that does not compile, an answer the compile does not ask for, a missing answer
            rejects(&changed(&at(expression, "source"), json!("count(")), "invalid graph");
            rejects(&changed(&at(expression, "namespaces"), json!([["x", "urn:x"]])), "invalid graph");
            rejects(&changed(&at(expression, "namespaces"), json!([])), "invalid graph");
            rejects(&changed(&at(expression, "document"), json!(node)), "invalid graph");
            let result = records.iter().position(|r| r["type"] == XPATH_RESULT && r["watch"].is_array()).unwrap();
            rejects(&changed(&at(result, "resultType"), json!(1)), "invalid graph");
            rejects(&changed(&at(result, "watch"), json!([999999, 0, false])), "invalid graph");
            rejects(&changed(&at(result, "nodes"), json!([["r", object]])), "invalid graph");
            rejects(&changed("/graph/selection", json!({ "type": ["s", "Range"] })), "invalid graph");
            rejects(&changed("/graph/selection", json!({ "type": ["s", "None"], "text": ["s", ""], "anchor": ["z"], "anchorOffset": ["n", 0],
                "focus": ["z"], "focusOffset": ["n", 0], "range": ["z"] })), "invalid graph");
        }

        print!("{}", run_driven("refuse-bridge", &bridge, None));
        println!("unsupported bridge state was refused");
        print!("{}", run_driven("refuse-workers", &bridge, None));
        println!("unsupported worker state was refused, and the source and its workers went on");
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
            Some("capture-bridge-natives") => {
                let mut page = bridge_natives_fixture();
                verify_natives(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("bridge natives save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-services") => {
                capture_services(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
            }
            Some("refuse-viewer-services") => {
                refuse_viewer_services(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
            }
            Some(mode @ ("restore-bridge-services" | "restore-bridge-services-deleted-db")) => {
                restore_services(&PathBuf::from(args.next().unwrap()), mode.ends_with("deleted-db"));
                mrt_js::shutdown();
            }
            Some("capture-bridge-clicks") => {
                let mut page = clicks_fixture();
                verify_clicks(&mut page);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("clicks save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some(mode @ ("capture-collections" | "capture-bridge-collections")) => {
                let mut page = collections_fixture(mode == "capture-bridge-collections");
                verify_collections(&mut page);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("collections save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some(mode @ ("capture-handlers" | "capture-bridge-handlers")) => {
                // (not checked before the save: the uncompiled handlers would compile)
                let mut page = handlers_fixture(mode == "capture-bridge-handlers");
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("handlers save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some(mode @ ("capture-queries" | "capture-bridge-queries")) => {
                // (not checked before the save, which would leave the XSLT processor compiled: the
                // save of a page whose processor compiled is covered by the recapture)
                let mut page = queries_fixture(mode == "capture-bridge-queries");
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("queries save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some(mode @ ("capture-bridge-history" | "capture-bridge-history-waits")) => {
                let mut page = history_fixture();
                if mode == "capture-bridge-history-waits" {
                    // (task d7ad9) a location and a traversal to the earlier document, whose tasks have not come
                    assert!(page.eval("historyFixture.waits = true; location.href = '/other'; history.go(-4);", "history.js"));
                } else {
                    verify_history(&mut page, false);
                }
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("history save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-patched") => {
                let mut page = patched_fixture();
                verify_patched(&mut page);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("patched save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-observers") => {
                let mut page = observers_fixture();
                verify_observers(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("observers save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-animations") => {
                let mut page = animations_fixture();
                verify_animations(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("animations save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-streams") => {
                let mut page = streams_fixture();
                verify_streams(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("streams save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-interfaces") => {
                let mut page = interfaces_fixture();
                verify_interfaces(&mut page, false);
                assert_eq!(page.eval_number("interfacesFixture.queueRuntimeTasks() ? 1 : 0", "checkpoint-interfaces"), 1.0, "runtime tasks");
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("interfaces save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-modules") => {
                let mut page = modules_fixture();
                verify_modules(&mut page);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("modules save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-workers") => {
                let mut page = workers_fixture();
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("workers save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-remote") => {
                let mut page = remote_fixture();
                if std::env::var_os("REMOTE_SOURCE").is_some() {
                    verify_remote(&mut page, true);
                }
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("remote save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-bridge-xorigin") => {
                let mut page = xorigin_fixture();
                if std::env::var_os("XORIGIN_SOURCE").is_some() {
                    verify_xorigin(&mut page, true);
                }
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("xorigin save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("check-bridge-frames") => {
                let mut page = frames_fixture();
                verify_frames(&mut page, true);
                drop(page);
                mrt_js::shutdown();
                println!("[0,0,0,0]");
            }
            Some("capture-bridge-frames") => {
                let mut page = frames_fixture();
                verify_frames(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("frames save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some(mode @ ("capture-scheduled" | "capture-bridge-scheduled")) => {
                let mut page = scheduled_fixture(mode == "capture-bridge-scheduled");
                verify_scheduled(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(Fault::None)).expect("scheduled save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("refuse-workers") => {
                refuse_workers(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
            }
            Some("refuse-bridge") => {
                refuse_bridge(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
            }
            Some("capture-natives") => {
                let mut page = natives_fixture();
                // The source sees the same behavior the restored pages are checked against.
                verify_natives(&mut page, false);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(fixture_fault())).expect("natives save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            // (task c9ec5) encode.js against binary.rs's encoder, on graphs the walk does not make
            Some("encoder") => {
                let mut page = Page::new(Dom::parse("<!DOCTYPE html><p>"));
                encoder_cases(&mut page);
                drop(page);
                mrt_js::shutdown();
                println!("ok");
            }
            Some("capture-plain") => {
                let mut page = plain_fixture();
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(fixture_fault())).expect("plain save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
            }
            Some("capture-builtins") => {
                let mut page = builtins_fixture();
                verify_builtins(&mut page);
                let path = PathBuf::from(args.next().unwrap());
                let report = checkpoint::save(&mut page, &path, &config(fixture_fault())).expect("built-ins save");
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!([report.records, report.bytes, 0, 0]));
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
