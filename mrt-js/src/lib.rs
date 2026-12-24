//! Stage 3: script over the arena DOM. SpiderMonkey from the Firefox tree runs the page's scripts;
//! the C++ layer in `glue/` holds the reflectors and calls back into `host.rs` for every DOM read or
//! change. See DESIGN "Stage 3: JS" in the project docs.

pub mod flushrec;
// zlib-rs's C API (the MOZ_Z_ symbols the C++ layer's CompressionStream calls), linked in
extern crate libz_rs_sys;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod checkpoint;
mod direct_fetch;
pub mod preload_scan;
pub use direct_fetch::take_held_document;
mod host;
pub mod procmem;
mod worker;

use std::ffi::{c_char, c_int, c_void, CString};
use std::collections::HashMap;

pub use host::{linked_sheets_bytes, replay_flushes, take_task_times, Host, TaskTimes};
pub use mrt_layout;
pub use mrt_style;
use mrt_style::mrt_dom::{Dom, Kind, NodeId, DOCUMENT, NS_HTML};

/// The default viewport, as in `layoutcount` and the Firefox runs of the test pages.
pub const WIDTH: i32 = 1489;
pub const HEIGHT: i32 = 844;

static VIEWPORT: [std::sync::atomic::AtomicI32; 2] = [std::sync::atomic::AtomicI32::new(WIDTH), std::sync::atomic::AtomicI32::new(HEIGHT)];

/// The viewport the page is laid out at, in CSS px (`WIDTH` by `HEIGHT` unless `set_viewport`).
pub fn viewport() -> (i32, i32) {
    use std::sync::atomic::Ordering::Relaxed;
    (VIEWPORT[0].load(Relaxed), VIEWPORT[1].load(Relaxed))
}

/// Lay pages out at `width` by `height` CSS px: `realsite` takes the bridge tab's viewport, so a
/// site sees the same window size on both sides (GAPS B28). Set before the first layout.
pub fn set_viewport(width: i32, height: i32) {
    use std::sync::atomic::Ordering::Relaxed;
    VIEWPORT[0].store(width, Relaxed);
    VIEWPORT[1].store(height, Relaxed);
}

#[repr(C)]
struct MrtJs {
    _private: [u8; 0],
}

/// Bytes of one realm or zone, grouped as `JS::ServoSizes` groups them.
#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct JsSizes {
    pub gc_used: usize,
    pub gc_unused: usize,
    pub gc_admin: usize,
    pub malloc_heap: usize,
    pub non_heap: usize,
}

impl JsSizes {
    pub fn total(&self) -> usize {
        self.gc_used + self.gc_unused + self.gc_admin + self.malloc_heap + self.non_heap
    }
}

/// The page's JS memory: its realm (Firefox's `js-realm` under the window) and its zone (`js-zone`).
#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct JsMemory {
    pub realm: JsSizes,
    pub zone: JsSizes,
    /// Free and admin bytes of the zone's GC buffer allocator, not under the window in Firefox's
    /// report and so not in `zone`.
    pub zone_buffer_slack: usize,
    /// The C++ layer's wrapper cache, 8 bytes per node id up to the highest one wrapped (Gecko keeps
    /// the same pointer in each node, so it belongs with the DOM).
    pub wrapper_cache: usize,
    pub reflectors: usize,
    pub preserved: usize,
}

#[repr(C)]
struct MrtGlobalOptions {
    origin: *const c_char,
    origin_len: usize,
    secure_context: i32,
    cross_origin_isolated: i32,
}

/// What Gecko's window global is made from (`CreateNativeGlobalForInner`): the document's origin
/// ("null" for an opaque one), whether it is a secure context, whether it is cross-origin isolated
/// (only then is there a `SharedArrayBuffer` constructor).
#[derive(Debug, Clone)]
pub struct GlobalOptions {
    pub origin: String,
    pub secure_context: bool,
    pub cross_origin_isolated: bool,
}

impl GlobalOptions {
    /// A page served from `http://localhost`, as Firefox's side of the test pages loads them
    /// (`bench/firefox_js.py`): loopback is a secure context; not cross-origin isolated.
    pub fn localhost() -> GlobalOptions {
        GlobalOptions { origin: "http://localhost".into(), secure_context: true, cross_origin_isolated: false }
    }

    fn raw(&self) -> MrtGlobalOptions {
        MrtGlobalOptions {
            origin: self.origin.as_ptr() as *const c_char,
            origin_len: self.origin.len(),
            secure_context: self.secure_context as i32,
            cross_origin_isolated: self.cross_origin_isolated as i32,
        }
    }
}

/// How a frame's global sits relative to the page's (`Page::frame_global_relation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameGlobalRelation {
    pub same_zone_as_page: bool,
    pub same_compartment_as_page: bool,
    pub secure_context: bool,
    pub same_compartment_as_earlier_frame: bool,
}

/// The DOM checkpoint fixture's listener, as a test reads it.
#[doc(hidden)]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckpointFixtureListener {
    pub node: u32,
    pub flags: u32,
    pub id: u32,
    pub next_id: u32,
}

/// A frame window as the C++ layer reports it (MrtCheckpointWindow in mrt_js.cpp).
#[repr(C)]
struct CheckpointWindowRaw {
    doc: u32,
    frame: u32,
    initial_doc: u32,
    closed: i32,
    secure: i32,
    isolated: i32,
    proxy: i32,
    creation: u64,
    origin: *const c_char,
    origin_len: usize,
    baseline: *const c_char,
    baseline_len: usize,
}

/// A frame window of a page (task 5da5c): its document, its frame element, the document it was made
/// with, its state and origin, and the checkpoint baseline it recorded when it was made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CheckpointWindow {
    pub doc: u32,
    pub frame: u32,
    pub initial_doc: u32,
    pub closed: bool,
    pub secure: bool,
    pub isolated: bool,
    /// (task 64af4) it has a WindowProxy of its own: a frame's initial window, not one a navigation to
    /// another origin made
    pub proxy: bool,
    /// (task 64af4) a root window's viewport (no frame element): the size it is laid out at
    pub viewport: Option<(i32, i32)>,
    pub creation: u64,
    pub origin: String,
    pub baseline: String,
}

unsafe extern "C" {
    fn mrt_js_new(host: *mut c_void, page: *const MrtGlobalOptions) -> *mut MrtJs;
    fn mrt_js_new_frame_global(js: *mut MrtJs, frame: *const MrtGlobalOptions) -> i32;
    fn mrt_js_new_worker(host: *mut c_void, worker: *const MrtGlobalOptions, shared: i32) -> *mut MrtJs;
    fn mrt_js_frame_global_relation(js: *mut MrtJs, i: i32) -> i32;
    fn mrt_js_free(js: *mut MrtJs);
    fn mrt_js_set_window_script(js: *mut MrtJs, which: i32, src: *const c_char, len: usize);
    fn mrt_js_shutdown();
    fn mrt_js_take_native_times(out: *mut c_char, len: usize, max: usize) -> usize;
    fn mrt_js_eval(js: *mut MrtJs, src: *const c_char, len: usize, filename: *const c_char) -> i32;
    fn mrt_js_eval_number(js: *mut MrtJs, src: *const c_char, len: usize, filename: *const c_char, out: *mut f64) -> i32;
    fn mrt_js_eval_string(js: *mut MrtJs, src: *const c_char, len: usize, filename: *const c_char, out_len: *mut usize) -> *const c_char;
    fn mrt_js_errors(js: *mut MrtJs) -> usize;
    fn mrt_js_checkpoint_census(js: *mut MrtJs, timers: i32, out: *mut *const c_char) -> i32;
    fn mrt_js_checkpoint_fixture_addresses(js: *mut MrtJs, out: *mut usize) -> i32;
    fn mrt_js_checkpoint_listener(js: *mut MrtJs, record: *mut CheckpointFixtureListener) -> i32;
    fn mrt_js_checkpoint_preserved_nodes(js: *mut MrtJs, out: *mut u32, cap: usize) -> usize;
    fn mrt_js_checkpoint_stage_reflectors(js: *mut MrtJs) -> i32;
    fn mrt_js_checkpoint_stage_natives(js: *mut MrtJs) -> i32;
    fn mrt_js_checkpoint_parse_graph(js: *mut MrtJs, text: *const c_char, len: usize) -> i32;
    fn mrt_js_heap_image_supported() -> i32;
    fn mrt_js_heap_image_read(js: *mut MrtJs, data: *const u8, len: usize, contiguous: c_int, stats: *mut f64) -> i64;
    fn mrt_js_checkpoint_set_window_script(js: *mut MrtJs, src: *const c_char, len: usize);
    fn mrt_js_checkpoint_window_count(js: *mut MrtJs) -> usize;
    fn mrt_js_checkpoint_window_eval(js: *mut MrtJs, realm: usize, src: *const c_char, len: usize, out_len: *mut usize) -> *const c_char;
    fn mrt_js_checkpoint_window(js: *mut MrtJs, i: usize, out: *mut CheckpointWindowRaw) -> i32;
    fn mrt_js_checkpoint_open_window(
        js: *mut MrtJs,
        doc: u32,
        initial_doc: u32,
        frame: u32,
        origin: *const c_char,
        origin_len: usize,
        secure: i32,
        isolated: i32,
        proxy: i32,
        creation: u64,
        width: i32,
        height: i32,
    ) -> i32;
    fn mrt_js_checkpoint_close_window(js: *mut MrtJs, i: usize) -> i32;
    fn mrt_js_checkpoint_fixture_members(js: *mut MrtJs) -> i32;
    fn mrt_js_parser_stopped();
    fn mrt_js_parser_script(script: u32);
    fn mrt_js_gc(js: *mut MrtJs);
    fn mrt_js_idle_gc(js: *mut MrtJs) -> usize;
    fn mrt_js_shrink_gc(js: *mut MrtJs);
    fn mrt_js_drop_window_stencils(js: *mut MrtJs);
    fn mrt_js_memory(js: *mut MrtJs, out: *mut JsMemory);
    fn mrt_js_memory_detail(js: *mut MrtJs, out: *mut c_char, cap: usize) -> usize;
    fn mrt_js_session_storage_bytes(js: *mut MrtJs) -> usize;
}

const PRELUDE_SOURCE: &str = include_str!("../glue/prelude.js");
/// Generated by tools/gen_event_attribute_names.py; put into prelude.js's scope at its
/// `@EVENT_ATTRIBUTE_NAMES@` line (Trusted Types' event handler attributes).
const EVENT_ATTRIBUTE_NAMES: &str = include_str!("../glue/event_attribute_names.js");
/// Generated by tools/gen_dom_arity.py; put into prelude.js's scope at its `@DOM_ARITY@` line (the DOM
/// operations' required argument counts).
const DOM_ARITY: &str = include_str!("../glue/dom_arity.js");
/// The prelude with its generated parts in place, and its pieces (task c395e) taken out
/// (`split_pieces`), as bridge.js's are.
static PRELUDE_PARTS: std::sync::LazyLock<(String, HashMap<String, (String, u32)>)> = std::sync::LazyLock::new(|| {
    let full = PRELUDE_SOURCE.replacen("  // @EVENT_ATTRIBUTE_NAMES@", EVENT_ATTRIBUTE_NAMES, 1)
        .replacen("  // @DOM_ARITY@", DOM_ARITY, 1);
    split_pieces("prelude.js", &full, PRELUDE_PIECES)
});
/// What tools/gen_pieces.py found each piece of prelude.js to need, as PIECES for bridge.js.
const PRELUDE_PIECES: &str = include_str!("../glue/prelude_pieces.txt");
const BRIDGE: &str = include_str!("../glue/bridge.js");
/// Generated by tools/gen_html_interfaces.py; put into bridge.js's scope at its `@HTML_INTERFACES@` line.
const HTML_INTERFACES: &str = include_str!("../glue/html_interfaces.js");
/// The structured-clone codec shared with the bridge tab's IndexedDB side (bench/idb_bridge.js); put
/// into bridge.js at its `@CLONE_CODEC@` line.
const CLONE_CODEC: &str = include_str!("../glue/clone_codec.js");
/// Where release Firefox puts each name of a dedicated worker's global (tools/gen_worker_names.py); put
/// into bridge.js's worker section at its `@WORKER_NAMES@` line.
const WORKER_NAMES: &str = include_str!("../glue/worker_names.js");
/// WebGL forwarded to the bridge tab (task 23bb); put into bridge.js at its `@WEBGL@` line, with the
/// tables tools/gen_webgl_idl.py generates from Gecko's WebIDL at webgl.js's `@WEBGL_IDL@` line.
const WEBGL: &str = include_str!("../glue/webgl.js");
const WEBGL_IDL: &str = include_str!("../glue/webgl_idl.js");
/// The 2d canvas context, drawn by the HTTP viewer (B242, task 99413); put into bridge.js at its
/// `@CANVAS2D@` line.
const CANVAS2D: &str = include_str!("../glue/canvas2d.js");
/// bridge.js with its generated and separate parts in place, and its pieces (task 4c904) taken out
/// (`split_pieces`).
static BRIDGE_PARTS: std::sync::LazyLock<(String, HashMap<String, (String, u32)>)> = std::sync::LazyLock::new(|| {
    let (globals, idl) = split_webgl_idl(WEBGL_IDL);
    let full = BRIDGE.replacen("// @HTML_INTERFACES@", HTML_INTERFACES, 1).replacen("// @CLONE_CODEC@", CLONE_CODEC, 1).replacen("// @WORKER_NAMES@", WORKER_NAMES, 1)
        .replacen("  // @WEBGL@\n", &WEBGL.replacen("  // @WEBGL_GLOBALS@\n", &globals, 1).replacen("  // @WEBGL_IDL@\n", idl, 1), 1)
        .replacen("  // @CANVAS2D@\n", CANVAS2D, 1);
    split_pieces("bridge.js", &full, PIECES)
});
/// What tools/gen_pieces.py found each piece of bridge.js to need: "name hash param..." per line.
const PIECES: &str = include_str!("../glue/pieces.txt");

/// webgl_idl.js in two: the main part's WEBGL_GLOBALS line with WEBGL_GLOBAL_PREFS (each global's pref,
/// read from its table) after it, and the rest (the tables), which only the WebGL piece needs.
fn split_webgl_idl(idl: &str) -> (String, &str) {
    let start = idl.find("const WEBGL_GLOBALS = ").expect("webgl_idl.js has WEBGL_GLOBALS");
    let end = start + idl[start..].find('\n').unwrap() + 1;
    let line = &idl[start..end];
    let mut prefs = Vec::new();
    for name in line.split('"').skip(1).step_by(2) {
        let key = format!("\n  \"{name}\": ");
        let Some(at) = idl.find(&key) else { continue };
        let entry = &idl[at + 1..at + 1 + idl[at + 1..].find('\n').unwrap()];
        if let Some(p) = entry.rfind("\"pref\":\"") {
            let v = &entry[p + 8..];
            prefs.push(format!("\"{name}\": \"{}\"", &v[..v.find('"').unwrap()]));
        }
    }
    (format!("  {}  const WEBGL_GLOBAL_PREFS = {{ {} }};\n", line, prefs.join(", ")), &idl[end..])
}

/// FNV-1a, 64 bits: what tools/gen_pieces.py records of a piece and its surroundings.
fn fnv64(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for part in parts {
        for b in part.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    h
}

/// Takes the pieces of `file` (bridge.js or prelude.js) out of `src` (DESIGN "Bindings made on first
/// use"): the lines between a
/// "// @PIECE name" line and its "// @END name" line. Each becomes a script whose value is a strict
/// function of the names `table` lists for it, its body the piece's lines, at their line numbers in
/// bridge.js; in the main script the marker line calls it (`loadPiece`) and the rest are left blank,
/// so that every line keeps its number. Panics when the table does not match the source (a piece, or
/// a line of the file's top level, changed since tools/gen_pieces.py ran): the parameters would be
/// stale.
fn split_pieces(file: &str, src: &str, table: &str) -> (String, HashMap<String, (String, u32)>) {
    let mut lines: Vec<String> = src.split('\n').map(str::to_string).collect();
    let mut found = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some(name) = lines[i].trim_start().strip_prefix("// @PIECE ") {
            let name = name.trim().to_string();
            let end_marker = format!("// @END {name}");
            let end = (i + 1..lines.len()).find(|&j| lines[j].trim() == end_marker).unwrap_or_else(|| panic!("{file}: piece {name} has no end"));
            let body = lines[i + 1..end].join("\n");
            let indent = lines[i].len() - lines[i].trim_start().len();
            found.push((name, i, indent, body));
            for line in &mut lines[i..=end] {
                line.clear();
            }
            i = end;
        }
        i += 1;
    }
    // the file's top level, whose names the pieces read: a line that starts a statement of it
    let top: String = lines.iter().filter(|l| l.starts_with("  ") && !l[2..].starts_with([' ', '/'])).map(|l| format!("{l}\n")).collect();
    let mut pieces = HashMap::new();
    for (name, at, indent, body) in found {
        let entry = table.lines().find(|l| l.split(' ').next() == Some(name.as_str()));
        let hash = format!("{:016x}", fnv64(&[&body, "\n", &top]));
        let params = match entry.map(|l| l.split(' ').collect::<Vec<_>>()) {
            Some(fields) if fields.len() >= 2 && fields[1] == hash => fields[2..].join(", "),
            _ => panic!("{file}'s piece {name} or the file's top level changed: run tools/gen_pieces.py"),
        };
        lines[at] = format!("{}loadPiece({:?})({params});", " ".repeat(indent), name);
        pieces.insert(name, (format!("\"use strict\";(function ({params}) {{\n{body}\n}})"), at as u32 + 1));
    }
    (lines.join("\n"), pieces)
}

/// The source of the piece `name` of bridge.js or prelude.js for the C++ layer (mrt_js.h): its
/// script, the line of the file its first line is, and the file (`in_prelude`: 1 for prelude.js, 0 for
/// bridge.js). Null for a name the build lacks. (The two files' piece names differ.)
#[unsafe(no_mangle)]
extern "C" fn mrt_js_piece_source(name: *const c_char, name_len: usize, len: *mut usize, line: *mut u32, in_prelude: *mut i32) -> *const c_char {
    let name = unsafe { std::slice::from_raw_parts(name as *const u8, name_len) };
    let Ok(name) = std::str::from_utf8(name) else { return std::ptr::null() };
    let (found, prelude) = match BRIDGE_PARTS.1.get(name) {
        Some(p) => (Some(p), 0),
        None => (PRELUDE_PARTS.1.get(name), 1),
    };
    let Some((src, at)) = found else { return std::ptr::null() };
    unsafe {
        *len = src.len();
        *line = *at;
        *in_prelude = prelude;
    }
    src.as_ptr() as *const c_char
}

/// Shut SpiderMonkey down. Call once, after every `Page` is dropped, before the process exits.
/// The page's natives timed since the last call (MRT_LOOP_TRACE, task 9caa0): a "natives calls ms"
/// line for all of them, then the `max` costliest as "name calls ms" lines; the counts start again.
/// Empty without MRT_LOOP_TRACE.
pub fn take_native_times(max: usize) -> String {
    let mut buf = vec![0u8; 64 + max * 160];
    let n = unsafe { mrt_js_take_native_times(buf.as_mut_ptr() as *mut c_char, buf.len(), max) };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

pub fn shutdown() {
    unsafe { mrt_js_shutdown() }
}

/// What `run_scripts` did.
#[derive(Default, Debug)]
pub struct ScriptRun {
    pub run: usize,
    /// Classic `<script src>` and scripts of other types: not run (no loading here).
    pub skipped: usize,
}

/// A document with a JS global. One per thread: SpiderMonkey's context, and the layout a flush
/// does, belong to the thread that made it.
pub struct Page {
    host: Box<Host>,
    js: *mut MrtJs,
    /// The bootstrap state `checkpoint::prepare` recorded before page code ran; None until then.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) checkpoint_baseline: Option<checkpoint::Baseline>,
    /// The URL `load_bridge` gave the page: a checkpoint restores a bridge page by loading the bridge
    /// at it again. None for a page without the bridge.
    pub(crate) bridge_url: Option<String>,
    /// What the page's global was made from: a checkpoint makes the restored page's from it (task 64af4).
    pub(crate) global: GlobalOptions,
}

impl Page {
    /// Make the global for `dom` and run the prelude.
    /// A page with the global Firefox gives a page served from localhost (`GlobalOptions::localhost`).
    pub fn new(dom: Dom) -> Page {
        Page::with_global(dom, &GlobalOptions::localhost())
    }

    /// A page whose global is made as Gecko makes a content window's from `global`.
    pub fn with_global(dom: Dom, global: &GlobalOptions) -> Page {
        let mut host = Box::new(Host::new(dom));
        let raw = global.raw();
        let js = unsafe { mrt_js_new(&mut *host as *mut Host as *mut c_void, &raw) };
        assert!(!js.is_null(), "SpiderMonkey failed to start");
        let mut page = Page {
            host,
            js,
            #[cfg(any(target_os = "linux", target_os = "android"))]
            checkpoint_baseline: None,
            bridge_url: None,
            global: global.clone(),
        };
        assert!(page.eval(&PRELUDE_PARTS.0, "prelude.js"), "the prelude threw");
        // every frame's window evaluates it too (DESIGN, "Same-origin frames: the build plan", S3)
        unsafe { mrt_js_set_window_script(page.js, 0, PRELUDE_PARTS.0.as_ptr() as *const c_char, PRELUDE_PARTS.0.len()) };
        page
    }

    /// A worker's global (worker.rs), made on the calling thread, which is the worker's own: a
    /// SharedWorkerGlobalScope when `shared`, else a DedicatedWorkerGlobalScope. `load_worker_bridge`
    /// gives it its JS half.
    pub(crate) fn new_worker(global: &GlobalOptions, shared: bool) -> Page {
        let mut host = Box::new(Host::new(Dom::default()));
        let raw = global.raw();
        let js = unsafe { mrt_js_new_worker(&mut *host as *mut Host as *mut c_void, &raw, shared as i32) };
        assert!(!js.is_null(), "SpiderMonkey failed to start a worker");
        Page {
            host,
            js,
            #[cfg(any(target_os = "linux", target_os = "android"))]
            checkpoint_baseline: None,
            bridge_url: None,
            global: global.clone(),
        }
    }

    /// A worker's JS half: prelude.js and bridge.js, which leave out what is [Exposed=Window] only.
    pub(crate) fn load_worker_bridge(&mut self) {
        assert!(self.eval(&PRELUDE_PARTS.0, "prelude.js"), "the prelude threw in a worker");
        let bridge: &str = &BRIDGE_PARTS.0;
        assert!(self.eval(bridge, "bridge.js"), "bridge.js threw in a worker");
    }

    pub(crate) fn host_mut(&mut self) -> &mut Host {
        &mut self.host
    }

    /// Run a script in the page's global; false if it threw (reported on stderr).
    pub fn eval(&mut self, src: &str, filename: &str) -> bool {
        let name = CString::new(filename).unwrap();
        unsafe { mrt_js_eval(self.js, src.as_ptr() as *const c_char, src.len(), name.as_ptr()) != 0 }
    }

    /// Run a script and return its value as a number (NaN if it threw or is not a number).
    pub fn eval_number(&mut self, src: &str, filename: &str) -> f64 {
        let name = CString::new(filename).unwrap();
        let mut out = f64::NAN;
        unsafe { mrt_js_eval_number(self.js, src.as_ptr() as *const c_char, src.len(), name.as_ptr(), &mut out) };
        out
    }

    /// Run a script and return its value as text (empty if it threw).
    pub fn eval_string(&mut self, src: &str, filename: &str) -> String {
        let name = CString::new(filename).unwrap();
        let mut len = 0;
        let p = unsafe { mrt_js_eval_string(self.js, src.as_ptr() as *const c_char, src.len(), name.as_ptr(), &mut len) };
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p as *const u8, len) }).into_owned()
    }

    /// The checkpoint admission census, after the page's last top-level evaluation: per-class
    /// counts of the page compartment's reachable objects, or the first eligibility reason.
    ///
    /// `checkpoint::save` checks the counts against the type registry.
    #[doc(hidden)]
    pub fn checkpoint_fixture_census(&mut self) -> Result<String, String> {
        self.checkpoint_census(false)
    }

    /// The census; with `timers`, pending timers are counted (a `Timers\t<n>` line) rather than
    /// refusing the page, for the checkpoint writer to save or refuse (task e39c6).
    #[doc(hidden)]
    pub fn checkpoint_census(&mut self, timers: bool) -> Result<String, String> {
        // (workers are saved by their own threads, at the save's shared pause: task 355af)
        if !self.host.parsers.is_empty() {
            return Err("parser-active".into());
        }
        let mut out = std::ptr::null();
        // The page owns this context on the calling thread. Copy the native report before
        // returning, since the glue can reuse its buffer on the next call.
        let ok = unsafe { mrt_js_checkpoint_census(self.js, i32::from(timers), &mut out) != 0 };
        let report = unsafe { std::ffi::CStr::from_ptr(out) }.to_string_lossy().into_owned();
        if ok { Ok(report) } else { Err(report) }
    }

    /// Addresses for comparing the trusted in-tree checkpoint fixture across processes.
    #[doc(hidden)]
    pub fn checkpoint_fixture_addresses(&mut self) -> Option<[usize; 4]> {
        if self.host.bridge {
            return None;
        }
        let mut out = [0; 4];
        let ok = unsafe { mrt_js_checkpoint_fixture_addresses(self.js, out.as_mut_ptr()) != 0 };
        ok.then_some(out)
    }

    /// A test aid for the DOM checkpoint fixture: its one click listener list on a preserved node
    /// reflector, if the page has exactly that.
    #[doc(hidden)]
    pub fn checkpoint_fixture_listener(&mut self) -> Option<CheckpointFixtureListener> {
        let mut record = CheckpointFixtureListener::default();
        let ok = !self.host.bridge && unsafe { mrt_js_checkpoint_listener(self.js, &mut record) != 0 };
        if ok {
            self.eval("delete globalThis.checkpointListener;", "checkpoint-listener");
        }
        ok.then_some(record)
    }

    /// Node IDs of the preserved reflectors (those carrying expandos or native state), in order.
    pub(crate) fn checkpoint_preserved_nodes(&mut self) -> Vec<u32> {
        let mut ids = Vec::new();
        loop {
            let total = unsafe { mrt_js_checkpoint_preserved_nodes(self.js, ids.as_mut_ptr(), ids.capacity()) };
            if total <= ids.capacity() {
                unsafe { ids.set_len(total) };
                return ids;
            }
            ids.reserve_exact(total);
        }
    }

    /// Define `checkpointReflectors`, [node ID, reflector] pairs of the live cached reflectors, and
    /// `checkpointAttrs`, the preserved attached Attrs.
    pub(crate) fn checkpoint_stage_reflectors(&mut self) -> bool {
        unsafe { mrt_js_checkpoint_stage_reflectors(self.js) != 0 }
    }

    /// Define `checkpointNatives`, the checkpoint loader's makers of native objects, on each window
    /// (task 5da5c: each window's are made in its realm).
    pub(crate) fn checkpoint_stage_natives(&mut self) -> bool {
        unsafe { mrt_js_checkpoint_stage_natives(self.js) != 0 }
    }

    /// (task 0dc13) Parse the checkpoint loader's graph JSON (UTF-8) in the page's realm as
    /// `$mrtGraph` on its global, without a script of it. False if it is not JSON.
    pub(crate) fn checkpoint_parse_graph(&mut self, json: &[u8]) -> bool {
        unsafe { mrt_js_checkpoint_parse_graph(self.js, json.as_ptr().cast(), json.len()) != 0 }
    }

    /// (task ecc1f) Restore a heap image's cells in the page's realm and stage them for restore.js
    /// (`checkpointHeapCells`): the cell count and the engine's numbers (cells, buffers, templates,
    /// check, shapes and install milliseconds, install's alloc and write passes in milliseconds and
    /// the relocated object words, task 363f4; the string values made and their milliseconds, task
    /// 520ac; whether the cells went into one contiguous range, its registration milliseconds, chunks
    /// and arenas, task 72925; the range's start address, 0 on the free lists, task e8572), or None
    /// when the engine refused the image or the glue was built without the experiment's engine. `contiguous` picks the range loader over the free-list one.
    pub(crate) fn checkpoint_heap_image(&mut self, bytes: &[u8], contiguous: bool) -> Option<(u64, [f64; 16])> {
        let mut stats = [0.0; 16];
        let n = unsafe {
            mrt_js_heap_image_read(self.js, bytes.as_ptr(), bytes.len(), c_int::from(contiguous), stats.as_mut_ptr())
        };
        u64::try_from(n).ok().map(|n| (n, stats))
    }

    /// The baseline script each window this page makes runs when it is made (task 5da5c), as
    /// `checkpoint::prepare` runs it on the page's own window.
    pub(crate) fn checkpoint_set_window_script(&mut self, script: &str) {
        unsafe { mrt_js_checkpoint_set_window_script(self.js, script.as_ptr().cast(), script.len()) }
    }

    /// Run a debugger-realm script whose `target` is window `realm` (0 the page's, `i + 1` frame
    /// window `i`; task 5da5c); its result as text (empty if it failed).
    pub(crate) fn checkpoint_window_eval(&mut self, realm: usize, script: &str) -> String {
        let mut len = 0;
        let p = unsafe { mrt_js_checkpoint_window_eval(self.js, realm, script.as_ptr().cast(), script.len(), &mut len) };
        if len == 0 { String::new() } else { String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) }).into_owned() }
    }

    /// The page's frame windows (task 5da5c), in order: realm `i + 1` of a checkpoint is element `i`.
    pub(crate) fn checkpoint_windows(&mut self) -> Vec<CheckpointWindow> {
        let count = unsafe { mrt_js_checkpoint_window_count(self.js) };
        let text = |p: *const c_char, len: usize| {
            if len == 0 { String::new() } else { String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p.cast::<u8>(), len) }).into_owned() }
        };
        (0..count)
            .filter_map(|i| {
                let mut raw = std::mem::MaybeUninit::<CheckpointWindowRaw>::zeroed();
                if unsafe { mrt_js_checkpoint_window(self.js, i, raw.as_mut_ptr()) } == 0 {
                    return None;
                }
                let raw = unsafe { raw.assume_init() };
                Some(CheckpointWindow {
                    doc: raw.doc,
                    frame: raw.frame,
                    initial_doc: raw.initial_doc,
                    closed: raw.closed != 0,
                    secure: raw.secure != 0,
                    isolated: raw.isolated != 0,
                    proxy: raw.proxy != 0,
                    viewport: if raw.frame == 0 { self.host.root_viewport(raw.doc) } else { None },
                    creation: raw.creation,
                    origin: text(raw.origin, raw.origin_len),
                    baseline: text(raw.baseline, raw.baseline_len),
                })
            })
            .collect()
    }

    /// Make a frame's window again on a restored page (task 5da5c): `frame`'s window, made with
    /// `initial_doc` and then given `doc`. False when the nodes are not such a frame and documents.
    pub(crate) fn checkpoint_open_window(&mut self, window: &CheckpointWindow) -> bool {
        unsafe {
            mrt_js_checkpoint_open_window(
                self.js,
                window.doc,
                window.initial_doc,
                window.frame,
                window.origin.as_ptr().cast(),
                window.origin.len(),
                i32::from(window.secure),
                i32::from(window.isolated),
                i32::from(window.proxy),
                window.creation,
                window.viewport.map_or(300, |v| v.0),
                window.viewport.map_or(150, |v| v.1),
            ) != 0
        }
    }

    /// Close frame window `i` of a restored page again (task 355af), as removing its frame closed it on
    /// the source. False when it is no open frame window.
    pub(crate) fn checkpoint_close_window(&mut self, i: usize) -> bool {
        unsafe { mrt_js_checkpoint_close_window(self.js, i) != 0 }
    }

    /// A test aid: define `checkpointFixtureMember(interface, name)`, which returns a node member's
    /// functions as bridge.js would put them on its prototype, without putting them there.
    #[doc(hidden)]
    pub fn checkpoint_fixture_members(&mut self) -> bool {
        unsafe { mrt_js_checkpoint_fixture_members(self.js) != 0 }
    }

    /// Run the timers due before `limit_ms` on the clock one per evaluation, so that the promise
    /// jobs each one queues run before the next (a microtask checkpoint, as in Firefox). The clock is
    /// real (task 8586b): before each timer the thread sleeps until it is due. Stops after `max`
    /// callbacks (a page polling with a short interval), or when no timer is left before the limit.
    /// Returns how many ran.
    pub fn run_timers_stepwise(&mut self, limit_ms: u32, max: usize) -> usize {
        let mut ran = 0;
        while ran < max {
            let next = self.eval_number("__mrt.nextTimerTime()", "driver");
            if next < 0.0 || next > limit_ms as f64 {
                break;
            }
            self.sleep_until(next);
            if self.eval_number(&format!("__mrt.runNextTimer({limit_ms})"), "driver") != 1.0 {
                break;
            }
            ran += 1;
        }
        ran
    }

    /// Sleep until `at` ms on the page's clock (no sooner than now: the clock may be past it).
    pub fn sleep_until(&mut self, at: f64) {
        loop {
            let now = self.eval_number("__mrt.clockNow()", "driver");
            if !(at > now) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs_f64(((at - now) / 1000.0).min(1.0)));
        }
    }

    /// A request of the runtime's own to the driver (not bridge.js's), and the reply line.
    pub fn bridge_raw(&mut self, req: &str) -> String {
        self.host.bridge_request(req)
    }

    /// Stage 6: send `__mrtBridge` requests to the driver on stdout and read replies on stdin.
    pub fn enable_bridge(&mut self) {
        self.host.bridge = true;
    }

    /// Load the bridge's JS side (glue/bridge.js) and point the page at `url`. Needs `enable_bridge`:
    /// it asks Firefox for the browser's identity and API names at once. A page opted in to
    /// checkpoints calls `checkpoint::prepare` right after this, before any page code.
    pub fn load_bridge(&mut self, url: &str) -> bool {
        let bridge: &str = &BRIDGE_PARTS.0;
        unsafe { mrt_js_set_window_script(self.js, 1, bridge.as_ptr() as *const c_char, bridge.len()) };
        self.bridge_url = Some(url.to_string());
        self.eval(bridge, "bridge.js") && self.eval(&format!("__mrt.setURL({})", js_string(url)), "driver")
    }

    /// Trim the DOM's arrays and drop the boxes of the last layout flush, as `finish_loading` does.
    pub fn trim(&mut self) {
        self.host.dom.shrink_to_fit();
        self.host.drop_layout_cache();
    }

    /// Layout flushes allowed before layout reads are answered from the last flush (see `Host`).
    pub fn set_max_flushes(&mut self, n: usize) {
        self.host.max_flushes = n;
    }

    /// (bridge calls, stale layout reads, layout panics)
    pub fn bridge_stats(&self) -> (usize, usize, usize) {
        (self.host.bridge_calls, self.host.stale_reads, self.host.layout_panics)
    }

    /// Layout threads running now, one per document with a layout (Host::layouts_live).
    pub fn layouts_live(&self) -> usize {
        self.host.layouts_live()
    }

    /// Layout threads started (Host::layout_threads).
    pub fn layout_threads(&self) -> usize {
        self.host.layout_threads
    }

    /// Drop the style data kept between flushes (the parsed sheets, GAPS B41, the rule tables and
    /// every element's style): computed results; the next flush styles the whole page.
    pub fn drop_kept_style(&mut self) {
        self.host.drop_kept_style();
    }

    /// Hibernate the layout of the page and of every frame document in this runtime (Host::hibernate):
    /// style data, frames, boxes and layout threads go; the DOM, the JS heap and the windows stay.
    /// The page is then a background tab (SPEC decision 22, prelude.js's `hide`): each document
    /// gets `visibilitychange` in a task and is hidden, animation frames wait, timeouts are throttled.
    pub fn hibernate(&mut self) {
        self.eval("__mrt.prepareTransitions()", "driver");
        self.host.hibernate();
        self.eval("__mrt.hide()", "driver");
    }

    /// The page shown again after `hibernate`: every document visible, its timeouts and animation
    /// frames as in a visible tab. Layout comes back at the next read, from scratch.
    pub fn wake(&mut self) {
        self.eval("__mrt.show()", "driver");
    }

    /// An HTTP viewer's viewport, synchronized before its first input is accepted.
    pub fn resize_viewport(&mut self, width: i32, height: i32) {
        if viewport() != (width, height) {
            self.host.resize_page(width, height);
            self.eval(&format!("__mrt.viewerViewport({width}, {height})"), "driver");
        }
    }

    /// Every document laid out (Host::flush_all): each one's boxes by element, by document.
    pub fn flush_all(&mut self) -> std::collections::BTreeMap<NodeId, std::collections::HashMap<NodeId, [f64; 8]>> {
        self.host.flush_all()
    }

    /// Whether a frame document's `resize` waits for the next refresh tick.
    pub fn resizes_pending(&self) -> bool {
        self.host.resizes_pending()
    }

    /// Run the page's inline classic scripts in document order, as the parser would have when it
    /// reached each one, except that the whole document is already there (DESIGN "Stage 3"); then
    /// its module scripts, in document order after the classic ones as Firefox defers them (async
    /// ones too: they are ready at once). External classic scripts are skipped (no loading here).
    pub fn run_scripts(&mut self, name: &str) -> ScriptRun {
        let mut run = ScriptRun::default();
        let mut modules = Vec::new();
        for (i, id) in script_elements(&self.host.dom).into_iter().enumerate() {
            let dom = &self.host.dom;
            let kind = dom.get_attribute_ns(id, "", "type").unwrap_or("").trim().to_ascii_lowercase();
            if kind == "module" {
                modules.push(id);
                continue;
            }
            let classic = matches!(kind.as_str(), "" | "text/javascript" | "application/javascript");
            if dom.get_attribute_ns(id, "", "src").is_some() || !classic {
                run.skipped += 1;
                continue;
            }
            let src = dom.text_content(id);
            self.eval(&src, &format!("{name}#script{i}"));
            run.run += 1;
        }
        for id in modules {
            // the element by its place among the document's scripts now (earlier scripts may have
            // added some)
            let Some(k) = script_elements(&self.host.dom).iter().position(|&s| s == id) else { continue };
            self.eval(&format!("__mrt.runModuleScript(document.querySelectorAll('script')[{k}])"), "driver");
            run.run += 1;
        }
        run
    }

    /// DOMContentLoaded and load, then the timers until `limit_ms` on the clock.
    /// Then the DOM's arrays are trimmed, as after parsing, and the boxes of the last layout flush are
    /// dropped (the page's own layout makes them again).
    pub fn finish_loading(&mut self, limit_ms: u32) {
        self.eval("__mrt.fireLoadEvents()", "driver");
        // one timer per task, each with its microtask checkpoint and rejection flush, as the event
        // loop runs them
        self.run_timers_stepwise(limit_ms, 50_000);
        self.host.dom.shrink_to_fit();
        self.host.drop_layout_cache();
    }

    /// Exceptions that reached the top (scripts, timers, listeners are caught and logged separately).
    pub fn errors(&self) -> usize {
        unsafe { mrt_js_errors(self.js) }
    }

    /// Heap bytes of the page's sessionStorage, which is page state (SPEC decision 14).
    pub fn session_storage_bytes(&self) -> usize {
        unsafe { mrt_js_session_storage_bytes(self.js) }
    }

    pub fn console(&self) -> &[String] {
        &self.host.console
    }

    /// Print console messages to stderr as they come.
    pub fn echo_console(&mut self, on: bool) {
        self.host.echo_console = on;
    }

    /// Layout flushes the script caused (offsetWidth and the others).
    pub fn flushes(&self) -> usize {
        self.host.flushes
    }

    /// Two full, non-shrinking GCs, as `bench/firefox_js.py` runs `windowUtils.garbageCollect()` twice
    /// before Firefox's report (see `mrt_js_gc`).
    /// The page's dedicated workers too (W5), as Gecko's memory-pressure GC reaches workers.
    pub fn gc(&mut self) {
        unsafe { mrt_js_gc(self.js) }
        self.host.workers.gc(false);
    }

    /// The page going idle, as Firefox's content process does once the user is inactive: a
    /// shrinking GC (the nursery to its minimum, script sources compressed on the helper threads).
    /// Returns the milliseconds spent waiting for the compressions.
    /// The page's dedicated workers go idle with it (W5); the longest wait is returned.
    pub fn idle_gc(&mut self) -> usize {
        let page = unsafe { mrt_js_idle_gc(self.js) };
        page.max(self.host.workers.gc(true))
    }

    /// One shrinking GC of the page and its dedicated workers, for a page in use that has been idle
    /// a while (realsite --interactive, GAPS A22): `idle_gc` without its wait for the source
    /// compressions.
    pub fn shrink_gc(&mut self) {
        unsafe { mrt_js_shrink_gc(self.js) }
        self.host.workers.shrink_gc();
    }

    /// The cached stencils of prelude.js, bridge.js and bridge.js's pieces dropped, as memory
    /// pressure drops a cache the next window compiles again (SPEC decision 14). Their bytes are
    /// `memory_detail`'s `js.malloc.window_stencils` while kept.
    pub fn drop_window_stencils(&mut self) {
        unsafe { mrt_js_drop_window_stencils(self.js) }
    }

    /// Each dedicated worker's JS runtime (W5): `{"config": {...}, "js": {...}}` with the same fields as
    /// `memory_detail`.
    pub fn workers_memory(&mut self) -> Vec<String> {
        self.host.workers.memory()
    }

    pub fn memory(&self) -> JsMemory {
        let mut m = JsMemory::default();
        unsafe { mrt_js_memory(self.js, &mut m) };
        m
    }

    /// The whole JS runtime's memory as a JSON object in bytes (`mrt_js_memory_detail`): malloc by
    /// owner, the GC chunks, the nursery and JIT code, and the page's realm and zone by category.
    pub fn memory_detail(&self) -> String {
        let mut buf = vec![0u8; 8192];
        let n = unsafe { mrt_js_memory_detail(self.js, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        if n >= buf.len() {
            buf = vec![0u8; n + 1];
            unsafe { mrt_js_memory_detail(self.js, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        }
        buf.truncate(n);
        String::from_utf8(buf).unwrap()
    }

    /// A frame's global, placed by Gecko's zone and compartment rule for an in-process frame of
    /// this page (`SelectZone`). Frames are not run yet (stage 6 phase 3); this exercises the rule.
    /// Returns the frame's index.
    pub fn new_frame_global(&mut self, frame: &GlobalOptions) -> Option<i32> {
        let raw = frame.raw();
        let i = unsafe { mrt_js_new_frame_global(self.js, &raw) };
        (i >= 0).then_some(i)
    }

    pub fn frame_global_relation(&self, i: i32) -> FrameGlobalRelation {
        let r = unsafe { mrt_js_frame_global_relation(self.js, i) };
        assert!(r >= 0, "no frame global {i}");
        FrameGlobalRelation {
            same_zone_as_page: r & 1 != 0,
            same_compartment_as_page: r & 2 != 0,
            secure_context: r & 4 != 0,
            same_compartment_as_earlier_frame: r & 8 != 0,
        }
    }

    /// The page's document is parsed by `parser` (its load's parser, the document's active parser
    /// until it is parsed), at its scripts' pace: `parse_step`.
    pub fn begin_parse(&mut self, parser: mrt_style::mrt_dom::DocumentParser) {
        self.host.parsers.insert(mrt_style::mrt_dom::DOCUMENT, (parser, false));
    }

    /// Parse the page's document on with its load's parser until it pops a `<script>`, which bridge.js
    /// then runs (or keeps, a deferred one): false once the document is parsed, or its parser was
    /// stopped (a document.open). The changes the parser makes are notified as a script's are
    /// (host.rs's ParserNotifier); what they start (custom element reactions, frames' windows, sheet
    /// loads) runs when the parser stops, before the script. A document.write of the script inserts
    /// its text at the parser's place and parses it then (prelude.js).
    pub fn parse_step(&mut self) -> bool {
        let doc = mrt_style::mrt_dom::DOCUMENT;
        let Some((mut parser, false)) = self.host.parsers.remove(&doc) else { return false };
        let mut notifier = host::ParserNotifier { host: &mut *self.host as *mut Host };
        let dom: *mut Dom = &mut self.host.dom;
        let script = parser.resume(unsafe { &mut *dom }, Some(&mut notifier));
        if script.is_some() {
            self.host.parsers.insert(doc, (parser, false));
        }
        unsafe { mrt_js_parser_stopped() };
        match script {
            Some(script) => {
                unsafe { mrt_js_parser_script(script) };
                true
            }
            None => false,
        }
    }

    pub fn dom(&self) -> &Dom {
        &self.host.dom
    }

    /// Move the DOM out to style and lay it out. Script must not run until `put_dom` gives it back.
    pub fn take_dom(&mut self) -> Dom {
        std::mem::take(&mut self.host.dom)
    }

    /// Give the DOM back (after hibernation, or a restore from bytes: node ids are unchanged, so the
    /// reflectors still point at the same nodes).
    pub fn put_dom(&mut self, dom: Dom) {
        self.host.dom = dom;
        self.host.drop_layout_cache();
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        unsafe { mrt_js_free(self.js) }
    }
}

/// The HTML `<script>` elements of the document, in tree order.
fn script_elements(dom: &Dom) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack = vec![DOCUMENT];
    while let Some(id) = stack.pop() {
        let n = dom.node(id);
        if n.kind == Kind::Element && n.ns == NS_HTML && dom.tag(id) == "script" {
            out.push(id);
        }
        let first = stack.len();
        stack.extend(dom.children(id));
        stack[first..].reverse();
    }
    out
}

/// `s` as a JS string literal.
pub fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// (task ecc1f) Whether this build's engine and glue have the heap image experiment
/// (js/experimental/HeapImage.h, found by build.rs).
pub fn heap_image_engine() -> bool {
    unsafe { mrt_js_heap_image_supported() != 0 }
}
