//! Persistent page checkpoints: the opt-in entry point (task 797f5).
//!
//! [`save`] writes a paused page to a disk image and [`restore`] makes a page from one in a fresh
//! process. Nothing in the runtime calls them: an embedder opts in per page, and a page that fails
//! admission stays on the in-process hibernation path.
//!
//! The image carries the format, the type registry's version, the exact build (the GNU build IDs
//! of the executable and of SpiderMonkey) and the profile it belongs to. Restore rejects any image
//! whose header differs, and validates every record against the [`REGISTRY`] and the limits below
//! before it makes the page.
//!
//! What a save captures is still the controlled fixture's scope: the JS graph rooted at
//! [`ROOT`], registered closures, ordinary node reflectors with the DOM arena, and the root node's
//! single native click listener. The registry decides, for every embedding class a page can reach,
//! whether a save keeps it, rebuilds it, or refuses the page; a refusal names the class.

use crate::Page;
use crate::mrt_style::mrt_dom::Dom;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The image's format name.
pub const FORMAT: &str = "tabbraid-checkpoint";
/// The image layout's version. Bump on any change to the header or the record encoding.
pub const FORMAT_VERSION: u64 = 3;
/// The [`REGISTRY`]'s version. Bump when a type ID, a policy or a record's fields change.
pub const REGISTRY_VERSION: u64 = 1;
/// The page global that holds the saved JS graph.
pub const ROOT: &str = "checkpointRoot";

/// Bounds checked before anything is allocated for a record.
pub const MAX_IMAGE_BYTES: u64 = 1 << 20;
pub const MAX_RECORDS: usize = 4096;
pub const MAX_EDGES: usize = 256;
pub const MAX_NAME_BYTES: usize = 256;
pub const MAX_BUFFER_BYTES: usize = 64 * 1024;
pub const MAX_PROFILE_BYTES: usize = 128;
pub const MAX_BINDINGS: usize = 16;

const CAPTURE: &str = include_str!("capture.js");
const RESTORE: &str = include_str!("restore.js");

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
    pub const CLOSURE: u16 = 3;
    pub const NODE: u16 = 4;
    pub const LISTENER: u16 = 5;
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
pub const REGISTRY: &[TypeEntry] = &[
    // JS built-ins the graph writer saves
    entry(types::OBJECT, "Object", false, Policy::Save),
    entry(types::ARRAY_BUFFER, "ArrayBuffer", false, Policy::Save),
    entry(types::CLOSURE, "Function", false, Policy::Save),
    // Ordinary reflectors: preserved ones must be saved node records; the others are made again
    // by lookup. A legacy proxy reflector is refused by the writer.
    entry(types::NODE, "Node", true, Policy::Save),
    entry(types::LISTENER, "ListenerList", true, Policy::Save),
    // The page realm's bootstrap
    rebuild(16, "Window", Some(1)),
    // The census names the WindowProxy apart from the class it shares with scripted proxies.
    rebuild(17, "WindowProxy", Some(1)),
    reject(58, "Proxy", "scripted Proxy (task ed86e)"),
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

/// The kind of a registered closure's captured binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// A safe integer.
    Integer,
    /// A reference to another saved record.
    Reference,
}

/// A closure the embedder registers by ID (a native function ID for page code). The image names
/// the ID and the binding values; the loader never evaluates source from the image.
#[derive(Clone, Debug)]
pub struct Code {
    pub id: String,
    /// A JS expression for a factory: called with no arguments, it returns `{function, bind}`, a
    /// fresh closure and a function that sets its bindings in `bindings` order.
    pub factory: String,
    pub bindings: Vec<(String, Binding)>,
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
    /// The registered closure codes.
    pub codes: Vec<Code>,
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

fn registry_spec(config: &Config) -> Value {
    json!({
        "root": ROOT,
        "types": {
            "object": types::OBJECT,
            "buffer": types::ARRAY_BUFFER,
            "closure": types::CLOSURE,
            "node": types::NODE,
            "listener": types::LISTENER,
        },
        "limits": {
            "records": MAX_RECORDS,
            "edges": MAX_EDGES,
            "name": MAX_NAME_BYTES,
            "buffer": MAX_BUFFER_BYTES,
        },
        "codes": config.codes.iter().map(|code| json!({
            "id": code.id,
            "bindings": code.bindings.iter().map(|(name, kind)| json!([name, match kind {
                Binding::Integer => "integer",
                Binding::Reference => "reference",
            }])).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn factories(config: &Config) -> String {
    let list: Vec<&str> = config.codes.iter().map(|code| code.factory.as_str()).collect();
    format!("[{}]", list.join(", "))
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
/// Call it with the page paused at a task boundary. On success the image is published and the
/// caller may retire the page. On any error the page keeps running unchanged, nothing new is
/// published, and an image already at `path` is left as it was. An [`Error::Ineligible`] page can
/// still hibernate in process.
pub fn save(page: &mut Page, path: &Path, config: &Config) -> Result<SaveReport, Error> {
    if !check_profile(&config.profile) {
        return Err(Error::Ineligible("invalid profile ID".into()));
    }
    let build = build_id()?;
    // A temporary image is never read. One left by an interrupted save is discarded.
    let _ = std::fs::remove_file(temporary(path));

    // Collect first: garbage is not page state, and an earlier capture's debugger leaves debug
    // environment proxies in the page compartment until a GC (they would count as Proxy objects).
    page.gc();
    // Native admission: task boundary, no scheduled work, no other realm, parser or bridge, and
    // no embedding class the registry rejects. The census evicts the nursery.
    let census = page.checkpoint_fixture_census().map_err(Error::Ineligible)?;
    let counts = census_counts(&census);
    admit(&counts, |_| None)?;

    // The JS graph, through the debugger. The native hook reads the root node's click listener.
    let listener = page.checkpoint_fixture_listener().map(|entry| {
        json!({"node": entry.node, "flags": entry.flags, "id": entry.id, "nextId": entry.next_id})
    });
    if !page.checkpoint_stage_reflectors() {
        return Err(Error::Ineligible("reflectors could not be staged".into()));
    }
    let capture = format!(
        "({CAPTURE})({}, {}, {})",
        registry_spec(config),
        listener.as_ref().map_or("null".into(), Value::to_string),
        factories(config)
    );
    let literal = serde_json::to_string(&capture).unwrap();
    let graph = page.eval_string(&format!("__mrtDebuggerEval({literal})"), "checkpoint-capture");
    // The staged pairs are writer state; page code must not see them.
    page.eval("delete globalThis.checkpointReflectors;", "checkpoint-capture");
    let graph: Value = serde_json::from_str(&graph)
        .map_err(|_| Error::Ineligible("JS graph capture failed".into()))?;
    if let Some(error) = graph["error"].as_str() {
        return Err(Error::Ineligible(format!("unsupported JS state: {error}")));
    }

    // Every preserved reflector must be a saved node record, and every listener list saved.
    let records = graph["records"].as_array().map_or(&[][..], Vec::as_slice);
    let saved_nodes: HashSet<u64> = records
        .iter()
        .filter(|record| record["type"] == types::NODE)
        .filter_map(|record| record["node"].as_u64())
        .collect();
    if let Some(node) = page.checkpoint_preserved_nodes().into_iter().find(|id| !saved_nodes.contains(&u64::from(*id))) {
        return Err(Error::Ineligible(format!("unsupported native state: preserved node {node} outside the saved graph")));
    }
    let lists = usize::from(!graph["listener"].is_null());
    admit(&counts, |class| match class {
        "Node" => None,
        "ListenerList" => Some(lists),
        _ => Some(0),
    })?;

    let arena = (!saved_nodes.is_empty()).then(|| page.dom().to_bytes());
    let image = json!({
        "format": FORMAT,
        "version": FORMAT_VERSION,
        "registry": REGISTRY_VERSION,
        "build": build,
        "profile": config.profile,
        "graph": graph,
        "arena": arena,
    });
    let bytes = serde_json::to_vec(&image).unwrap();
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Error::Ineligible("image too large".into()));
    }
    publish(path, &bytes, config.fault)?;
    Ok(SaveReport { bytes: bytes.len(), records: records.len() })
}

/// A validated image, ready to allocate.
struct Image {
    dom: Dom,
    /// The graph with code IDs resolved to indexes into `Config::codes`, as a JS string literal.
    graph: String,
    /// Node IDs of the node records, in record order.
    nodes: Vec<u32>,
    listener: Option<crate::CheckpointFixtureListener>,
}

/// Restore the page saved at `path` (opt-in; in a fresh process, or any process of the same build).
///
/// Reads at most [`MAX_IMAGE_BYTES`], checks the header against this build, the registry and
/// `config.profile`, and validates every record before making the page. Then allocates the
/// records, resolves references, attaches native records and publishes the graph as [`ROOT`].
/// On an error no page exists any more; no page code ran.
pub fn restore(path: &Path, config: &Config) -> Result<Page, Error> {
    let image = open(path, config)?;
    let mut page = Page::new(image.dom);
    if !page.checkpoint_stage_nodes(&image.nodes) {
        return Err(Error::Rejected("invalid node record"));
    }
    let types = json!({
        "object": types::OBJECT,
        "buffer": types::ARRAY_BUFFER,
        "closure": types::CLOSURE,
        "node": types::NODE,
    });
    let script = format!("({RESTORE})(JSON.parse({}), {types}, {});", image.graph, factories(config));
    if !page.eval(&script, "checkpoint-restore") {
        return Err(Error::Rejected("invalid graph"));
    }
    if let Some(record) = image.listener {
        if !page.checkpoint_fixture_restore_listener(record) {
            return Err(Error::Rejected("invalid native listener"));
        }
    }
    let publish = format!("globalThis.{ROOT} = checkpointStaging; delete globalThis.checkpointStaging;");
    if !page.eval(&publish, "checkpoint-restore") {
        return Err(Error::Rejected("publication failed"));
    }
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
    let mut graph = image["graph"].clone();
    let (nodes, listener) = validate_graph(&mut graph, config)?;
    let dom = match (&image["arena"], nodes.is_empty()) {
        (Value::Null, true) => Dom::new(),
        (Value::Array(_), false) => {
            let bytes: Vec<u8> =
                serde_json::from_value(image["arena"].clone()).map_err(|_| Rejected("invalid DOM arena"))?;
            // Cap the arena's header counts by its size before the shared decoder allocates.
            let counts = bytes.get(8..32).ok_or(Rejected("invalid DOM arena"))?;
            if counts.chunks_exact(4).any(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize > bytes.len()) {
                return Err(Rejected("invalid DOM arena"));
            }
            Dom::from_bytes(&bytes).ok_or(Rejected("invalid DOM arena"))?
        }
        _ => return Err(Rejected("invalid DOM arena")),
    };
    let graph = serde_json::to_string(&graph).unwrap();
    Ok(Image { dom, graph: serde_json::to_string(&graph).unwrap(), nodes, listener })
}

/// Check every record's type, fields, bounds and typed references, and resolve code IDs to
/// indexes into `config.codes`. Returns the node records' node IDs and the listener record.
fn validate_graph(
    graph: &mut Value,
    config: &Config,
) -> Result<(Vec<u32>, Option<crate::CheckpointFixtureListener>), Error> {
    use Error::Rejected;
    let invalid = Rejected("invalid graph");
    let count = graph["records"].as_array().map_or(0, Vec::len);
    if count == 0 || count > MAX_RECORDS {
        return Err(invalid);
    }
    let types_of: Vec<u16> = graph["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["type"].as_u64().and_then(|t| u16::try_from(t).ok()).unwrap_or(0))
        .collect();
    // A reference: an index in range whose record has one of `allowed` types (empty: any).
    let reference = |value: &Value, allowed: &[u16]| -> Result<usize, Error> {
        let id = value.as_u64().map(|id| id as usize).filter(|&id| id < count).ok_or(Rejected("invalid graph"))?;
        if allowed.is_empty() || allowed.contains(&types_of[id]) { Ok(id) } else { Err(Rejected("invalid graph")) }
    };
    let root = reference(&graph["root"], &[types::OBJECT])?;
    let mut nodes = Vec::new();
    let mut seen_nodes = HashSet::new();
    for record in graph["records"].as_array_mut().unwrap() {
        let kind = record["type"].as_u64().and_then(|t| u16::try_from(t).ok()).unwrap_or(0);
        match kind {
            types::OBJECT | types::NODE => {
                if kind == types::NODE {
                    let node = record["node"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n != 0);
                    let node = node.ok_or(Rejected("invalid node record"))?;
                    if !seen_nodes.insert(node) {
                        return Err(Rejected("invalid node record"));
                    }
                    nodes.push(node);
                }
                let edges = record["edges"].as_array().ok_or(Rejected("invalid graph"))?;
                if edges.len() > MAX_EDGES {
                    return Err(Rejected("invalid graph"));
                }
                let mut names = HashSet::new();
                for edge in edges {
                    let pair = edge.as_array().filter(|pair| pair.len() == 2).ok_or(Rejected("invalid graph"))?;
                    let name = pair[0].as_str().filter(|n| n.len() <= MAX_NAME_BYTES).ok_or(Rejected("invalid graph"))?;
                    if !names.insert(name) {
                        return Err(Rejected("invalid graph"));
                    }
                    reference(&pair[1], &[])?;
                }
            }
            types::ARRAY_BUFFER => {
                let bytes = record["bytes"].as_array().ok_or(Rejected("invalid graph"))?;
                if bytes.len() > MAX_BUFFER_BYTES || !bytes.iter().all(|b| b.as_u64().is_some_and(|b| b <= 255)) {
                    return Err(Rejected("invalid graph"));
                }
            }
            types::CLOSURE => {
                let id = record["code"].as_str().ok_or(Rejected("invalid graph"))?;
                let index = config.codes.iter().position(|code| code.id == id).ok_or(Rejected("unknown code ID"))?;
                let code = &config.codes[index];
                let bindings = record["bindings"].as_array().ok_or(Rejected("invalid graph"))?;
                if bindings.len() > MAX_BINDINGS || bindings.len() != code.bindings.len() {
                    return Err(Rejected("invalid graph"));
                }
                for (value, (_, expected)) in bindings.iter().zip(&code.bindings) {
                    let pair = value.as_array().filter(|pair| pair.len() == 2).ok_or(Rejected("invalid graph"))?;
                    match (pair[0].as_str(), expected) {
                        (Some("integer"), Binding::Integer) if pair[1].as_i64().is_some() => {}
                        (Some("reference"), Binding::Reference) => {
                            reference(&pair[1], &[])?;
                        }
                        _ => return Err(Rejected("invalid graph")),
                    }
                }
                record["code"] = json!(index);
            }
            _ => return Err(Rejected("unknown record type")),
        }
    }

    let listener = &graph["listener"];
    if listener.is_null() {
        return Ok((nodes, None));
    }
    if listener["type"] != types::LISTENER || listener["incumbent"] != "page-window" || listener["eventType"] != "click" {
        return Err(Rejected("invalid native listener"));
    }
    let target = reference(&listener["target"], &[types::NODE])?;
    let callback = reference(&listener["callback"], &[types::CLOSURE])?;
    let field = |name: &str| {
        listener[name].as_u64().and_then(|value| u32::try_from(value).ok()).ok_or(Rejected("invalid native listener"))
    };
    let record = crate::CheckpointFixtureListener {
        node: field("node")?,
        flags: field("flags")?,
        id: field("id")?,
        next_id: field("nextId")?,
    };
    if graph["records"][target]["node"].as_u64() != Some(u64::from(record.node)) {
        return Err(Rejected("invalid native listener"));
    }
    // The native hook attaches the listener to root.node with root.update as its callback.
    let root_edge = |name: &str, id: usize| {
        graph["records"][root]["edges"].as_array().unwrap().iter().any(|edge| edge[0] == name && edge[1] == id)
    };
    if !root_edge("node", target) || !root_edge("update", callback) {
        return Err(Rejected("invalid native listener"));
    }
    Ok((nodes, Some(record)))
}
