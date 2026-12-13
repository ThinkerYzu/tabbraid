//! Persistent page checkpoints: the opt-in entry point (tasks 797f5 and ed86e).
//!
//! [`save`] writes a paused page to a disk image and [`restore`] makes a page from one in a fresh
//! process. Nothing in the runtime calls them: an embedder opts in per page by calling [`prepare`]
//! right after making it, and a page that fails admission stays on the in-process hibernation path.
//!
//! The image carries the format, the type registry's version, the exact build (the GNU build IDs
//! of the executable and of SpiderMonkey), the profile it belongs to and a hash of the page's
//! bootstrap. Restore rejects any image whose header differs, and validates every record against
//! the [`REGISTRY`] and the limits below before it makes the page.
//!
//! A save walks the page realm from its roots: the global properties and global lexical bindings
//! the page added, the preserved node reflectors and the native listener's callback. It saves the
//! JS objects, script functions (their source text) and the scopes they close over as typed records,
//! and built-in objects as paths into the bootstrap (native function IDs). The registry decides, for
//! every embedding class a page can reach, whether a save keeps it, rebuilds it, or refuses the
//! page; a refusal names the class and the task that adds it.

use crate::Page;
use crate::mrt_style::mrt_dom::Dom;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The image's format name.
pub const FORMAT: &str = "tabbraid-checkpoint";
/// The image layout's version. Bump on any change to the header or the record encoding.
pub const FORMAT_VERSION: u64 = 4;
/// The [`REGISTRY`]'s version. Bump when a type ID, a policy or a record's fields change.
pub const REGISTRY_VERSION: u64 = 2;
/// The task that adds the JS classes and function forms the writer refuses.
pub const JS_TASK: &str = "a6bb2";

/// Bounds checked before anything is allocated for a record.
pub const MAX_IMAGE_BYTES: u64 = 16 << 20;
pub const MAX_RECORDS: usize = 65536;
/// Own properties of one object, entries of one collection.
pub const MAX_PROPERTIES: usize = 16384;
pub const MAX_ENTRIES: usize = 65536;
pub const MAX_NAME_BYTES: usize = 1024;
pub const MAX_STRING_BYTES: usize = 1 << 20;
pub const MAX_SOURCE_BYTES: usize = 1 << 20;
pub const MAX_BUFFER_BYTES: usize = 1 << 20;
pub const MAX_PROFILE_BYTES: usize = 128;
/// Bindings of one scope, scopes from a function to the global level, segments of a path.
pub const MAX_BINDINGS: usize = 1024;
pub const MAX_SCOPE_DEPTH: usize = 256;
pub const MAX_PATH: usize = 8;

const BOOTSTRAP: &str = include_str!("bootstrap.js");
const BASELINE: &str = include_str!("baseline.js");
const CAPTURE: &str = include_str!("capture.js");
const CHECK: &str = include_str!("check.js");
const RESTORE: &str = include_str!("restore.js");

/// Page globals the writer and loader define while they run; never page state.
const STAGING: &[&str] = &["checkpointReflectors", "checkpointListener", "checkpointNodes"];

/// The bootstrap state of a page, recorded by [`prepare`] before page code runs.
#[derive(Clone, Debug)]
pub struct Baseline {
    /// What baseline.js returned: global names, lexical names, symbol count, seed hashes.
    json: String,
    /// A hash of `json`. Pages made the same way by the same build have the same one.
    hash: String,
}

/// What a checkpoint does with a type the page can reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// A record codec saves each instance. A census count above what the codec saved refuses the
    /// page (the codec did not see them all).
    Save,
    /// Recreated by the destination runtime's bootstrap, so not saved. `bootstrap` is how many
    /// instances bootstrap makes; more refuse the page. `None`: runtime-owned, any count.
    Rebuild { bootstrap: Option<usize> },
    /// Not supported yet. The page is ineligible; the text names the state and the task that adds it.
    Reject(&'static str),
}

/// One registry entry: a type ID, the class name the GC census and the debugger report, and its policy.
#[derive(Clone, Copy, Debug)]
pub struct TypeEntry {
    pub id: u16,
    pub class: &'static str,
    /// An embedding class (a `JSClass` in `glue/`), checked against the whole runtime's census.
    /// Otherwise a JS built-in with a graph record codec, checked as the writer reaches it.
    pub native: bool,
    pub policy: Policy,
}

/// Record type IDs in the image.
pub mod types {
    pub const OBJECT: u16 = 1;
    pub const ARRAY_BUFFER: u16 = 2;
    /// A script function: source text, scope, own properties.
    pub const FUNCTION: u16 = 3;
    pub const NODE: u16 = 4;
    pub const LISTENER: u16 = 5;
    /// A scope a saved function closes over: its bindings and enclosing scope.
    pub const ENVIRONMENT: u16 = 6;
    pub const ARRAY: u16 = 7;
    pub const MAP: u16 = 8;
    pub const SET: u16 = 9;
    pub const WEAK_MAP: u16 = 10;
    pub const WEAK_SET: u16 = 11;
}

const fn entry(id: u16, class: &'static str, native: bool, policy: Policy) -> TypeEntry {
    TypeEntry { id, class, native, policy }
}

const fn reject(id: u16, class: &'static str, why: &'static str) -> TypeEntry {
    entry(id, class, true, Policy::Reject(why))
}

const fn rebuild(id: u16, class: &'static str, bootstrap: Option<usize>) -> TypeEntry {
    entry(id, class, true, Policy::Rebuild { bootstrap })
}

/// The type registry, version [`REGISTRY_VERSION`]. Covers each embedding class name (the 45
/// descriptors of the native state audit; ordinary and legacy reflectors share `Node`) and the JS
/// built-ins with a record codec. A test checks it against the `JSClass` definitions in `glue/`.
/// The writer refuses any other JS class by name, with [`JS_TASK`].
pub const REGISTRY: &[TypeEntry] = &[
    // JS built-ins and scopes the graph writer saves
    entry(types::OBJECT, "Object", false, Policy::Save),
    entry(types::ARRAY_BUFFER, "ArrayBuffer", false, Policy::Save),
    entry(types::FUNCTION, "Function", false, Policy::Save),
    entry(types::ENVIRONMENT, "Environment", false, Policy::Save),
    entry(types::ARRAY, "Array", false, Policy::Save),
    entry(types::MAP, "Map", false, Policy::Save),
    entry(types::SET, "Set", false, Policy::Save),
    entry(types::WEAK_MAP, "WeakMap", false, Policy::Save),
    entry(types::WEAK_SET, "WeakSet", false, Policy::Save),
    // Ordinary reflectors: preserved ones and those the graph reaches are saved node records; the
    // others are made again by lookup. A legacy proxy reflector is refused by the writer.
    entry(types::NODE, "Node", true, Policy::Save),
    entry(types::LISTENER, "ListenerList", true, Policy::Save),
    // The page realm's bootstrap
    rebuild(16, "Window", Some(1)),
    // The census names the WindowProxy apart from the class it shares with scripted proxies.
    rebuild(17, "WindowProxy", Some(1)),
    reject(58, "Proxy", "scripted Proxy (task a6bb2)"),
    // A page-compartment wrapper of another realm's object. The census counts the writer's
    // debugger realm apart and refuses frames and workers, so one here is unexpected.
    reject(59, "CrossCompartmentWrapper", "cross-realm reference (task 5da5c)"),
    rebuild(18, "RealmBindings", Some(1)),
    // Defined names refuse the page in the native census (custom-elements).
    rebuild(19, "CustomElementRegistry", Some(1)),
    // The writer's own debugger realm: holds no page state.
    rebuild(20, "MrtDebuggerGlobal", None),
    reject(21, "MrtFramePolicyGlobal", "frame policy realm (task 5da5c)"),
    reject(22, "DedicatedWorkerGlobalScope", "worker (task 5da5c)"),
    reject(23, "SharedWorkerGlobalScope", "shared worker (task 5da5c)"),
    // Reflectors, bindings and events (task 4d3d8)
    reject(24, "Attr", "Attr (task 4d3d8)"),
    reject(25, "DOMImplementation", "DOMImplementation (task 4d3d8)"),
    reject(26, "DOMParser", "DOMParser (task 4d3d8)"),
    reject(27, "XMLSerializer", "XMLSerializer (task 4d3d8)"),
    reject(28, "ValidityState", "ValidityState (task 4d3d8)"),
    reject(29, "EventTarget", "EventTarget (task 4d3d8)"),
    reject(30, "Event", "Event (task 4d3d8)"),
    reject(31, "DevicePart", "DevicePart (task 4d3d8)"),
    reject(32, "DOMExceptionState", "DOMException (task 4d3d8)"),
    // Collections and CSS declarations (task 0f662)
    reject(33, "NodeList", "NodeList (task 0f662)"),
    reject(34, "HTMLCollection", "HTMLCollection (task 0f662)"),
    reject(35, "HTMLFormControlsCollection", "HTMLFormControlsCollection (task 0f662)"),
    reject(36, "RadioNodeList", "RadioNodeList (task 0f662)"),
    reject(37, "HTMLOptionsCollection", "HTMLOptionsCollection (task 0f662)"),
    reject(38, "StyleSheetList", "StyleSheetList (task 0f662)"),
    reject(39, "DOMTokenList", "DOMTokenList (task 0f662)"),
    reject(40, "DOMStringMap", "DOMStringMap (task 0f662)"),
    reject(41, "HTMLAllCollection", "HTMLAllCollection (task 0f662)"),
    reject(42, "NamedNodeMap", "NamedNodeMap (task 0f662)"),
    reject(43, "CSSStyleProperties", "CSSStyleProperties (task 0f662)"),
    // Ranges, traversal, selection and XML queries (task 67c73)
    reject(44, "Range", "Range (task 67c73)"),
    reject(45, "StaticRange", "StaticRange (task 67c73)"),
    reject(46, "Selection", "Selection (task 67c73)"),
    reject(47, "NodeIterator", "NodeIterator (task 67c73)"),
    reject(48, "TreeWalker", "TreeWalker (task 67c73)"),
    reject(49, "XPathEvaluator", "XPathEvaluator (task 67c73)"),
    reject(50, "XPathExpression", "XPathExpression (task 67c73)"),
    reject(51, "XPathResult", "XPathResult (task 67c73)"),
    reject(52, "XSLTProcessor", "XSLTProcessor (task 67c73)"),
    // Scheduled work, observers, abort graphs and codecs (task e39c6)
    reject(53, "MutationObserver", "MutationObserver (task e39c6)"),
    reject(54, "MutationRecord", "MutationRecord (task e39c6)"),
    reject(55, "AbortSignal", "AbortSignal (task e39c6)"),
    reject(56, "AbortController", "AbortController (task e39c6)"),
    reject(57, "CompressionAlgorithms", "compression stream (task e39c6)"),
];

/// The registry entry for `class`, if any.
pub fn registry_entry(class: &str) -> Option<&'static TypeEntry> {
    REGISTRY.iter().find(|entry| entry.class == class)
}

/// Where a save stops early, for lifecycle tests.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// Fail after writing the temporary image, before publication.
    FailBeforePublish,
    /// End the process without cleanup after writing the temporary image, before publication.
    ExitBeforePublish,
}

/// What a save or restore needs from the embedder.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The profile the page belongs to. An image restores only into the same profile.
    pub profile: String,
    #[doc(hidden)]
    pub fault: Fault,
}

/// Why a save or restore failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The page holds state the registry cannot save. Nothing was written; the page keeps running.
    Ineligible(String),
    /// The save failed while writing. The published image, if any, is unchanged.
    Write(String),
    /// The image cannot be restored. No page was made, or the partial one was discarded.
    Rejected(&'static str),
    /// The process cannot identify its own build, so it can neither write nor trust an image.
    NoBuildId,
}

impl Error {
    /// A short reason, as tests and logs print it.
    pub fn reason(&self) -> String {
        match self {
            Error::Ineligible(why) | Error::Write(why) => why.clone(),
            Error::Rejected(why) => (*why).to_string(),
            Error::NoBuildId => "no build ID".into(),
        }
    }
}

/// What a successful save wrote.
#[derive(Clone, Copy, Debug)]
pub struct SaveReport {
    pub bytes: usize,
    pub records: usize,
}

/// The exact build: hex GNU build IDs of the executable and of the loaded SpiderMonkey library,
/// `exe:<id>;mozjs:<id>`. Read once from the loaded program headers; the linker computed them.
pub fn build_id() -> Result<String, Error> {
    static ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ID.get_or_init(read_build_ids).clone().ok_or(Error::NoBuildId)
}

fn read_build_ids() -> Option<String> {
    struct Found {
        exe: Option<String>,
        mozjs: Option<String>,
    }
    unsafe extern "C" fn each(info: *mut libc::dl_phdr_info, _: libc::size_t, data: *mut libc::c_void) -> i32 {
        let info = unsafe { &*info };
        let found = unsafe { &mut *(data as *mut Found) };
        let name = if info.dlpi_name.is_null() {
            &[][..]
        } else {
            unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }.to_bytes()
        };
        // The first object is the executable, with an empty name.
        let slot = if found.exe.is_none() && name.is_empty() {
            &mut found.exe
        } else if found.mozjs.is_none()
            && name
                .rsplit(|&b| b == b'/')
                .next()
                .is_some_and(|file| file.starts_with(b"libmozjs-") && file.ends_with(b".so"))
        {
            &mut found.mozjs
        } else {
            return 0;
        };
        let headers = unsafe { std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize) };
        for header in headers.iter().filter(|h| h.p_type == libc::PT_NOTE) {
            let start = (info.dlpi_addr as usize).wrapping_add(header.p_vaddr as usize);
            let notes = unsafe { std::slice::from_raw_parts(start as *const u8, header.p_memsz as usize) };
            if let Some(id) = gnu_build_id(notes) {
                *slot = Some(id);
                break;
            }
        }
        0
    }
    let mut found = Found { exe: None, mozjs: None };
    unsafe { libc::dl_iterate_phdr(Some(each), &mut found as *mut Found as *mut libc::c_void) };
    Some(format!("exe:{};mozjs:{}", found.exe?, found.mozjs?))
}

/// The NT_GNU_BUILD_ID descriptor in an ELF note segment, as hex.
fn gnu_build_id(mut notes: &[u8]) -> Option<String> {
    const NT_GNU_BUILD_ID: u32 = 3;
    let align = |n: usize| (n + 3) & !3;
    while notes.len() >= 12 {
        let word = |i: usize| u32::from_ne_bytes(notes[i..i + 4].try_into().unwrap());
        let (namesz, descsz, kind) = (word(0) as usize, word(4) as usize, word(8));
        let desc = 12 + align(namesz);
        let end = desc.checked_add(align(descsz))?;
        if notes.len() < desc + descsz {
            return None;
        }
        if kind == NT_GNU_BUILD_ID && &notes[12..12 + namesz] == b"GNU\0" && descsz > 0 {
            return Some(notes[desc..desc + descsz].iter().map(|b| format!("{b:02x}")).collect());
        }
        notes = notes.get(end..)?;
    }
    None
}

fn check_profile(profile: &str) -> bool {
    !profile.is_empty() && profile.len() <= MAX_PROFILE_BYTES
}

/// FNV-1a, 64 bits, as hex: a stable hash for comparing bootstraps across processes.
fn hash(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        h = (h ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Run `script` (a JS expression) in a fresh debugger realm whose `target` is the page global;
/// its result as text.
fn debugger_eval(page: &mut Page, script: &str, filename: &str) -> String {
    let literal = serde_json::to_string(script).unwrap();
    page.eval_string(&format!("__mrtDebuggerEval({literal})"), filename)
}

/// Record `page`'s bootstrap state, which [`save`] compares the page against and the image
/// carries. Call it after making the page and before any page code runs; a page saved without
/// it is refused. Costs a walk of the built-ins (about 10 ms).
pub fn prepare(page: &mut Page) -> Result<(), Error> {
    let json = debugger_eval(page, &format!("({BASELINE})({BOOTSTRAP})"), "checkpoint-prepare");
    let parsed: Value = serde_json::from_str(&json).map_err(|_| Error::Ineligible("bootstrap baseline failed".into()))?;
    if !parsed["names"].is_array() || !parsed["hashes"].is_object() {
        return Err(Error::Ineligible("bootstrap baseline failed".into()));
    }
    let hash = hash(&json);
    page.checkpoint_baseline = Some(Baseline { json, hash });
    // The walk's debugger realm is garbage now; without a GC it stays for the page's lifetime.
    page.gc();
    Ok(())
}

/// What the writer needs: record type IDs, limits, staging names, the preserved reflectors and
/// the native listener record.
fn writer_spec(preserved: &[u32], listener: Option<&crate::CheckpointFixtureListener>) -> Value {
    json!({
        "types": record_types(),
        "limits": {
            "records": MAX_RECORDS,
            "properties": MAX_PROPERTIES,
            "entries": MAX_ENTRIES,
            "name": MAX_NAME_BYTES,
            "string": MAX_STRING_BYTES,
            "strings": MAX_IMAGE_BYTES,
            "source": MAX_SOURCE_BYTES,
            "buffer": MAX_BUFFER_BYTES,
            "bindings": MAX_BINDINGS,
        },
        "task": JS_TASK,
        "staging": STAGING,
        "preserved": preserved,
        "listener": listener.map(|entry| json!({
            "node": entry.node, "flags": entry.flags, "id": entry.id, "nextId": entry.next_id,
        })),
    })
}

fn record_types() -> Value {
    json!({
        "object": types::OBJECT,
        "buffer": types::ARRAY_BUFFER,
        "function": types::FUNCTION,
        "node": types::NODE,
        "listener": types::LISTENER,
        "environment": types::ENVIRONMENT,
        "array": types::ARRAY,
        "map": types::MAP,
        "set": types::SET,
        "weakmap": types::WEAK_MAP,
        "weakset": types::WEAK_SET,
    })
}

/// The temporary image a save writes before publishing it at `path`.
pub fn temporary(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Publish a complete image at `path`, or leave whatever was published there unchanged.
///
/// Writes and syncs a temporary file in the same directory, renames it over `path`, and syncs
/// the directory, so a reader of `path` sees the old image or the new one. On a failed save the
/// temporary file is removed.
fn publish(path: &Path, bytes: &[u8], fault: Fault) -> Result<(), Error> {
    let tmp = temporary(path);
    let fail = |err: std::io::Error| {
        let _ = std::fs::remove_file(&tmp);
        Error::Write(err.to_string())
    };
    let mut file = std::fs::File::create(&tmp).map_err(fail)?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(fail)?;
    drop(file);
    match fault {
        Fault::None => {}
        Fault::FailBeforePublish => {
            let _ = std::fs::remove_file(&tmp);
            return Err(Error::Write("save failed before publication".into()));
        }
        // No destructors, no engine shutdown, no atexit handlers: as if the process were killed.
        Fault::ExitBeforePublish => unsafe { libc::_exit(86) },
    }
    std::fs::rename(&tmp, path).map_err(fail)?;
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(|err| Error::Write(err.to_string()))
}

/// The per-class counts of the page's GC census (`JSObject/<class>\t<count>` lines).
fn census_counts(report: &str) -> Vec<(&str, usize)> {
    report
        .lines()
        .filter_map(|line| {
            let (key, count) = line.split_once('\t')?;
            Some((key.strip_prefix("JSObject/")?, count.parse().ok()?))
        })
        .collect()
}

/// Refuse the page if the census holds an embedding class the registry rejects or bounds below
/// its count. `saved` is how many instances of each Save class the writer recorded.
fn admit(counts: &[(&str, usize)], saved: impl Fn(&str) -> Option<usize>) -> Result<(), Error> {
    for &(class, count) in counts {
        let Some(entry) = registry_entry(class).filter(|entry| entry.native) else {
            continue;
        };
        let limit = match entry.policy {
            Policy::Reject(why) => return Err(Error::Ineligible(format!("unsupported native state: {why}"))),
            Policy::Rebuild { bootstrap } => bootstrap,
            Policy::Save => saved(class),
        };
        if limit.is_some_and(|limit| count > limit) {
            return Err(Error::Ineligible(format!(
                "unsupported native state: {count} {class} objects, {} saved or rebuilt",
                limit.unwrap()
            )));
        }
    }
    Ok(())
}

/// Save `page` to `path` (opt-in; the page's embedder decides when).
///
/// Call it with the page paused at a task boundary, on a page [`prepare`]d when it was made. On
/// success the image is published and the caller may retire the page. On any error the page keeps
/// running unchanged, nothing new is published, and an image already at `path` is left as it was.
/// An [`Error::Ineligible`] page can still hibernate in process.
pub fn save(page: &mut Page, path: &Path, config: &Config) -> Result<SaveReport, Error> {
    if !check_profile(&config.profile) {
        return Err(Error::Ineligible("invalid profile ID".into()));
    }
    let build = build_id()?;
    let baseline = page.checkpoint_baseline.clone().ok_or(Error::Ineligible("no bootstrap baseline".into()))?;
    // A temporary image is never read. One left by an interrupted save is discarded.
    let _ = std::fs::remove_file(temporary(path));

    // Collect first: garbage is not page state, and an earlier capture's debugger leaves debug
    // environment proxies in the page compartment until a GC (they would count as Proxy objects).
    page.gc();
    // Native admission: task boundary, no scheduled work, no other realm, parser or bridge, and
    // no embedding class the registry rejects. The census evicts the nursery.
    let census = page.checkpoint_fixture_census().map_err(Error::Ineligible)?;
    let counts = census_counts(&census);
    // The native listener record saves one list; the census may hold no more.
    let listener = page.checkpoint_stage_listener();
    let lists = usize::from(listener.is_some());
    if let Err(error) = admit(&counts, |class| match class {
        "Node" => None,
        "ListenerList" => Some(lists),
        _ => Some(0),
    }) {
        page.eval("delete globalThis.checkpointListener;", "checkpoint-capture");
        return Err(error);
    }

    // The JS realm walk, through the debugger. The native hooks stage the listener's callback and
    // the live reflectors by node ID; page code never runs while they are defined.
    let preserved = page.checkpoint_preserved_nodes();
    if !page.checkpoint_stage_reflectors() {
        page.eval("delete globalThis.checkpointListener;", "checkpoint-capture");
        return Err(Error::Ineligible("reflectors could not be staged".into()));
    }
    let capture = format!(
        "({CAPTURE})({}, {}, {BOOTSTRAP})",
        writer_spec(&preserved, listener.as_ref()),
        baseline.json
    );
    let result = debugger_eval(page, &capture, "checkpoint-capture");
    page.eval("delete globalThis.checkpointReflectors; delete globalThis.checkpointListener;", "checkpoint-capture");
    let result: Value =
        serde_json::from_str(&result).map_err(|_| Error::Ineligible("JS graph capture failed".into()))?;
    if let Some(error) = result["error"].as_str() {
        return Err(Error::Ineligible(format!("unsupported JS state: {error}")));
    }

    let graph = &result["graph"];
    let records = graph["records"].as_array().map_or(0, Vec::len);

    let image = json!({
        "format": FORMAT,
        "version": FORMAT_VERSION,
        "registry": REGISTRY_VERSION,
        "build": build,
        "profile": config.profile,
        "bootstrap": {
            "base": baseline.hash,
            "lazy": result["bootstrap"]["lazy"],
            "hashes": result["bootstrap"]["hashes"],
        },
        "graph": graph,
        "arena": page.dom().to_bytes(),
    });
    let bytes = serde_json::to_vec(&image).unwrap();
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Error::Ineligible("image too large".into()));
    }
    publish(path, &bytes, config.fault)?;
    Ok(SaveReport { bytes: bytes.len(), records })
}

/// A validated image, ready to allocate.
struct Image {
    dom: Dom,
    /// The bootstrap hash, interfaces resolved after the baseline and their hashes.
    base: String,
    lazy: Value,
    hashes: Value,
    /// The validated graph, as a JS string literal of its JSON.
    graph: String,
    /// Node IDs of the node records, in record order.
    nodes: Vec<u32>,
    /// Names of the global lexical bindings, to declare before the graph is made.
    lexicals: Vec<String>,
    /// The function sources, for the parse check.
    sources: Vec<String>,
    listener: Option<crate::CheckpointFixtureListener>,
}

/// Restore the page saved at `path` (opt-in; in a fresh process, or any process of the same build).
///
/// Reads at most [`MAX_IMAGE_BYTES`], checks the header against this build, the registry and
/// `config.profile`, and validates every record before making the page. Then records the new page's
/// baseline as [`prepare`] does and checks its bootstrap against the image's, makes the records, resolves references and
/// scopes, attaches native records and defines the page's globals. On an error no page exists any
/// more; no page code ran. The restored page can be saved again.
pub fn restore(path: &Path, config: &Config) -> Result<Page, Error> {
    let image = open(path, config)?;
    let mut page = Page::new(image.dom);
    // The new page's baseline and the image check share one debugger realm.
    let script = format!(
        "(() => {{ const baseline = ({BASELINE})({BOOTSTRAP}); \
         return JSON.stringify({{baseline, check: ({CHECK})({BOOTSTRAP}, JSON.parse(baseline), {}, {}, {})}}); }})()",
        image.lazy,
        image.hashes,
        json!(image.sources)
    );
    let result: Value = serde_json::from_str(&debugger_eval(&mut page, &script, "checkpoint-check"))
        .map_err(|_| Error::Rejected("incompatible bootstrap"))?;
    let json = result["baseline"].as_str().ok_or(Error::Rejected("incompatible bootstrap"))?.to_string();
    let baseline = Baseline { hash: hash(&json), json };
    if baseline.hash != image.base {
        return Err(Error::Rejected("incompatible bootstrap"));
    }
    match result["check"].as_str() {
        Some("ok") => {}
        Some("source") => return Err(Error::Rejected("invalid function source")),
        _ => return Err(Error::Rejected("incompatible bootstrap")),
    }
    page.checkpoint_baseline = Some(baseline);
    if !page.checkpoint_stage_nodes(&image.nodes) {
        return Err(Error::Rejected("invalid node record"));
    }
    if !image.lexicals.is_empty() && !page.eval(&format!("let {};", image.lexicals.join(", ")), "checkpoint-restore") {
        return Err(Error::Rejected("invalid graph"));
    }
    let script = format!("({RESTORE})(JSON.parse({}), {});", image.graph, record_types());
    if !page.eval(&script, "checkpoint-restore") {
        return Err(Error::Rejected("invalid graph"));
    }
    if let Some(record) = image.listener {
        if !page.checkpoint_fixture_restore_listener(record) {
            return Err(Error::Rejected("invalid native listener"));
        }
    }
    // The check's debugger realm and the loader's program are garbage.
    page.gc();
    Ok(page)
}

/// Read and validate the image at `path`. No page exists yet.
fn open(path: &Path, config: &Config) -> Result<Image, Error> {
    use Error::Rejected;
    if !check_profile(&config.profile) {
        return Err(Rejected("invalid profile ID"));
    }
    let build = build_id()?;
    let mut input = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| Rejected("open failed"))?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut input)
        .map_err(|_| Rejected("read failed"))?;
    if input.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Rejected("image too large"));
    }
    let image: Value = serde_json::from_slice(&input).map_err(|_| Rejected("invalid image"))?;
    if image["format"].as_str() != Some(FORMAT) || image["version"].as_u64() != Some(FORMAT_VERSION) {
        return Err(Rejected("incompatible format"));
    }
    if image["registry"].as_u64() != Some(REGISTRY_VERSION) {
        return Err(Rejected("incompatible type registry"));
    }
    if image["build"].as_str() != Some(build.as_str()) {
        return Err(Rejected("incompatible build"));
    }
    if image["profile"].as_str() != Some(config.profile.as_str()) {
        return Err(Rejected("other profile"));
    }
    let bootstrap = &image["bootstrap"];
    let base = bootstrap["base"].as_str().ok_or(Rejected("incompatible bootstrap"))?.to_string();
    let lazy = bootstrap["lazy"].as_array().ok_or(Rejected("incompatible bootstrap"))?;
    let hashes = bootstrap["hashes"].as_object().ok_or(Rejected("incompatible bootstrap"))?;
    if lazy.len() > MAX_PROPERTIES
        || hashes.len() != lazy.len()
        || !lazy.iter().all(|name| {
            name.as_str().is_some_and(|name| name.len() <= MAX_NAME_BYTES && hashes.get(name).is_some_and(Value::is_string))
        })
    {
        return Err(Rejected("incompatible bootstrap"));
    }
    let graph = &image["graph"];
    let checked = validate_graph(graph)?;
    let bytes: Vec<u8> =
        serde_json::from_value(image["arena"].clone()).map_err(|_| Rejected("invalid DOM arena"))?;
    // Cap the arena's header counts by its size before the shared decoder allocates.
    let counts = bytes.get(8..32).ok_or(Rejected("invalid DOM arena"))?;
    if counts.chunks_exact(4).any(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize > bytes.len()) {
        return Err(Rejected("invalid DOM arena"));
    }
    let dom = Dom::from_bytes(&bytes).ok_or(Rejected("invalid DOM arena"))?;
    let graph = serde_json::to_string(graph).unwrap();
    Ok(Image {
        dom,
        base,
        lazy: Value::Array(lazy.clone()),
        hashes: Value::Object(hashes.clone()),
        graph: serde_json::to_string(&graph).unwrap(),
        nodes: checked.nodes,
        lexicals: checked.lexicals,
        sources: checked.sources,
        listener: checked.listener,
    })
}

/// What [`validate_graph`] found.
struct Checked {
    nodes: Vec<u32>,
    lexicals: Vec<String>,
    sources: Vec<String>,
    listener: Option<crate::CheckpointFixtureListener>,
}

/// Reserved words and names a restored scope may not declare.
const RESERVED: &[&str] = &[
    "arguments", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default",
    "delete", "do", "else", "enum", "eval", "export", "extends", "false", "finally", "for", "function", "if",
    "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "package", "private",
    "protected", "public", "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof",
    "undefined", "var", "void", "while", "with", "yield",
];

/// A binding name the loader can declare with `let` in generated code: an ASCII identifier, not
/// reserved, not the loader's own.
fn binding_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !RESERVED.contains(&name)
        && !name.starts_with("$mrtCheckpoint")
}

/// Check every record's type, fields, bounds and typed references, the scope tree, and the
/// globals, lexical bindings and listener. The JS loader relies on these checks.
fn validate_graph(graph: &Value) -> Result<Checked, Error> {
    use Error::Rejected;
    let invalid = || Rejected("invalid graph");
    let records = graph["records"].as_array().ok_or_else(invalid)?;
    let count = records.len();
    if count > MAX_RECORDS {
        return Err(invalid());
    }
    let types_of: Vec<u16> = records
        .iter()
        .map(|record| record["type"].as_u64().and_then(|t| u16::try_from(t).ok()).unwrap_or(0))
        .collect();
    let object_type = |t: u16| !matches!(t, types::ENVIRONMENT | types::LISTENER | 0);
    // A reference: an index in range whose record has one of `allowed` types.
    let reference = |value: &Value, allowed: &dyn Fn(u16) -> bool| -> Result<usize, Error> {
        let id = value.as_u64().map(|id| id as usize).filter(|&id| id < count).ok_or_else(invalid)?;
        if allowed(types_of[id]) { Ok(id) } else { Err(invalid()) }
    };
    let path = |value: &Value| -> bool {
        let Some(segments) = value.as_array().filter(|s| !s.is_empty() && s.len() <= MAX_PATH) else { return false };
        segments[0].as_str().is_some_and(|s| s.len() <= MAX_NAME_BYTES)
            && segments[1..].iter().all(|segment| match segment {
                Value::String(s) => s.len() <= MAX_NAME_BYTES,
                Value::Array(pair) => {
                    pair.len() == 2
                        && matches!(pair[0].as_str(), Some("get" | "set"))
                        && pair[1].as_str().is_some_and(|s| s.len() <= MAX_NAME_BYTES)
                }
                _ => false,
            })
    };
    // A value: ["u"], ["z"], ["b", bool], ["n", number or special], ["s", text], ["r", object
    // record], ["i", path]. With `object`, only a record reference or a path.
    let value = |v: &Value, object: bool| -> Result<(), Error> {
        let v = v.as_array().ok_or_else(invalid)?;
        let ok = match (v.first().and_then(Value::as_str), v.len()) {
            (Some("r"), 2) => return reference(&v[1], &object_type).map(|_| ()),
            (Some("i"), 2) => path(&v[1]),
            _ if object => false,
            (Some("u" | "z"), 1) => true,
            (Some("b"), 2) => v[1].is_boolean(),
            (Some("n"), 2) => v[1].is_number() || matches!(v[1].as_str(), Some("NaN" | "Infinity" | "-Infinity" | "-0")),
            (Some("s"), 2) => v[1].as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES),
            _ => false,
        };
        if ok { Ok(()) } else { Err(invalid()) }
    };
    let prototype = |v: &Value| -> Result<(), Error> {
        if v.as_array().is_some_and(|v| v.len() == 1 && v[0] == "z") { Ok(()) } else { value(v, true) }
    };
    // Own properties: [key, "d", value, flags] or [key, "a", getter, setter, flags], keys unique.
    let properties = |props: &Value| -> Result<(), Error> {
        let props = props.as_array().filter(|p| p.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
        let mut keys = HashSet::new();
        for prop in props {
            let prop = prop.as_array().ok_or_else(invalid)?;
            let key = prop.first().and_then(Value::as_str).filter(|k| k.len() <= MAX_NAME_BYTES).ok_or_else(invalid)?;
            if !keys.insert(key) {
                return Err(invalid());
            }
            let flags = |v: &Value, max: u64| v.as_u64().filter(|&f| f <= max).ok_or_else(invalid);
            match (prop.get(1).and_then(Value::as_str), prop.len()) {
                (Some("d"), 4) => {
                    value(&prop[2], false)?;
                    flags(&prop[3], 7)?;
                }
                (Some("a"), 5) => {
                    for accessor in &prop[2..4] {
                        if !accessor.as_array().is_some_and(|a| a.len() == 1 && a[0] == "u") {
                            value(accessor, true)?;
                        }
                    }
                    flags(&prop[4], 6)?;
                }
                _ => return Err(invalid()),
            }
        }
        Ok(())
    };

    let mut nodes = Vec::new();
    let mut seen_nodes = HashSet::new();
    let mut sources = Vec::new();
    let mut strict_of = HashMap::new();
    for (id, record) in records.iter().enumerate() {
        let kind = types_of[id];
        let with_object = |record: &Value| -> Result<(), Error> {
            prototype(&record["proto"])?;
            if !record["extensible"].is_boolean() {
                return Err(invalid());
            }
            properties(&record["props"])
        };
        match kind {
            types::OBJECT | types::ARRAY => with_object(record)?,
            types::NODE => {
                let node = record["node"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n != 0);
                let node = node.ok_or(Rejected("invalid node record"))?;
                if !seen_nodes.insert(node) {
                    return Err(Rejected("invalid node record"));
                }
                nodes.push(node);
                properties(&record["props"])?;
            }
            types::ARRAY_BUFFER => {
                let bytes = record["bytes"].as_array().ok_or_else(invalid)?;
                if bytes.len() > MAX_BUFFER_BYTES || !bytes.iter().all(|b| b.as_u64().is_some_and(|b| b <= 255)) {
                    return Err(invalid());
                }
            }
            types::FUNCTION => {
                with_object(record)?;
                let source = record["source"].as_str().filter(|s| s.len() <= MAX_SOURCE_BYTES).ok_or_else(invalid)?;
                sources.push(source.to_string());
                let strict = record["strict"].as_bool().ok_or_else(invalid)?;
                if !record["env"].is_null() {
                    let env = reference(&record["env"], &|t| t == types::ENVIRONMENT)?;
                    if records[env]["strict"].as_bool() != Some(strict) {
                        return Err(invalid());
                    }
                }
            }
            types::ENVIRONMENT => {
                let strict = record["strict"].as_bool().ok_or_else(invalid)?;
                strict_of.insert(id, strict);
                if !record["parent"].is_null() {
                    let parent = reference(&record["parent"], &|t| t == types::ENVIRONMENT)?;
                    // Strictness only grows inward.
                    if records[parent]["strict"].as_bool() == Some(true) && !strict {
                        return Err(invalid());
                    }
                }
                let bindings = record["bindings"].as_array().filter(|b| b.len() <= MAX_BINDINGS).ok_or_else(invalid)?;
                let mut names = HashSet::new();
                for binding in bindings {
                    let pair = binding.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
                    let name = pair[0].as_str().filter(|n| binding_name(n)).ok_or_else(invalid)?;
                    if !names.insert(name) {
                        return Err(invalid());
                    }
                    if !pair[1].is_null() {
                        value(&pair[1], false)?;
                    }
                }
            }
            types::MAP | types::SET | types::WEAK_MAP | types::WEAK_SET => {
                with_object(record)?;
                let entries = record["entries"].as_array().filter(|e| e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                for item in entries {
                    match kind {
                        types::MAP | types::WEAK_MAP => {
                            let pair = item.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
                            value(&pair[0], kind == types::WEAK_MAP)?;
                            value(&pair[1], false)?;
                        }
                        _ => value(item, kind == types::WEAK_SET)?,
                    }
                }
            }
            _ => return Err(Rejected("unknown record type")),
        }
    }
    // Every scope reaches the global level within the depth bound: no cycles.
    for &start in strict_of.keys() {
        let mut at = start;
        let mut depth = 0;
        while let Some(parent) = records[at]["parent"].as_u64() {
            at = parent as usize;
            depth += 1;
            if depth > MAX_SCOPE_DEPTH {
                return Err(invalid());
            }
        }
    }

    // Globals: own properties of the window; lexical bindings: declared names.
    let globals = graph["globals"].as_array().ok_or_else(invalid)?;
    properties(&graph["globals"])?;
    if globals.iter().any(|g| STAGING.contains(&g[0].as_str().unwrap_or_default())) {
        return Err(invalid());
    }
    let lexicals = graph["lexicals"].as_array().filter(|l| l.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
    let mut lexical_names = Vec::new();
    for binding in lexicals {
        let pair = binding.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
        let name = pair[0].as_str().filter(|n| binding_name(n)).ok_or_else(invalid)?;
        if lexical_names.iter().any(|n| n == name) {
            return Err(invalid());
        }
        value(&pair[1], false)?;
        lexical_names.push(name.to_string());
    }

    let listener = &graph["listener"];
    if listener.is_null() {
        return Ok(Checked { nodes, lexicals: lexical_names, sources, listener: None });
    }
    if listener["type"] != types::LISTENER || listener["incumbent"] != "page-window" || listener["eventType"] != "click" {
        return Err(Rejected("invalid native listener"));
    }
    let target = reference(&listener["target"], &|t| t == types::NODE)?;
    reference(&listener["callback"], &|t| t == types::FUNCTION)?;
    let field = |name: &str| {
        listener[name].as_u64().and_then(|value| u32::try_from(value).ok()).ok_or(Rejected("invalid native listener"))
    };
    let record = crate::CheckpointFixtureListener {
        node: field("node")?,
        flags: field("flags")?,
        id: field("id")?,
        next_id: field("nextId")?,
    };
    if records[target]["node"].as_u64() != Some(u64::from(record.node)) {
        return Err(Rejected("invalid native listener"));
    }
    Ok(Checked { nodes, lexicals: lexical_names, sources, listener: Some(record) })
}
