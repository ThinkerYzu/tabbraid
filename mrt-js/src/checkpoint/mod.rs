//! Persistent page checkpoints: the opt-in entry point (tasks 797f5, ed86e, 4d3d8, c280b, 0f662, 994bc,
//! 67c73, e39c6, 5da5c and b7da4).
//!
//! [`save`] writes a paused page to a disk image and [`restore`] makes a page from one in a fresh
//! process. Nothing in the runtime calls them: an embedder opts in per page by calling [`prepare`]
//! right after making it (after `load_bridge` on a page with the bridge), and a page that fails
//! admission stays on the in-process hibernation path.
//!
//! Since task 05aad the image starts with a line naming the SHA-256 digest of the rest (the JSON
//! body; see [`seal`]). Restore checks it before it reads anything else, so a changed byte anywhere is
//! refused as a corrupt image rather than restoring a different page.
//!
//! The image carries the format, the type registry's version, the exact build (the GNU build IDs
//! of the executable and of SpiderMonkey), the profile it belongs to and a hash of the page's
//! bootstrap. Restore rejects any image whose header differs, and validates every record against
//! the [`REGISTRY`] and the limits below before it makes the page.
//!
//! A save walks the page realm from its roots: the global properties and global lexical bindings
//! the page added, the preserved node reflectors and Attrs, live documents' DOMImplementations and
//! the window's listeners. It saves the JS objects, script functions (their source text) and the
//! scopes they close over as typed records, built-in objects as paths into the bootstrap (native
//! function IDs; since task 15e1b the paths they had at the baseline, and the built-ins the page
//! changed as the graph's `builtins`, which restore puts back last), and the native objects the registry saves (reflectors, Attrs, events, listener
//! lists, collections and declarations, ranges, traversal and XML queries...) as records of their native state. The registry decides, for every embedding class a
//! page can reach, whether a save keeps it, rebuilds it, or refuses the page; a refusal names the
//! class and the task that adds it.
//!
//! The runtime's own JS state (prelude.js and bridge.js: closures, private tables) is made again by
//! loading the runtime, so it is not saved as a graph. The baseline fingerprints it, and a save
//! checks every slot that changed or holds a page object against [`RUNTIME_RULES`]; the rules save
//! some bindings, and the entries of the tables keyed by nodes (form state, element scroll offsets,
//! sheet objects) and, since task b7da4, of the weak tables of the JS-written interfaces' objects
//! (DOMRect, DOMPoint, FileReader). The image also carries the Host's page state outside the arena (scroll offsets,
//! sheet generations, linked sheet text) and the tab's sessionStorage. Since task e39c6 it also
//! carries the page's scheduled work and its holders: abort signals and controllers, the page's
//! timers (kept on the page's clock, which restore moves to the saved time), mutation observers
//! and records, custom element definitions, Blobs and the window's blob: URLs. A bridge page's
//! image records the URL the bridge was loaded at; restore loads it there again, so the restored
//! page talks to the restoring process's driver.
//!
//! Since task 5da5c a page may have same-origin frames: the open windows of its frame elements, which
//! share its compartment. Each is a realm of the image (0 the page's window, `i + 1` frame window `i`).
//! A window records its own baseline when it is made on a prepared page; the writer checks each
//! window's globals, bootstrap and runtime state against its own, and saves each object with the
//! realm that made it. Restore makes each frame's window again for its frame element, with the
//! document it was made with and then its current one, before the graph. Since task 64af4 a frame
//! window may be of another origin of the page's site, or opaque (a data: URL), in a compartment of
//! its own: the walk follows a wrapper between two windows' compartments to the object it wraps, and
//! saves a window's cross-origin view of another window as a record its viewer makes again.

use crate::Page;
use crate::mrt_style::mrt_dom::Dom;
use serde_json::{Value, json};
use slots::{Graph, Slot};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

mod slots;
mod handoff;
pub mod binary;
pub mod input;

/// The image's format name.
pub const FORMAT: &str = "tabbraid-checkpoint";
/// The image layout's version. Bump on any change to the header or the record encoding.
pub const FORMAT_VERSION: u64 = 44;
/// The [`REGISTRY`]'s version. Bump when a type ID, a policy or a record's fields change.
pub const REGISTRY_VERSION: u64 = 59;
/// The task that adds the JS classes and function forms the writer refuses (since task 602f2
/// closed the ones it listed).
pub const JS_TASK: &str = "a5339";
/// (task 602f2) The Intl and Temporal classes saved by their options or text.
const INTL_KINDS: &[&str] = &[
    "Collator", "DateTimeFormat", "DisplayNames", "DurationFormat", "ListFormat", "Locale", "NumberFormat", "PluralRules",
    "RelativeTimeFormat", "Segmenter",
];
const TEMPORAL_KINDS: &[&str] =
    &["Duration", "Instant", "PlainDate", "PlainDateTime", "PlainMonthDay", "PlainTime", "PlainYearMonth", "ZonedDateTime"];
/// The tasks the writer names when it refuses native state it reaches: listeners and objects of a
/// window it does not save, ports it cannot move, and the runtime's JS-written objects and private
/// state.
const NATIVE_TASKS: &[(&str, &str)] = &[
    ("frames", FRAMES_TASK),
    ("runtime", RUNTIME_TASK),
    ("resume", RESUME_TASK),
];
// Work the runtime has outside the page that a restore can neither resume nor repeat safely (a load
// in flight, an XHR, an event stream, a BroadcastChannel) is refused for good, by a reason that
// names no task (task 7cf87, DESIGN "External services in checkpoints").
/// (task 30f05) A document still loading, its own or a frame's: Gecko keeps it out of the bfcache
/// (BFCacheStatus::PAGE_LOADING, from the document's SetScriptGlobalObject to its pageshow).
pub const LOADING_REFUSAL: &str = "document still loading (Firefox keeps a loading page out of the bfcache)";
/// (task 30f05) A Web Locks lock held or requested: Gecko keeps the page out of the bfcache while a
/// LockRequestChild lives (BFCacheStatus::ACTIVE_LOCK).
pub const LOCKS_REFUSAL: &str = "Web Locks lock held or requested (Firefox keeps a page with a lock out of the bfcache)";
/// (task 30f05) A task a driver queued with a closure of its own (`__mrt.queueTimeout`): the
/// restored runtime has no driver code to make it again; the driver queues its own work again.
pub const DRIVER_TASK_REFUSAL: &str = "task the driver queued (a closure of the driver's, which it queues again itself)";
/// The task that adds workers, frames of other runtimes and origins, closed frame windows and
/// window messages pending at the boundary, under one pause with the page (after task 5da5c).
pub const FRAMES_TASK: &str = "355af";
/// The task that saves the runtime state no rule covers and the tasks the runtime queued for itself
/// that are none of the saved kinds (after tasks b7da4 and cdad1, which covered the JS-written
/// interface objects and the state their rules name, 750b8, which covered bridge.js's event,
/// settle and call tasks and the runtime's pending promises the page sees, 3c5e4, which covered
/// images' load and error tasks, details toggles, text selection events, FileReader steps and Blob
/// reads, and 9f3f1, which covered storage events, a pending navigation, the focused element, the
/// image cache, module scripts and frames loaded after the document's load, SourceBuffer's update
/// tasks and an idle lock hub, and 30f05, which covered permission and geolocation answers, a lock
/// query's and databases()'s answers, a written document's load events and prelude.js's module
/// timer, and refused for good a loading document, a held or requested lock, a loading image and a
/// driver's closure). What is left is found by task 4726a's pages.
pub const RUNTIME_TASK: &str = "23270";
/// The task that would resume a suspended generator or async generator, an async function in flight,
/// an iterator helper or a module awaiting at its top level with engine support: refused in the
/// pinned engine (task 06b7b, which saves pending promises).
pub const RESUME_TASK: &str = "5a535";
/// (task 11b1a) The kinds of a stream's steps (prelude.js's streams piece, `STEPS`): the runtime
/// closures a stream still makes, saved as STREAM_STEP records of one of these kinds.
pub const STREAM_STEP_KINDS: &[&str] = &[
    "undefined", "ignore", "self",
    "readableStarted", "readableError", "pulled", "writableStarted", "writableError", "written", "writeFailed",
    "transformFailed", "flushed", "flushFailed",
    "teePull", "teeChunk", "teeReadFailed", "teeCancel", "teeClosed",
    "iteratorNext", "iteratorRead", "iteratorFailed", "iteratorReturn", "iteratorReturned",
    "fromPull", "fromNext", "fromCancel",
    "pipeStep", "pipeChunk", "pipeWriteFailed", "pipeReadFailed", "pipeDone", "pipeFailed",
    "bodyRead", "bodyChunk", "bodyAborted", "bodyAs",
];

/// The runtime's own scripts. Their state is made again by loading them, not saved as a graph.
const RUNTIME_FILES: &[&str] = &["prelude.js", "bridge.js"];

/// What a save does with a slot of the runtime's own JS state (runtime.js) that changed since the
/// baseline or holds a page object, by its name: the file and the path from a scope binding
/// ("bridge.js readyState"); a rule covers the paths under its name too. Version [`REGISTRY_VERSION`].
///   rebuild: made again by the restored runtime (caches, made-on-first-use pieces, counters)
///   save: a primitive scope binding or object property the loader sets on the restored runtime
///   clock: the page's clock, which the loader moves to the saved time
///   brands: the brand registry, saved per object with the object's record
///   nodes: a table keyed by nodes (a WeakMap, Map, WeakSet or Set), saved entry by entry: a value
///     that is a primitive, a page object (saved as a record) or a plain object of primitives; the
///     loader puts the entries in the fresh runtime's table (tables.js)
///   objects: a weak table of an interface's objects (task b7da4), saved entry by entry for the keys
///     the page holds: a value as a "nodes" table's, its plain object's properties may also be
///     records; the loader puts the entries in the fresh runtime's table (tables.js)
///   handlers: the event handler tables (task 994bc), saved per target as the graph's `handlers`
///     (capture.js) and put back by tables.js; their places are entries of the listener lists
///   timers: the timer queue (task e39c6), the page's timers saved as the graph's `timers`
///     (capture.js) and put back by prelude.js's restoreTimers
///   remote: the frames whose documents run in other runtimes and the proxies of their windows (task
///     64af4), saved as the graph's `remoteFrames` and RemoteWindow records (capture.js)
///   history: the session history (task 0f663): the document's URL and the entries, saved per window
///     as the graph's `history` through bridge.js's historyState (capture.js) and put back by its
///     restoreHistory
///   animations: the animations in effect (task 7858b), a Set saved in its order as the graph's
///     `animations` (capture.js) and put back by prelude.js's restoreAnimations
///   firstUse: an object the window makes once on first use (task b7da4): made again by the restored
///     page's first use; refused by name when the page holds it, unless it is one of bootstrap.js's
///     MADE_ONCE, a seed "%made.<name>%" the page's reference is saved as (task cdad1)
///   list: a Set of the page's objects the runtime keeps in its order (task cdad1): each saved as a
///     record, and added in order to the fresh runtime's Set (tables.js)
///   named: a Map of the page's objects by string (task cdad1): each entry saved as its key and a
///     record, and put in the fresh runtime's Map (tables.js)
///   data: a Map of plain objects of primitives by string (task 9f3f1): each entry saved as its key
///     and the object's properties, and put in the fresh runtime's Map as a new object (tables.js)
///   focus: the window's focused element and its number (task 9f3f1), saved as the window's `focus`
///     through bridge.js's focusState (capture.js) and put back by its restoreFocus
///   busy:<why>: live work the page cannot be saved with, when its slots are not empty (a collection
///     with entries, a flag that is true); also checked before the census
///   reject:<why>: refused with this reason
/// Any other change refuses the page as "runtime state <name>" (task [`RUNTIME_TASK`]).
pub const RUNTIME_RULES: &[(&str, &str)] = &[
    // prelude.js
    ("prelude.js brands", "brands"),
    // (reached through `shared` first in a shared worker's scope: task 355af)
    ("prelude.js shared.brands", "brands"),
    ("prelude.js clock", "clock"),
    // the page's timers (task e39c6), saved as the graph's `timers` by capture.js; the runtime's own
    // tasks among them refuse the page there
    ("prelude.js timers", "timers"),
    ("prelude.js shared.timers", "timers"),
    ("bridge.js shared.timers", "timers"),
    // (an animation frame timer's closure over the page's callback, which the timer saves)
    ("prelude.js timerFrameCallback", "timers"),
    // (task 80601) an idle request's tasks' closure over its handle and the page's callback, which
    // the timers save (kind "idle")
    ("bridge.js idleRequest", "timers"),
    ("bridge.js idleCallback", "timers"),
    // interfaces made since the baseline: the loader (makeInterface) or the page's first use makes
    // them again, and registers them here again
    ("prelude.js interfaceOfPrototype", "rebuild"),
    ("prelude.js ownRealm", "rebuild"),
    // (task 11b1a) the streams' steps, by function: each saved as its kind and args (a STREAM_STEP
    // record), and registered here again when the restored runtime makes it
    ("prelude.js streamSteps", "rebuild"),
    // (task 11b1a) the codecs of compression streams, native objects: made again on first use when no
    // input reached them; a codec holding input refuses the page in the writer
    ("prelude.js codecHandles", "rebuild"),
    ("prelude.js htmlInterfaces", "rebuild"),
    ("prelude.js htmlPending", "rebuild"),
    // (task b7da4) whether a group of interfaces written in JS (lazyGlobals: the streams and
    // encoders, animations, trusted types; bridge.js's WebSocket, DOMPoint, scheduler...) was made:
    // its names are resolved and listed in the image, and the loader makes the group again
    ("prelude.js made", "rebuild"),
    // the receiver checks' shared specs, a cache the interfaces made since fill (task b7da4)
    ("prelude.js guardSpecs", "rebuild"),
    // Objects a window makes once, on first use (task b7da4): the factory of trustedTypes, made again
    // on the restored page's first use; a page that holds one is refused (firstUse)
    ("prelude.js tt.factory", "firstUse"),
    // (task cdad1) the trusted types policies the window made, in order, with their names and the
    // page's callbacks; each Trusted object's type and string; the factory's emptyHTML and emptyScript
    ("prelude.js ttPolicies", "list"),
    ("prelude.js ttPolicyNames", "objects"),
    ("prelude.js ttPolicyOptions", "objects"),
    ("prelude.js trustedData", "objects"),
    ("prelude.js shared.trustedData", "objects"),
    ("prelude.js ttEmpty", "named"),
    // a load in flight (fetch, XHR, sendBeacon, EventSource): its request may have reached the
    // server, so a restore can neither send it again nor deliver its answer (Gecko's BFCacheStatus
    // REQUEST keeps such a page out of the bfcache). Refused for good (task 7cf87).
    ("prelude.js timers[].networkPoll", "busy:in-flight network request"),
    // the layout generation the observers' last update saw (task 0f662: a scroll moves it with no
    // observer): -1 or any other value makes the next update look again
    ("prelude.js intersectionObservers.generation", "rebuild"),
    ("prelude.js resizeObservers.generation", "rebuild"),
    // event handlers (task 994bc): the values by target, and the raw (uncompiled) content attribute
    // handlers among them; reached by their bindings or through the windows' shared state
    ("prelude.js eventHandlers", "handlers"),
    ("prelude.js rawHandlers", "handlers"),
    ("prelude.js shared.eventHandlers", "handlers"),
    ("prelude.js shared.rawHandlers", "handlers"),
    // the warning once per document of a preventDefault() a passive listener or handler ignored
    // (Gecko's Document::WarnOnceAbout)
    ("prelude.js warnedPassivePreventDefault", "save"),
    // Frame windows (task 5da5c). Whether the window's document ever had a frame, which named access
    // looks for frames by; each frame element's navigation state (prelude.js) and count of document
    // loads (bridge.js), saved by element.
    ("bridge.js hasFrames", "save"),
    // (task 64af4) realsite's embedder state: when the load event ran, on the page's clock
    ("bridge.js shared.loadedAt", "save"),
    // (task 64af4) the executor run a timeout started: it only holds timeouts back while scheduler
    // tasks are queued (webTasks.scheduled), whose pending tasks a save refuses (task 80601); the next
    // task sets it again
    ("prelude.js webTasks.run", "rebuild"),
    // (task cdad1: the same object, reached first as __mrt's webTasks)
    ("g.__mrt.webTasks.run", "rebuild"),
    // the counts of the scripts a window's document ran (its frame's parsed ones, task 5da5c)
    ("bridge.js scripts.inline", "save"),
    ("bridge.js scripts.external", "save"),
    ("bridge.js scripts.dynamic", "save"),
    ("bridge.js scripts.failed", "save"),
    // (task 913bb8e1) the src and credentials mode of inserted module scripts that have not run yet
    ("bridge.js startedModules", "nodes"),
    ("bridge.js scripts.module", "save"),
    ("bridge.js scripts.module_failed", "save"),
    ("bridge.js scripts.module_fetch_failed", "save"),
    ("bridge.js scripts.nomodule", "save"),
    ("bridge.js scripts.not_js", "save"),
    ("bridge.js scripts.fetch_failed", "save"),
    // (task 0ace144c) the modules that failed for a module script that waits for its turn: a restored
    // page's script loads them again
    ("bridge.js moduleFailures", "rebuild"),
    ("bridge.js waitingFailures", "rebuild"),
    ("prelude.js frameStates", "nodes"),
    ("prelude.js frameTurns", "nodes"),
    // (task 4771f7a6) whether the frame's document, or the one it loads, is sandboxed to an opaque origin
    ("bridge.js frameSandboxes", "nodes"),
    // (a link's or script's task that waits is refused as a runtime task, so a save finds none counted)
    ("prelude.js frameLinks", "nodes"),
    ("prelude.js frameScripts", "nodes"),
    ("bridge.js crossFrameLoads", "nodes"),
    // (task 06cc7) the documents a page gone back to still keeps for its frames: of frames this load of
    // it does not have, or of lazy ones not loaded yet, which load their src in a restored page
    ("bridge.js keptFrames", "rebuild"),
    // Registries of the windows, which making each window again fills again: their realms and native
    // interfaces, animation event prototypes, histories, storage, screen and report windows,
    // external objects and scheduler globals.
    ("prelude.js realms", "rebuild"),
    ("bridge.js storageBackend", "rebuild"),
    ("bridge.js shared.storageBackend", "rebuild"),
    // (task 64af4) the cross-origin views of windows of this runtime: a view the page holds is a
    // record, made again by its viewer's windowView, which fills these tables again
    ("bridge.js sharedViews", "rebuild"),
    ("bridge.js ownViews", "rebuild"),
    ("bridge.js viewTargets", "rebuild"),
    ("bridge.js shared.crossOriginViews", "rebuild"),
    ("bridge.js shared.crossOriginViewTargets", "rebuild"),
    ("bridge.js viewRefs", "rebuild"),
    ("bridge.js shared.crossOriginViewRefs", "rebuild"),
    // (the bindings of a view's own closures: its window and itself, a saved record)
    ("bridge.js viewedWindow", "rebuild"),
    ("bridge.js crossView", "rebuild"),
    // (task 64af4) the driver's answers of each origin's site, asked again of the restoring driver
    ("bridge.js shared.sites", "rebuild"),
    // (task 64af4) a window's frames whose documents run in other runtimes, by the driver's id, and
    // its proxies of their windows (and of a frame runtime's embedder): the graph's remoteFrames and
    // the RemoteWindow records, which bridge.js's restoreRemoteFrame and remoteWindow fill again
    ("bridge.js crossFrames", "remote"),
    ("bridge.js crossFrameSizes", "remote"),
    ("bridge.js crossFrameOf", "remote"),
    // (restoreRemoteFrame gives it the frames there are, and the RemoteWindow records the ids whose document
    // was gone at the save, if their frame was not)
    ("bridge.js remoteFrameNumbers", "remote"),
    ("bridge.js crossOriginFaces", "remote"),
    ("bridge.js crossOriginWindows", "remote"),
    ("bridge.js crossOriginTargets", "remote"),
    // (each window's Location with its proxy or view of another origin's window: made with that)
    ("bridge.js windowLocations", "remote"),
    ("bridge.js locationWindows", "remote"),
    ("bridge.js remoteLocation", "remote"),
    ("bridge.js viewLocation", "rebuild"),
    ("bridge.js crossOriginWindowsHeld", "remote"),
    ("bridge.js remoteWindows", "remote"),
    ("bridge.js shared.remoteWindows", "remote"),
    ("bridge.js shared.crossFrameOwners", "remote"),
    ("bridge.js shared.crossFrames", "remote"),
    ("bridge.js remoteTarget", "remote"),
    ("bridge.js remoteProxy", "remote"),
    // the root windows this runtime runs, by their embedders' frame ids: the graph's rootWindows,
    // which bridge.js's restoreRootWindow (becomeRootFrame) fills again
    ("bridge.js shared.rootWindows", "remote"),
    // the ports whose other end is in another runtime: the graph's remotePorts
    ("bridge.js remotePorts", "ports"),
    ("bridge.js shared.remotePorts", "ports"),
    ("bridge.js rootFrameId", "remote"),
    // (task 64af4) a frame runtime's role, which its embedder gives it again on restore (realsite
    // --frame: becomeFrameRuntime)
    ("bridge.js isFrameRuntime", "rebuild"),
    ("bridge.js shared.frameProcess", "rebuild"),
    ("bridge.js shared.firstFrameWindow", "rebuild"),
    // (each window's proxy of its embedder is a record; made again, it is in the list again)
    ("bridge.js embedderProxies", "rebuild"),
    ("bridge.js shared.embedderProxies", "rebuild"),
    ("bridge.js embedderAccess", "rebuild"),
    // (whether the driver still has to be told of the window's frames: sent before the save's own request,
    // and the driver's manifest has what was sent)
    ("bridge.js frameListChanged", "rebuild"),
    // (each frame element's count of document loads: it drops an open queued before a newer load,
    // and a save refuses a queued open as a runtime task)
    ("bridge.js crossFrameLoads", "rebuild"),
    // (a frame of another runtime still loading holds the window's load: refused by remoteFrameState)
    // (task 305638b0: the frames whose document has not come hold the load too, so this is empty)
    ("bridge.js pendingFrames", "rebuild"),
    // (the name for an element's next frame of another runtime: its name attribute's after a restore)
    ("bridge.js remoteFrameNames", "rebuild"),
    ("bridge.js crossFrameUnblocks", "busy:frame of another runtime still loading (task 64af4)"),
    ("bridge.js shared.realms", "rebuild"),
    ("prelude.js realmCount", "rebuild"),
    ("bridge.js shared.realmCount", "rebuild"),
    ("prelude.js nativeInterfaces", "rebuild"),
    ("bridge.js shared.nativeInterfaces", "rebuild"),
    ("prelude.js animationEventPrototypes", "rebuild"),
    ("bridge.js shared.animationEventPrototypes", "rebuild"),
    // bridge.js's count of its requests by op, for the run's report (task 1db3e: a module script's
    // fetch counts one): it counts again from zero
    ("bridge.js calls", "rebuild"),
    // the bytes of the keepalive requests under way (task 3ff8461e): none in a page that can be saved
    ("bridge.js keepaliveBytes", "rebuild"),
    // (task b7da4) the document's number in the driver's bridge tab, given on its first live fetch
    // job, WebGL batch, cookie, crypto, socket, storage, IndexedDB or permissions call, and the
    // counter of the windows sharing the runtime: a restored page talks to a new driver connection,
    // and its next such call gets a number there
    ("bridge.js fetchDocument", "rebuild"),
    ("bridge.js shared.fetchDocuments", "rebuild"),
    // (the hooks pieces made on first use push, made again with them)
    ("bridge.js bridgeLostHooks", "rebuild"),
    // the document's URL when the window first used localStorage (storage events' url)
    ("bridge.js storageURL", "save"),
    // the window's IndexedDB factory, SubtleCrypto, Scheduler and LockManager, made on first use (since
    // task cdad1 the last three are seeds, "%made.<name>%", which the page may hold)
    ("bridge.js idbFactory.value", "firstUse"),
    ("bridge.js cryptoBox.subtle", "firstUse"),
    ("bridge.js schedulerBox.scheduler", "firstUse"),
    ("bridge.js lockLink.manager", "firstUse"),
    ("bridge.js clipboardBox.manager", "firstUse"),
    // the scheduler's queue of postTask tasks (bridge.js webTaskLoop): the queued tasks and the order
    // counter are the graph's webTasks (task 80601), made again through bridge.js's restoreWebTasks
    ("bridge.js shared.webTaskLoop", "rebuild"),
    // (the Scheduler's state, by the window's scheduler: the scheduling state of the task running,
    // none between tasks; made again with the scheduler)
    ("bridge.js shared.schedulerData", "rebuild"),
    ("bridge.js shared.webTaskLoop.tasks", "rebuild"),
    // (a delayed task's timer's closure over its task, which the timers save: kind webTaskDelay)
    ("bridge.js delayedTask", "timers"),
    // (a queued task's closure: its signal, callback, scheduling state, promise and resolving
    // functions, which the graph's webTasks save or make again)
    ("bridge.js webTask", "timers"),
    ("bridge.js webTaskSignal", "timers"),
    // (task cdad1) a TaskSignal's priority, whether it is changing, its source and dependents; the
    // TaskControllers; a TaskPriorityChangeEvent's previous priority
    ("bridge.js shared.taskSignalData", "objects"),
    ("bridge.js shared.taskControllers", "objects"),
    ("bridge.js shared.taskPriorityChangeEvents", "objects"),
    ("bridge.js webTaskCallback", "timers"),
    // (task 750b8) the scopes of bridge.js's eventTask, settleTask and callTask, saved with the timers
    // that hold them (kinds event, settle, call)
    ("bridge.js eventTaskTarget", "timers"),
    ("bridge.js eventTaskType", "timers"),
    ("bridge.js eventTaskInit", "timers"),
    ("bridge.js eventTaskInterface", "timers"),
    ("bridge.js settleTaskFunction", "timers"),
    ("bridge.js settleTaskValue", "timers"),
    ("bridge.js callTaskCallback", "timers"),
    ("bridge.js callTaskArgs", "timers"),
    // (task 3c5e4) the scopes of bridge.js's imageEventTask, toggleTask and
    // selectionChangeTask (kinds image, toggle, selectionchange); a details element's pending toggle
    // and a text control's pending selectionchange, put back by those tasks when they are made again
    ("bridge.js imageTaskElement", "timers"),
    ("bridge.js imageTaskRequest", "timers"),
    ("bridge.js imageTaskType", "timers"),
    ("bridge.js toggleTaskElement", "timers"),
    ("bridge.js toggleTaskTracker", "timers"),
    ("bridge.js toggleTaskNewState", "timers"),
    ("bridge.js selectionTaskElement", "timers"),
    // (task 3c5e4) the scopes of bridge.js's readerStepTask and blobReadTask (kinds readerStep, blobRead)
    ("bridge.js readerStepReader", "timers"),
    ("bridge.js readerStepRead", "timers"),
    ("bridge.js readerStepName", "timers"),
    ("bridge.js blobReadBlob", "timers"),
    ("bridge.js blobReadMember", "timers"),
    ("bridge.js blobReadResolve", "timers"),
    ("bridge.js blobReadHop", "timers"),
    ("bridge.js toggleTrackers", "timers"),
    // (task 9f3f1) the scopes of bridge.js's insertedModuleTask and prelude.js's frameLoadTask (kinds
    // insertedModule, frameLoad: saved once the document's load fired)
    ("bridge.js moduleTaskNode", "timers"),
    ("bridge.js moduleTaskUnblock", "timers"),
    // (task 30f05) the scopes of prelude.js's writtenLoadTask (a written document's load events) and
    // moduleRunTask (an inserted module script's run on a page without the bridge)
    ("prelude.js writtenLoadDocument", "timers"),
    ("prelude.js moduleRunElement", "timers"),
    ("prelude.js frameTaskElement", "timers"),
    ("prelude.js frameTaskHTML", "timers"),
    ("prelude.js frameTaskURL", "timers"),
    ("prelude.js frameTaskUnblock", "timers"),
    ("prelude.js frameTaskTurn", "timers"),
    // (task 9f3f1) what blocks the document's load, not fired yet
    ("bridge.js writtenLoads", "busy:document still loading (Firefox keeps a loading page out of the bfcache)"),
    ("bridge.js insertedLoads", "busy:script or stylesheet still loading"),
    ("bridge.js otherLoads", "busy:image, module, preload or request still loading"),
    ("bridge.js onloadBlockers", "busy:document still loading (Firefox keeps a loading page out of the bfcache)"),
    // (task 9f3f1) the scopes of bridge.js's sourceBufferAppendTask and sourceBufferRemoveTask
    ("bridge.js appendTaskBuffer", "timers"),
    ("bridge.js appendTaskToken", "timers"),
    ("bridge.js removeTaskBuffer", "timers"),
    // (task 9f3f1) the global's Web Locks client id (Gecko's ClientInfo id), a string made on first
    // use; locks held or requested are refused by their slots in the lock hub and the global's requests
    ("bridge.js lockClientId", "save"),
    ("bridge.js lockOrigins", "lockHub"),
    // (task 9f3f1) the scope of bridge.js's storageEventTask (kind storage)
    // (task 30f05) the scope of bridge.js's permissionAnswerTask, saved with the timers (kind
    // "permission"); geolocation's watches waiting for their answer (put back by the restored
    // tasks) and its next watch id
    ("bridge.js permissionSite", "timers"),
    ("bridge.js permissionAnswer", "timers"),
    ("bridge.js permissionArgs", "timers"),
    ("bridge.js geoWatches", "timers"),
    ("bridge.js lastWatchId", "save"),
    ("bridge.js storageTaskKey", "timers"),
    ("bridge.js storageTaskOld", "timers"),
    ("bridge.js storageTaskNew", "timers"),
    ("bridge.js storageTaskURL", "timers"),
    ("bridge.js selectionChangePending", "timers"),
    ("bridge.js shared.selectionChangePending", "timers"),
    ("bridge.js webTaskState", "timers"),
    ("bridge.js webTaskResolve", "timers"),
    ("bridge.js webTaskReject", "timers"),
    ("bridge.js webTaskPromise", "timers"),
    ("bridge.js schedulerHooks", "rebuild"),
    // (task 80601) each compression stream's format, direction and whether its streams were read:
    // made again by the constructor the loader calls for an unused one (a record's `compression`)
    ("prelude.js compressionStates", "rebuild"),
    ("prelude.js compressionHooks", "rebuild"),
    ("prelude.js compressionStreams", "rebuild"),
    ("bridge.js shared.calls", "rebuild"),
    ("bridge.js histories", "rebuild"),
    ("bridge.js shared.histories", "rebuild"),
    ("bridge.js storageWindows", "rebuild"),
    ("bridge.js shared.storageWindows", "rebuild"),
    ("bridge.js externalOf", "rebuild"),
    ("bridge.js shared.externalOf", "rebuild"),
    ("bridge.js screenWindows", "rebuild"),
    ("bridge.js shared.screenWindows", "rebuild"),
    ("bridge.js reportWindows", "rebuild"),
    ("bridge.js shared.reportWindows", "rebuild"),
    ("bridge.js schedulerGlobals", "rebuild"),
    ("bridge.js shared.schedulerGlobals", "rebuild"),
    // the frames by name, a cache made again from the document
    ("bridge.js namedFrames", "rebuild"),
    // MessagePorts (task 5da5c): each port's state, the registry by id, where each port is and each
    // channel's ports are saved with the port and channel records (capture.js) and made again by
    // bridge.js's makePort and makeChannel; the next port id continues. A message waiting for a port on
    // its way, a port of another runtime and a worker's refuse the page.
    ("bridge.js portStates", "ports"),
    ("bridge.js shared.portStates", "ports"),
    ("bridge.js portRegistry", "ports"),
    ("bridge.js shared.ports", "ports"),
    ("bridge.js portWhere", "ports"),
    ("bridge.js shared.portWhere", "ports"),
    ("bridge.js channelPorts", "ports"),
    // (a port's state and object, which its closures keep: its delivery task's, its makePort's)
    ("bridge.js portSt", "ports"),
    ("bridge.js madePort", "ports"),
    // (a worker's ports it sent out to the hub, saved as the graph's portsOut: task 355af)
    ("bridge.js portShippedOut", "ports"),
    ("bridge.js portPending", "busy:message for a port on its way (task 355af)"),
    ("bridge.js shared.portPending", "busy:message for a port on its way (task 355af)"),
    // Workers (task 355af): each Worker's state and the handler of what its worker hands back, saved
    // with the Worker's record and made again by bridge.js's makeWorker; the worker of each port tag,
    // which makeWorker sets again; the next tag continues. A page holding a nested worker, a shared
    // worker or a worker's lock client is refused.
    ("bridge.js workerOfTag", "workers"),
    ("bridge.js shared.workerOfTag", "workers"),
    ("bridge.js workerStates", "workers"),
    ("bridge.js shared.workers", "workers"),
    ("prelude.js workers", "workers"),
    ("prelude.js shared.workers", "workers"),
    ("bridge.js madeWorker", "workers"),
    ("bridge.js workerSt", "workers"),
    ("bridge.js workerItem", "workers"),
    // (a window message's task, saved as a timer of its own kind: capture.js workerTask)
    ("bridge.js windowMessage", "workers"),
    ("bridge.js windowCaller", "workers"),
    ("bridge.js portMessage", "ports"),
    ("bridge.js workerHooks", "rebuild"),
    ("bridge.js shared.nextWorkerTag", "save"),
    // (nested workers: the hub's list, saved as the graph's nestedWorkers; in a worker, its Worker
    // objects, saved with their records, and the count its next one's tag continues)
    ("bridge.js nested", "workers"),
    ("bridge.js shared.nestedWorkers", "workers"),
    ("bridge.js nestedC", "workers"),
    ("bridge.js nestedWorkers", "workers"),
    ("bridge.js nestedStates", "workers"),
    ("bridge.js nestedCount", "save"),
    // (shared workers: the registry by script URL and name, each SharedWorker's port, and the handler
    // of what each shared worker hands back, saved with the SharedWorker records)
    ("bridge.js sharedWorkers", "workers"),
    ("bridge.js sharedWorkerStates", "workers"),
    ("bridge.js sharedSw", "workers"),
    ("bridge.js sharedKey", "workers"),
    ("bridge.js workerLockClients", "busy:Web Locks client of a worker (task 355af)"),
    ("bridge.js shared.nextPortId", "save"),
    // The windows' names (window.name, the browsing context's): saved per window as the graph's
    // `name` through the window's own name getter, set again through its setter.
    ("bridge.js contextNames", "windowNames"),
    ("bridge.js shared.contextNames", "windowNames"),
    // bridge.js: the document's load state (Document.readyState, the load event's place)
    ("bridge.js readyState", "save"),
    ("bridge.js loadArmed", "save"),
    ("bridge.js loadFired", "save"),
    // (true from a written document's end until its load events, whose task is saved)
    ("bridge.js writtenEnded", "save"),
    // (true only inside fireLoad's dispatch, never between tasks; GAPS B444)
    ("bridge.js loadDispatching", "save"),
    // (task f73cc) what tells a frame's embedder that its load ended, called again when the frame is
    // removed. A saved page's loads are over, so it would do nothing: a restored frame has none
    ("bridge.js frameLoaded", "rebuild"),
    // (prelude.js's tables shared by all windows, reached first from bridge.js's `shared`)
    ("bridge.js shared.brands", "brands"),
    ("bridge.js shared.interfaceOfPrototype", "rebuild"),
    ("bridge.js shared.eventHandlers", "handlers"),
    ("bridge.js shared.rawHandlers", "handlers"),
    // pieces made on first use, and caches made again from the DOM
    ("bridge.js lazyPieces", "rebuild"),
    ("bridge.js lazyImpls", "rebuild"),
    ("bridge.js nameTables", "rebuild"),
    ("bridge.js namedCache", "rebuild"),
    // Form control state the DOM does not hold (task 0f662): values, checkedness, a text control's
    // selection, option selectedness, a select's chosen none and default pick, custom validity
    // messages. (A table shared by the windows is reached as `shared.<name>` or by its binding.)
    // (task 750b8) a dialog's return value, by its element
    ("bridge.js dialogReturn", "nodes"),
    ("bridge.js inputValues", "nodes"),
    ("bridge.js shared.inputValues", "nodes"),
    // (task 3149d) a range input's value that is not script's, and where an image button was clicked
    ("bridge.js rangeValues", "nodes"),
    ("bridge.js shared.rangeValues", "nodes"),
    ("bridge.js imageClickPoints", "nodes"),
    ("bridge.js shared.imageClickPoints", "nodes"),
    // (task 7d843) by click event: the element its last dispatch activated (null for none), and the
    // events the viewer's tab sent. What keeps a later dispatch from activating is in the event's
    // record, which is saved with it (bridge.js clickFlag). (The forms and clicks a dispatch
    // is under way for, heldForms, submitClicks, submitEvents, firingForms, constructingForms and
    // resettingForms, are empty between tasks and have no rule.)
    ("bridge.js clickOutcome", "objects"),
    ("bridge.js shared.clickOutcome", "objects"),
    ("bridge.js replayedInput", "objects"),
    ("bridge.js shared.replayedInput", "objects"),
    // (task 7d843) the submission a frame loads, by its form and by its frame, until its answer comes
    ("bridge.js formSubmissions", "busy:in-flight form submission"),
    ("bridge.js shared.formSubmissions", "busy:in-flight form submission"),
    ("bridge.js frameSubmissions", "busy:in-flight form submission"),
    // (task 7d843) counts of the owner's input and the navigations not made, for the driver's report
    ("bridge.js input", "rebuild"),
    // (task 780bf) a file input's FileList and webkitEntries, and the length of each such list
    ("bridge.js fileLists", "nodes"),
    ("bridge.js shared.fileLists", "nodes"),
    // (task 0c418) the elements set as popoverTargetElement and commandForElement
    ("bridge.js popoverTargets", "nodes"),
    ("bridge.js shared.popoverTargets", "nodes"),
    ("bridge.js commandTargets", "nodes"),
    ("bridge.js shared.commandTargets", "nodes"),
    // (task 56a13) the open popovers and modal dialogs in their order, what is known of each, and of
    // their documents; (task 35e9f) the same for the open dialogs and the close watchers. (The count of
    // close watcher groups follows user activations, which are not saved.)
    ("bridge.js topLayer", "list"),
    ("bridge.js shared.topLayer", "list"),
    ("bridge.js shownElements", "objects"),
    ("bridge.js shared.shownElements", "objects"),
    ("bridge.js popoverDocuments", "objects"),
    ("bridge.js shared.popoverDocuments", "objects"),
    ("bridge.js openDialogs", "list"),
    ("bridge.js shared.openDialogs", "list"),
    ("bridge.js dialogStates", "objects"),
    ("bridge.js shared.dialogStates", "objects"),
    ("bridge.js watching", "list"),
    ("bridge.js shared.watching", "list"),
    ("bridge.js closeWatcherStates", "objects"),
    ("bridge.js shared.closeWatcherStates", "objects"),
    ("bridge.js closeWatchers", "rebuild"),
    ("bridge.js fileEntries", "nodes"),
    ("bridge.js shared.fileEntries", "nodes"),
    ("bridge.js listLengths", "objects"),
    ("bridge.js shared.listLengths", "objects"),
    // (task 7b792) a file input's files, and the state of DataTransfers, their lists and their items
    ("bridge.js inputFiles", "nodes"),
    ("bridge.js shared.inputFiles", "nodes"),
    ("bridge.js shared.dataTransfers", "objects"),
    // (task ef9bb084) a FileSystem, its entries and their readers; and what makes them, with their piece
    ("bridge.js shared.fileSystemEntries", "objects"),
    ("bridge.js entryHooks", "rebuild"),
    // (task 7e1656e7) the bytes of files a person chose, until all of them are here
    ("bridge.js filePieces", "busy:files on their way from the viewer"),
    // (task 9d122) what the piece data-transfer gives makeClipboardData: made again with the piece
    ("bridge.js transferHooks", "rebuild"),
    // (task 3395f) the state of ClipboardItems, and what the piece clipboard gives the viewer's answers; a
    // paste is over when a page is saved, so its data is not kept
    ("bridge.js shared.clipboardItems", "objects"),
    ("bridge.js clipboardBox.answer", "rebuild"),
    ("bridge.js clipboard.transfer", "rebuild"),
    ("bridge.js clipboard.pasted", "rebuild"),
    ("bridge.js textareaValues", "nodes"),
    ("bridge.js shared.textareaValues", "nodes"),
    // (task 4400a) an output's default value, while its value is script's
    ("bridge.js outputDefaults", "nodes"),
    ("bridge.js shared.outputDefaults", "nodes"),
    ("bridge.js textSelections", "nodes"),
    ("bridge.js shared.textSelections", "nodes"),
    ("bridge.js optionSelectedSet", "nodes"),
    ("bridge.js shared.optionSelectedSet", "nodes"),
    ("bridge.js selectNone", "nodes"),
    ("bridge.js shared.selectNone", "nodes"),
    ("bridge.js defaultPicks", "nodes"),
    ("bridge.js shared.selectDefaultPicks", "nodes"),
    // (which option was last found selected: only a shortcut, found again at the next read)
    ("bridge.js lastSelected", "rebuild"),
    // (the same: without them the select's options are gone through once more)
    ("bridge.js noDefaultPick", "rebuild"),
    ("bridge.js onlySelected", "rebuild"),
    ("bridge.js shared.selectOnlySelected", "rebuild"),
    ("bridge.js customValidity", "nodes"),
    ("bridge.js shared.customValidity", "nodes"),
    // (task fddfa) an element's ElementInternals, by element; what each one and its CustomStateSet hold
    ("bridge.js elementInternals", "nodes"),
    ("bridge.js shared.elementInternals", "nodes"),
    ("bridge.js internalsStates", "objects"),
    ("bridge.js shared.internalsStates", "objects"),
    ("bridge.js customStates", "objects"),
    ("bridge.js shared.customStates", "objects"),
    ("bridge.js internalsBox", "rebuild"),
    // (task 49a34) a Highlight's ranges (a Set), priority and type; a document's HighlightRegistry
    // ([SameObject]), by document, and its document and highlights (a Map)
    ("bridge.js highlightStates", "objects"),
    ("bridge.js highlightRegistries", "nodes"),
    ("bridge.js highlightRegistryStates", "objects"),
    ("bridge.js highlightBox", "rebuild"),
    // (task 49a34) a ViewTransition's phase, promises with their resolving functions, and types; a
    // page with an active one, or with an update callback still to call, is refused: hiding the page
    // skips its transition, so only a save at another time finds one. Each window's entry in the
    // refresh tick is made again with the interfaces.
    ("bridge.js viewTransitionStates", "objects"),
    ("bridge.js viewTransitionTypeSets", "objects"),
    ("bridge.js viewTransition.active", "busy:active view transition"),
    ("bridge.js viewTransition.callbacks", "busy:active view transition"),
    ("bridge.js viewTransition.canceled", "busy:active view transition"),
    ("bridge.js viewTransitionBox", "rebuild"),
    // (task ca4e1c66) the Navigation API: a document's Navigation, by document, and its state (its entries'
    // objects, by the session history's order, and what a navigation that goes on will settle); each
    // NavigationHistoryEntry's; the members of its other objects; a navigate event's. How the document came.
    // (a page with a navigation that goes on has promises with the runtime's own reactions, and is refused)
    ("bridge.js navigations", "nodes"),
    ("bridge.js navigationStates", "objects"),
    ("bridge.js navigationEntryStates", "objects"),
    ("bridge.js navigationParts", "objects"),
    ("bridge.js navigateEventStates", "objects"),
    ("bridge.js inboundActivation", "save"),
    ("bridge.js navigationBox", "rebuild"),
    // (a clicked link's or form's navigate event whose task has not come: without it the document loads)
    ("bridge.js startEvents", "rebuild"),
    // (task f2ecb) whether an animation frame has shown the document, and what the document before it
    // captured, for its pagereveal event; the windows that wait for one, made with each window
    ("bridge.js pageRevealed", "save"),
    ("bridge.js inboundTransition", "save"),
    ("prelude.js reveals.docs", "rebuild"),
    ("prelude.js shared.reveals.docs", "rebuild"),
    ("prelude.js reveals.at", "rebuild"),
    ("prelude.js shared.reveals.at", "rebuild"),
    // (task 7647b) the windows' focus fixups, made with each window
    ("prelude.js focusFixups.docs", "rebuild"),
    ("bridge.js shared.focusFixups.docs", "rebuild"),
    ("prelude.js viewTransitions.docs", "rebuild"),
    ("prelude.js viewTransitions.suppressed", "busy:active view transition"),
    ("bridge.js shared.viewTransitions.docs", "rebuild"),
    ("bridge.js shared.viewTransitions.suppressed", "busy:active view transition"),
    // (a form's elements list's RadioNodeLists by name, made again with the list by its getter; a
    // page that holds one is refused, as an unkeyed query list)
    ("bridge.js formRadioLists", "rebuild"),
    // (task b7da4) a form's past names map (HTML's): the element each name last gave, by form; a
    // Map, saved as a record
    ("bridge.js pastNames", "nodes"),
    // Scrolling (task 0f662): the root offset (also in the Host image), each element scroll
    // container's offset; the numbers for the viewer's copy start again with a new copy.
    ("bridge.js rootScroll._x", "save"),
    ("bridge.js rootScroll._y", "save"),
    ("bridge.js rootScroll.seq", "rebuild"),
    // (task f8bfa, B429) the DOM generation the refresh tick last took scroll anchoring's moves at
    ("bridge.js syncedGeneration", "rebuild"),
    ("bridge.js rootScroll.sent", "rebuild"),
    // (task bc1ac, B433) scroll anchoring's adjustments since the page's own last scroll, for the
    // copy's offsets from before them: numbers of the copy, which a restore starts again
    ("bridge.js rootScroll.anchors", "rebuild"),
    ("bridge.js elementScroll.anchors", "rebuild"),
    ("bridge.js shared.elementScroll.anchors", "rebuild"),
    ("bridge.js elementScroll.byElement", "nodes"),
    ("bridge.js shared.elementScroll.byElement", "nodes"),
    ("bridge.js elementScroll.seq", "rebuild"),
    ("bridge.js shared.elementScroll.seq", "rebuild"),
    ("bridge.js elementScroll.changed", "rebuild"),
    ("bridge.js shared.elementScroll.changed", "rebuild"),
    // Style sheets (task 0f662): what script did to a sheet is in the arena; the CSSStyleSheet object
    // of each <style> or <link> is kept for its owner (identity), and which links loaded, with whether
    // the page may read their rules. The edit counts are for the viewer's copy, which a restore makes anew.
    ("bridge.js sheets", "nodes"),
    ("bridge.js shared.sheets", "nodes"),
    ("bridge.js loadedLinks", "nodes"),
    ("bridge.js shared.loadedLinks", "nodes"),
    // (task 23270) adoptedStyleSheets: each document's or shadow root's ObservableArray proxy (its
    // handler the path %made.adoptedHandler%) and its backing array, saved as records, and the node
    // each backing array belongs to; the adopted ids are in the arena
    ("bridge.js adopted", "nodes"),
    ("bridge.js shared.adopted", "nodes"),
    ("bridge.js adoptedLists", "nodes"),
    ("bridge.js shared.adoptedLists", "nodes"),
    ("bridge.js adoptedOwners", "objects"),
    ("bridge.js shared.adoptedOwners", "objects"),
    ("bridge.js cssomEdits", "rebuild"),
    ("bridge.js cssomTouched", "rebuild"),
    ("bridge.js constructedEdits", "rebuild"),
    // the XSLT engine's host (task 67c73), made on a window's first compile: its collator cache and
    // the last EXSLT error, which each compile and transform clears first
    ("bridge.js xsltHostBox.host", "rebuild"),
    // The base URL is derived from the restored DOM and document URL (B405).
    ("bridge.js documentBaseKept", "rebuild"),
    // Session history (task 0f663): the document's URL, which history.pushState, replaceState, a
    // fragment navigation and a traversal move, and the entries; the bridge is loaded again at the
    // URL it was loaded at (the principal URL), then given these. The image's entries win over the
    // driver's env.navigation for the restored document.
    ("bridge.js pageURL", "history"),
    ("bridge.js historyState", "history"),
    // (the window's History is the path ["%History%"]; this one holds a page object only when the page
    // replaced the window's `history` accessor, so the walk saved it as an object)
    ("bridge.js pageHistory", "reject:History not reached through the window's history accessor"),
    // (task 30f05) an image still loading (runImageTask's request, held by the task that ends its
    // load or by its job's poll): a load in flight, which Gecko's load group keeps out of the bfcache
    // (BFCacheStatus::REQUEST); a decode() waits only while its image loads
    ("bridge.js imageRequest", "reject:in-flight network request"),
    // The animations (task 7858b): each animation's and effect's state, saved for the objects the
    // walk saved (a running animation's finish timer is its state's `timer`, saved with the timers);
    // the animations in effect, in their order, are the graph's `animations` (roots), put back by
    // prelude.js's restoreAnimations. The closures of an animation's finish task and of its finish or
    // cancel event's task are saved with the timers (kinds animationFinish and animationEvent).
    ("prelude.js animations", "animations"),
    ("prelude.js shared.animations", "animations"),
    ("prelude.js animationStates", "objects"),
    ("prelude.js shared.animationStates", "objects"),
    ("prelude.js effectStates", "objects"),
    ("prelude.js shared.effectStates", "objects"),
    ("prelude.js finishingAnimation", "timers"),
    ("prelude.js eventAnimation", "timers"),
    ("prelude.js eventTask", "timers"),
    // (task cdad1) when the refresh tick runs: the queued tick is not saved (capture.js timers), and
    // the restored runtime queues one when a frame is wanted (a running CSS animation's)
    ("prelude.js refresh.at", "rebuild"),
    ("prelude.js shared.refresh.at", "rebuild"),
    // getAnimations()'s CSSAnimation and CSSTransition objects (task cdad1): each one's row from the
    // style engine as of the last getAnimations() (read again at the next) and whether it was
    // canceled; by element, each one's object by pseudo-element, kind and name (a Map), so the next
    // getAnimations() gives the same objects
    ("prelude.js cssAnimationRows", "objects"),
    ("prelude.js shared.cssAnimationRows", "objects"),
    ("prelude.js cssAnimationObjects", "nodes"),
    ("prelude.js shared.cssAnimationObjects", "nodes"),
    // (task 9eb63) which of the style engine's animations each object stands for: the restored engine
    // numbers its animations anew, and the next getAnimations() finds them by name
    ("prelude.js cssAnimationNumbers", "rebuild"),
    ("prelude.js shared.cssAnimationNumbers", "rebuild"),
    // JS-written observers (task 80601): an observer's state by observer (its callback, its
    // observations or targets with what was last reported, an IntersectionObserver's queued entries),
    // and an entry's state (ResizeObserverEntry, its sizes, IntersectionObserverEntry), saved for the
    // objects the walk saved. The observers each document registered are the graph's
    // resizeObservers and intersectionObservers (roots), registered again by the loader through
    // bridge.js's restoreResizeObservers and restoreIntersectionObservers; the document lists and the
    // shared lists of documents are made again with that. Whether a tick was asked for is saved.
    ("bridge.js shared.resizeObserverStates", "objects"),
    ("bridge.js shared.intersectionObserverStates", "objects"),
    ("bridge.js resizeObserverStates", "objects"),
    ("bridge.js intersectionObserverStates", "objects"),
    ("bridge.js resizeEntryStates", "objects"),
    ("bridge.js resizeSizeStates", "objects"),
    ("bridge.js intersectionEntryStates", "objects"),
    ("bridge.js resizeDocObservers", "rebuild"),
    ("bridge.js intersectionDocObservers", "rebuild"),
    ("bridge.js resizeObserverHooks", "rebuild"),
    ("bridge.js resizeDocEntry", "rebuild"),
    ("bridge.js intersectionDocEntry", "rebuild"),
    ("bridge.js resizeObservers.docs", "rebuild"),
    ("bridge.js intersectionObservers.docs", "rebuild"),
    ("bridge.js resizeObservers.scheduled", "save"),
    ("bridge.js intersectionObservers.scheduled", "save"),
    ("prelude.js resizeObservers.docs", "rebuild"),
    ("prelude.js intersectionObservers.docs", "rebuild"),
    ("prelude.js resizeObservers.scheduled", "save"),
    ("prelude.js intersectionObservers.scheduled", "save"),
    // Idle callbacks requested and not run yet (task 80601): each request's tasks are saved with the
    // timers (kind "idle"), and the loader registers the request again under them
    // (bridge.js __mrt.idleTask). The next idle handle continues, so a handle the page kept names no
    // new request.
    ("bridge.js idleRequests", "rebuild"),
    ("bridge.js idleHandle", "save"),
    // (task b7da4) the state of DOMRect, DOMPoint and DOMQuad objects, by object: saved for the
    // objects the page holds, put in the fresh runtime's tables
    ("bridge.js rectStates", "objects"),
    ("bridge.js shared.domRects", "objects"),
    ("bridge.js shared.domPoints", "objects"),
    ("bridge.js shared.domQuads", "objects"),
    // (a FileReader's state: its ready state, result or error, and while it reads what it reads (the
    // format, the Blob, the text label), whose next step a saved timer is: task 3c5e4)
    ("bridge.js fileReaderStates", "objects"),
    // (task 24d5b) a URL's parts and its searchParams
    ("bridge.js urlStates", "objects"),
    ("bridge.js shared.urlStates", "objects"),
    // (task 3c5e4) an image element's requests (current and pending: url, status, size), its queued
    // image task's flags and its decode generation, by element; the requests are records, so a
    // saved load or error task (kind image) still names the current one. A decode() waiting holds the
    // promise's resolving functions, refused by the pending-promise check.
    ("bridge.js imageStates", "objects"),
    ("bridge.js shared.imageStates", "objects"),
    // (task cdad1) a MediaQueryList's query and whether it matched; a document's FontFaceSet ([SameObject]), by document, and
    // each set's document
    ("bridge.js mediaQueryStates", "objects"),
    // (task 40d2c) the lists with a `change` listener: the graph's mediaQueries, put back through
    // bridge.js's restoreMediaQueries; when to look for those without one starts again
    ("bridge.js watchedMediaQueries", "rebuild"),
    ("bridge.js mediaQueryLimit", "rebuild"),
    ("bridge.js fontSets", "nodes"),
    ("bridge.js fontSetDocuments", "objects"),
    // (task 4881e) the faces a set holds, by set; a FontFace's state (its status, descriptors, the
    // reason its `loaded` rejects with, `loaded` and, while that is pending, its resolving functions)
    ("bridge.js fontSetFaces", "objects"),
    ("bridge.js fontFaceStates", "objects"),
    // (task cdad1) the 2d canvas (canvas2d.js): a canvas's context (WebGL's are refused with their
    // own objects), a context's state (its canvas, attributes, transform, saved states; the journal
    // and pending commands, empty without an HTTP viewer), ImageData's size and pixels, a Path2D's
    // segments, a gradient's or a pattern's state
    ("bridge.js contexts", "nodes"),
    ("bridge.js shared.contexts", "nodes"),
    ("bridge.js c2dState", "objects"),
    ("bridge.js shared.c2dState", "objects"),
    ("bridge.js imageDatas", "objects"),
    ("bridge.js paths", "objects"),
    ("bridge.js gradients", "objects"),
    ("bridge.js patterns", "objects"),
    ("bridge.js colorCache", "rebuild"),
    // (task cdad1) a form's radio lists by collection and name, and each one's origin: made again by
    // the loader for the lists the page holds (bridge.js radioList), and by the collection's maker
    ("bridge.js radioListOrigins", "rebuild"),
    // (task cdad1) the media types' answers, a cache the driver answers again
    ("bridge.js mediaTypes", "rebuild"),
    ("bridge.js formRadioLists", "rebuild"),
    // (task cdad1) a MediaSource's blob: URLs, which stay in the window
    ("bridge.js objectURLs", "named"),
    // (task 9f3f1) the loaded images' sizes by URL, which a later <img> of the same URL takes at once
    // (Firefox's image cache): kept as data
    ("bridge.js imageCache", "data"),
    ("bridge.js shared.imageCache", "data"),
    // (task 9f3f1) the focused element and its number (focus(), blur(), a text control's select(), the
    // tab's input); the number the tab was last told is told again
    ("bridge.js focus", "focus"),
    // (task 9f3f1) a navigation the window started, waiting for its task (startNavigation, kind
    // "navigate", which puts these back); when the owner's last activating input was
    ("bridge.js navigation.pending", "timers"),
    ("bridge.js navigation.queued", "timers"),
    // (tasks 0ae2a, d7ad9) the links, javascript: URLs and traversal that wait for their own tasks, which
    // put them back
    ("bridge.js navigation.links", "timers"),
    ("bridge.js navigation.scripts", "timers"),
    ("bridge.js navigation.traversal", "timers"),
    ("bridge.js navigationStepData", "timers"),
    ("bridge.js navigation.activatedAt", "save"),
    ("bridge.js navigation.everActivated", "save"),
    // (task cdad1) the counts of the stub members a page called, for the runtime's report: the restored
    // process reports its own
    ("bridge.js stubbed", "rebuild"),
    ("bridge.js shared.stubbed", "rebuild"),
    // (the contexts the HTTP viewer's copy draws, with their journals: a mirrored page is refused for
    // its mirror, task f995c)
    // (task 23270) the copy of the document in the bridge tab or the HTTP viewer (mirrorStart,
    // mirrorSnapshot): its node ids and what the copy has. A restored page is not copied into a tab
    // again yet, so a page mirrored since its baseline is refused by name (task f995c, parked); the
    // text of the adopted sheets it sent is a cache
    ("bridge.js mirror", "reject:page mirrored into its tab (task f995c)"),
    ("bridge.js shared.viewerMirror", "reject:page mirrored into its tab (task f995c)"),
    ("bridge.js mirrorAdoptedText", "rebuild"),
    ("bridge.js shared.canvas2d.ctxs", "busy:2d canvas drawn for the HTTP viewer (task f995c)"),
    ("bridge.js c2d.ctxs", "busy:2d canvas drawn for the HTTP viewer (task f995c)"),
    // (task cdad1) the window's performance marks and measures, in the order they were made (read
    // sorted by start time), and each entry's name, type, times and detail
    ("bridge.js userEntries", "list"),
    ("bridge.js entryStates", "objects"),
    // (task a4a55e0e) the navigation entry, once made, and what it says of the document and its load
    ("bridge.js navigationEntries", "list"),
    // (saved also when they equal the baseline: ALWAYS_SAVED)
    ("bridge.js navigationTiming.type", "save"),
    ("bridge.js navigationTiming.name", "save"),
    ("bridge.js navigationTiming.status", "save"),
    ("bridge.js navigationTiming.contentType", "save"),
    ("bridge.js navigationTiming.redirects", "save"),
    ("bridge.js navigationTiming.decoded", "save"),
    ("bridge.js navigationTiming.encoded", "save"),
    ("bridge.js navigationTiming.unloads", "save"),
    ("bridge.js navigationTiming.parsed", "save"),
    ("bridge.js navigationTiming.response", "save"),
    ("bridge.js navigationTiming.domInteractive", "save"),
    ("bridge.js navigationTiming.domContentLoadedEventStart", "save"),
    ("bridge.js navigationTiming.domContentLoadedEventEnd", "save"),
    ("bridge.js navigationTiming.domComplete", "save"),
    ("bridge.js navigationTiming.loadEventStart", "save"),
    ("bridge.js navigationTiming.loadEventEnd", "save"),
    // (the frames' loads: a frame's next document says that none of its origin was unloaded for it)
    ("bridge.js frameLoads", "rebuild"),
    // live connections (task 7cf87)
    ("bridge.js liveSockets", "rebuild"),
    ("bridge.js wsStates", "rebuild"),
    ("bridge.js wsPolling", "rebuild"),
    ("bridge.js idbDatabases", "rebuild"),
    ("bridge.js idbClient", "rebuild"),
    ("bridge.js idbNative", "rebuild"),
    ("bridge.js idbPollQueued", "rebuild"),
    ("bridge.js idbLastMs", "rebuild"),
    ("bridge.js idbLastWait", "rebuild"),
    ("bridge.js idbReopen", "rebuild"),
    ("bridge.js idbLiveTx", "busy:active IndexedDB transaction"),
    ("bridge.js idbAwaited", "busy:active IndexedDB request"),
    ("bridge.js keyStates", "rebuild"),
    ("bridge.js cryptoToken", "rebuild"),
    ("bridge.js shared.cryptoToken", "rebuild"),
    ("bridge.js shared.cryptoNextKey", "rebuild"),
];

/// Rules that apply to a frame window's runtime state before [`RUNTIME_RULES`] (task 5da5c). A frame
/// window's state is compared with its own baseline, taken when the window was made with its initial
/// about:blank; its document's load moved what these name.
///   frameURL: the document's URL (bridge.js's pageURL), saved as its href; the loader gives it to the
///     restored window's frameNavigated, which also sets the principal URL again
pub const FRAME_RULES: &[(&str, &str)] = &[
    ("bridge.js pageURL", "frameURL"),
    ("bridge.js principalURL", "rebuild"),
    ("bridge.js loadGeneration", "save"),
    // (task 23805dc2) the frame's navigation its document came from, compared with prelude.js's frameTurns
    ("bridge.js documentTurn", "save"),
    // (task 64af4) a window of another origin: the driver's context its requests are served in, and
    // whether an ancestor is of another site (setBridgeContext)
    ("bridge.js bridgeContext", "save"),
    ("bridge.js foreignAncestor", "save"),
    // (task 4771f7a6) whether the document is sandboxed without allow-same-origin
    ("bridge.js sandboxedOrigin", "save"),
    // (task 7b897) whether the document came with Cache-Control: no-store
    ("bridge.js documentNoStore", "save"),
    // (task 06cc7) an about:srcdoc document's text when its element's attribute has another
    ("bridge.js documentSource", "save"),
    // (task d85058a3) an about:blank document's base URL, whether a <base> replaced it, and the URL of
    // the document that opened it
    ("bridge.js blankBase", "save"),
    ("bridge.js blankBaseDropped", "save"),
    ("bridge.js openedURL", "save"),
    // (task b2333) the id and URL of a form's answer, when the document is one
    ("bridge.js documentAnswer", "save"),
    // (task d9459) whether that answer came after a redirect; the document's referrer
    ("bridge.js answerRedirected", "save"),
    ("bridge.js documentReferrer", "save"),
    // (task 67d2ce47) the origin of the window that navigated the frame to it
    ("bridge.js documentInitiator", "save"),
];

/// The slots of a frame window that a save writes even when they equal the window's baseline (task
/// 65c24): the loader calls the restored window's frameNavigated, which moves them from it, also for a
/// frame that never loaded a document. Each needs a "save" rule. What else frameNavigated sets is the
/// baseline's value, so a slot that differs is saved as any other.
pub const FRAME_RESETS: &[&str] = &["bridge.js readyState", "bridge.js loadGeneration", "bridge.js documentTurn"];

/// The object whose members a save writes for every window even when they equal the baseline (task
/// a4a55e0e): loading the runtime sets them from the document's response and the clock, before the
/// baseline, and a restored process has another response and another time. Each needs a "save" rule.
pub const ALWAYS_SAVED: &str = "bridge.js navigationTiming.";

/// The most frame windows an image may have (task 5da5c).
pub const MAX_WINDOWS: usize = 64;
/// The largest driver id of a frame of another runtime (task 64af4).
pub const MAX_FRAME_ID: u64 = 1 << 40;

/// Rules for a worker's runtime state (task 355af), over [`RUNTIME_RULES`]. A worker's state is
/// compared with the baseline it recorded before its script was loaded; `workerStart` then set what
/// these name.
///   workerStart: set again from the worker's config by bridge.js's `workerResume`, which the loader
///     calls in place of `workerStart` (the script is not loaded again)
pub const WORKER_RULES: &[(&str, &str)] = &[
    ("bridge.js config", "workerStart"),
    ("bridge.js started", "workerStart"),
    ("bridge.js scriptURL", "workerStart"),
    ("bridge.js pageURL", "workerStart"),
    ("bridge.js portPrefix", "workerStart"),
    ("bridge.js blobURLOwner", "workerStart"),
    ("bridge.js bridgeContext", "workerStart"),
    ("bridge.js closing", "busy:worker closing (task 355af)"),
    ("bridge.js early", "busy:message for a worker whose script has not run (task 355af)"),
    // (a message's task, saved as a timer of its own kind: capture.js workerTask)
    ("bridge.js workerMessage", "workers"),
];

/// The most live workers an image may have, and the longest worker list (task 355af).
pub const MAX_WORKERS: usize = 64;
pub const MAX_WORKER_IDS: usize = 4096;

/// What a save does with a page-reached object a JS-written interface made (prelude.js's brands), by
/// the interface: "save" saves it as an object record with its brand ("save; omit <names>": without
/// those own properties, caches the runtime makes again); otherwise the reason it is refused. Interfaces not listed are refused for task [`RUNTIME_TASK`].
pub const INTERFACE_RULES: &[(&str, &str)] = &[
    ("EventTarget", "save"),
    // a sheet (its rules are in the arena), kept for its owner (task 0f662), with its rule objects
    // (task cdad1: a cache of the arena's rules, kept so a rule the page holds stays the sheet's)
    ("CSSStyleSheet", "save"),
    // (task cdad1) a rule list, its own properties (its owner: a sheet or a grouping rule), behind a
    // proxy whose handler is the path %made.cssRuleListHandler%; the rules, their own properties (the
    // arena's data, sheet, parent, children; a rule's declaration is refused)
    ("CSSRuleList", "save"),
    ("MediaList", "save"),
    ("CSSRule", "save"),
    ("CSSGroupingRule", "save"),
    ("CSSConditionRule", "save"),
    ("CSSStyleRule", "save"),
    ("CSSMediaRule", "save"),
    ("CSSSupportsRule", "save"),
    ("CSSContainerRule", "save"),
    ("CSSMozDocumentRule", "save"),
    ("CSSLayerBlockRule", "save"),
    ("CSSScopeRule", "save"),
    ("CSSStartingStyleRule", "save"),
    ("CSSPageRule", "save"),
    ("CSSImportRule", "save"),
    ("CSSNamespaceRule", "save"),
    ("CSSKeyframesRule", "save"),
    ("CSSKeyframeRule", "save"),
    ("CSSFontFaceRule", "save"),
    ("CSSCounterStyleRule", "save"),
    ("CSSFontFeatureValuesRule", "save"),
    ("CSSFontPaletteValuesRule", "save"),
    ("CSSPropertyRule", "save"),
    ("CSSLayerStatementRule", "save"),
    ("CSSPositionTryRule", "save"),
    ("CSSMarginRule", "save"),
    ("CSSViewTransitionRule", "save"),
    // a port (task 5da5c), with its state: made again by bridge.js's makePort for its id
    ("MessagePort", "save"),
    // (task 355af) its state is bridge.js's, read by workerState and made again by makeWorker
    ("Worker", "save"),
    ("SharedWorker", "save"),
    // Interfaces written in JS whose state is the object's own data properties (task b7da4): a
    // URLSearchParams (one of a URL points back at it; the URL's state is in bridge.js's urlStates), headers, form data (its
    // Files are Blob records), the encoders (a decoder's pending bytes) and the queuing strategies
    ("URL", "save"),
    ("URLSearchParams", "save"),
    ("Headers", "save"),
    ("FormData", "save"),
    // (task 780bf) its length is in bridge.js's listLengths, an "objects" table
    ("FileList", "save"),
    // (task 7b792) their state is in bridge.js's shared.dataTransfers
    ("DataTransfer", "save"),
    ("DataTransferItemList", "save"),
    ("DataTransferItem", "save"),
    // (task 3395f) its state is in bridge.js's shared.clipboardItems
    ("ClipboardItem", "save"),
    // (task 35e9f, an EventTarget) its state is in bridge.js's shared.closeWatcherStates
    ("CloseWatcher", "save"),
    // (task ef9bb084) their state is in bridge.js's shared.fileSystemEntries
    ("FileSystem", "save"),
    ("FileSystemFileEntry", "save"),
    ("FileSystemDirectoryEntry", "save"),
    ("FileSystemDirectoryReader", "save"),
    // (task fddfa) their state is in bridge.js's internalsStates and customStates
    ("ElementInternals", "save"),
    ("CustomStateSet", "save"),
    // (task 49a34) their state is in bridge.js's highlightStates, highlightRegistryStates,
    // viewTransitionStates and viewTransitionTypeSets
    ("Highlight", "save"),
    ("HighlightRegistry", "save"),
    ("ViewTransition", "save"),
    ("ViewTransitionTypeSet", "save"),
    // (task ca4e1c66) their state is in bridge.js's navigationStates, navigationEntryStates and navigationParts
    ("Navigation", "save"),
    ("NavigationHistoryEntry", "save"),
    ("NavigationActivation", "save"),
    ("NavigationDestination", "save"),
    ("NavigationTransition", "save"),
    ("NavigationPrecommitController", "save"),
    ("TextEncoder", "save"),
    ("TextDecoder", "save"),
    ("CountQueuingStrategy", "save"),
    ("ByteLengthQueuingStrategy", "save"),
    // (an EventTarget whose state is in bridge.js's fileReaderStates, an "objects" table)
    ("FileReader", "save"),
    // (task cdad1) EventTargets whose state is in bridge.js's mediaQueryStates and fontSets
    ("MediaQueryList", "save"),
    ("FontFaceSet", "save"),
    // (task 4881e) its state is in bridge.js's fontFaceStates
    ("FontFace", "save"),
    // (task cdad1) bridge.js's stub, which keeps no state (it gets no entries)
    ("PerformanceObserver", "save"),
    // (task cdad1) media data kept in own properties: a media element's TimeRanges, its text tracks
    // with their cues (dom/media/webvtt as data: nothing plays), a MediaSource and its lists
    ("TimeRanges", "save"),
    ("TextTrackCue", "save"),
    ("VTTCue", "save"),
    ("TextTrack", "save"),
    ("TextTrackList", "save"),
    ("TextTrackCueList", "save"),
    ("MediaSource", "save"),
    ("SourceBufferList", "save"),
    // (its state, own properties: no bytes are kept without the bridge tab's media, whose link a page
    // with one refuses)
    ("SourceBuffer", "save"),
    // a Request, with its internal request (a private field); a Response, whose state is its own
    // properties (a body read as a stream holds a ReadableStream)
    ("Request", "save"),
    ("Response", "save"),
    // the streams (task 3ccb9): their state, the algorithms included, is their own properties (the
    // page's source, sink or transformer, a size algorithm's name, a TransformStream on its
    // controllers, read and write requests as resolving functions); the closures still made for one
    // are steps, STREAM_STEP records (task 11b1a). TransformStream has no brand: a plain object.
    ("ReadableStream", "save"),
    ("ReadableStreamDefaultReader", "save"),
    ("ReadableStreamDefaultController", "save"),
    ("WritableStream", "save"),
    ("WritableStreamDefaultWriter", "save"),
    ("WritableStreamDefaultController", "save"),
    ("TransformStreamDefaultController", "save"),
    // the animations (task 7858b): their state is in prelude.js's animationStates and effectStates,
    // "objects" tables (an Animation is an EventTarget, with its listeners)
    ("Animation", "save"),
    ("KeyframeEffect", "save"),
    // Services refused for good (task 7cf87, DESIGN "External services in checkpoints"): an XHR's
    // request and response are the API process's; an event stream is a request that stays open;
    // other documents post to a BroadcastChannel while the page is saved (Gecko removes a page whose
    // channel gets a message from the bfcache).
    ("XMLHttpRequest", "XMLHttpRequest (its request and response stay with the process that made it)"),
    ("WebSocketImpl", "save"),
    ("WebSocket", "save"),
    ("IDBDatabase", "save; omit _id"),
    ("IDBTransaction", "active or retained IndexedDB transaction"),
    ("IDBRequest", "active or retained IndexedDB request"),
    ("IDBOpenDBRequest", "active or retained IndexedDB open request"),
    ("CryptoKey", "save"),
    ("EventSource", "EventSource (an open event stream)"),
    ("BroadcastChannel", "BroadcastChannel (other documents may post to it meanwhile)"),
    // (the window's Location is the path ["%Location%"], task 0f663; any other is the window's own
    // reached in a way its path does not cover)
    ("Location", "Location not reached through the window's location accessor"),
];

/// Bounds checked before anything is allocated for a record.
pub const MAX_IMAGE_BYTES: u64 = 16 << 20;
/// (task 55c8e) Records, and the own properties of one object or array (an array's elements
/// included), are bounded in proportion to the image, as the writer must accept a data model of
/// 100,000 objects in one array (pages/synthetic-js.html). The loader's work per record and per
/// property is a few checks and a hash insert, so validation stays linear in the image's bytes.
pub const MAX_RECORDS: usize = (MAX_IMAGE_BYTES / 32) as usize;
pub const MAX_OBJECT_PROPERTIES: usize = (MAX_IMAGE_BYTES / 16) as usize;
/// Entries of one of the runtime's own lists (lexical bindings, tables, handler tables, session items).
pub const MAX_PROPERTIES: usize = 16384;
pub const MAX_ENTRIES: usize = 65536;
pub const MAX_NAME_BYTES: usize = 1024;
pub const MAX_STRING_BYTES: usize = 1 << 20;
pub const MAX_SOURCE_BYTES: usize = 1 << 20;
pub const MAX_BUFFER_BYTES: usize = 1 << 20;
pub const MAX_PROFILE_BYTES: usize = 128;
pub const MAX_PARTITION_BYTES: usize = 1024;
/// Bindings of one scope, scopes from a function to the global level, segments of a path.
pub const MAX_BINDINGS: usize = 1024;
pub const MAX_SCOPE_DEPTH: usize = 256;
pub const MAX_PATH: usize = 8;

const BOOTSTRAP: &str = include_str!("bootstrap.js");
const BASELINE: &str = include_str!("baseline.js");
const CAPTURE: &str = include_str!("capture.js");
const CHECK: &str = include_str!("check.js");
const CLASSES: &str = include_str!("classes.js");
const ENCODE: &str = include_str!("encode.js");
const RESTORE: &str = include_str!("restore.js");
const RUNTIME: &str = include_str!("runtime.js");
const EXTERNAL: &str = include_str!("external.js");
const APPLY: &str = include_str!("apply.js");
const TABLES: &str = include_str!("tables.js");

/// Page globals the writer and loader define while they run; never page state.
const STAGING: &[&str] =
    &["checkpointReflectors", "checkpointAttrs", "checkpointNatives", "checkpointCells", "checkpointHandlers", "checkpointWindowList",
      "checkpointHeapCells"];

/// The bootstrap state of a page, recorded by [`prepare`] before page code runs.
#[derive(Clone, Debug)]
pub struct Baseline {
    /// What baseline.js returned: global names, lexical names, symbol count, seed hashes.
    json: String,
    /// A hash of `json`. Pages made the same way by the same build have the same one.
    hash: String,
    /// The census of the page's compartment when the baseline was recorded: objects of each class
    /// its bootstrap (the prelude, and bridge.js on a bridge page) made, which a restore makes again.
    census: HashMap<String, usize>,
    /// The fingerprint of the runtime's own JS state (runtime.js), as JSON.
    runtime: String,
}

/// Run baseline.js on `page`: its base (as JSON, and its hash) and its runtime fingerprint.
fn split_baseline(json: &str) -> Option<(String, String)> {
    let parsed: Value = serde_json::from_str(json).ok()?;
    let base = &parsed["base"];
    if !base["names"].is_array() || !base["hashes"].is_object() || !parsed["runtime"].is_object() {
        return None;
    }
    Some((base.to_string(), parsed["runtime"].to_string()))
}

/// What a checkpoint does with a type the page can reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// A record codec saves each instance. A census count above what the codec saved refuses the
    /// page (the codec did not see them all).
    Save,
    /// Recreated by the destination runtime's bootstrap, so not saved. `bootstrap` is how many
    /// instances the page may hold beyond the baseline's census (one made on first use); more
    /// refuse the page. `None`: runtime-owned, any count.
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

/// Record type IDs in the image. A native object's record type is its class's registry ID.
pub mod types {
    pub const OBJECT: u16 = 1;
    pub const ARRAY_BUFFER: u16 = 2;
    /// A script function: source text, scope, own properties.
    pub const FUNCTION: u16 = 3;
    /// A reflector, ordinary or legacy: node ID, wrapper-cache preservation, prototype, expandos.
    pub const NODE: u16 = 4;
    /// A target's listener list: the target, the ordered entries and the next entry ID.
    pub const LISTENER: u16 = 5;
    /// A scope a saved function closes over: its bindings and enclosing scope.
    pub const ENVIRONMENT: u16 = 6;
    pub const ARRAY: u16 = 7;
    pub const MAP: u16 = 8;
    pub const SET: u16 = 9;
    pub const WEAK_MAP: u16 = 10;
    pub const WEAK_SET: u16 = 11;
    /// A compiled event handler content attribute (task 994bc): its element, `with` scope objects,
    /// name, argument names, body and URL, compiled again by the loader; prototype and own properties.
    pub const HANDLER_FUNCTION: u16 = 12;
    /// A Blob or File (task e39c6; bridge.js's, its bytes in a private field): its bytes, type, a
    /// File's name and date, prototype and own properties.
    pub const BLOB: u16 = 13;
    /// An Attr: attached (its element) or detached (its document, names and value).
    pub const ATTR: u16 = 24;
    pub const DOM_IMPLEMENTATION: u16 = 25;
    pub const DOM_PARSER: u16 = 26;
    pub const XML_SERIALIZER: u16 = 27;
    pub const VALIDITY_STATE: u16 = 28;
    pub const EVENT_TARGET: u16 = 29;
    /// An event: its interface and its state record (an object record).
    pub const EVENT: u16 = 30;
    /// A DeviceAcceleration or DeviceRotationRate.
    pub const DEVICE_PART: u16 = 31;
    /// A DOMException or QuotaExceededError: its name, message and quota fields.
    pub const DOM_EXCEPTION: u16 = 32;
    /// Lists, element maps and declarations (task 0f662), one record codec: how the loader makes it
    /// again (`make`), the node and key it is kept for, the list's state or members, and the
    /// expandos and prototype of the proxy's target.
    pub const NODE_LIST: u16 = 33;
    pub const HTML_COLLECTION: u16 = 34;
    pub const HTML_FORM_CONTROLS_COLLECTION: u16 = 35;
    pub const RADIO_NODE_LIST: u16 = 36;
    pub const HTML_OPTIONS_COLLECTION: u16 = 37;
    pub const STYLE_SHEET_LIST: u16 = 38;
    pub const DOM_TOKEN_LIST: u16 = 39;
    pub const DOM_STRING_MAP: u16 = 40;
    pub const HTML_ALL_COLLECTION: u16 = 41;
    pub const NAMED_NODE_MAP: u16 = 42;
    pub const CSS_STYLE_PROPERTIES: u16 = 43;
    /// The list-like record types and their class names.
    pub const LISTS: &[(u16, &str)] = &[
        (NODE_LIST, "NodeList"),
        (HTML_COLLECTION, "HTMLCollection"),
        (HTML_FORM_CONTROLS_COLLECTION, "HTMLFormControlsCollection"),
        (RADIO_NODE_LIST, "RadioNodeList"),
        (HTML_OPTIONS_COLLECTION, "HTMLOptionsCollection"),
        (STYLE_SHEET_LIST, "StyleSheetList"),
        (DOM_TOKEN_LIST, "DOMTokenList"),
        (DOM_STRING_MAP, "DOMStringMap"),
        (HTML_ALL_COLLECTION, "HTMLAllCollection"),
        (NAMED_NODE_MAP, "NamedNodeMap"),
        (CSS_STYLE_PROPERTIES, "CSSStyleProperties"),
    ];
    pub fn is_list(t: u16) -> bool {
        LISTS.iter().any(|&(id, _)| id == t)
    }
    /// Ranges, traversal and XML queries (task 67c73). A live Range: its boundaries, each ["n", node
    /// ID] or ["r", Attr record], and offsets.
    pub const RANGE: u16 = 44;
    /// A StaticRange: its boundary node records and offsets.
    pub const STATIC_RANGE: u16 = 45;
    /// (46, Selection: the window's is the path ["%Selection%"], its state the graph's `selection`)
    /// A NodeIterator: root, whatToShow, filter, its reference (a node ID; null for an Attr root) and
    /// pointerBeforeReference.
    pub const NODE_ITERATOR: u16 = 47;
    /// A TreeWalker: root, whatToShow, filter and current node.
    pub const TREE_WALKER: u16 = 48;
    pub const XPATH_EVALUATOR: u16 = 49;
    /// An XPathExpression: its source, its evaluator's document (a node ID or 0) and its resolver's
    /// answers, compiled again by the loader.
    pub const XPATH_EXPRESSION: u16 = 50;
    /// An XPathResult: its type, value, nodes, iterator position and document watch.
    pub const XPATH_RESULT: u16 = 51;
    /// An XSLTProcessor: its stylesheet's document and element, and its parameters.
    pub const XSLT_PROCESSOR: u16 = 52;
    /// Abort graphs (task e39c6). An AbortSignal: aborted, its reason (none while `lazy`: the
    /// AbortError is made on first read), dependent, its sources and dependents (signal records), and
    /// its followers in order, each a listener entry [list record, entry id].
    pub const ABORT_SIGNAL: u16 = 55;
    /// An AbortController: its signal's record.
    pub const ABORT_CONTROLLER: u16 = 56;
    /// A MutationObserver (task e39c6): its callback and its registrations in order, each [target node
    /// ID, childList, attributes, characterData, subtree, attributeOldValue, characterDataOldValue,
    /// allAttributes, attributeFilter]; the graph's `observers` orders them.
    pub const MUTATION_OBSERVER: u16 = 53;
    /// A MutationRecord: its nine slots (type, target, added and removed nodes, siblings, attribute
    /// name and namespace, old value).
    pub const MUTATION_RECORD: u16 = 54;
    /// A scripted Proxy (task a6bb2): its target and handler, null for a revoked one, and whether it
    /// is callable. The census counts proxies; the ones the walk did not save refuse the page.
    pub const PROXY: u16 = 58;
    /// JS built-ins (task a6bb2). A unique symbol: its description (null for none). A value names it
    /// ["y", record]; a well-known or registered symbol needs no record.
    pub const SYMBOL: u16 = 60;
    /// A typed array: its class, its ArrayBuffer record, byte offset and length; object fields.
    pub const TYPED_ARRAY: u16 = 61;
    /// A DataView: its ArrayBuffer record, byte offset and byte length; object fields.
    pub const DATA_VIEW: u16 = 62;
    /// A Date: its time value; object fields.
    pub const DATE: u16 = 63;
    /// A RegExp: source and flags; object fields (lastIndex is an own property).
    pub const REGEXP: u16 = 64;
    /// An Error that is no DOMException: its class (Error, TypeError...) and object fields (message,
    /// fileName, cause...). The stack is not saved.
    pub const ERROR: u16 = 65;
    /// A Number, String, Boolean, Symbol or BigInt object: its class and primitive value.
    pub const WRAPPER: u16 = 66;
    /// A settled promise: rejected or fulfilled, its value or reason, and whether a rejection was
    /// handled. Since task 06b7b also a pending one: `pending`, how it is made (`made`: "executor",
    /// by `new Promise` with a pair of resolving functions; "reaction", by a reaction of another
    /// pending promise; "whenDefined", by customElements.whenDefined) and its `reactions` in order,
    /// ["then", onFulfilled, onRejected, result] or ["follows", null, null, promise resolved to it].
    pub const PROMISE: u16 = 67;
    /// A bound function: target, bound this and arguments; object fields (its length and name).
    pub const BOUND_FUNCTION: u16 = 68;
    /// A class: its text as classes.js rewrote it (evaluating it runs no page code), its members
    /// [static, kind, key], scope, strictness, its prototype object's record; object fields.
    pub const CLASS: u16 = 69;
    /// A method, getter or setter of a class: its class's record and member index; object fields.
    pub const MEMBER: u16 = 70;
    /// A WeakRef (task ad7a0): its target (an object or a unique symbol), or null when the engine had
    /// cleared it; object fields.
    pub const WEAK_REF: u16 = 71;
    /// A Proxy's revoke function (task ad7a0): its proxy's record, made revocable, or null once it
    /// ran; object fields.
    pub const REVOKE: u16 = 72;
    /// An Array or String Iterator (task ad7a0): "array" with its item kind, target (null when done)
    /// and next index, or "string" with its string and next index; object fields.
    pub const LIST_ITERATOR: u16 = 73;
    /// (task 64af4) A window's cross-origin view of another window of this runtime (bridge.js's
    /// crossOriginView proxy): the viewer is the record's realm, `target` the realm of the window it
    /// shows. Made again by the viewer's bridge.js (windowView), as the C++ layer asks for it.
    pub const CROSS_ORIGIN_VIEW: u16 = 75;
    /// (task 64af4) A window's proxy of a window of another runtime (bridge.js's crossOriginWindow):
    /// `target` the driver's id of the frame, "parent" (a frame runtime's embedder), "sibling:N"
    /// (the embedder's frame of number N, when it runs in another runtime too) or "window:R:N" (the frame of
    /// number N that the runtime of the driver's id R embeds, 0 the page's). Made again by
    /// the record realm's bridge.js (restoreRemoteWindow). `number`, for a frame's document that is gone:
    /// the number of the window that the frame has (bridge.js's windowNumber), by which a Location
    /// that the page kept navigates it.
    pub const REMOTE_WINDOW: u16 = 76;
    /// The Location of a window of another origin (bridge.js's crossOriginLocation): `window` the record
    /// of its window, a CROSS_ORIGIN_VIEW or REMOTE_WINDOW before this one. Made again with that by the
    /// record realm's bridge.js (restoreLocation).
    pub const CROSS_ORIGIN_LOCATION: u16 = 83;
    /// (task 06b7b) A promise's resolve or reject function: `kind` and its pending promise's record,
    /// made by `new Promise` (the loader's pair), or null once either of the pair ran; object fields.
    pub const RESOLVER: u16 = 77;
    /// (task 11b1a) A stream's step, a runtime closure of prelude.js's streams piece: its `kind` (one
    /// of [`super::STREAM_STEP_KINDS`]) and `args`, the values it works on; object fields. Made again by
    /// its window's streams piece (`__mrt.makeStreamStep`).
    pub const STREAM_STEP: u16 = 78;
    /// (task 602f2) An Intl object: `kind` (one of [`super::INTL_KINDS`]), `locale` and its resolved
    /// `options` (null for a Locale, whose `locale` is its whole text); object fields. Made again by its
    /// window's constructor.
    pub const INTL: u16 = 79;
    /// (task 602f2) A Temporal object: `kind` (one of [`super::TEMPORAL_KINDS`]) and its `text`, with
    /// its calendar; object fields. Made again by its window's `from`.
    pub const TEMPORAL: u16 = 80;
    /// Whether `t` is the record type of a native class with a maker (its prototype may be ["d"]).
    pub fn is_native(t: u16) -> bool {
        t == NODE
            || (ATTR..=DOM_EXCEPTION).contains(&t)
            || is_list(t)
            || ((RANGE..=XSLT_PROCESSOR).contains(&t) && t != 46)
            || t == ABORT_SIGNAL
            || t == ABORT_CONTROLLER
            || t == MUTATION_OBSERVER
            || t == MUTATION_RECORD
    }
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

/// The type registry, version [`REGISTRY_VERSION`]. Covers each embedding class name (the 47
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
    // (task a6bb2) symbols, views, dates, regular expressions, errors, wrappers, settled promises and
    // bound functions
    entry(types::SYMBOL, "Symbol", false, Policy::Save),
    entry(types::TYPED_ARRAY, "TypedArray", false, Policy::Save),
    entry(types::DATA_VIEW, "DataView", false, Policy::Save),
    entry(types::DATE, "Date", false, Policy::Save),
    entry(types::REGEXP, "RegExp", false, Policy::Save),
    entry(types::ERROR, "Error", false, Policy::Save),
    entry(types::WRAPPER, "PrimitiveWrapper", false, Policy::Save),
    entry(types::PROMISE, "Promise", false, Policy::Save),
    entry(types::BOUND_FUNCTION, "BoundFunctionObject", false, Policy::Save),
    entry(types::CLASS, "Class", false, Policy::Save),
    entry(types::MEMBER, "ClassMember", false, Policy::Save),
    // (task ad7a0) weak references, revoke functions, and array and string iterators
    entry(types::WEAK_REF, "WeakRef", false, Policy::Save),
    entry(types::REVOKE, "RevokeFunction", false, Policy::Save),
    entry(types::LIST_ITERATOR, "ListIterator", false, Policy::Save),
    // (task 64af4) a cross-origin view, a scripted Proxy of the runtime's, counted as "Proxy"
    entry(types::CROSS_ORIGIN_VIEW, "CrossOriginView", false, Policy::Save),
    // (task 64af4) a proxy of a window of another runtime, a scripted Proxy of the runtime's
    entry(types::REMOTE_WINDOW, "RemoteWindow", false, Policy::Save),
    // the Location of one of the two above, a scripted Proxy of the runtime's
    entry(types::CROSS_ORIGIN_LOCATION, "CrossOriginLocation", false, Policy::Save),
    // (task 06b7b) a promise's resolve or reject function
    entry(types::RESOLVER, "ResolvingFunction", false, Policy::Save),
    // (task 11b1a) a stream's step, a runtime closure saved as its kind and args
    entry(types::STREAM_STEP, "StreamStep", false, Policy::Save),
    // (task 602f2) Intl and Temporal objects, by their options or text
    entry(types::INTL, "Intl", false, Policy::Save),
    entry(types::TEMPORAL, "Temporal", false, Policy::Save),
    // Reflectors (ordinary and legacy): preserved ones and those the graph reaches are saved node
    // records; the others are made again by lookup.
    entry(types::NODE, "Node", true, Policy::Save),
    entry(types::LISTENER, "ListenerList", true, Policy::Save),
    // Reflectors, bindings and events (task 4d3d8)
    entry(types::ATTR, "Attr", true, Policy::Save),
    entry(types::DOM_IMPLEMENTATION, "DOMImplementation", true, Policy::Save),
    entry(types::DOM_PARSER, "DOMParser", true, Policy::Save),
    entry(types::XML_SERIALIZER, "XMLSerializer", true, Policy::Save),
    entry(types::VALIDITY_STATE, "ValidityState", true, Policy::Save),
    entry(types::EVENT_TARGET, "EventTarget", true, Policy::Save),
    entry(types::EVENT, "Event", true, Policy::Save),
    entry(types::DEVICE_PART, "DevicePart", true, Policy::Save),
    // A DOMException is an Error whose state object is this class.
    entry(types::DOM_EXCEPTION, "DOMExceptionState", true, Policy::Save),
    // The page realm's bootstrap. A reference to the window is the path ["%Window%"] (a frame
    // window's ["%Window%"] with its realm, task 5da5c); its listener list is saved. RealmBindings'
    // interfaces are bootstrap paths; those made after the baseline are checked on restore, by their
    // state as made when the window recorded one (task b9d00), else by their hash. Each
    // frame window makes one of each again (admit).
    rebuild(16, "Window", Some(1)),
    // The census names the WindowProxy apart from the class it shares with scripted proxies.
    rebuild(17, "WindowProxy", Some(1)),
    // A scripted Proxy (task a6bb2) the walk reaches is saved (since task cdad1 a sheet's cssRules
    // too); any other (the runtime's: the mirror's, task f995c) refuses the page in the census (task
    // RUNTIME_TASK).
    entry(types::PROXY, "Proxy", true, Policy::Save),
    // A page-compartment wrapper of an object of no window's compartment. The census counts the
    // writer's debugger realm and workers apart, so one here is unexpected.
    reject(59, "CrossCompartmentWrapper", "cross-realm reference (task 64af4)"),
    // (task 64af4) a wrapper in one window's compartment of an object of another window's (a window
    // of another origin has a compartment of its own). The writer saves the object it wraps; the
    // engine makes the wrapper again when the restored reference crosses.
    rebuild(74, "WindowCrossCompartmentWrapper", None),
    rebuild(18, "RealmBindings", Some(1)),
    // The window's registry; its definitions are the graph's `customElements` (task e39c6). Reactions
    // waiting refuse the page in the census (custom-element-reactions).
    rebuild(19, "CustomElementRegistry", Some(1)),
    // The writer's own debugger realm: holds no page state.
    rebuild(20, "MrtDebuggerGlobal", None),
    // (task 355af) The operator's frame policy realm: a global of the process, in a compartment of
    // its own, which a page's bridge installs from the embedder's env before any page code runs. The
    // restored process installs its own from its configuration; what the script kept between
    // decisions is the operator's, not the page's, and starts again.
    rebuild(21, "MrtFramePolicyGlobal", None),
    // (task 355af) a worker's own global, counted by its own census: made again by its thread
    rebuild(22, "DedicatedWorkerGlobalScope", Some(1)),
    rebuild(23, "SharedWorkerGlobalScope", Some(1)),
    // (task 133e1) the global of the standalone application worker (glue/application.cpp, task
    // 1e0f0), a separate executable: a page process makes none, so one reached is refused.
    reject(81, "Application", "the application worker's global (task 133e1)"),
    // (task 7441a) the global of the pattern attribute's expressions, in a context of its own (pattern.rs)
    reject(82, "MrtPatternGlobal", "the global of the pattern attribute's expressions"),
    // Collections, element maps and CSS declarations (task 0f662): made again for their node and
    // key, from their members, or by their getter (types::LISTS)
    entry(types::NODE_LIST, "NodeList", true, Policy::Save),
    entry(types::HTML_COLLECTION, "HTMLCollection", true, Policy::Save),
    entry(types::HTML_FORM_CONTROLS_COLLECTION, "HTMLFormControlsCollection", true, Policy::Save),
    entry(types::RADIO_NODE_LIST, "RadioNodeList", true, Policy::Save),
    entry(types::HTML_OPTIONS_COLLECTION, "HTMLOptionsCollection", true, Policy::Save),
    entry(types::STYLE_SHEET_LIST, "StyleSheetList", true, Policy::Save),
    entry(types::DOM_TOKEN_LIST, "DOMTokenList", true, Policy::Save),
    entry(types::DOM_STRING_MAP, "DOMStringMap", true, Policy::Save),
    entry(types::HTML_ALL_COLLECTION, "HTMLAllCollection", true, Policy::Save),
    entry(types::NAMED_NODE_MAP, "NamedNodeMap", true, Policy::Save),
    entry(types::CSS_STYLE_PROPERTIES, "CSSStyleProperties", true, Policy::Save),
    // Ranges, traversal, selection and XML queries (task 67c73): registered again for the restored
    // arena (live boundaries, an iterator result's document watch). The window's Selection is
    // bridge.js's, made again by loading it, its state saved apart; a page makes no other.
    entry(types::RANGE, "Range", true, Policy::Save),
    entry(types::STATIC_RANGE, "StaticRange", true, Policy::Save),
    rebuild(46, "Selection", Some(0)),
    entry(types::NODE_ITERATOR, "NodeIterator", true, Policy::Save),
    entry(types::TREE_WALKER, "TreeWalker", true, Policy::Save),
    entry(types::XPATH_EVALUATOR, "XPathEvaluator", true, Policy::Save),
    entry(types::XPATH_EXPRESSION, "XPathExpression", true, Policy::Save),
    entry(types::XPATH_RESULT, "XPathResult", true, Policy::Save),
    entry(types::XSLT_PROCESSOR, "XSLTProcessor", true, Policy::Save),
    // Scheduled work, observers, abort graphs and codecs (task e39c6). A signal's followers are its
    // listeners' (made again by the loader); a runtime closure among them refuses the page.
    // An observer with records to deliver refuses the page in the census ("observers").
    entry(types::MUTATION_OBSERVER, "MutationObserver", true, Policy::Save),
    entry(types::MUTATION_RECORD, "MutationRecord", true, Policy::Save),
    entry(types::ABORT_SIGNAL, "AbortSignal", true, Policy::Save),
    entry(types::ABORT_CONTROLLER, "AbortController", true, Policy::Save),
    // A codec is reachable only through a JS-written TransformStream. One of a CompressionStream or
    // DecompressionStream's codec is made on its first chunk (task 11b1a): a stream no input reached
    // has none, and the restored runtime makes it on first use. One flushed is dropped. One with input
    // consumed and not flushed cannot be made again at all (zlib's and Brotli's state is not
    // exportable): refused while its writable is open, counted as saved once no input can reach it.
    entry(57, "CompressionAlgorithms", true, Policy::Save),
];

/// The registry entry for `class`, if any.
pub fn registry_entry(class: &str) -> Option<&'static TypeEntry> {
    REGISTRY.iter().find(|entry| entry.class == class)
}

/// Where a save stops early, for lifecycle tests; or (DebuggerReads) how it reads the page.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// Fail after writing the temporary image, before publication.
    FailBeforePublish,
    /// End the process without cleanup after writing the temporary image, before publication.
    ExitBeforePublish,
    /// (task 1868e) Save as usual, but read every object through the Debugger, not plain objects
    /// and arrays through plainObjectData: a test compares the two images' graphs.
    DebuggerReads,
}

/// What a save or restore needs from the embedder.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// The profile the page belongs to. An image restores only into the same profile.
    pub profile: String,
    /// The storage partition the page's profile data is under (task 7cf87): the key the embedder's
    /// API service files the page's cookies, storage, IndexedDB and protected keys by, such as its
    /// site, top-level site and foreign-ancestor bit. An image restores only into the same one, so
    /// a restored page never reads another partition's data. Up to [`MAX_PARTITION_BYTES`].
    pub partition: String,
    #[doc(hidden)]
    pub fault: Fault,
    /// (task ef234) Write the JSON image (format 35) instead of the binary one ([`binary`], the
    /// default since ef234). Kept only to compare the two formats (task dbd7c); restore reads both.
    pub json: bool,
    /// (task c9ec5) For tests: a binary save also has capture.js write the graph's JSON, and is
    /// refused unless capture.js's binary graph sections (the page's and each worker's) are the
    /// bytes [`binary`]'s encoder makes of that JSON.
    #[doc(hidden)]
    pub check_encoder: bool,
}

/// (task c9ec5) How [`capture`] gets the graph from capture.js: as its JSON text (a JSON image), or
/// as the binary graph section encode.js makes (`binary`), with the JSON as well to compare (`check`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct GraphForm {
    pub(crate) binary: bool,
    pub(crate) check: bool,
    /// (task ecc1f) the heap image experiment: opt-in with MRT_HEAP_IMAGE=1, on a binary save with
    /// an engine built with it; the page's own graph only, never a worker's
    pub(crate) heap: bool,
}

impl GraphForm {
    fn of(config: &Config) -> GraphForm {
        let heap = !config.json && std::env::var("MRT_HEAP_IMAGE").as_deref() == Ok("1") && crate::heap_image_engine();
        GraphForm { binary: !config.json, check: !config.json && config.check_encoder, heap }
    }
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

fn check_profile(config: &Config) -> bool {
    !config.profile.is_empty() && config.profile.len() <= MAX_PROFILE_BYTES && config.partition.len() <= MAX_PARTITION_BYTES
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

/// (task 6faff) The largest nursery the save's walk runs with: a page whose GC heap is at least half
/// of it walks with a nursery the size of its heap, up to this (`__mrtDebuggerEval` in the glue). The
/// walk's Debugger makes every minor GC trace one wrapper per object reached so far, so with the
/// nursery the walk's garbage leaves (2 MiB) its time grew with the square of the records. On
/// `near-limit-binary` (515,014 records, a 40 MB heap) 32 MiB takes the walk from 3.95 to 2.96 s;
/// 8 and 16 MiB gave 3.47 and 3.42 s. Given to every page, it cost the small ones (3 MB heaps) up to
/// 17 ms and 21 MB more peak; they keep their own.
const SAVE_NURSERY_BYTES: u32 = 32 << 20;

/// [`debugger_eval`] with a nursery that grows with the page's heap, up to `nursery` bytes, while
/// `script` runs ([`SAVE_NURSERY_BYTES`]).
fn debugger_eval_nursery(page: &mut Page, script: &str, filename: &str, nursery: u32) -> String {
    let literal = serde_json::to_string(script).unwrap();
    page.eval_string(&format!("__mrtDebuggerEval({literal}, {nursery})"), filename)
}

/// Record `page`'s bootstrap state, which [`save`] compares the page against and the image
/// carries. Call it after making the page and before any page code runs; a page saved without
/// it is refused. Costs a walk of the built-ins and the store of them a save compares against (task
/// 15e1b; about 45 ms on a bridge page, 24 of them the store's).
pub fn prepare(page: &mut Page) -> Result<(), Error> {
    // (task 5da5c) each window the page makes from now on records its own baseline when it is made
    page.checkpoint_set_window_script(&window_script());
    // (task 355af) and each worker it starts records its own before its script runs
    page.host_mut().checkpoint_workers = true;
    let result = debugger_eval(page, &format!("({BASELINE})({BOOTSTRAP}, {RUNTIME})"), "checkpoint-prepare");
    let (json, runtime) = split_baseline(&result).ok_or(Error::Ineligible("bootstrap baseline failed".into()))?;
    let hash = hash(&json);
    // The walk's debugger realm is garbage now; without a GC it stays for the page's lifetime.
    page.gc();
    let census = bootstrap_census(page)?;
    page.checkpoint_baseline = Some(Baseline { json, hash, census, runtime });
    Ok(())
}

/// The baseline script a window runs when it is made (task 5da5c): the same as the page's.
fn window_script() -> String {
    format!("({BASELINE})({BOOTSTRAP}, {RUNTIME})")
}

/// A frame window's baseline as the writer takes it, {base, runtime}, and the hash of its base, which
/// the image carries; None when the window recorded none.
fn window_baseline(window: &crate::CheckpointWindow) -> Option<(Value, String)> {
    let (base, runtime) = split_baseline(&window.baseline)?;
    let hash = hash(&base);
    Some((json!({ "base": serde_json::from_str::<Value>(&base).ok()?, "runtime": serde_json::from_str::<Value>(&runtime).ok()? }), hash))
}

/// The census of a page whose bootstrap just ran, per class. Admission counts only what the page
/// holds beyond it, for every class.
fn bootstrap_census(page: &mut Page) -> Result<HashMap<String, usize>, Error> {
    let report = page.checkpoint_fixture_census().map_err(|why| Error::Ineligible(format!("bootstrap census: {why}")))?;
    Ok(census_counts(&report).into_iter().map(|(class, count)| (class.to_string(), count)).collect())
}

/// What the writer needs: record type IDs, limits, staging names, the tasks it names in
/// refusals, the preserved reflectors, the frame windows' baselines (task 5da5c), and whether the
/// global is a worker's (task 355af).
fn writer_spec(preserved: &[u32], windows: &[Value], worker: bool, debugger_reads: bool, form: GraphForm) -> Value {
    json!({
        // (task c9ec5) the graph as binary bytes, not JSON text; and both, to compare
        "binary": form.binary,
        "checkEncoder": form.check,
        // (task ecc1f) the heap image experiment, for the page's graph
        "heapImage": form.heap && !worker,
        "types": record_types(),
        "limits": {
            "records": MAX_RECORDS,
            "properties": MAX_PROPERTIES,
            "objectProperties": MAX_OBJECT_PROPERTIES,
            "entries": MAX_ENTRIES,
            "name": MAX_NAME_BYTES,
            "string": MAX_STRING_BYTES,
            "strings": MAX_IMAGE_BYTES,
            "source": MAX_SOURCE_BYTES,
            "buffer": MAX_BUFFER_BYTES,
            "bindings": MAX_BINDINGS,
        },
        "task": JS_TASK,
        "tasks": NATIVE_TASKS.iter().map(|&(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        "staging": STAGING,
        // (task 30f05) refused for good, as Gecko's bfcache refuses them (PAGE_LOADING, ACTIVE_LOCK);
        // a closure the driver queued, which only the driver can queue again
        "loading": LOADING_REFUSAL,
        "locks": LOCKS_REFUSAL,
        "driverTask": DRIVER_TASK_REFUSAL,
        "preserved": preserved,
        "runtime": runtime_spec(worker),
        "windows": windows,
        "worker": worker,
        // (task 1868e) plain objects and arrays read by plainObjectData (Fault::DebuggerReads: not)
        "plainNative": !debugger_reads,
    })
}

/// The runtime rules, as the writer and the external check read them. A worker's (task 355af) are
/// [`RUNTIME_RULES`] with [`WORKER_RULES`] over them.
fn runtime_spec(worker: bool) -> Value {
    let worker_rules: &[(&str, &str)] = if worker { WORKER_RULES } else { &[] };
    json!({
        "files": RUNTIME_FILES,
        "rules": RUNTIME_RULES.iter().chain(worker_rules).map(|&(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        "interfaces": INTERFACE_RULES.iter().map(|&(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        "frameRules": FRAME_RULES.iter().map(|&(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        "frameResets": FRAME_RESETS,
        "alwaysSaved": ALWAYS_SAVED,
    })
}

fn record_types() -> Value {
    let types = json!({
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
        "handlerFunction": types::HANDLER_FUNCTION,
        "blob": types::BLOB,
        "attr": types::ATTR,
        "implementation": types::DOM_IMPLEMENTATION,
        "DOMParser": types::DOM_PARSER,
        "XMLSerializer": types::XML_SERIALIZER,
        "validity": types::VALIDITY_STATE,
        "EventTarget": types::EVENT_TARGET,
        "event": types::EVENT,
        "part": types::DEVICE_PART,
        "exception": types::DOM_EXCEPTION,
        "NodeList": types::NODE_LIST,
        "lists": types::LISTS.iter().map(|&(id, name)| (name.to_string(), json!(id))).collect::<serde_json::Map<_, _>>(),
        "listNames": types::LISTS.iter().map(|&(id, name)| (id.to_string(), json!(name))).collect::<serde_json::Map<_, _>>(),
        "Range": types::RANGE,
        "StaticRange": types::STATIC_RANGE,
        "NodeIterator": types::NODE_ITERATOR,
        "TreeWalker": types::TREE_WALKER,
        "XPathEvaluator": types::XPATH_EVALUATOR,
        "XPathExpression": types::XPATH_EXPRESSION,
        "XPathResult": types::XPATH_RESULT,
        "XSLTProcessor": types::XSLT_PROCESSOR,
        "AbortSignal": types::ABORT_SIGNAL,
        "AbortController": types::ABORT_CONTROLLER,
        "MutationObserver": types::MUTATION_OBSERVER,
        "MutationRecord": types::MUTATION_RECORD,
    });
    // (task a6bb2; apart, for the json! macro's recursion limit)
    let builtins = json!({
        "proxy": types::PROXY,
        "view": types::CROSS_ORIGIN_VIEW,
        "remote": types::REMOTE_WINDOW,
        "location": types::CROSS_ORIGIN_LOCATION,
        "symbol": types::SYMBOL,
        "typed": types::TYPED_ARRAY,
        "dataView": types::DATA_VIEW,
        "date": types::DATE,
        "regexp": types::REGEXP,
        "error": types::ERROR,
        "wrapper": types::WRAPPER,
        "promise": types::PROMISE,
        "bound": types::BOUND_FUNCTION,
        "class": types::CLASS,
        "member": types::MEMBER,
        "weakRef": types::WEAK_REF,
        "revoke": types::REVOKE,
        "listIterator": types::LIST_ITERATOR,
        "resolver": types::RESOLVER,
        "step": types::STREAM_STEP,
        "intl": types::INTL,
        "temporal": types::TEMPORAL,
    });
    let mut all = types;
    all.as_object_mut().unwrap().extend(builtins.as_object().unwrap().clone());
    all
}

/// The start of an image's first line (task 05aad): this, 64 hex digits of the SHA-256 digest of
/// the body, and a newline. The body, the image's JSON, follows.
pub const SEAL_PREFIX: &[u8] = b"tabbraid-checkpoint sha256:";
/// The first line's length: [`SEAL_PREFIX`], the digest's 64 hex digits and the newline.
pub const SEAL_BYTES: usize = SEAL_PREFIX.len() + 64 + 1;

/// The first line of an image whose body is `body`: [`SEAL_PREFIX`], the body's digest, a newline.
fn seal_line(body: &[u8]) -> Vec<u8> {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(body);
    let mut line = Vec::with_capacity(SEAL_BYTES);
    line.extend_from_slice(SEAL_PREFIX);
    for byte in digest {
        line.extend_from_slice(format!("{byte:02x}").as_bytes());
    }
    line.push(b'\n');
    line
}

/// The image of `body` (the image's JSON): its digest line followed by the body. Save writes
/// these two parts without joining them; this is for tests and tools that change an image.
pub fn seal(body: &[u8]) -> Vec<u8> {
    let mut image = seal_line(body);
    image.extend_from_slice(body);
    image
}

/// The body of `image` if its first line is a digest line that matches the rest; `None` for an
/// image that is empty, truncated, unsealed or changed anywhere.
pub fn unseal(image: &[u8]) -> Option<&[u8]> {
    let (line, body) = (image.get(..SEAL_BYTES)?, &image[SEAL_BYTES..]);
    (line == seal_line(body).as_slice()).then_some(body)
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
/// temporary file is removed. The image is `seal` (the digest line) followed by `bytes` (the body).
fn publish(path: &Path, seal: &[u8], bytes: &[u8], fault: Fault) -> Result<(), Error> {
    let tmp = temporary(path);
    let fail = |err: std::io::Error| {
        let _ = std::fs::remove_file(&tmp);
        Error::Write(err.to_string())
    };
    let mut file = std::fs::File::create(&tmp).map_err(fail)?;
    file.write_all(seal).and_then(|()| file.write_all(bytes)).and_then(|()| file.sync_all()).map_err(fail)?;
    drop(file);
    match fault {
        Fault::None | Fault::DebuggerReads => {}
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
/// its count. `saved` is how many instances of each Save class the writer recorded. `base` is the
/// baseline's census: what the bootstrap made, which the restore's bootstrap makes again, is not
/// page state and counts for no class.
/// `windows` frame windows (task 5da5c) each made what a page window's bootstrap makes, and a
/// WindowProxy: their counts are allowed as the page's are.
fn admit(
    counts: &[(&str, usize)],
    base: &HashMap<String, usize>,
    windows: usize,
    saved: impl Fn(&str) -> Option<usize>,
) -> Result<(), Error> {
    for &(class, count) in counts {
        let Some(entry) = registry_entry(class).filter(|entry| entry.native) else {
            continue;
        };
        let made = base.get(class).copied().unwrap_or(0) * (1 + windows) + if class == "WindowProxy" { windows } else { 0 };
        let count = count.saturating_sub(made);
        if count == 0 {
            continue;
        }
        let limit = match entry.policy {
            Policy::Reject(why) => return Err(Error::Ineligible(format!("unsupported native state: {why}"))),
            Policy::Rebuild { bootstrap } => bootstrap.map(|n| n * (1 + windows)),
            Policy::Save => saved(class),
        };
        if class == "Proxy" && limit.is_some_and(|limit| count > limit) {
            return Err(Error::Ineligible(format!("unsupported JS state: scripted Proxy of the runtime (task {RUNTIME_TASK})")));
        }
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
    if !check_profile(config) {
        return Err(Error::Ineligible("invalid profile ID".into()));
    }
    let build = build_id()?;
    // A temporary image is never read. One left by an interrupted save is discarded.
    let _ = std::fs::remove_file(temporary(path));
    SAVE_PHASES.with(|p| *p.borrow_mut() = (Some(std::time::Instant::now()), Vec::new()));
    let form = GraphForm::of(config);
    let mut captured = capture(page, false, config.fault == Fault::DebuggerReads, form)?;
    // (task 355af) The shared pause: the page is at a task boundary and its workers wait for it, so
    // each worker saves its state now. One that cannot refuses the page's save, and nothing is
    // published: the page and every worker go on as they were (the writers only read).
    if !page.host_mut().worker_pending.iter().all(|(_, items)| items.is_empty()) {
        return Err(Error::Ineligible(format!("message from a worker on its way (task {FRAMES_TASK})")));
    }
    let (workers, worker_ids) = page.host_mut().workers.checkpoint(form).map_err(|why| Error::Ineligible(format!("unsupported worker state: {why}")))?;
    if workers.len() > MAX_WORKERS || worker_ids > MAX_WORKER_IDS {
        return Err(Error::Ineligible("too many workers".into()));
    }
    save_lap("workers");
    let result = &captured.result;
    let records = result["records"].as_u64().unwrap_or(0) as usize;
    let windows = &captured.windows;

    let mut image = json!({
        "bridge": page.bridge_url,
        // (task 64af4) what the page's global was made from: its origin, secure context and isolation
        "global": { "origin": page.global.origin, "secure": page.global.secure_context, "isolated": page.global.cross_origin_isolated },
        "bootstrap": {
            "base": captured.base,
            "lazy": result["bootstrap"]["lazy"],
            "hashes": result["bootstrap"]["hashes"],
            "made": result["bootstrap"]["made"],
        },
        // (task 5da5c) the frame windows in realm order: what makes each again, and its bootstrap's hash
        "windows": windows.iter().zip(&captured.window_hashes).map(|(w, hash)| json!({
            "doc": w.doc, "frame": w.frame, "initialDoc": w.initial_doc, "origin": w.origin, "secure": w.secure,
            "isolated": w.isolated, "base": hash, "closed": w.closed, "proxy": w.proxy, "creation": w.creation,
            // (task 64af4) a root window's viewport; null for a frame's window
            "viewport": w.viewport.map(|(width, height)| json!([width, height])),
        })).collect::<Vec<_>>(),
        // (task 355af) the live workers by id, each with what started it and its own state; the
        // length of the page's worker list, whose ended ids stay taken
        // (task c9ec5) a binary save's worker graphs are not in it: they are graph sections of their own
        "workers": workers.iter().map(|(id, start, image, _)| {
            let mut worker = json!({
                "id": id, "config": start.config, "origin": start.origin, "secure": start.secure, "isolated": start.isolated,
                "shared": start.shared,
                "bootstrap": image["bootstrap"],
            });
            if !form.binary {
                worker["graph"] = image["graph"].clone();
            }
            worker
        }).collect::<Vec<_>>(),
        "workerIds": worker_ids,
        "host": page.host_mut().checkpoint_state(),
    });
    let arena = page.dom().to_bytes();
    if form.binary {
        let graph = captured.graph_bytes.take().ok_or(Error::Ineligible("JS graph capture failed".into()))?;
        let heap = captured.heap_bytes.take();
        drop(captured);
        let workers = workers.into_iter().map(|(.., graph)| graph.ok_or(Error::Ineligible("unsupported worker state: worker checkpoint failed".into())))
            .collect::<Result<Vec<_>, _>>()?;
        return save_binary(path, config, &build, image, &arena, &graph, &workers, heap.as_deref(), records);
    }
    // (the header's keys; serde_json's maps keep keys sorted, so the bytes are as before c39cc)
    let header = image.as_object_mut().unwrap();
    header.insert("format".into(), json!(FORMAT));
    header.insert("version".into(), json!(FORMAT_VERSION));
    header.insert("registry".into(), json!(REGISTRY_VERSION));
    header.insert("build".into(), json!(build));
    header.insert("profile".into(), json!(config.profile));
    header.insert("partition".into(), json!(config.partition));
    // (task 55c8e: base64, not a list of numbers, which took 2.7 bytes of the image per byte)
    header.insert("arena".into(), json!(base64_encode(&arena)));
    drop(arena);
    let mut bytes = serde_json::to_vec(&image).unwrap();
    drop(image);
    // (task 1868e) the graph as capture.js wrote it, the image's last key: not read into a Value and
    // written again (13 MB on synthetic-js, 250 ms of the save's pause)
    debug_assert_eq!(bytes.last(), Some(&b'}'));
    bytes.pop();
    bytes.extend_from_slice(b",\"graph\":");
    bytes.extend_from_slice(captured.graph().as_bytes());
    bytes.push(b'}');
    drop(captured);
    if (SEAL_BYTES + bytes.len()) as u64 > MAX_IMAGE_BYTES {
        return Err(Error::Ineligible("image too large".into()));
    }
    // (task 05aad) the body's digest, which restore checks before it reads anything else
    save_lap("serialize");
    let seal = seal_line(&bytes);
    save_lap("digest");
    publish(path, &seal, &bytes, config.fault)?;
    save_lap("publish");
    Ok(SaveReport { bytes: SEAL_BYTES + bytes.len(), records })
}

/// (task c39cc) The rest of [`save`] for a binary image: `meta` is the image's keys but the header's,
/// the arena's and the graph's. (task c9ec5) `graph` and `workers` are the graph sections capture.js
/// made (encode.js), the page's and each worker's in meta's `workers` order, put in as they are; the
/// size limit, the digest and the publication are the JSON image's.
#[allow(clippy::too_many_arguments)]
fn save_binary(
    path: &Path,
    config: &Config,
    build: &str,
    meta: Value,
    arena: &[u8],
    graph: &[u8],
    workers: &[Vec<u8>],
    heap: Option<&[u8]>,
    records: usize,
) -> Result<SaveReport, Error> {
    let header = binary::Header { registry: REGISTRY_VERSION as u32, build, profile: &config.profile, partition: &config.partition };
    let (seal, bytes) = binary::encode_image_with_heap(&header, &meta, arena, graph, workers, heap)?;
    if (seal.len() + bytes.len()) as u64 > MAX_IMAGE_BYTES {
        return Err(Error::Ineligible("image too large".into()));
    }
    save_lap("serialize");
    publish(path, &seal, &bytes, config.fault)?;
    save_lap("publish");
    Ok(SaveReport { bytes: seal.len() + bytes.len(), records })
}

/// What [`capture`] took from a page or a worker.
struct Captured {
    /// capture.js's result but the graph: {bootstrap, counts, records}
    result: Value,
    /// (task 1868e) capture.js's text: the result's line, then from `graph_at` the graph's JSON (none
    /// for a binary save, task c9ec5, but to check its encoder)
    text: String,
    graph_at: usize,
    /// (task c9ec5) for a binary save, the graph section encode.js made
    graph_bytes: Option<Vec<u8>>,
    /// (task ecc1f) the heap image the engine wrote, when the graph names its cells
    heap_bytes: Option<Vec<u8>>,
    /// the hash of the baseline the page was checked against
    base: String,
    /// (task 5da5c) the frame windows the census admitted, and the hashes of their baselines
    windows: Vec<crate::CheckpointWindow>,
    window_hashes: Vec<String>,
}

impl Captured {
    /// The graph's JSON, as capture.js wrote it.
    fn graph(&self) -> &str {
        &self.text[self.graph_at..]
    }
}

/// Check `page` (a window's page, or a worker's: `worker`) against its baseline and the registry,
/// and walk its realms: the part of a save before anything is written. On an error the page keeps
/// running unchanged.
fn capture(page: &mut Page, worker: bool, debugger_reads: bool, form: GraphForm) -> Result<Captured, Error> {
    let baseline = page.checkpoint_baseline.clone().ok_or(Error::Ineligible("no bootstrap baseline".into()))?;

    // Collect first: garbage is not page state, and an earlier capture's debugger leaves debug
    // environment proxies in the page compartment until a GC (they would count as Proxy objects).
    page.gc();
    // Native admission: task boundary, no scheduled work, no other realm or parser, and no
    // embedding class the registry rejects beyond what the bootstrap made. The census evicts the nursery. The Save classes are
    // checked against what the writer saved, after the walk.
    // Pending timers are counted, not refused: the writer saves the page's (task e39c6).
    let census = page.checkpoint_census(true).map_err(Error::Ineligible)?;
    save_lap("census");
    // Live connections and requests in flight poll with timers: name them first (the runtime's busy
    // rules), before the writer reaches their timers or objects.
    if census.lines().any(|line| line.starts_with("Timers\t")) {
        let script = format!("({EXTERNAL})({RUNTIME}, {}, {})", baseline.json, runtime_spec(worker));
        let external = debugger_eval(page, &script, "checkpoint-external");
        page.gc();
        if external != "ok" {
            return Err(Error::Ineligible(if external.is_empty() { "pending-tasks".into() } else { external }));
        }
    }
    let counts = census_counts(&census);
    // (task 5da5c) the frame windows the census admitted, each with the baseline it recorded
    let windows = if worker { Vec::new() } else { page.checkpoint_windows() };
    let mut window_specs = Vec::new();
    let mut window_hashes = Vec::new();
    for window in &windows {
        let (spec, hash) = window_baseline(window).ok_or(Error::Ineligible("frame window baseline failed".into()))?;
        window_specs.push(spec);
        window_hashes.push(hash);
    }
    if windows.len() > MAX_WINDOWS {
        return Err(Error::Ineligible("too many frame windows".into()));
    }
    admit(&counts, &baseline.census, windows.len(), |_| None)?;
    save_lap("admit");

    // The JS realm walk, through the debugger. The native hook stages the live reflectors by node
    // ID and the preserved Attrs; page code never runs while they are defined.
    let preserved = page.checkpoint_preserved_nodes();
    let staged = page.checkpoint_stage_reflectors();
    page.host_mut().checkpoint_graph = None;
    let text = if staged {
        let capture = format!(
            "({CAPTURE})({}, {}, {}, {BOOTSTRAP}, {RUNTIME}, {CLASSES}, {ENCODE})",
            writer_spec(&preserved, &window_specs, worker, debugger_reads, form),
            baseline.json,
            baseline.runtime
        );
        page.host_mut().checkpoint_services = true;
        let result = debugger_eval_nursery(page, &capture, "checkpoint-capture", SAVE_NURSERY_BYTES);
        page.host_mut().checkpoint_services = false;
        result
    } else {
        String::new()
    };
    let graph_bytes = page.host_mut().checkpoint_graph.take();
    let heap_bytes = page.host_mut().checkpoint_heap.take();
    page.eval("delete globalThis.checkpointReflectors; delete globalThis.checkpointAttrs;", "checkpoint-capture");
    if !staged {
        return Err(Error::Ineligible("reflectors could not be staged".into()));
    }
    save_lap("walk");
    // (task 1868e) only the first line is read here; {error} has no second
    let (head, graph_at) = match text.find('\n') {
        Some(at) => (&text[..at], at + 1),
        None => (text.as_str(), text.len()),
    };
    let result: Value = serde_json::from_str(head).map_err(|_| Error::Ineligible("JS graph capture failed".into()))?;
    save_lap("parse");
    if let Some(error) = result["error"].as_str() {
        return Err(Error::Ineligible(format!("unsupported JS state: {error}")));
    }
    // (task c9ec5) encode.js's time, inside the walk's
    if let Some(ms) = result["encodeMs"].as_f64() {
        save_note("graph_encode", ms);
    }
    if (!form.binary || form.check) && graph_at == text.len() || form.binary && graph_bytes.is_none() {
        return Err(Error::Ineligible("JS graph capture failed".into()));
    }
    if form.check {
        let graph: Graph = serde_json::from_str(&text[graph_at..]).map_err(|_| Error::Ineligible("JS graph capture failed".into()))?;
        if graph_bytes.as_deref() != Some(&binary::encode_graph(&graph)[..]) {
            return Err(Error::Ineligible("encode.js's graph section differs from binary.rs's (task c9ec5)".into()));
        }
    }
    // Every instance of a saved native class the census found must be one the writer saved.
    let saved = &result["counts"];
    admit(&counts, &baseline.census, windows.len(), |class| match class {
        "Node" => None,
        _ => Some(saved[class].as_u64().unwrap_or(0) as usize),
    })?;
    // (task ecc1f) the heap image, when the graph names its cells
    let heap_bytes = heap_bytes.filter(|_| result["heapCells"].as_u64().unwrap_or(0) > 0);
    if let Some(cells) = result["heapCells"].as_u64() {
        save_note("heap_cells", cells as f64);
    }
    Ok(Captured { result, text, graph_at, graph_bytes, heap_bytes, base: baseline.hash, windows, window_hashes })
}

/// (task c9ec5) For tests: whether encode.js makes of graph `expr` (a JS expression, evaluated in a
/// debugger global of `page`) the graph section [`binary`]'s encoder makes of its JSON text. Err:
/// encode.js's error (it refuses a lone surrogate) or where the two differ.
#[doc(hidden)]
pub fn check_encoder(page: &mut Page, expr: &str) -> Result<(), String> {
    page.host_mut().checkpoint_graph = None;
    let script = format!(
        "(() => {{ const g = ({expr}); try {{ const {{ bytes, length }} = ({ENCODE}).graph(g); \
         checkpointGraphOut(bytes, length); }} catch (e) {{ return 'error: ' + e.message; }} return JSON.stringify(g); }})()"
    );
    let text = debugger_eval(page, &script, "checkpoint-encode");
    let bytes = page.host_mut().checkpoint_graph.take();
    if let Some(error) = text.strip_prefix("error: ") {
        return Err(error.to_string());
    }
    let graph: Graph = serde_json::from_str(&text).map_err(|e| format!("JSON not readable: {e}: {text}"))?;
    let expected = binary::encode_graph(&graph);
    let bytes = bytes.ok_or("no graph section")?;
    if bytes != expected {
        let at = bytes.iter().zip(&expected).position(|(a, b)| a != b).unwrap_or(bytes.len().min(expected.len()));
        return Err(format!("differs at byte {at} of {} / {}: {text}", bytes.len(), expected.len()));
    }
    Ok(())
}

/// (task 355af) A worker's part of its page's checkpoint, on the worker's thread: its bootstrap and
/// its graph, as the page's image carries them for it. The worker keeps running either way. (task
/// c9ec5) For a binary save the graph is the graph section encode.js made, beside the JSON.
pub(crate) fn capture_worker(page: &mut Page, form: GraphForm) -> Result<(Value, Option<Vec<u8>>), Error> {
    let mut captured = capture(page, true, false, form)?;
    let result = &captured.result;
    let mut image = json!({
        "bootstrap": { "base": captured.base, "lazy": result["bootstrap"]["lazy"], "hashes": result["bootstrap"]["hashes"],
            "made": result["bootstrap"]["made"] },
    });
    if !form.binary {
        image["graph"] = serde_json::from_str(captured.graph()).map_err(|_| Error::Ineligible("JS graph capture failed".into()))?;
    }
    Ok((image, captured.graph_bytes.take()))
}

/// A validated image, ready to allocate.
pub(crate) struct Image {
    /// The URL the source page loaded the bridge at; None for a page without the bridge.
    bridge: Option<String>,
    /// (task 64af4) what the source page's global was made from
    global: crate::GlobalOptions,
    /// The runtime bindings the "save" rules saved, as JSON [[key, value]...], and the page's clock.
    runtime: Value,
    /// The runtime tables' entries the "nodes" rules saved (tables.js), as JSON.
    tables: Value,
    /// The Host's page state outside the arena (Host::checkpoint_state).
    host: Value,
    clock: Option<f64>,
    /// The bootstrap hash, interfaces resolved after the baseline and their hashes.
    base: String,
    lazy: Value,
    hashes: Value,
    /// (task b9d00) the lazy names the source recorded as made, and the hash each had then
    made: Value,
    /// The validated graph for restore.js: the loader's JSON (slots.rs) of a JSON image, the slots
    /// of a binary one (task 6284c, handoff.rs).
    graph: LoaderGraph,
    /// Names of the global lexical bindings, to declare before the graph is made.
    lexicals: Vec<String>,
    /// (task a6bb2) names of the global const bindings, declared after the graph with its values
    consts: Vec<String>,
    /// (task 602f2) names of the global lexical bindings not initialized yet, declared by a script that
    /// throws first
    dead: Vec<String>,
    /// The function sources, for the parse check: [source] or, for a method (task a6bb2), [source,
    /// kind, key].
    sources: Vec<Value>,
    /// (task 5da5c) the frame windows, in realm order: how to make each again and the hash of its
    /// bootstrap, and its state
    windows: Vec<(crate::CheckpointWindow, String)>,
    frames: Vec<FrameChecked>,
    /// (task 355af) the live workers: id, start and their own image, checked by [`open`] (task
    /// ef234: not JSON text read again on the worker's thread),
    /// and the length of the page's worker list
    workers: Vec<(usize, crate::worker::WorkerStart, Box<Image>)>,
    worker_ids: usize,
    /// the worker ids the graph's live Workers name
    worker_objects: Vec<u64>,
    /// (task ecc1f) the page's heap image (checked by the engine when it restores the cells) and its
    /// cell count, which the graph's placeholders name; none for a worker
    heap: Option<Vec<u8>>,
    heap_cells: u64,
}

/// Restore the page saved at `path` (opt-in; in a fresh process, or any process of the same build).
///
/// Reads at most [`MAX_IMAGE_BYTES`], checks the header against this build, the registry and
/// `config.profile`, and validates every record before making the page. Then records the new page's
/// baseline as [`prepare`] does and checks its bootstrap against the image's, makes the records, resolves references and
/// scopes, attaches native records and defines the page's globals. On an error no page exists any
/// more; no page code ran. The restored page can be saved again.
pub fn restore(path: &Path, config: &Config) -> Result<Page, Error> {
    RESTORE_PHASES.with(|p| *p.borrow_mut() = (Some(std::time::Instant::now()), Vec::new()));
    RESTORE_PEAKS.with(|p| p.borrow_mut().clear());
    let (dom, mut image) = open(path, config)?;
    restore_lap("open");
    let mut page = Page::with_global(dom, &image.global);
    // A bridge page's runtime is made again by loading the bridge at the source's URL; its requests
    // go to this process's driver.
    if let Some(url) = &image.bridge {
        page.enable_bridge();
        if !page.load_bridge(url) {
            return Err(Error::Rejected("bridge failed"));
        }
    }
    restore_lap("bootstrap");
    restore_into(&mut page, &image, None)?;
    // (task 355af) the workers, each on a thread of its own under its id, made again from its state;
    // their Worker objects were made with the graph. One that fails rejects the page, whose workers
    // end with it.
    let echo = page.host_mut().echo_console;
    page.host_mut().checkpoint_workers = true;
    for (id, start, worker) in std::mem::take(&mut image.workers) {
        page.host_mut().workers.restore(id, start, worker, echo).map_err(|_| Error::Rejected("invalid worker"))?;
    }
    page.host_mut().workers.reserve(image.worker_ids);
    restore_lap("workers");
    Ok(page)
}

thread_local! {
    /// (task c91fd) Where the last [`restore`] on this thread spent its time: each phase's name and
    /// its milliseconds, in order. See [`restore_phases`].
    static RESTORE_PHASES: std::cell::RefCell<(Option<std::time::Instant>, Vec<(&'static str, f64)>)> =
        const { std::cell::RefCell::new((None, Vec::new())) };
}

/// (task c91fd) Close the restore's current phase as `name`: the time since the last one closed (or
/// since `restore` began).
fn restore_lap(name: &'static str) {
    RESTORE_PHASES.with(|p| {
        let mut p = p.borrow_mut();
        let now = std::time::Instant::now();
        if let Some(last) = p.0 {
            p.1.push((name, now.duration_since(last).as_secs_f64() * 1000.0));
        }
        p.0 = Some(now);
    });
    RESTORE_PEAKS.with(|p| p.borrow_mut().push((name, peak_rss_kib())));
}

thread_local! {
    /// (task 0dc13) The process's peak resident size (VmHWM, KiB) as each restore phase closed: the
    /// phase whose value first reaches the final one is where the restore's peak is.
    static RESTORE_PEAKS: std::cell::RefCell<Vec<(&'static str, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// (task 0dc13) The process's peak resident size so far, in KiB (VmHWM; 0 where /proc is missing).
fn peak_rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("VmHWM:").and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())))
        .unwrap_or(0)
}

/// (task 0dc13) The peak resident size (KiB) as each phase of the last [`restore`] on this thread
/// closed, in order: see [`restore_phases`] for the phases.
pub fn restore_peaks() -> Vec<(&'static str, u64)> {
    RESTORE_PEAKS.with(|p| p.borrow().clone())
}

thread_local! {
    /// (task 0dc13) Where the last [`save`] on this thread spent its time, as [`RESTORE_PHASES`].
    static SAVE_PHASES: std::cell::RefCell<(Option<std::time::Instant>, Vec<(&'static str, f64)>)> =
        const { std::cell::RefCell::new((None, Vec::new())) };
}

/// (task 0dc13) Close the save's current phase as `name` (see [`save_phases`]).
fn save_lap(name: &'static str) {
    SAVE_PHASES.with(|p| {
        let mut p = p.borrow_mut();
        let now = std::time::Instant::now();
        if let Some(last) = p.0 {
            p.1.push((name, now.duration_since(last).as_secs_f64() * 1000.0));
        }
        p.0 = Some(now);
    })
}

/// (task 0dc13) The phases of the last [`save`] on this thread, in order, as (name, milliseconds):
/// `census` (the GC and the census of native objects), `admit` (runtime services, frame windows'
/// baselines, admission), `walk` (capture.js walks the realm and writes its records as JSON),
/// `parse` (the line before the graph read back as a `Value`, task 1868e) and the checks of what it
/// saved, `workers` (the workers' own saves), `serialize` (the image assembled and written as JSON,
/// the graph's JSON put in as capture.js wrote it), `digest` (its SHA-256, task 05aad) and `publish`
/// (written to disk). (task c9ec5) A binary save has `graph_encode` after `walk`, the part of the
/// walk encode.js took to make the binary graph section (listed, not taken from `walk`), and its
/// `serialize` includes the digest. Partial after a refused save.
pub fn save_phases() -> Vec<(&'static str, f64)> {
    SAVE_PHASES.with(|p| p.borrow().1.clone())
}

/// (task c9ec5) A part of the save's current phase timed on its own (inside a script): listed, but
/// not taken from the phase's time.
fn save_note(name: &'static str, ms: f64) {
    SAVE_PHASES.with(|p| p.borrow_mut().1.push((name, ms)))
}

/// (task c91fd) A part of the current phase timed on its own (inside a script): listed, but not
/// taken from the phase's time.
fn restore_note(name: &'static str, ms: f64) {
    RESTORE_PHASES.with(|p| p.borrow_mut().1.push((name, ms)))
}

/// (task c91fd) The phases of the last [`restore`] on this thread, in order, as (name, milliseconds):
/// the image read (`open_read`), its digest checked (`open_digest`, task 05aad), parsed with its records as slots (`open_parse`, task 0dc13), its DOM
/// arena decoded (`open_arena`), its graph validated (`open_check`) and written as the loader's JSON
/// (`open_loader_json`) for a JSON image, as builder operations (`open_tape`, task 6284c) for a
/// binary one, and the rest of `open` (header and workers); `bootstrap`
/// (the new page's runtime and bridge), `check` (its baseline, checked against the image's, the
/// runtime bindings applied), `windows` (host state, frame windows and global bindings), `graph_parse`
/// (a JSON image's loader JSON parsed in the page realm) or `graph_build` (a binary image's graph made
/// there from its slots, task 6284c), `graph` (restore.js makes the records), `tables` (const bindings
/// and the runtime's node-keyed tables), `gc` (the loader's garbage collected) and `workers`. Empty
/// before the first restore; partial after a refused one.
pub fn restore_phases() -> Vec<(&'static str, f64)> {
    RESTORE_PHASES.with(|p| p.borrow().1.clone())
}

/// (task 6284c) The loader's JSON written for restore.js and parsed in a page realm; (task ef234)
/// in the whole process, so a worker's thread's count too.
static LOADER_JSON: [std::sync::atomic::AtomicUsize; 2] = [std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0)];

/// (task 6284c) A test aid: how many times this process wrote the loader's JSON of a graph
/// (`slots::loader_json`) and parsed one in a page or worker realm, as (written, parsed). A binary
/// image's restore does neither, for its page or its workers (task ef234).
pub fn loader_json_uses() -> (usize, usize) {
    use std::sync::atomic::Ordering::Relaxed;
    (LOADER_JSON[0].load(Relaxed), LOADER_JSON[1].load(Relaxed))
}

/// Count a use of the loader's JSON (see [`loader_json_uses`]).
fn count_loader_json(written: usize, parsed: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    LOADER_JSON[0].fetch_add(written, Relaxed);
    LOADER_JSON[1].fetch_add(parsed, Relaxed);
}

/// (task 355af) Make a worker's state again on its new thread from its part of its page's image
/// (`image`, the JSON of {bootstrap, graph}), the worker made with `config` as its Worker was: its
/// baseline recorded as `prepare` does, checked against the image's, its config given back
/// (bridge.js's workerResume) without loading its script, then its graph. The worker can be saved again.
pub(crate) fn restore_worker(page: &mut Page, image: &Image, config: &str) -> Result<(), Error> {
    if !image.windows.is_empty() {
        return Err(Error::Rejected("invalid image"));
    }
    page.host_mut().checkpoint_workers = true;
    restore_into(page, image, Some(config))
}

/// Make the state of `image` in `page`, a fresh page with its runtime loaded (a window's, or with
/// `worker` the config of a worker's, task 355af). On an error the page must be discarded.
fn restore_into(page: &mut Page, image: &Image, worker: Option<&str>) -> Result<(), Error> {
    // (task 5da5c) the frame windows made below, as each one the restored page makes later, record
    // their baselines when made
    page.checkpoint_set_window_script(&window_script());
    // The new page's baseline and the image check share one debugger realm. Between them, the
    // interfaces the source page named by script after its baseline are made again (makeInterface);
    // the check then hashes them with the other names made since the baseline. Then the runtime
    // bindings the image saved are set (apply.js).
    let runtime_files = json!(RUNTIME_FILES);
    let script = format!(
        "(() => {{ const t0 = Date.now(); const made = JSON.parse(({BASELINE})({BOOTSTRAP}, {RUNTIME})); const t1 = Date.now(); \
         const lazy = {}; lazy.forEach(makeInterface); \
         const check = ({CHECK})({BOOTSTRAP}, made.base, lazy, {}, {}, {}, {CLASSES}, {runtime_files}); const t2 = Date.now(); \
         const applied = check === 'ok' && ({APPLY})({RUNTIME}, made.base, {}); \
         return JSON.stringify({{base: made.base, runtime: made.runtime, check, applied, ms: [t1 - t0, t2 - t1, Date.now() - t2]}}); }})()",
        image.lazy,
        image.hashes,
        image.made,
        json!(image.sources),
        image.runtime
    );
    restore_lap("check_compile");
    let result: Value = serde_json::from_str(&debugger_eval(page, &script, "checkpoint-check"))
        .map_err(|_| Error::Rejected("incompatible bootstrap"))?;
    if !result["base"].is_object() || !result["runtime"].is_object() {
        return Err(Error::Rejected("incompatible bootstrap"));
    }
    // (task c91fd) the script's own split: the new page's baseline walk, the image's check (lazy
    // interfaces and function sources), the runtime bindings applied
    for (i, name) in ["check_baseline", "check_sources", "check_apply"].into_iter().enumerate() {
        restore_note(name, result["ms"][i].as_f64().unwrap_or(0.0));
    }
    restore_lap("check_eval");
    let json = result["base"].to_string();
    let runtime = result["runtime"].to_string();
    let base_json = json.clone();
    let census = bootstrap_census(page).map_err(|_| Error::Rejected("incompatible bootstrap"))?;
    restore_lap("check_census");
    let baseline = Baseline { hash: hash(&json), json, census, runtime };
    if baseline.hash != image.base {
        return Err(Error::Rejected("incompatible bootstrap"));
    }
    match result["check"].as_str() {
        Some("ok") => {}
        Some("source") => return Err(Error::Rejected("invalid function source")),
        _ => return Err(Error::Rejected("incompatible bootstrap")),
    }
    if result["applied"] != true {
        return Err(Error::Rejected("incompatible runtime state"));
    }
    restore_lap("check_rest");
    if worker.is_none() && !page.host_mut().restore_checkpoint_state(&image.host, MAX_STRING_BYTES) {
        return Err(Error::Rejected("invalid host state"));
    }
    if let Some(clock) = image.clock {
        page.eval(&format!("__mrt.setClock({clock})"), "checkpoint-restore");
    }
    page.checkpoint_baseline = Some(baseline);
    // (task 355af) a worker's config, as workerStart set it, without loading its script again
    if let Some(config) = worker {
        if page.eval_string(&format!("__mrt.workerResume({})", crate::js_string(config)), "checkpoint-restore") != "true" {
            return Err(Error::Rejected("invalid worker"));
        }
    }
    // (task 5da5c) The frame windows, in realm order: each made again for its frame element with the
    // document it was made with, then given its current document; its new baseline must hash as the
    // source window's did. Its document's URL goes to its runtime as a frame navigation tells it
    // (frameNavigated), then the check and the runtime bindings as for the page's window.
    for (i, ((window, base), frame)) in image.windows.iter().zip(&image.frames).enumerate() {
        if !page.checkpoint_open_window(window) {
            return Err(Error::Rejected("invalid frame window"));
        }
        let made = page.checkpoint_windows().get(i).cloned().ok_or(Error::Rejected("invalid frame window"))?;
        let (spec, hash) = window_baseline(&made).ok_or(Error::Rejected("incompatible bootstrap"))?;
        if &hash != base {
            return Err(Error::Rejected("incompatible bootstrap"));
        }
        let script = format!(
            "(() => {{ target.__mrt.frameNavigated({}); const made = {}; const lazy = {}; lazy.forEach(makeInterface); \
             const check = ({CHECK})({BOOTSTRAP}, made, lazy, {}, {}, [], {CLASSES}, {runtime_files}); \
             const applied = check === 'ok' && ({APPLY})({RUNTIME}, made, {}); \
             return JSON.stringify({{check, applied}}); }})()",
            json!(frame.url),
            spec["base"],
            frame.lazy,
            frame.hashes,
            frame.made,
            frame.window.runtime
        );
        let result: Value =
            serde_json::from_str(&page.checkpoint_window_eval(i + 1, &script)).map_err(|_| Error::Rejected("incompatible bootstrap"))?;
        if result["check"] != "ok" {
            return Err(Error::Rejected("incompatible bootstrap"));
        }
        if result["applied"] != true {
            return Err(Error::Rejected("incompatible runtime state"));
        }
        // (task 355af) a closed window is closed again, as its frame's removal closed it: before the
        // next window is made, which may be the same frame element's new one
        if window.closed && !page.checkpoint_close_window(i) {
            return Err(Error::Rejected("invalid frame window"));
        }
    }
    if !image.lexicals.is_empty() && !page.eval(&format!("let {};", image.lexicals.join(", ")), "checkpoint-restore") {
        return Err(Error::Rejected("invalid graph"));
    }
    // (task 602f2) the global lexical bindings not initialized yet, each window's
    if !image.dead.is_empty() && debugger_eval(page, &dead_script(&image.dead), "checkpoint-restore") != "true" {
        return Err(Error::Rejected("invalid graph"));
    }
    for (i, frame) in image.frames.iter().enumerate() {
        if !frame.window.dead.is_empty() && page.checkpoint_window_eval(i + 1, &dead_script(&frame.window.dead)) != "true" {
            return Err(Error::Rejected("invalid graph"));
        }
    }
    // (a frame window's, as a script of its global: an eval's would stay in the eval)
    for (i, frame) in image.frames.iter().enumerate() {
        if !frame.window.lexicals.is_empty() &&
            page.checkpoint_window_eval(i + 1, &global_script(&format!("let {};", frame.window.lexicals.join(", ")))) != "true"
        {
            return Err(Error::Rejected("invalid graph"));
        }
    }
    if !page.checkpoint_stage_natives() {
        return Err(Error::Rejected("invalid graph"));
    }
    restore_lap("windows");
    // (task ecc1f) the heap image's cells, made by the engine as raw tenured cells with their values,
    // staged for restore.js as checkpointHeapCells; a build without the experiment's engine refuses it
    if let Some(heap) = &image.heap {
        // (task 72925) cells in one mapped range by default; MRT_HEAP_IMAGE_LOADER=indexed takes each
        // from the free lists, the loader before it, for comparison
        let contiguous = std::env::var("MRT_HEAP_IMAGE_LOADER").as_deref() != Ok("indexed");
        match page.checkpoint_heap_image(heap, contiguous) {
            Some((cells, stats)) if cells == image.heap_cells => {
                // (task 363f4) install split into its alloc and write passes, and the relocated words;
                // (task 520ac) the string values made, and the time that took; (task 72925) the range;
                // (task e8572) its start address
                const NAMES: [&str; 16] = ["heap_cells", "heap_buffers", "heap_templates", "heap_check", "heap_shapes",
                                           "heap_install", "heap_alloc", "heap_write", "heap_relocations",
                                           "heap_strings", "heap_string_make", "heap_contiguous", "heap_register",
                                           "heap_chunks", "heap_arenas", "heap_range_start"];
                for (name, value) in NAMES.iter().zip(stats) {
                    restore_note(name, value);
                }
            }
            Some(_) => return Err(Error::Rejected("invalid heap image")),
            None if crate::heap_image_engine() => return Err(Error::Rejected("invalid heap image")),
            None => return Err(Error::Rejected("heap image needs the experiment's engine (task ecc1f)")),
        }
        restore_lap("heap_image");
    }
    // (task 0dc13) parsed straight from the loader's JSON, not from a script holding it as a literal;
    // (task 6284c) a binary image's made from its slots, which fill reads while restore.js runs
    let (parsed, filling) = match &image.graph {
        LoaderGraph::Json(json) => {
            let parsed = page.checkpoint_parse_graph(json);
            count_loader_json(0, 1);
            restore_lap("graph_parse");
            (parsed, None)
        }
        LoaderGraph::Slots(tape) => {
            let filling = handoff::Filling::new(page.js, tape);
            let parsed = handoff::build(page.js, tape);
            restore_lap("graph_build");
            (parsed, Some(filling))
        }
    };
    let script = format!("({RESTORE})((() => {{ const g = globalThis.$mrtGraph; delete globalThis.$mrtGraph; return g; }})(), {});", record_types());
    page.host_mut().checkpoint_services = true;
    let ok = parsed && page.eval(&script, "checkpoint-restore");
    page.host_mut().checkpoint_services = false;
    drop(filling);
    page.eval("delete globalThis.checkpointNatives;", "checkpoint-restore");
    if !ok {
        page.eval("delete globalThis.checkpointCells; delete globalThis.checkpointHandlers;", "checkpoint-restore");
        return Err(Error::Rejected("invalid graph"));
    }
    restore_lap("graph");
    // (task a6bb2) each window's global const bindings, with the values restore.js staged
    let declare = |consts: &[String]| {
        global_script(&format!(
            "const {}; delete globalThis.$mrtCheckpointConsts;",
            consts.iter().enumerate().map(|(i, name)| format!("{name} = $mrtCheckpointConsts[{i}]")).collect::<Vec<_>>().join(", ")
        ))
    };
    let mut declared = image.consts.is_empty() || debugger_eval(page, &declare(&image.consts), "checkpoint-consts") == "true";
    for (i, frame) in image.frames.iter().enumerate() {
        declared = declared && (frame.window.consts.is_empty() || page.checkpoint_window_eval(i + 1, &declare(&frame.window.consts)) == "true");
    }
    if !declared {
        page.eval("delete globalThis.checkpointCells; delete globalThis.checkpointHandlers;", "checkpoint-restore");
        return Err(Error::Rejected("invalid graph"));
    }
    // The runtime's tables keyed by nodes, now that the nodes and values exist (tables.js): each frame
    // window's (task 5da5c), then the page's.
    for (i, frame) in image.frames.iter().enumerate() {
        let made = page.checkpoint_windows().get(i).cloned().ok_or(Error::Rejected("invalid frame window"))?;
        let (spec, _) = window_baseline(&made).ok_or(Error::Rejected("incompatible bootstrap"))?;
        let script = format!("({TABLES})({RUNTIME}, {}, {}, true)", spec["base"], frame.window.tables);
        if page.checkpoint_window_eval(i + 1, &script) != "true" {
            page.eval("delete globalThis.checkpointCells; delete globalThis.checkpointHandlers;", "checkpoint-restore");
            return Err(Error::Rejected("incompatible runtime state"));
        }
    }
    let script = format!("({TABLES})({RUNTIME}, {}, {}, false)", base_json, image.tables);
    let tables = debugger_eval(page, &script, "checkpoint-tables");
    page.eval("delete globalThis.checkpointCells; delete globalThis.checkpointHandlers;", "checkpoint-restore");
    if tables != "true" {
        return Err(Error::Rejected("incompatible runtime state"));
    }
    restore_lap("tables");
    // The check's debugger realm and the loader's program are garbage.
    page.gc();
    restore_lap("gc");
    Ok(())
}

/// A debugger-realm script that runs `code` as a script of the window's global (task a6bb2): its
/// `let` and `const` declarations are the window's global lexical bindings, which an eval's are not.
/// Returns "true" when it ran. The names in `code` are validated binding names.
/// Whether `v` is a stamping argument template (task 602f2): 0, or arrays and objects of templates,
/// at most 32 deep and [`MAX_ENTRIES`] nodes in all. Keys are any names (a pattern's).
fn stamp_template(v: &Value, depth: usize, count: &mut usize) -> bool {
    *count += 1;
    if depth > 32 || *count > MAX_ENTRIES {
        return false;
    }
    match v {
        Value::Number(n) => n.as_u64() == Some(0),
        Value::Array(items) => items.iter().all(|item| stamp_template(item, depth + 1, count)),
        Value::Object(map) => map.iter().all(|(key, item)| key.len() <= MAX_NAME_BYTES && stamp_template(item, depth + 1, count)),
        _ => false,
    }
}

/// A debugger-realm script that declares `names` as global `let` bindings left uninitialized (task
/// 602f2): a script of the window's own that throws before its declarations, which global
/// declaration instantiation made, so they stay in their dead zone as the page's did. "true" when it
/// threw its own `null` (a name that clashes throws a SyntaxError before it runs).
fn dead_script(names: &[String]) -> String {
    format!(
        "(() => {{ const dbg = new Debugger(); try {{ const done = dbg.addDebuggee(target).executeInGlobal({}); \
         return done && 'throw' in done && done.throw === null ? 'true' : 'false'; }} finally {{ dbg.removeAllDebuggees(); }} }})()",
        serde_json::to_string(&format!("throw null; let {};", names.join(", "))).unwrap()
    )
}

fn global_script(code: &str) -> String {
    format!(
        "(() => {{ const dbg = new Debugger(); try {{ const done = dbg.addDebuggee(target).executeInGlobal({}); \
         return done && 'return' in done ? 'true' : 'false'; }} finally {{ dbg.removeAllDebuggees(); }} }})()",
        serde_json::to_string(code).unwrap()
    )
}

/// (task f65c5) Release the image's bytes once everything was copied out of them, refusing a
/// mapped file that changed in place while it was read (see `input.rs`).
///
/// (task bde1e) A warmup thread still reading is stopped first; what it did is listed as notes:
/// `warm_pages` of `warm_total`, `warm_start_ms` and `warm_end_ms` since the file was mapped (at
/// the end of `open_read`), and `warm_wait_ms`, the time this thread waited for it to stop. A
/// refused image's input is dropped without them; the drop stops the thread the same way.
///
/// (task 44c63) Also the page faults each thread took: this one's since `open` began
/// (`open_minflt`, `open_majflt`: read, digest and decoding; `faults` is its count then), and the
/// warmup thread's over its reads (`warm_minflt`, `warm_majflt`). Notes are counts, not times.
fn unchanged(mut input: input::Input, faults: (u64, u64)) -> Result<(), Error> {
    let now = input::thread_faults();
    restore_note("open_minflt", (now.0 - faults.0) as f64);
    restore_note("open_majflt", (now.1 - faults.1) as f64);
    if let Some(warm) = input.stop_warmup() {
        restore_note("warm_minflt", warm.faults.0 as f64);
        restore_note("warm_majflt", warm.faults.1 as f64);
        restore_note("warm_pages", warm.pages as f64);
        restore_note("warm_total", warm.total as f64);
        restore_note("warm_start_ms", warm.start_ms);
        restore_note("warm_end_ms", warm.end_ms);
        restore_note("warm_wait_ms", warm.wait_ms);
    }
    if input.changed() {
        return Err(Error::Rejected("image changed while read"));
    }
    Ok(())
}

/// Read and validate the image at `path`. No page exists yet.
fn open(path: &Path, config: &Config) -> Result<(Dom, Image), Error> {
    use Error::Rejected;
    if !check_profile(config) {
        return Err(Rejected("invalid profile ID"));
    }
    let build = build_id()?;
    let faults = input::thread_faults();
    // (task f65c5) into a buffer, or through a private mapping (MRT_CHECKPOINT_INPUT=mmap): the
    // mapping's pages are read at their first access, in the digest check; (task bde1e) or ahead
    // of it by a warmup thread (MRT_CHECKPOINT_WARMUP=thread), which the digest check does not wait for
    let input = input::read_with(path, input::Arm::from_env(), input::Warmup::from_env())?;
    restore_note("open_input", input.kind() as f64);
    restore_note("open_warm", input.warming() as u8 as f64);
    restore_lap("open_read");
    // (task c39cc) a binary image checks its digest and header in binary::decode, in the same order
    let binary = binary::is_binary(&input);
    let (image, arena, graph, mut worker_graphs, heap) = if binary {
        let header = binary::Header { registry: REGISTRY_VERSION as u32, build: &build, profile: &config.profile, partition: &config.partition };
        let binary::Decoded { meta, arena, graph, workers, heap } = binary::decode(&input, &header)?;
        unchanged(input, faults)?;
        (meta, Some(arena), Some(graph), Some(workers.into_iter()), heap)
    } else {
        // (task 05aad) the digest line, checked before any of the body is read: a changed byte anywhere,
        // which could still be a well-formed image of another page, is refused here
        let body = unseal(&input).ok_or(Rejected("corrupt image"))?;
        restore_lap("open_digest");
        // (task 0dc13) the graph's records as slots, not a Value tree (slots.rs)
        let slots::ImageDoc { rest: image, graph } = serde_json::from_slice(body).map_err(|_| Rejected("invalid image"))?;
        unchanged(input, faults)?;
        restore_lap("open_parse");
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
        if image["partition"].as_str() != Some(config.partition.as_str()) {
            return Err(Rejected("other partition"));
        }
        (image, None, graph, None, None)
    };
    let bridge = match &image["bridge"] {
        Value::Null => None,
        Value::String(url) if !url.is_empty() && url.len() <= MAX_NAME_BYTES * 8 => Some(url.clone()),
        _ => return Err(Rejected("invalid image")),
    };
    let bytes = match arena {
        Some(bytes) => bytes,
        None => image["arena"].as_str().and_then(base64_decode).ok_or(Rejected("invalid DOM arena"))?,
    };
    // Cap the arena's header counts by its size before the shared decoder allocates.
    let counts = bytes.get(8..32).ok_or(Rejected("invalid DOM arena"))?;
    if counts.chunks_exact(4).any(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize > bytes.len()) {
        return Err(Rejected("invalid DOM arena"));
    }
    let dom = Dom::from_bytes(&bytes).ok_or(Rejected("invalid DOM arena"))?;
    restore_lap("open_arena");
    let global = &image["global"];
    let global = crate::GlobalOptions {
        origin: global["origin"].as_str().filter(|o| !o.is_empty() && o.len() <= MAX_NAME_BYTES).ok_or(Rejected("invalid image"))?.to_string(),
        secure_context: global["secure"].as_bool().ok_or(Rejected("invalid image"))?,
        cross_origin_isolated: global["isolated"].as_bool().ok_or(Rejected("invalid image"))?,
    };
    let graph = graph.unwrap_or_else(|| Graph::from_value(Value::Null));
    let mut image = image;
    let mut body = read_body(&image["bootstrap"], graph, Some(&image["windows"]), &image["host"], binary)?;
    body.bridge = bridge;
    body.global = global;
    // (task ecc1f) a heap image part exactly when the graph has placeholders for its cells
    if heap.is_some() != (body.heap_cells > 0) {
        return Err(Rejected("invalid image"));
    }
    body.heap = heap;
    // (task 355af) the workers: each one's start and its own image, validated now as the page's is,
    // before any page or thread is made; ids unique and below the list's length
    let worker_ids = image["workerIds"].as_u64().map(|n| n as usize).filter(|&n| n <= MAX_WORKER_IDS).ok_or(Rejected("invalid image"))?;
    let listed = image["workers"].as_array_mut().filter(|w| w.len() <= MAX_WORKERS).ok_or(Rejected("invalid image"))?;
    let mut last = None;
    for w in listed {
        let id = w["id"].as_u64().map(|n| n as usize).filter(|&id| id < worker_ids && last.is_none_or(|last| id > last))
            .ok_or(Rejected("invalid worker"))?;
        last = Some(id);
        let text = |key: &str| w[key].as_str().filter(|t| t.len() <= MAX_STRING_BYTES).map(str::to_string).ok_or(Rejected("invalid worker"));
        let start = crate::worker::WorkerStart {
            config: text("config")?,
            origin: text("origin")?,
            secure: w["secure"].as_bool().ok_or(Rejected("invalid worker"))?,
            isolated: w["isolated"].as_bool().ok_or(Rejected("invalid worker"))?,
            shared: w["shared"].as_bool().ok_or(Rejected("invalid worker"))?,
        };
        // (its config is bridge.js's JSON object, read by workerResume)
        if !serde_json::from_str::<Value>(&start.config).is_ok_and(|c| c.is_object()) {
            return Err(Rejected("invalid worker"));
        }
        // (task ef234) a binary image's worker graph is the section of its own the decoder read; it
        // is validated here once, and the worker's thread takes the checked image as it is: a tape
        // for a binary image, the loader's JSON for a JSON one (as the page's)
        let graph = match worker_graphs.as_mut() {
            Some(sections) => sections.next().ok_or(Rejected("invalid image"))?,
            None => Graph::from_value(w["graph"].take()),
        };
        let worker = read_body(&w["bootstrap"], graph, None, &Value::Null, binary)?;
        if !worker.windows.is_empty() || !worker.worker_objects.is_empty() || worker.heap_cells > 0 {
            return Err(Rejected("invalid worker"));
        }
        body.workers.push((id, start, Box::new(worker)));
    }
    body.worker_ids = worker_ids;
    // (a live Worker names a worker of the page's list: live, or ended since)
    if body.worker_objects.iter().any(|&id| id as usize >= worker_ids) {
        return Err(Rejected("invalid worker"));
    }
    Ok((dom, body))
}

/// Read and validate the part of an image a page or a worker (task 355af) is made from: its
/// bootstrap, its graph, its frame windows (a page's `windows`; None for a worker, which has none)
/// and its Host state.
///
/// (task 6284c) `slots`: keep the validated graph as the value builder's operations (a binary
/// image's, handoff.rs) rather than writing the loader's JSON.
fn read_body(bootstrap: &Value, graph: Graph, windows: Option<&Value>, host: &Value, slots: bool) -> Result<Image, Error> {
    use Error::Rejected;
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
    let made = made_hashes(&bootstrap["made"], lazy).ok_or(Rejected("incompatible bootstrap"))?;
    let checked = validate_graph(&graph.rest, graph.records.as_deref())?;
    restore_lap("open_check");
    // (task 5da5c) the frame windows: one per frame state, each a frame element's window with its own
    // documents; the arena check below finds whether the nodes are such
    let empty = json!([]);
    let listed = windows.unwrap_or(&empty).as_array().filter(|w| w.len() == checked.frames.len()).ok_or_else(|| Rejected("invalid image"))?;
    let mut windows = Vec::new();
    for w in listed {
        let node = |key: &str| w[key].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 1).ok_or(Rejected("invalid image"));
        // (task 64af4) a root window: no frame element (0), and its viewport
        let viewport = match &w["viewport"] {
            Value::Null => None,
            v => {
                let size = |i: usize| v.get(i).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| (1..=100_000).contains(n));
                Some((size(0).ok_or(Rejected("invalid image"))?, size(1).ok_or(Rejected("invalid image"))?))
            }
        };
        let window = crate::CheckpointWindow {
            doc: node("doc")?,
            frame: if viewport.is_some() && w["frame"] == 0 { 0 } else { node("frame")? },
            viewport,
            initial_doc: node("initialDoc")?,
            // (task 355af) a frame window the page's frame removal closed
            closed: w["closed"].as_bool().ok_or(Rejected("invalid image"))?,
            secure: w["secure"].as_bool().ok_or(Rejected("invalid image"))?,
            isolated: w["isolated"].as_bool().ok_or(Rejected("invalid image"))?,
            // (task 64af4) a window a navigation to another origin made has no WindowProxy of its own
            // and keeps its frame's creation number; the C++ side bounds it
            proxy: w["proxy"].as_bool().ok_or(Rejected("invalid image"))?,
            creation: w["creation"].as_u64().filter(|&n| n > 0).ok_or(Rejected("invalid image"))?,
            origin: w["origin"].as_str().filter(|o| !o.is_empty() && o.len() <= MAX_NAME_BYTES).ok_or(Rejected("invalid image"))?.to_string(),
            baseline: String::new(),
        };
        let base = w["base"].as_str().filter(|b| b.len() == 16).ok_or(Rejected("invalid image"))?.to_string();
        windows.push((window, base));
    }
    // (task 64af4) the open root windows are those the graph lists, by realm (validate_graph checked
    // each entry)
    let listed_roots: HashSet<u64> = graph.rest["rootWindows"].as_array().map_or(HashSet::new(), |r| r.iter().filter_map(|e| e[1].as_u64()).collect());
    let open_roots: HashSet<u64> = windows.iter().enumerate().filter(|(_, (w, _))| w.frame == 0 && !w.closed).map(|(i, _)| i as u64 + 1).collect();
    if listed_roots != open_roots {
        return Err(Rejected("invalid image"));
    }
    let graph = if slots {
        let tape = handoff::Tape::new(graph);
        restore_lap("open_tape");
        LoaderGraph::Slots(tape)
    } else {
        let json = slots::loader_json(&graph);
        count_loader_json(1, 0);
        restore_lap("open_loader_json");
        LoaderGraph::Json(json)
    };
    Ok(Image {
        bridge: None,
        global: crate::GlobalOptions::localhost(),
        runtime: checked.runtime,
        tables: checked.tables,
        host: host.clone(),
        clock: checked.clock,
        base,
        lazy: Value::Array(lazy.clone()),
        hashes: Value::Object(hashes.clone()),
        made,
        graph,
        lexicals: checked.lexicals,
        consts: checked.consts,
        dead: checked.dead,
        sources: checked.sources,
        windows,
        frames: checked.frames,
        workers: Vec::new(),
        worker_ids: 0,
        worker_objects: checked.workers,
        heap: None,
        heap_cells: checked.heap_cells,
    })
}

/// (task 6284c) How the validated graph reaches restore.js.
enum LoaderGraph {
    /// A JSON image's: the loader's JSON, parsed in the page realm (`graph_parse`).
    Json(Vec<u8>),
    /// A binary image's: the validated slots as the glue's value builder operations (`open_tape`),
    /// replayed in the page realm (`graph_build`) and read by `checkpointNatives.fill`, with no JSON
    /// in between (handoff.rs).
    Slots(handoff::Tape),
}

/// What [`validate_graph`] found.
struct Checked {
    /// (task 355af) the worker ids of the Workers not terminated
    workers: Vec<u64>,
    lexicals: Vec<String>,
    consts: Vec<String>,
    dead: Vec<String>,
    sources: Vec<Value>,
    runtime: Value,
    tables: Value,
    clock: Option<f64>,
    frames: Vec<FrameChecked>,
    /// (task ecc1f) the heap image's cell count (the graph's `heapCells`): each a placeholder
    /// record's, once
    heap_cells: u64,
}

/// A window's own state, as [`validate_graph`] found it.
struct WindowChecked {
    lexicals: Vec<String>,
    /// (task a6bb2) the global const bindings, declared after the graph with their values
    consts: Vec<String>,
    /// (task 602f2) the global lexical bindings not initialized yet
    dead: Vec<String>,
    runtime: Value,
    tables: Value,
    clock: Option<f64>,
}

/// A frame window's state (task 5da5c): its own, its document's URL and its bootstrap.
struct FrameChecked {
    url: String,
    lazy: Value,
    hashes: Value,
    made: Value,
    window: WindowChecked,
}

/// (task b9d00) A bootstrap's `made`: an object of names among `lazy`, each with a hash (16 hex
/// digits, bootstrap.js's); None when it is anything else.
fn made_hashes(made: &Value, lazy: &[Value]) -> Option<Value> {
    let made = made.as_object()?;
    let ok = made.iter().all(|(name, hash)| {
        lazy.iter().any(|l| l.as_str() == Some(name.as_str()))
            && hash.as_str().is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    ok.then(|| Value::Object(made.clone()))
}

/// A runtime slot's rule name: its key without its scope's line and depth (capture.js ruleKey).
fn runtime_rule_name(key: &str) -> String {
    if let Some((scope, rest)) = key.split_once(' ') {
        if let Some((file, at)) = scope.split_once(':') {
            if at.split_once('/').is_some_and(|(line, depth)| {
                !line.is_empty() && !depth.is_empty() && (line.bytes().chain(depth.bytes())).all(|b| b.is_ascii_digit())
            }) {
                return format!("{file} {rest}");
            }
        }
    }
    key.to_string()
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` in standard base64, padded (the image's DOM arena, task 55c8e).
fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { BASE64[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// The bytes of padded standard base64 text; None for anything else, a non-canonical form included.
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    if text.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let last = text.len() / 4;
    for (index, group) in text.chunks(4).enumerate() {
        let pad = group.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && index + 1 != last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &group[..4 - pad] {
            let sextet = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            n = n << 6 | sextet as u32;
        }
        n <<= 6 * pad as u32;
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        // (the bits padding leaves out must be zero)
        if pad > 0 && bytes[3 - pad..].iter().any(|&b| b != 0) {
            return None;
        }
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    Some(out)
}

/// Whether a property name has an array index's form (digits, no leading zero), as capture.js's
/// `arrayIndex` tells (task 55c8e).
fn array_index(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) && (name == "0" || !name.starts_with('0'))
}

/// Checks what the import() calls of a function or class use, if its record has it (task 5d91cf8c):
/// `fetch`, [base URL, withCredentials].
fn fetch_info(record: &Value) -> Result<(), Error> {
    let Some(fetch) = record.get("fetch") else { return Ok(()) };
    match fetch.as_array().map(Vec::as_slice) {
        Some([Value::String(base), Value::Bool(_)]) if !base.is_empty() && base.len() <= MAX_STRING_BYTES => Ok(()),
        _ => Err(Error::Rejected("invalid graph")),
    }
}

/// A runtime table's plain object: [[name, primitive]...], names unique.
fn properties_primitive(props: &Value, value: &dyn Fn(&Value, bool) -> Result<(), Error>) -> Result<(), Error> {
    let invalid = || Error::Rejected("invalid graph");
    let props = props.as_array().filter(|p| p.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
    let mut names = HashSet::new();
    for prop in props {
        let prop = prop.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
        prop[0].as_str().filter(|n| n.len() <= MAX_NAME_BYTES && names.insert(*n)).ok_or_else(invalid)?;
        value(&prop[1], false)?;
        if prop[1].get(0) == Some(&json!("r")) || prop[1].get(0) == Some(&json!("i")) {
            return Err(invalid());
        }
    }
    Ok(())
}

/// An "objects" table's plain value (task b7da4): [[name, value]...], each value a primitive or a
/// record, not a path (the loader takes it from the made objects).
fn properties_records(props: &Value, value: &dyn Fn(&Value, bool) -> Result<(), Error>) -> Result<(), Error> {
    let invalid = || Error::Rejected("invalid graph");
    let props = props.as_array().filter(|p| p.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
    let mut names = HashSet::new();
    for prop in props {
        let prop = prop.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
        prop[0].as_str().filter(|n| n.len() <= MAX_NAME_BYTES && names.insert(*n)).ok_or_else(invalid)?;
        value(&prop[1], false)?;
        if prop[1].get(0) == Some(&json!("i")) {
            return Err(invalid());
        }
    }
    Ok(())
}

/// Reserved words and names a restored scope may not declare.
const RESERVED: &[&str] = &[
    "arguments", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default",
    "delete", "do", "else", "enum", "eval", "export", "extends", "false", "finally", "for", "function", "if",
    "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "package", "private",
    "protected", "public", "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof",
    "undefined", "var", "void", "while", "with", "yield",
];

/// (task 30f05) Plain data as a bridge answer is: null, a boolean, a number, a string, an array or an
/// object of such, at most four levels deep, within the image's limits.
fn plain_data(v: &Value, depth: usize) -> bool {
    match v {
        Value::Null | Value::Bool(_) | Value::Number(_) => true,
        Value::String(s) => s.len() <= MAX_STRING_BYTES,
        Value::Array(items) => depth < 4 && items.len() <= MAX_ENTRIES && items.iter().all(|item| plain_data(item, depth + 1)),
        Value::Object(entries) => {
            depth < 4
                && entries.len() <= MAX_ENTRIES
                && entries.iter().all(|(k, item)| k.len() <= MAX_NAME_BYTES && k != "__proto__" && plain_data(item, depth + 1))
        }
    }
}

/// Words reserved only in strict code (task 3180d), which sloppy code may declare and a sloppy
/// rebuilt scope declares again. Not `yield`, which a scope rebuilt as a generator (const bindings)
/// reserves, nor `let`, which `let` cannot declare. capture.js's SLOPPY_NAMES lists the same.
const STRICT_RESERVED: &[&str] = &["implements", "interface", "package", "private", "protected", "public", "static"];

/// A binding name the loader can declare with `let` in generated code: an identifier, not
/// reserved, not the loader's own but for the `this` binding of a rebuilt call scope (task ad7a0),
/// which the saved sources of its arrow functions name.
fn binding_name(name: &str) -> bool {
    let mut chars = name.chars();
    // (task 602f2) Unicode names: no alphabetic or numeric character is punctuation, a quote or white
    // space, so such a name cannot end the declaration it is put in. The writer accepts a subset (its
    // ID_Start and ID_Continue characters among these).
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$' || c == '\u{200C}' || c == '\u{200D}')
        && !RESERVED.contains(&name)
        && (!name.starts_with("$mrtCheckpoint") || name == "$mrtCheckpointThis")
}

/// The names a module made by the loader gives its own bindings (task 1db3e): the binding of an
/// `export default` expression and the aliases that export its consts.
fn module_binding_name(name: &str) -> bool {
    name == "$mrtCheckpointDefault"
        || name.strip_prefix("$mrtCheckpointExport").is_some_and(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Check a list, element map or declaration record's fields (task 0f662), beside its object fields:
/// `make` and what it takes. "keyed": its node and key, and for a list over the arena its state
/// [kind, interface, string, html, namespace]; "query": the node and the key that names its getter;
/// "arena": a root node and its state; "static": the interface and the members; "computed": the
/// element and the pseudo-element. Every field is present, null where `make` takes none.
fn validate_list(
    record: &Value,
    kind: u16,
    reference: &dyn Fn(&Value, &dyn Fn(u16) -> bool) -> Result<usize, Error>,
    value: &dyn Fn(&Value, bool) -> Result<(), Error>,
    text: &dyn Fn(&Value, usize, bool) -> Result<(), Error>,
) -> Result<(), Error> {
    let invalid = || Error::Rejected("invalid graph");
    let make = record["make"].as_str().ok_or_else(invalid)?;
    let has = |field: &str| !record[field].is_null();
    let node = |nullable: bool| -> Result<(), Error> {
        if nullable && record["node"].is_null() { Ok(()) } else { reference(&record["node"], &|t| t == types::NODE).map(|_| ()) }
    };
    // [kind, interface, string, html, namespace or null]: a list over the arena (native_lists.h ListKind)
    let state = |required: bool| -> Result<(), Error> {
        if record["list"].is_null() && !required {
            return Ok(());
        }
        let list = record["list"].as_array().filter(|l| l.len() == 5).ok_or_else(invalid)?;
        let ok = list[0].as_u64().is_some_and(|k| k <= 10)
            && list[1].as_i64().is_some_and(|i| (-1..1024).contains(&i))
            && list[3].is_boolean();
        if !ok {
            return Err(invalid());
        }
        text(&list[2], MAX_STRING_BYTES, false)?;
        text(&list[4], MAX_NAME_BYTES, true)
    };
    match make {
        "keyed" => {
            node(false)?;
            text(&record["key"], MAX_NAME_BYTES, false)?;
            state(false)?;
        }
        "query" => {
            node(false)?;
            let key = record["key"].as_str().ok_or_else(invalid)?;
            if key.is_empty() || key.len() > MAX_NAME_BYTES || key.contains('\0') || has("list") {
                return Err(invalid());
            }
        }
        "arena" => {
            node(false)?;
            state(true)?;
            if has("key") {
                return Err(invalid());
            }
        }
        "static" => {
            node(true)?;
            let iface = record["iface"].as_i64().filter(|i| (-1..1024).contains(i)).ok_or_else(invalid)?;
            let items = record["items"].as_array().filter(|i| i.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
            for item in items {
                value(item, false)?;
            }
            // (a list of a JS interface has the prototype its maker takes)
            if has("node") || has("key") || has("list") || (iface < 0 && record["proto"] == json!(["d"])) {
                return Err(invalid());
            }
        }
        // (task cdad1) a form's RadioNodeList of the images of a name: the form and the name
        "images" if kind == types::RADIO_NODE_LIST => {
            node(false)?;
            text(&record["key"], MAX_NAME_BYTES, false)?;
            if has("list") {
                return Err(invalid());
            }
        }
        // (task cdad1) a form's RadioNodeList for a name: its HTMLFormControlsCollection and the name
        "radio" if kind == types::RADIO_NODE_LIST => {
            reference(&record["collection"], &|t| t == types::HTML_FORM_CONTROLS_COLLECTION)?;
            text(&record["key"], MAX_NAME_BYTES, false)?;
            if has("node") || has("list") {
                return Err(invalid());
            }
        }
        // (task cdad1) a CSS rule's declaration, made again for its rule (an object record)
        "rule" if kind == types::CSS_STYLE_PROPERTIES => {
            reference(&record["rule"], &|t| t == types::OBJECT)?;
            if has("node") || has("key") || has("list") {
                return Err(invalid());
            }
        }
        "computed" if kind == types::CSS_STYLE_PROPERTIES => {
            node(false)?;
            text(&record["pseudo"], MAX_NAME_BYTES, false)?;
            if has("key") || has("list") {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    if make != "static" && has("items") || make != "computed" && has("pseudo") || make != "rule" && has("rule") || make != "radio" && has("collection") || !record["preserved"].is_boolean() {
        return Err(invalid());
    }
    if has("supported") {
        let supported = record["supported"].as_array().filter(|s| s.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
        for token in supported {
            text(token, MAX_NAME_BYTES, false)?;
        }
    }
    // only a kept list can be preserved
    if record["preserved"] == true && (!has("key") || make == "radio" || make == "images") {
        return Err(invalid());
    }
    Ok(())
}

/// Check a range, traversal or XML query record's fields (task 67c73), beside its object fields. A
/// node or Attr is a record reference ["r", id]; a range boundary may also be ["n", node ID]. The
/// makers check node IDs against the arena, offsets against node lengths, and compile expressions.
fn validate_query(
    record: &Value,
    kind: u16,
    reference: &dyn Fn(&Value, &dyn Fn(u16) -> bool) -> Result<usize, Error>,
    value: &dyn Fn(&Value, bool) -> Result<(), Error>,
    text: &dyn Fn(&Value, usize, bool) -> Result<(), Error>,
) -> Result<(), Error> {
    let invalid = || Error::Rejected("invalid graph");
    let u32_field = |v: &Value| v.as_u64().filter(|&n| n <= u64::from(u32::MAX)).ok_or_else(invalid);
    let node_id = |v: &Value| u32_field(v).and_then(|n| if n == 0 { Err(invalid()) } else { Ok(n) });
    // ["r", a node or Attr record]
    let node_or_attr = |v: &Value| -> Result<(), Error> {
        let v = v.as_array().filter(|v| v.len() == 2 && v[0] == "r").ok_or_else(invalid)?;
        reference(&v[1], &|t| t == types::NODE || t == types::ATTR).map(|_| ())
    };
    let nodes = |v: &Value| -> Result<(), Error> {
        let items = v.as_array().filter(|i| i.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
        items.iter().try_for_each(node_or_attr)
    };
    let node_record = |v: &Value, nullable: bool| -> Result<(), Error> {
        if nullable && v.is_null() { Ok(()) } else { reference(v, &|t| t == types::NODE).map(|_| ()) }
    };
    match kind {
        types::RANGE => {
            for (point, offset) in [("start", "startOffset"), ("end", "endOffset")] {
                let p = record[point].as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
                match p[0].as_str() {
                    Some("n") => node_id(&p[1]).map(|_| ())?,
                    Some("r") => reference(&p[1], &|t| t == types::ATTR).map(|_| ())?,
                    _ => return Err(invalid()),
                }
                u32_field(&record[offset])?;
            }
        }
        types::STATIC_RANGE => {
            node_record(&record["start"], false)?;
            node_record(&record["end"], false)?;
            u32_field(&record["startOffset"])?;
            u32_field(&record["endOffset"])?;
        }
        types::NODE_ITERATOR | types::TREE_WALKER => {
            node_or_attr(&record["root"])?;
            u32_field(&record["whatToShow"])?;
            if record["filter"] != json!(["z"]) {
                value(&record["filter"], true)?;
            }
            if kind == types::TREE_WALKER {
                node_or_attr(&record["current"])?;
            } else {
                if !record["reference"].is_null() {
                    node_id(&record["reference"])?;
                }
                if !record["before"].is_boolean() {
                    return Err(invalid());
                }
            }
        }
        types::XPATH_EVALUATOR => {}
        types::XPATH_EXPRESSION => {
            text(&record["source"], MAX_SOURCE_BYTES, false)?;
            u32_field(&record["document"])?;
            if !record["namespaces"].is_null() {
                let answers = record["namespaces"].as_array().filter(|a| a.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                for answer in answers {
                    let pair = answer.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
                    text(&pair[0], MAX_NAME_BYTES, false)?;
                    text(&pair[1], MAX_STRING_BYTES, true)?;
                }
            }
        }
        types::XPATH_RESULT => {
            let result_type = record["resultType"].as_u64().filter(|t| (1..=9).contains(t)).ok_or_else(invalid)?;
            value(&record["value"], false)?;
            if record["value"].get(0) == Some(&json!("r")) || record["value"].get(0) == Some(&json!("i")) {
                return Err(invalid());
            }
            if result_type >= 4 { nodes(&record["nodes"])? } else if !record["nodes"].is_null() { return Err(invalid()) }
            u32_field(&record["position"])?;
            if !record["watch"].is_null() {
                let watch = record["watch"].as_array().filter(|w| w.len() == 3).ok_or_else(invalid)?;
                u32_field(&watch[0])?;
                u32_field(&watch[1])?;
                if !watch[2].is_boolean() || !(4..=5).contains(&result_type) {
                    return Err(invalid());
                }
            }
        }
        types::XSLT_PROCESSOR => {
            node_record(&record["document"], true)?;
            node_record(&record["root"], true)?;
            if record["document"].is_null() && !record["root"].is_null() {
                return Err(invalid());
            }
            let params = record["params"].as_array().filter(|p| p.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
            let mut names = HashSet::new();
            for param in params {
                let param = param.as_array().filter(|p| p.len() == 4).ok_or_else(invalid)?;
                text(&param[0], MAX_NAME_BYTES, false)?;
                text(&param[1], MAX_NAME_BYTES, false)?;
                if !names.insert((param[0].as_str(), param[1].as_str())) {
                    return Err(invalid());
                }
                let tag = param[3].get(0).and_then(Value::as_str);
                // the kinds of native_xslt.h: number, boolean, string, node, sequence, XPathResult
                let ok = match param[2].as_u64() {
                    Some(0) => tag == Some("n"),
                    Some(1) => tag == Some("b"),
                    Some(2) => tag == Some("s"),
                    Some(3) => tag == Some("r"),
                    Some(4) => true,
                    Some(5) => tag == Some("r"),
                    _ => false,
                };
                if !ok {
                    return Err(invalid());
                }
                match param[2].as_u64() {
                    Some(3) => node_or_attr(&param[3])?,
                    Some(4) => nodes(&param[3])?,
                    Some(5) => reference(&param[3][1], &|t| t == types::XPATH_RESULT).map(|_| ())?,
                    _ => value(&param[3], false)?,
                }
            }
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

/// Check every record's type, fields, bounds and typed references, the scope tree, and the
/// globals, lexical bindings and listener. The JS loader relies on these checks.
fn validate_graph(graph: &Value, slots: Option<&[Slot]>) -> Result<Checked, Error> {
    use Error::Rejected;
    let invalid = || Rejected("invalid graph");
    // (task 5da5c) the frame windows' states, realms 1 to `frame_count`
    let frames = graph["frames"].as_array().filter(|f| f.len() <= MAX_WINDOWS).ok_or_else(invalid)?;
    let frame_count = frames.len() as u64;
    let realm_of = |v: &Value| -> Result<u64, Error> {
        match v {
            Value::Null => Ok(0),
            v => v.as_u64().filter(|&r| r >= 1 && r <= frame_count).ok_or_else(invalid),
        }
    };
    let slots = slots.ok_or_else(invalid)?;
    // (task 1d903) the tape's own key for restore.js, never the image's (handoff.rs Tape::new)
    if graph.get("heapRuns").is_some() {
        return Err(invalid());
    }
    // (task 0dc13) each record as another record's check reads it (slots.rs: Slot::view)
    let (plain, stand_ins) = (json!({}), slots::stand_ins(slots));
    let records: Vec<&Value> = slots.iter().enumerate().map(|(id, slot)| slot.view(id, &plain, &stand_ins)).collect();
    let count = records.len();
    // (task 1db3e) the page's module scripts, each made again by the loader
    let modules = graph["modules"].as_array().filter(|m| m.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let module_count = modules.len() as u64;
    // (a JavaScript module that ran, whose namespace and import.meta a value may name)
    let evaluated_module =
        |i: u64| i < module_count && modules[i as usize]["state"] == "evaluated" && modules[i as usize]["type"] == "javascript";
    if count > MAX_RECORDS {
        return Err(invalid());
    }
    let types_of: Vec<u16> = slots
        .iter()
        .map(|slot| slot.ty().as_u64().and_then(|t| u16::try_from(t).ok()).unwrap_or(0))
        .collect();
    let object_type = |t: u16| !matches!(t, types::ENVIRONMENT | types::LISTENER | types::SYMBOL | 0);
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
                        && match pair[0].as_str() {
                            Some("get" | "set") => pair[1].as_str().is_some_and(|s| s.len() <= MAX_NAME_BYTES),
                            // (task 15e1b) keyed by a well-known symbol, by its name
                            Some("@@" | "get@@" | "set@@") => {
                                pair[1].as_str().is_some_and(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphabetic()))
                            }
                            _ => false,
                        }
                }
                _ => false,
            })
    };
    // A symbol (task a6bb2): ["y", symbol record], ["Y", registry key] or ["W", well-known name].
    let symbol = |v: &[Value]| -> bool {
        match (v.first().and_then(Value::as_str), v.len()) {
            (Some("y"), 2) => reference(&v[1], &|t| t == types::SYMBOL).is_ok(),
            (Some("Y"), 2) => v[1].as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES),
            (Some("W"), 2) => v[1].as_str().is_some_and(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphabetic())),
            _ => false,
        }
    };
    // A value: ["u"], ["z"], ["b", bool], ["n", number or special], ["s", text], ["r", object
    // record], ["i", path], a symbol, ["N", BigInt digits], ["S", code units] (task 602f2). With `object`, only a record reference or
    // a path.
    let value = |v: &Value, object: bool| -> Result<(), Error> {
        let v = v.as_array().ok_or_else(invalid)?;
        let ok = match (v.first().and_then(Value::as_str), v.len()) {
            (Some("r"), 2) => return reference(&v[1], &object_type).map(|_| ()),
            // (task 1db3e) a module's namespace
            (Some("m"), 2) => v[1].as_u64().is_some_and(|i| i < module_count && modules[i as usize]["state"] == "evaluated"),
            (Some("i"), 2) => path(&v[1]),
            // (a frame window's built-in: its realm, task 5da5c)
            (Some("i"), 3) => path(&v[1]) && v[2].as_u64().is_some_and(|r| r >= 1 && r <= frame_count),
            _ if object => false,
            (Some("u" | "z"), 1) => true,
            (Some("b"), 2) => v[1].is_boolean(),
            (Some("n"), 2) => v[1].is_number() || matches!(v[1].as_str(), Some("NaN" | "Infinity" | "-Infinity" | "-0")),
            (Some("s"), 2) => v[1].as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES),
            // (task 602f2) a string with a lone surrogate: its UTF-16 code units, four hex digits each
            (Some("S"), 2) => v[1].as_str().is_some_and(|s| {
                !s.is_empty() && s.len() % 4 == 0 && s.len() <= 4 * MAX_STRING_BYTES && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            }),
            (Some("y" | "Y" | "W"), 2) => symbol(v),
            (Some("N"), 2) => v[1].as_str().is_some_and(|s| {
                let digits = s.strip_prefix('-').unwrap_or(s);
                !digits.is_empty() && s.len() <= MAX_STRING_BYTES && digits.bytes().all(|b| b.is_ascii_digit()) &&
                    (digits == "0" || !digits.starts_with('0')) && s != "-0"
            }),
            _ => false,
        };
        if ok { Ok(()) } else { Err(invalid()) }
    };
    // A weak collection's key: an object, or a symbol that is not registered (task a6bb2).
    let weak_key = |v: &Value| -> Result<(), Error> {
        let a = v.as_array().ok_or_else(invalid)?;
        if matches!(a.first().and_then(Value::as_str), Some("y" | "W")) {
            return if symbol(a) { Ok(()) } else { Err(invalid()) };
        }
        value(v, true)
    };
    // A prototype: null, an object, or for a native object ["d"], its maker's own.
    let prototype = |v: &Value, native: bool| -> Result<(), Error> {
        let marker = |m: &str| v.as_array().is_some_and(|v| v.len() == 1 && v[0] == m);
        if marker("z") || (native && marker("d")) { Ok(()) } else { value(v, true) }
    };
    // Own properties: [key, "d", value, flags] or [key, "a", getter, setter, flags], keys unique; a
    // key is a name or a symbol (task a6bb2).
    let properties = |props: &Value| -> Result<(), Error> {
        let props = props.as_array().filter(|p| p.len() <= MAX_OBJECT_PROPERTIES).ok_or_else(invalid)?;
        let mut keys = HashSet::new();
        for prop in props {
            let prop = prop.as_array().ok_or_else(invalid)?;
            let key = match prop.first() {
                Some(Value::String(k)) if k.len() <= MAX_NAME_BYTES => k.clone(),
                Some(Value::Array(k)) if symbol(k) => Value::Array(k.clone()).to_string(),
                _ => return Err(invalid()),
            };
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

    // (task 55c8e) The shapes plain objects share: [prototype, extensible, [name...]], names unique. A
    // record naming one has a writable, enumerable, configurable data property per name, whose values
    // are its "data", in order.
    let shapes = graph["shapes"].as_array().filter(|s| s.len() <= MAX_RECORDS).ok_or_else(invalid)?;
    for shape in shapes {
        let shape = shape.as_array().filter(|s| s.len() == 3 && s[1].is_boolean()).ok_or_else(invalid)?;
        prototype(&shape[0], false)?;
        let names = shape[2].as_array().filter(|n| n.len() <= MAX_OBJECT_PROPERTIES).ok_or_else(invalid)?;
        let mut seen = HashSet::new();
        for name in names {
            name.as_str().filter(|n| n.len() <= MAX_NAME_BYTES && seen.insert(*n)).ok_or_else(invalid)?;
        }
    }
    let shape_names = |i: &Value| i.as_u64().and_then(|i| shapes.get(i as usize)).map_or(0, |s| s[2].as_array().map_or(0, Vec::len));

    // An event handler's name: "on" and letters.
    let handler_name = |v: &Value| -> Result<(), Error> {
        let ok = v.as_str().is_some_and(|n| {
            n.len() > 2 && n.len() <= MAX_NAME_BYTES && n.starts_with("on") && n.bytes().all(|b| b.is_ascii_alphabetic())
        });
        if ok { Ok(()) } else { Err(invalid()) }
    };
    let mut seen_nodes = HashSet::new();
    // (task 5da5c) the ids of the live ports, each once
    let mut port_ids = HashSet::new();
    // (task 355af) the ids of the live Workers' workers, each once
    let mut worker_ids: HashSet<u64> = HashSet::new();
    // (task 355af) the ids of the shared workers the SharedWorkers are clients of
    let mut shared_ids: HashSet<u64> = HashSet::new();
    let mut listener_targets = HashSet::new();
    let mut event_records = HashSet::new();
    let mut attr_lists = HashSet::new();
    let mut kept_lists = HashSet::new();
    // (task e39c6) listener entries signals follow, and signals controllers own: each once
    let mut followed = HashSet::new();
    let mut controlled = HashSet::new();
    let mut observer_ids = Vec::new();
    let mut sources = Vec::new();
    let mut strict_of = HashMap::new();
    // (task a6bb2) objects a class makes, members seen, and the home objects of methods using super
    let mut made_objects = HashSet::new();
    let mut members_seen = HashSet::new();
    // (task ad7a0) the proxies a saved revoke function revokes
    let mut revoked = HashSet::new();
    // (task 06b7b) each pending promise a reaction makes -> the promise whose reaction it is; those
    // made by a reaction and by whenDefined; the live resolving functions ([promise, kind], once each)
    let mut promise_parents: HashMap<usize, usize> = HashMap::new();
    let mut reaction_made = Vec::new();
    let mut when_defined_made = HashSet::new();
    let mut live_resolvers = HashSet::new();
    let mut homes: HashMap<usize, ((String, String, u64), Vec<(String, String)>)> = HashMap::new();
    // (task 1db3e) the modules whose import.meta and scope have records
    let mut metas = HashSet::new();
    let mut module_scopes = HashMap::new();
    // (task ecc1f) the heap image's cells, each named by one placeholder record {type, heap}
    let heap_cells = match graph.get("heapCells") {
        None => 0,
        Some(n) => n.as_u64().filter(|&n| n >= 1 && n as usize <= MAX_RECORDS).ok_or_else(invalid)?,
    };
    // (task 1d903) which cells a placeholder named, and how many
    let mut heap_seen = vec![false; heap_cells as usize];
    let mut heap_named = 0u64;
    let mut name_cell = |cell: u64| -> bool {
        match heap_seen.get_mut(cell as usize) {
            Some(seen) if !*seen => {
                *seen = true;
                heap_named += 1;
                true
            }
            _ => false,
        }
    };
    for (id, slot) in slots.iter().enumerate() {
        let kind = types_of[id];
        // (task 1d903) a binary image's placeholder, checked as the one below without making its map
        if let Slot::Heap { cell, .. } = slot {
            if !matches!(kind, types::OBJECT | types::ARRAY) || !name_cell(u64::from(*cell)) {
                return Err(invalid());
            }
            continue;
        }
        // (task 0dc13) the record as the image wrote it, made for this check where slots.rs holds it
        // in parts
        let made = slot.value();
        let record: &Value = &made;
        // (task ecc1f) a heap image cell's placeholder: a plain object or an array of the page's realm
        // whose values are in the cell; nothing else to check here (the engine checks the cell)
        if let Some(heap) = record.get("heap") {
            let cell = heap.as_u64().ok_or_else(invalid)?;
            if !matches!(kind, types::OBJECT | types::ARRAY) || record.as_object().is_none_or(|m| m.len() != 2) || !name_cell(cell) {
                return Err(invalid());
            }
            continue;
        }
        let native = types::is_native(kind);
        // (task 5da5c) the window whose realm makes it: none for a node or a listener list, which
        // the restored DOM's windows make
        let realm = realm_of(record.get("realm").unwrap_or(&Value::Null))?;
        if record.get("realm").is_some() && (realm == 0 || kind == types::NODE || kind == types::LISTENER) {
            return Err(invalid());
        }
        let with_object = |record: &Value| -> Result<(), Error> {
            // (task 55c8e) a plain object of a shared shape: one value per name of the shape
            if let Some(shape) = record.get("shape") {
                let data = record["data"].as_array().ok_or_else(invalid)?;
                if kind != types::OBJECT || shape.as_u64().is_none_or(|i| i as usize >= shapes.len()) || data.len() != shape_names(shape)
                    || ["proto", "extensible", "props", "elements"].iter().any(|k| record.get(k).is_some())
                {
                    return Err(invalid());
                }
                return data.iter().try_for_each(|v| value(v, false));
            }
            if record.get("data").is_some() {
                return Err(invalid());
            }
            prototype(&record["proto"], native)?;
            if !record["extensible"].is_boolean() {
                return Err(invalid());
            }
            properties(&record["props"])?;
            // (task 55c8e) a dense array's elements, 0 to length - 1 in order, each a writable,
            // enumerable, configurable data property: its length must be their count, and no other
            // property may be an index
            if let Some(elements) = record.get("elements") {
                let elements = elements.as_array().ok_or_else(invalid)?;
                let props = record["props"].as_array().ok_or_else(invalid)?;
                if kind != types::ARRAY || elements.len() + props.len() > MAX_OBJECT_PROPERTIES {
                    return Err(invalid());
                }
                let mut length = false;
                for prop in props {
                    match prop[0].as_str() {
                        Some("length") => length = prop[1] == "d" && prop[2] == json!(["n", elements.len()]),
                        Some(name) if array_index(name) => return Err(invalid()),
                        _ => {}
                    }
                }
                if !length {
                    return Err(invalid());
                }
                elements.iter().try_for_each(|v| value(v, false))?;
            }
            Ok(())
        };
        // A reference to a node record, or null where `nullable`.
        let node_field = |v: &Value, nullable: bool| -> Result<(), Error> {
            if v.is_null() && nullable { Ok(()) } else { reference(v, &|t| t == types::NODE).map(|_| ()) }
        };
        let text = |v: &Value, max: usize, nullable: bool| -> Result<(), Error> {
            let ok = (nullable && v.is_null()) || v.as_str().is_some_and(|s| s.len() <= max);
            if ok { Ok(()) } else { Err(invalid()) }
        };
        let number_or_null = |v: &Value| v.is_null() || v.is_number();
        if let Some(service) = record.get("service") {
            let s = service.as_array().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
            let text = |v: &Value| v.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES);
            if !matches!(kind, types::OBJECT | types::EVENT_TARGET) || record.get("brand").is_none() ||
                !match s[0].as_str() {
                    Some("socket") if s.len() == 7 && kind == types::EVENT_TARGET => s[1..4].iter().all(text) &&
                        matches!(s[4].as_str(), Some("blob" | "arraybuffer")) &&
                        s[5].as_f64().is_some_and(|n| n.is_finite() && n >= 0.0) && s[6].is_boolean(),
                    Some("database") if s.len() == 4 && kind == types::OBJECT => text(&s[1]) &&
                        s[2].as_u64().is_some_and(|n| n > 0 && n < (1 << 53)) && s[3].is_boolean(),
                    Some("key") if s.len() == 6 && kind == types::OBJECT => {
                        let handle = s[1].as_str().is_some_and(|h| h.len() == 32 &&
                            h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
                        handle && matches!(s[2].as_str(), Some("secret" | "private" | "public")) && s[3].is_boolean() &&
                            value(&s[4], true).is_ok() && value(&s[5], true).is_ok()
                    }
                    _ => false,
                }
            {
                return Err(invalid());
            }
        }
        match kind {
            types::OBJECT | types::ARRAY => {
                with_object(record)?;
                // (task ad7a0) an instance of classes with private elements: [class, field values] in
                // chain order, base-most first; only the first may be a class without heritage
                if let Some(stamp) = record.get("stamp") {
                    let stamp = stamp.as_array().filter(|s| !s.is_empty() && s.len() <= MAX_ENTRIES && kind == types::OBJECT)
                        .ok_or_else(invalid)?;
                    for (i, entry) in stamp.iter().enumerate() {
                        let pair = entry.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
                        let class = reference(&pair[0], &|t| t == types::CLASS)?;
                        let derived = records[class]["derived"].as_bool().ok_or_else(invalid)?;
                        let values = pair[1].as_array().filter(|v| v.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                        if (i > 0 && !derived) || realm_of(&records[class]["realm"]).ok() != Some(realm) {
                            return Err(invalid());
                        }
                        for v in values {
                            value(v, false)?;
                        }
                    }
                }
                // (task 3180d) an arguments object: mapped or not, made by its own maker, so none of
                // the other makers' fields
                if let Some(mapped) = record.get("arguments") {
                    if kind != types::OBJECT || !mapped.is_boolean() ||
                        ["stamp", "brand", "port", "channel", "request", "meta", "compression", "worker", "sharedWorker",
                         "nestedWorker", "service"].iter().any(|k| record.get(k).is_some())
                    {
                        return Err(invalid());
                    }
                }
                // (task 1db3e) a module's import.meta, which its made module gives, each once
                if let Some(meta) = record.get("meta") {
                    let index = meta.as_u64().filter(|&i| evaluated_module(i)).ok_or_else(invalid)?;
                    if kind != types::OBJECT || realm != 0 || ["stamp", "brand", "port", "channel", "request"].iter().any(|k| record.get(k).is_some()) ||
                        !metas.insert(index)
                    {
                        return Err(invalid());
                    }
                }
                // an object a JS-written interface made: the prototype it was branded with
                if let Some(brand) = record.get("brand") {
                    if kind != types::OBJECT {
                        return Err(invalid());
                    }
                    value(brand, true)?;
                }
                // (task 5da5c) a MessagePort's state: [id, other end's id, queued messages as JSON,
                // enabled, shipped, closed], on a branded object; a MessageChannel's two ports
                if let Some(port) = record.get("port") {
                    let p = port.as_array().filter(|p| p.len() == 6).ok_or_else(invalid)?;
                    let ids_ok = p[0].as_str().is_some_and(|i| !i.is_empty() && i.len() <= MAX_NAME_BYTES)
                        && p[1].as_str().is_some_and(|i| !i.is_empty() && i.len() <= MAX_NAME_BYTES)
                        && p[0] != p[1];
                    let messages = p[2].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                    if record.get("brand").is_none() || !ids_ok || !messages.is_some_and(|m| m.is_array()) || !p[3..].iter().all(Value::is_boolean) {
                        return Err(invalid());
                    }
                    if p[4] == false && !port_ids.insert(p[0].as_str().unwrap().to_string()) {
                        return Err(invalid());
                    }
                }
                // (task 355af) a Worker: its worker's id (one live Worker per id), whether it was
                // terminated, its port tag; a branded object of the page's window, no port or request
                if let Some(worker) = record.get("worker") {
                    let w = worker.as_array().filter(|w| w.len() == 3).ok_or_else(invalid)?;
                    let id = w[0].as_u64().filter(|&id| (id as usize) < MAX_WORKER_IDS).ok_or_else(invalid)?;
                    if record.get("brand").is_none() || realm != 0 || !w[1].is_boolean() ||
                        !w[2].as_str().is_some_and(|t| !t.is_empty() && t.len() <= MAX_NAME_BYTES) ||
                        ["port", "request", "channel"].iter().any(|k| record.get(k).is_some())
                    {
                        return Err(invalid());
                    }
                    if w[1] == false && !worker_ids.insert(id) {
                        return Err(invalid());
                    }
                }
                // (task 355af) a worker's Worker object of a nested worker: its tag, terminated
                if let Some(nested) = record.get("nestedWorker") {
                    let n = nested.as_array().filter(|n| n.len() == 2).ok_or_else(invalid)?;
                    if record.get("brand").is_none() || realm != 0 || !n[0].as_str().is_some_and(|t| !t.is_empty() && t.len() <= MAX_NAME_BYTES) ||
                        !n[1].is_boolean() || ["port", "request", "channel", "worker", "sharedWorker"].iter().any(|k| record.get(k).is_some())
                    {
                        return Err(invalid());
                    }
                }
                // (task 355af) a SharedWorker: its port's record, and its shared worker's key, id,
                // type, credentials and port tag (or null: connected to none)
                if let Some(shared) = record.get("sharedWorker") {
                    let w = shared.as_array().filter(|w| w.len() == 2 || w.len() == 6).ok_or_else(invalid)?;
                    let port = reference(&w[0], &|t| t == types::OBJECT)?;
                    let text = |v: &Value| v.as_str().is_some_and(|t| t.len() <= MAX_STRING_BYTES);
                    let worker_ok = if w.len() == 2 {
                        w[1].is_null()
                    } else {
                        text(&w[1]) && w[2].as_u64().is_some_and(|id| (id as usize) < MAX_WORKER_IDS) && text(&w[3]) && text(&w[4]) && text(&w[5])
                    };
                    if record.get("brand").is_none() || realm != 0 || !worker_ok || records[port].get("port").is_none() ||
                        ["port", "request", "channel", "worker"].iter().any(|k| record.get(k).is_some())
                    {
                        return Err(invalid());
                    }
                    if let Some(id) = w.get(2).and_then(Value::as_u64) {
                        shared_ids.insert(id);
                    }
                }
                // (task b7da4) a Request's internal request: a plain object of its window, on a
                // branded object
                if let Some(request) = record.get("request") {
                    let r = request.as_array().filter(|r| r.len() == 2 && r[0] == "r" && record.get("brand").is_some()).ok_or_else(invalid)?;
                    let id = reference(&r[1], &|t| t == types::OBJECT)?;
                    let st = &records[id];
                    if ["brand", "port", "channel", "request", "stamp", "meta"].iter().any(|k| st.get(k).is_some()) ||
                        realm_of(&st["realm"]).ok() != Some(realm) || record.get("port").is_some()
                    {
                        return Err(invalid());
                    }
                }
                // (task 80601) a CompressionStream or DecompressionStream never used: [format (0
                // deflate, 1 deflate-raw, 2 gzip, 3 brotli), decompress], on a plain object; (task
                // 11b1a) one whose streams the page read: also its TransformStream, a plain object of
                // its window
                if let Some(compression) = record.get("compression") {
                    let c = compression.as_array().filter(|c| c.len() == 2 || c.len() == 3).ok_or_else(invalid)?;
                    if kind != types::OBJECT || !c[0].as_u64().is_some_and(|f| f <= 3) || !c[1].is_boolean() ||
                        ["brand", "port", "channel", "request", "stamp", "meta", "worker", "sharedWorker", "nestedWorker"].iter().any(|k| record.get(k).is_some())
                    {
                        return Err(invalid());
                    }
                    if let Some(stream) = c.get(2) {
                        let stream = reference(stream, &|t| t == types::OBJECT)?;
                        let st = &records[stream];
                        if stream == id || st.get("brand").is_some() || st.get("compression").is_some() || realm_of(&st["realm"]).ok() != Some(realm) {
                            return Err(invalid());
                        }
                    }
                }
                if let Some(channel) = record.get("channel") {
                    let c = channel.as_array().filter(|c| c.len() == 2 && record.get("brand").is_none()).ok_or_else(invalid)?;
                    for end in c {
                        let end = end.as_array().filter(|e| e.len() == 2 && e[0] == "r").ok_or_else(invalid)?;
                        let id = reference(&end[1], &|t| t == types::OBJECT)?;
                        if records[id].get("port").is_none() {
                            return Err(invalid());
                        }
                    }
                }
            }
            types::NODE => {
                let node = record["node"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n != 0);
                let node = node.ok_or(Rejected("invalid node record"))?;
                if !seen_nodes.insert(node) || !record["legacy"].is_boolean() || !record["preserved"].is_boolean() {
                    return Err(Rejected("invalid node record"));
                }
                with_object(record)?;
            }
            types::LISTENER => {
                let target = record["target"].as_array().ok_or_else(invalid)?;
                let key = match (target.first().and_then(Value::as_str), target.len()) {
                    (Some("r"), 2) => {
                        let id = reference(&target[1], &|t| {
                            t == types::NODE || t == types::EVENT_TARGET || t == types::OBJECT || t == types::ABORT_SIGNAL
                        })?;
                        // (a plain object's list only on an object an EventTarget constructor branded)
                        if types_of[id] == types::OBJECT && records[id].get("brand").is_none() {
                            return Err(invalid());
                        }
                        Some(id)
                    }
                    (Some("i"), 2) if target[1] == json!(["%Window%"]) => None,
                    (Some("i"), 3) if target[1] == json!(["%Window%"]) => Some(count + realm_of(&target[2]).map(|r| r as usize)?),
                    _ => return Err(invalid()),
                };
                if !listener_targets.insert(key) {
                    return Err(invalid());
                }
                let next_id = record["nextId"].as_u64().filter(|&n| (1..=u64::from(u32::MAX)).contains(&n)).ok_or_else(invalid)?;
                let entries = record["entries"].as_array().filter(|e| !e.is_empty() && e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                let mut last = 0;
                let mut handler_types = HashSet::new();
                for item in entries {
                    let item = item.as_array().filter(|i| i.len() == 5).ok_or_else(invalid)?;
                    text(&item[0], MAX_NAME_BYTES, false)?;
                    // capture, once, passive; or an event handler's place (task 994bc): handler and
                    // passive only, no callback, no incumbent, one per type
                    let flags = item[2].as_u64().filter(|f| f & !0b1111 == 0).ok_or_else(invalid)?;
                    if flags & 4 != 0 {
                        if flags & 3 != 0 || item[1] != json!(["u"]) || item[4] != false || !handler_types.insert(item[0].as_str()) {
                            return Err(invalid());
                        }
                    } else {
                        value(&item[1], true)?;
                    }
                    let id = item[3].as_u64().filter(|&id| id > last && id <= next_id);
                    // (the incumbent: true the page's window, false none, or a frame window's realm)
                    if id.is_none() || !(item[4].is_boolean() || item[4].as_u64().is_some_and(|r| r >= 1 && r <= frame_count)) {
                        return Err(invalid());
                    }
                    last = id.unwrap();
                }
            }
            kind if types::is_list(kind) => {
                with_object(record)?;
                validate_list(record, kind, &reference, &value, &text)?;
            }
            types::ATTR => {
                with_object(record)?;
                // its [SameObject] childNodes, when made: an empty static NodeList no other Attr has
                if !record["childNodes"].is_null() {
                    let list = reference(&record["childNodes"], &|t| t == types::NODE_LIST)?;
                    if records[list]["make"] != "static" || records[list]["items"].as_array().is_none_or(|i| !i.is_empty())
                        || !attr_lists.insert(list)
                    {
                        return Err(invalid());
                    }
                }
                node_field(&record["element"], true)?;
                node_field(&record["document"], true)?;
                // attached (an element) or detached (a document), and only an attached one preserved
                let attached = !record["element"].is_null();
                if attached == !record["document"].is_null() || !record["preserved"].is_boolean() ||
                    (record["preserved"] == true && !attached)
                {
                    return Err(invalid());
                }
                text(&record["ns"], MAX_NAME_BYTES, true)?;
                text(&record["prefix"], MAX_NAME_BYTES, true)?;
                text(&record["local"], MAX_NAME_BYTES, false)?;
                text(&record["value"], MAX_STRING_BYTES, false)?;
                if !record["order"].is_null() && !record["order"].as_f64().is_some_and(|o| o > 0.0 && o < 1e15) {
                    return Err(invalid());
                }
            }
            types::DOM_IMPLEMENTATION => {
                with_object(record)?;
                node_field(&record["document"], false)?;
            }
            types::EVENT_TARGET => {
                with_object(record)?;
                if let Some(brand) = record.get("brand") {
                    if record.get("service").is_none() { return Err(invalid()); }
                    value(brand, true)?;
                }
            }
            types::DOM_PARSER | types::XML_SERIALIZER => with_object(record)?,
            types::VALIDITY_STATE => {
                with_object(record)?;
                node_field(&record["element"], false)?;
            }
            types::EVENT => {
                with_object(record)?;
                record["iface"].as_u64().filter(|&i| i < 1024).ok_or_else(invalid)?;
                // its own state record, an object record no other event shares
                let state = reference(&record["record"], &|t| t == types::OBJECT)?;
                if !event_records.insert(state) {
                    return Err(invalid());
                }
            }
            types::DEVICE_PART => {
                with_object(record)?;
                record["part"].as_u64().filter(|&p| p < 1024).ok_or_else(invalid)?;
                let values = record["values"].as_array().filter(|v| v.len() == 3).ok_or_else(invalid)?;
                if !values.iter().all(number_or_null) {
                    return Err(invalid());
                }
            }
            types::DOM_EXCEPTION => {
                with_object(record)?;
                text(&record["name"], MAX_STRING_BYTES, false)?;
                text(&record["message"], MAX_STRING_BYTES, false)?;
                let quota = record.get("quota");
                let requested = record.get("requested");
                match (quota, requested) {
                    (None, None) => {}
                    (Some(q), Some(r)) if number_or_null(q) && number_or_null(r) => {}
                    _ => return Err(invalid()),
                }
            }
            types::RANGE..=types::XSLT_PROCESSOR if kind != 46 => {
                with_object(record)?;
                validate_query(record, kind, &reference, &value, &text)?;
            }
            types::ABORT_SIGNAL => {
                with_object(record)?;
                // (task cdad1) a TaskSignal: the prototype bridge.js branded it with, a path
                if let Some(brand) = record.get("brand") {
                    if brand.get(0) != Some(&json!("i")) {
                        return Err(invalid());
                    }
                    value(brand, true)?;
                }
                let flag = |key: &str| record[key].as_bool().ok_or_else(invalid);
                let (aborted, lazy, dependent) = (flag("aborted")?, flag("lazy")?, flag("dependent")?);
                // a reason only when aborted, none while lazy
                value(&record["reason"], false)?;
                if (lazy && !aborted) || ((lazy || !aborted) && record["reason"] != json!(["u"])) {
                    return Err(invalid());
                }
                let signals = |key: &str| -> Result<Vec<usize>, Error> {
                    let list = record[key].as_array().filter(|l| l.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    let refs = list.iter().map(|v| reference(v, &|t| t == types::ABORT_SIGNAL)).collect::<Result<Vec<_>, _>>()?;
                    if refs.contains(&id) || refs.iter().collect::<HashSet<_>>().len() != refs.len() {
                        return Err(invalid());
                    }
                    Ok(refs)
                };
                let (from, to) = (signals("sources")?, signals("dependents")?);
                // AbortSignal.any: only a dependent signal has sources, and an aborted or dependent one
                // no dependents
                if (!from.is_empty() && !dependent) || (!to.is_empty() && (aborted || dependent)) {
                    return Err(invalid());
                }
                // listener entries [list record, entry id], each once; an aborted signal follows none
                let followers = record["followers"].as_array().filter(|f| f.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                if aborted && !followers.is_empty() {
                    return Err(invalid());
                }
                for follower in followers {
                    let pair = follower.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
                    let list = reference(&pair[0], &|t| t == types::LISTENER)?;
                    let entry_id = pair[1].as_u64().filter(|&n| n >= 1 && n <= u64::from(u32::MAX)).ok_or_else(invalid)?;
                    if !followed.insert((list, entry_id)) {
                        return Err(invalid());
                    }
                }
            }
            types::MUTATION_OBSERVER => {
                with_object(record)?;
                value(&record["callback"], true)?;
                observer_ids.push(id);
                let receivers = record["receivers"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                let mut targets = HashSet::new();
                for receiver in receivers {
                    let r = receiver.as_array().filter(|r| r.len() == 9).ok_or_else(invalid)?;
                    let target = r[0].as_u64().filter(|&n| n >= 1 && n <= u64::from(u32::MAX)).ok_or_else(invalid)?;
                    let filter = r[8].as_array().filter(|f| f.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    if !targets.insert(target) || !r[1..8].iter().all(Value::is_boolean) ||
                        !filter.iter().all(|n| n.as_str().is_some_and(|n| n.len() <= MAX_NAME_BYTES))
                    {
                        return Err(invalid());
                    }
                }
            }
            types::MUTATION_RECORD => {
                with_object(record)?;
                let slots = record["slots"].as_array().filter(|s| s.len() == 9).ok_or_else(invalid)?;
                let kind = slots[0].get(1).and_then(Value::as_str);
                if slots[0][0] != "s" || !matches!(kind, Some("attributes" | "characterData" | "childList")) {
                    return Err(invalid());
                }
                reference(&slots[1][1], &|t| t == types::NODE).ok().filter(|_| slots[1][0] == "r").ok_or_else(invalid)?;
                for slot in &slots[2..4] {
                    reference(&slot[1], &|t| t == types::ARRAY || t == types::NODE_LIST).ok().filter(|_| slot[0] == "r").ok_or_else(invalid)?;
                }
                for slot in &slots[4..] {
                    value(slot, false)?;
                }
            }
            types::ABORT_CONTROLLER => {
                with_object(record)?;
                let signal = reference(&record["signal"], &|t| t == types::ABORT_SIGNAL)?;
                if !controlled.insert(signal) {
                    return Err(invalid());
                }
            }
            types::BLOB => {
                with_object(record)?;
                let bytes = record["bytes"].as_array().ok_or_else(invalid)?;
                let file = !record["name"].is_null();
                if bytes.len() > MAX_BUFFER_BYTES
                    || !bytes.iter().all(|b| b.as_u64().is_some_and(|b| b <= 255))
                    || (file && !record["lastModified"].as_f64().is_some_and(f64::is_finite))
                    || (!file && !record["lastModified"].is_null())
                {
                    return Err(invalid());
                }
                text(&record["contentType"], MAX_NAME_BYTES, false)?;
                text(&record["name"], MAX_STRING_BYTES, true)?;
                // (task 7e1656e7) a file chosen with its folder: its webkitRelativePath
                text(&record["relativePath"], MAX_STRING_BYTES, true)?;
            }
            types::ARRAY_BUFFER => {
                // (task 602f2) its expandos, prototype and extensibility
                with_object(record)?;
                let bytes = record["bytes"].as_array().ok_or_else(invalid)?;
                if bytes.len() > MAX_BUFFER_BYTES || !bytes.iter().all(|b| b.as_u64().is_some_and(|b| b <= 255)) {
                    return Err(invalid());
                }
                // (task a6bb2) a detached buffer: empty
                if record.get("detached").is_some_and(|d| *d != true || !bytes.is_empty()) {
                    return Err(invalid());
                }
                // (task ad7a0) a resizable buffer: its maximum length, not below its length
                if let Some(max) = record.get("max") {
                    max.as_u64().filter(|&m| m as usize >= bytes.len() && m as usize <= MAX_BUFFER_BYTES).ok_or_else(invalid)?;
                    if record.get("detached").is_some() {
                        return Err(invalid());
                    }
                }
            }
            // (task ad7a0) a WeakRef: an object or a unique symbol, or null (cleared)
            // (task 602f2) an Intl object: a kind, a locale tag and options of names, numbers and
            // booleans; a Temporal object: a kind and its text, whose characters are those of the
            // ISO 8601 form with brackets for its time zone and calendar
            types::INTL => {
                with_object(record)?;
                let kind = record["kind"].as_str().filter(|k| INTL_KINDS.contains(k)).ok_or_else(invalid)?;
                let tag = |v: &Value| v.as_str().is_some_and(|t| !t.is_empty() && t.len() <= MAX_NAME_BYTES && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
                if !tag(&record["locale"]) {
                    return Err(invalid());
                }
                if kind == "Locale" {
                    if !record["options"].is_null() {
                        return Err(invalid());
                    }
                } else {
                    let options = record["options"].as_object().filter(|o| o.len() <= 64).ok_or_else(invalid)?;
                    for (key, v) in options {
                        let ok = key.len() <= 64 && key.bytes().all(|b| b.is_ascii_alphanumeric())
                            && (v.is_boolean() || v.as_f64().is_some_and(f64::is_finite) || v.as_str().is_some_and(|s| s.len() <= MAX_NAME_BYTES));
                        if !ok {
                            return Err(invalid());
                        }
                    }
                }
            }
            types::TEMPORAL => {
                with_object(record)?;
                record["kind"].as_str().filter(|k| TEMPORAL_KINDS.contains(k)).ok_or_else(invalid)?;
                let text = record["text"].as_str().ok_or_else(invalid)?;
                if text.is_empty() || text.len() > 256 || !text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-+:.,=/[]_!".contains(&b)) {
                    return Err(invalid());
                }
            }
            types::WEAK_REF => {
                with_object(record)?;
                if !record["target"].is_null() {
                    weak_key(&record["target"])?;
                }
            }
            // (task ad7a0) a revoke function: its proxy, which is revocable and revoked by this one only
            types::REVOKE => {
                with_object(record)?;
                if !record["proxy"].is_null() {
                    let proxy = reference(&record["proxy"], &|t| t == types::PROXY)?;
                    if records[proxy]["revocable"] != true || records[proxy]["target"].is_null() || !revoked.insert(proxy) {
                        return Err(invalid());
                    }
                }
            }
            // (task ad7a0) an Array Iterator over an object (none when done) or a String Iterator
            types::LIST_ITERATOR => {
                with_object(record)?;
                let index = record["index"].as_f64().filter(|i| *i >= 0.0 && i.fract() == 0.0 && *i <= 9_007_199_254_740_991.0)
                    .ok_or_else(invalid)?;
                match record["kind"].as_str() {
                    Some("array") => {
                        if !matches!(record["item"].as_u64(), Some(0..=2)) {
                            return Err(invalid());
                        }
                        if !record["target"].is_null() {
                            value(&record["target"], true)?;
                        }
                    }
                    Some("string") => {
                        text(&record["target"], MAX_STRING_BYTES, false)?;
                        if index > i32::MAX as f64 {
                            return Err(invalid());
                        }
                    }
                    _ => return Err(invalid()),
                }
            }
            // (task 64af4) a view of another window: a realm of the image, not the viewer's
            types::CROSS_ORIGIN_VIEW => {
                let target = record["target"].as_u64().filter(|&t| t <= frame_count).ok_or_else(invalid)?;
                if target == realm_of(&record["realm"])? {
                    return Err(invalid());
                }
            }
            // (task 64af4) a window of another runtime: the driver's id of its frame, "parent", "sibling:N" or "window:R:N"
            types::REMOTE_WINDOW => {
                let digits = |n: &str| (1..=15).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
                let frame_of_remote = record["target"].as_str().is_some_and(|t| match t.strip_prefix("window:") {
                    Some(rest) => rest.split_once(':').is_some_and(|(id, n)| digits(id) && id.parse().is_ok_and(|id: u64| id <= MAX_FRAME_ID) && digits(n)),
                    None => t.strip_prefix("sibling:").is_some_and(digits),
                });
                let frame = record["target"].as_u64().is_some_and(|id| id <= MAX_FRAME_ID);
                if record["target"] != "parent" && !frame_of_remote && !frame {
                    return Err(invalid());
                }
                if let Some(number) = record.get("number") {
                    if !frame || !number.as_u64().is_some_and(|n| (1..=1 << 53).contains(&n)) {
                        return Err(invalid());
                    }
                }
            }
            // the Location of one of the two above, made before it: of the same window, but for the
            // embedder's proxy, which windows share
            types::CROSS_ORIGIN_LOCATION => {
                let window = reference(&record["window"], &|t| t == types::CROSS_ORIGIN_VIEW || t == types::REMOTE_WINDOW)?;
                let realm = realm_of(&record["realm"])?;
                let shared = records[window]["target"] == "parent";
                if window >= id || (!shared && realm != realm_of(&records[window]["realm"])?) {
                    return Err(invalid());
                }
            }
            // JS built-ins (task a6bb2)
            types::SYMBOL => text(&record["description"], MAX_STRING_BYTES, true)?,
            types::PROXY => {
                let callable = record["callable"].as_bool().ok_or_else(invalid)?;
                // (task cdad1) a branded proxy: the prototype it was branded with, a path
                if let Some(brand) = record.get("brand") {
                    if brand.get(0) != Some(&json!("i")) || record["target"].is_null() {
                        return Err(invalid());
                    }
                    value(brand, true)?;
                }
                if record["target"].is_null() != record["handler"].is_null() {
                    return Err(invalid());
                }
                if !record["target"].is_null() {
                    value(&record["target"], true)?;
                    value(&record["handler"], true)?;
                    // (a proxy is callable when its target is)
                    if let Some(id) = record["target"].as_array().filter(|t| t[0] == "r").and_then(|t| t[1].as_u64()) {
                        let t = types_of[id as usize];
                        let target_callable = match t {
                            types::FUNCTION | types::HANDLER_FUNCTION | types::BOUND_FUNCTION | types::STREAM_STEP => Some(true),
                            types::PROXY => records[id as usize]["callable"].as_bool(),
                            _ => Some(false),
                        };
                        if target_callable != Some(callable) {
                            return Err(invalid());
                        }
                    }
                }
            }
            types::TYPED_ARRAY | types::DATA_VIEW => {
                with_object(record)?;
                let element = if kind == types::DATA_VIEW {
                    1
                } else {
                    match record["kind"].as_str() {
                        Some("Int8Array" | "Uint8Array" | "Uint8ClampedArray") => 1,
                        Some("Int16Array" | "Uint16Array" | "Float16Array") => 2,
                        Some("Int32Array" | "Uint32Array" | "Float32Array") => 4,
                        Some("Float64Array" | "BigInt64Array" | "BigUint64Array") => 8,
                        _ => return Err(invalid()),
                    }
                };
                let buffer = reference(&record["buffer"], &|t| t == types::ARRAY_BUFFER)?;
                let size = records[buffer]["bytes"].as_array().map_or(0, Vec::len) as u64;
                let offset = record["offset"].as_u64().ok_or_else(invalid)?;
                let length = record["length"].as_u64().ok_or_else(invalid)?;
                if offset % element != 0 || length.checked_mul(element).and_then(|n| n.checked_add(offset)).is_none_or(|end| end > size) {
                    return Err(invalid());
                }
                // (task ad7a0) over a resizable buffer: [tracks its length, initial length, initial
                // offset], within the buffer's maximum length
                if let Some(state) = record.get("resizable") {
                    let s = state.as_array().filter(|s| s.len() == 3).ok_or_else(invalid)?;
                    let max = records[buffer]["max"].as_u64().ok_or_else(invalid)?;
                    let tracking = s[0].as_bool().ok_or_else(invalid)?;
                    let (initial, start) = (s[1].as_u64().ok_or_else(invalid)?, s[2].as_u64().ok_or_else(invalid)?);
                    let end = if tracking { Some(start) } else { initial.checked_mul(element).and_then(|n| n.checked_add(start)) };
                    if start % element != 0 || end.is_none_or(|end| end > max) {
                        return Err(invalid());
                    }
                }
            }
            types::DATE => {
                with_object(record)?;
                value(&record["time"], false)?;
                if record["time"][0] != "n" {
                    return Err(invalid());
                }
            }
            types::REGEXP => {
                with_object(record)?;
                text(&record["source"], MAX_SOURCE_BYTES, false)?;
                let flags = record["flags"].as_str().ok_or_else(invalid)?;
                let mut seen = HashSet::new();
                if !flags.chars().all(|c| "dgimsuvy".contains(c) && seen.insert(c)) || (seen.contains(&'u') && seen.contains(&'v')) {
                    return Err(invalid());
                }
            }
            types::ERROR => {
                with_object(record)?;
                let kinds = ["Error", "InternalError", "AggregateError", "EvalError", "RangeError", "ReferenceError", "SyntaxError", "TypeError", "URIError"];
                if !record["kind"].as_str().is_some_and(|k| kinds.contains(&k)) {
                    return Err(invalid());
                }
            }
            types::WRAPPER => {
                with_object(record)?;
                value(&record["value"], false)?;
                let tag = record["value"][0].as_str();
                let ok = match record["kind"].as_str() {
                    Some("Number") => tag == Some("n"),
                    Some("String") => tag == Some("s"),
                    Some("Boolean") => tag == Some("b"),
                    Some("Symbol") => matches!(tag, Some("y" | "Y" | "W")),
                    Some("BigInt") => tag == Some("N"),
                    _ => false,
                };
                if !ok {
                    return Err(invalid());
                }
            }
            types::PROMISE => {
                with_object(record)?;
                value(&record["value"], false)?;
                let rejected = record["rejected"].as_bool().ok_or_else(invalid)?;
                let handled = record["handled"].as_bool().ok_or_else(invalid)?;
                if record.get("pending").is_none() {
                    if !rejected && handled {
                        return Err(invalid());
                    }
                } else {
                    // (task 06b7b) a pending promise: handled exactly when it has reactions, each
                    // ["then", onFulfilled or null, onRejected or null, result] or ["follows", null, null,
                    // promise], whose last is a pending promise made by that reaction, which no other makes
                    let reactions = record["reactions"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    if record["pending"] != true || rejected || record["value"] != json!(["u"]) || handled == reactions.is_empty() {
                        return Err(invalid());
                    }
                    match record["made"].as_str() {
                        Some("executor") => {}
                        Some("reaction") => reaction_made.push(id),
                        Some("whenDefined") if realm == 0 => {
                            when_defined_made.insert(id);
                        }
                        _ => return Err(invalid()),
                    }
                    for reaction in reactions {
                        let r = reaction.as_array().filter(|r| r.len() == 4).ok_or_else(invalid)?;
                        match r[0].as_str() {
                            Some("then") => {
                                for handler in &r[1..3] {
                                    if !handler.is_null() {
                                        value(handler, true)?;
                                    }
                                }
                            }
                            Some("follows") if r[1].is_null() && r[2].is_null() => {}
                            _ => return Err(invalid()),
                        }
                        // (task 602f2) a `then` whose result the script dropped has none
                        if r[3].is_null() && r[0] == "then" {
                            continue;
                        }
                        let child = reference(&r[3], &|t| t == types::PROMISE)?;
                        if child == id || records[child]["made"] != "reaction" || promise_parents.insert(child, id).is_some() {
                            return Err(invalid());
                        }
                    }
                }
            }
            // (task 11b1a) a stream's step: a kind the streams piece has, and the values it works on
            types::STREAM_STEP => {
                with_object(record)?;
                record["kind"].as_str().filter(|k| STREAM_STEP_KINDS.contains(k)).ok_or_else(invalid)?;
                let args = record["args"].as_array().filter(|a| a.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                for arg in args {
                    value(arg, false)?;
                }
            }
            // (task 06b7b) a resolving function: of a promise `new Promise` made, once per kind, or spent
            types::RESOLVER => {
                with_object(record)?;
                let kind = record["kind"].as_str().filter(|k| matches!(*k, "resolve" | "reject")).ok_or_else(invalid)?;
                if !record["promise"].is_null() {
                    let promise = reference(&record["promise"], &|t| t == types::PROMISE)?;
                    if records[promise]["made"] != "executor" || !live_resolvers.insert((promise, kind.to_string())) {
                        return Err(invalid());
                    }
                }
            }
            types::BOUND_FUNCTION => {
                with_object(record)?;
                let target = record["target"].as_array().ok_or_else(invalid)?;
                value(&record["target"], true)?;
                // (a function, or a callable proxy)
                if target[0] == "r" {
                    let id = target[1].as_u64().unwrap_or(0) as usize;
                    let callable = matches!(types_of[id], types::FUNCTION | types::HANDLER_FUNCTION | types::BOUND_FUNCTION | types::STREAM_STEP)
                        || (types_of[id] == types::PROXY && records[id]["callable"] == true);
                    if !callable {
                        return Err(invalid());
                    }
                }
                value(&record["this"], false)?;
                let args = record["args"].as_array().filter(|a| a.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                for arg in args {
                    value(arg, false)?;
                }
            }
            types::CLASS => {
                // (task a6bb2) a class: its text, members, scope and prototype object
                with_object(record)?;
                fetch_info(record)?;
                let source = record["source"].as_str().filter(|s| s.len() <= MAX_SOURCE_BYTES).ok_or_else(invalid)?;
                let members = record["members"].as_array().filter(|m| m.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                for member in members {
                    let m = member.as_array().filter(|m| m.len() == 3).ok_or_else(invalid)?;
                    if !m[0].is_boolean() || !matches!(m[1].as_str(), Some("method" | "get" | "set")) ||
                        !m[2].as_str().is_some_and(|k| k.len() <= MAX_NAME_BYTES)
                    {
                        return Err(invalid());
                    }
                }
                // (task ad7a0: and whether it has private elements, `derived` then, which the check
                // matches against its text: the loader constructs only such a class)
                // (task 602f2: and the arguments it is constructed with while the loader stamps)
                sources.push(json!([
                    source,
                    "class",
                    members,
                    record.get("derived").cloned().unwrap_or(Value::Null),
                    record.get("stampArgs").cloned().unwrap_or(Value::Null)
                ]));
                // (task ad7a0) the keys of its instance fields with computed keys: strings or symbols
                if let Some(keys) = record.get("fieldKeys") {
                    let keys = keys.as_array().filter(|k| !k.is_empty() && k.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    for key in keys {
                        value(key, false)?;
                        if !matches!(key[0].as_str(), Some("s" | "y" | "Y" | "W")) {
                            return Err(invalid());
                        }
                    }
                }
                // (task ad7a0) a class with private elements: whether it is derived, and the values of
                // its static private fields
                if let Some(derived) = record.get("derived") {
                    let statics = record["statics"].as_array().filter(|s| s.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    if !derived.is_boolean() {
                        return Err(invalid());
                    }
                    // (task 602f2) its stamping arguments: a template of 0s, arrays and objects
                    let mut count = 0;
                    if !record["stampArgs"].is_array() || !stamp_template(&record["stampArgs"], 0, &mut count) {
                        return Err(invalid());
                    }
                    for v in statics {
                        value(v, false)?;
                    }
                }
                let strict = record["strict"].as_bool().ok_or_else(invalid)?;
                if !record["env"].is_null() {
                    let env = reference(&record["env"], &|t| t == types::ENVIRONMENT)?;
                    if records[env]["strict"].as_bool() != Some(strict) || realm_of(&records[env]["realm"]).ok() != Some(realm) {
                        return Err(invalid());
                    }
                }
                // its prototype object: a plain object, made by the class; none for a class the page
                // held only through a member (task ad7a0)
                if !record["prototype"].is_null() {
                    let prototype = reference(&record["prototype"], &|t| t == types::OBJECT)?;
                    let p = &records[prototype];
                    if p.get("brand").is_some() || p.get("port").is_some() || p.get("channel").is_some() ||
                        realm_of(&p["realm"]).ok() != Some(realm) || !made_objects.insert(prototype)
                    {
                        return Err(invalid());
                    }
                }
            }
            types::MEMBER => {
                with_object(record)?;
                let class = reference(&record["cls"], &|t| t == types::CLASS)?;
                let index = record["index"].as_u64().ok_or_else(invalid)?;
                let count = records[class]["members"].as_array().map_or(0, Vec::len) as u64;
                if index >= count || !members_seen.insert((class, index)) || realm_of(&records[class]["realm"]).ok() != Some(realm) {
                    return Err(invalid());
                }
            }
            types::FUNCTION => {
                with_object(record)?;
                fetch_info(record)?;
                let source = record["source"].as_str().filter(|s| s.len() <= MAX_SOURCE_BYTES).ok_or_else(invalid)?;
                // (task a6bb2) a method or accessor written with method syntax: [kind, key]
                match record.get("method") {
                    None => sources.push(json!([source])),
                    Some(method) => {
                        let m = method.as_array().filter(|m| m.len() == 2).ok_or_else(invalid)?;
                        let kind = m[0].as_str().filter(|k| matches!(*k, "init" | "get" | "set")).ok_or_else(invalid)?;
                        let key = m[1].as_str().filter(|k| k.len() <= MAX_NAME_BYTES).ok_or_else(invalid)?;
                        sources.push(json!([source, kind, key]));
                    }
                }
                // (task a6bb2) a method using `super`: its home object, made as the object literal of
                // its methods, which share a scope and have distinct keys
                if let Some(home) = record.get("home") {
                    let home = reference(home, &|t| t == types::OBJECT)?;
                    let h = &records[home];
                    if record.get("method").is_none() || h.get("brand").is_some() || h.get("port").is_some() || h.get("channel").is_some() {
                        return Err(invalid());
                    }
                    let method = &record["method"];
                    let shape = (record["env"].to_string(), record["strict"].to_string(), realm);
                    let entry = homes.entry(home).or_insert_with(|| (shape.clone(), Vec::new()));
                    let (kind, key) = (method[0].as_str().unwrap_or(""), method[1].as_str().unwrap_or(""));
                    let clash = entry.1.iter().any(|(k, n): &(String, String)| n == key && (k == kind || k == "init" || kind == "init"));
                    if entry.0 != shape || clash {
                        return Err(invalid());
                    }
                    entry.1.push((kind.to_string(), key.to_string()));
                }
                let strict = record["strict"].as_bool().ok_or_else(invalid)?;
                if !record["env"].is_null() {
                    let env = reference(&record["env"], &|t| t == types::ENVIRONMENT)?;
                    // (task 5da5c: a scope of its own window)
                    if records[env]["strict"].as_bool() != Some(strict) || realm_of(&records[env]["realm"]).ok() != Some(realm) {
                        return Err(invalid());
                    }
                }
            }
            types::HANDLER_FUNCTION => {
                with_object(record)?;
                // the element (null for a window's handler from <body>), then the scope objects:
                // the element, its form owner and its document, or none
                node_field(&record["element"], true)?;
                let scope = record["scope"].as_array().filter(|s| s.len() <= 3).ok_or_else(invalid)?;
                for item in scope {
                    node_field(item, false)?;
                }
                if scope.is_empty() != record["element"].is_null() || scope.first().is_some_and(|first| *first != record["element"]) {
                    return Err(invalid());
                }
                handler_name(&record["name"])?;
                // prelude.js compileEventHandler's argument lists
                let args = &record["args"];
                if *args != json!(["event"]) && *args != json!(["evt"]) && *args != json!(["event", "source", "lineno", "colno", "error"]) {
                    return Err(invalid());
                }
                text(&record["body"], MAX_SOURCE_BYTES, false)?;
                text(&record["url"], MAX_STRING_BYTES, false)?;
            }
            types::ENVIRONMENT => {
                let strict = record["strict"].as_bool().ok_or_else(invalid)?;
                strict_of.insert(id, strict);
                // (task 1db3e) a module's scope: strict, at the global level, the page window's, once
                let module = match record.get("module") {
                    None => None,
                    Some(m) => {
                        let index = m.as_u64().filter(|&i| evaluated_module(i)).ok_or_else(invalid)?;
                        if !strict || !record["parent"].is_null() || realm != 0 || module_scopes.insert(index, id).is_some() {
                            return Err(invalid());
                        }
                        Some(index)
                    }
                };
                if !record["parent"].is_null() {
                    let parent = reference(&record["parent"], &|t| t == types::ENVIRONMENT)?;
                    // Strictness only grows inward; a scope's parent is of its window (task 5da5c).
                    if (records[parent]["strict"].as_bool() == Some(true) && !strict) ||
                        realm_of(&records[parent]["realm"]).ok() != Some(realm)
                    {
                        return Err(invalid());
                    }
                }
                let bindings = record["bindings"].as_array().filter(|b| b.len() <= MAX_BINDINGS).ok_or_else(invalid)?;
                let mut names = HashSet::new();
                for binding in bindings {
                    // [name, value] or [name, value, true] for a const binding (task a6bb2), which
                    // always has a value, or [name, null, "uninitialized"] for one the source had not
                    // initialized yet (task ad7a0)
                    let pair = binding.as_array().filter(|p| p.len() == 2 || (p.len() == 3 &&
                        ((p[2] == true && !p[1].is_null()) || (p[2] == "uninitialized" && p[1].is_null()))))
                        .ok_or_else(invalid)?;
                    // (a module's scope may hold the names a made module gives: task 1db3e)
                    // (a sloppy scope's may be a word reserved in strict code: task 3180d)
                    let name = pair[0].as_str().filter(|n| binding_name(n) || (!strict && STRICT_RESERVED.contains(n)) ||
                        (module.is_some() && module_binding_name(n)))
                        .ok_or_else(invalid)?;
                    if !names.insert(name) || (module.is_some() && pair.len() == 3 && pair[2] == "uninitialized") {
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
                            if kind == types::WEAK_MAP { weak_key(&pair[0])? } else { value(&pair[0], false)? }
                            value(&pair[1], false)?;
                        }
                        types::WEAK_SET => weak_key(item)?,
                        _ => value(item, false)?,
                    }
                }
            }
            _ => return Err(Rejected("unknown record type")),
        }
    }
    // (task a6bb2) a home object is no class's prototype
    if homes.keys().any(|home| made_objects.contains(home)) {
        return Err(invalid());
    }
    // A node keeps one list for a key.
    for record in records.iter().filter(|r| r["key"].is_string() && r["node"].is_u64()) {
        if !kept_lists.insert((record["node"].as_u64(), record["key"].as_str())) {
            return Err(invalid());
        }
    }
    // The modules (task 1db3e): each {url, type, inline, base, state}, a map module's type and URL
    // once. A failed fetch has nothing else. A JSON module has its default export's `value`. A
    // JavaScript module has `withCredentials`, its imports, re-exports, star exports and exports (names as any string,
    // made into string literals; local names as bindings), its `scope` (the record whose `module` is
    // it) or, without one, the `values` of its exported locals, each once; with one, every exported
    // local is a binding of the scope and no binding is an import.
    let mut map_keys = HashSet::new();
    for (index, module) in modules.iter().enumerate() {
        let url = module["url"].as_str().filter(|u| !u.is_empty() && u.len() <= MAX_STRING_BYTES).ok_or_else(invalid)?;
        let type_ = module["type"].as_str().filter(|t| matches!(*t, "javascript" | "json")).ok_or_else(invalid)?;
        let inline = module["inline"].as_bool().ok_or_else(invalid)?;
        if !inline && !map_keys.insert((type_, url)) {
            return Err(invalid());
        }
        fn local(v: &Value) -> Option<&str> {
            v.as_str().filter(|n| binding_name(n) || module_binding_name(n))
        }
        fn export_name(v: &Value) -> Option<&str> {
            v.as_str().filter(|n| n.len() <= MAX_NAME_BYTES)
        }
        fn list(v: &Value) -> Result<&Vec<Value>, Error> {
            v.as_array().filter(|l| l.len() <= MAX_BINDINGS).ok_or(Error::Rejected("invalid graph"))
        }
        let specifier = |v: &Value| v.as_str().filter(|s| s.len() <= MAX_STRING_BYTES).is_some();
        let import_type = |v: &Value| v.is_null() || *v == "json";
        match module["state"].as_str() {
            Some("failed") if !inline => {}
            Some("evaluated") if type_ == "json" && !inline => {
                module["base"].as_str().filter(|b| b.len() <= MAX_STRING_BYTES).ok_or_else(invalid)?;
                value(&module["value"], false)?;
            }
            Some("evaluated") => {
                module["base"].as_str().filter(|b| b.len() <= MAX_STRING_BYTES).ok_or_else(invalid)?;
                module["withCredentials"].as_bool().ok_or_else(invalid)?;
                let mut imported = HashSet::new();
                for item in list(&module["imports"])? {
                    let i = item.as_array().filter(|i| i.len() == 4).ok_or_else(invalid)?;
                    let name = i[0].as_str().filter(|n| binding_name(n)).ok_or_else(invalid)?;
                    if !imported.insert(name) || !specifier(&i[1]) || !import_type(&i[2]) || !(i[3].is_null() || export_name(&i[3]).is_some()) {
                        return Err(invalid());
                    }
                }
                let mut exported = HashSet::new();
                for item in list(&module["reexports"])? {
                    let i = item.as_array().filter(|i| i.len() == 4).ok_or_else(invalid)?;
                    let name = export_name(&i[0]).ok_or_else(invalid)?;
                    if !exported.insert(name) || !specifier(&i[1]) || !import_type(&i[2]) || !(i[3].is_null() || export_name(&i[3]).is_some()) {
                        return Err(invalid());
                    }
                }
                for item in list(&module["stars"])? {
                    let i = item.as_array().filter(|i| i.len() == 2).ok_or_else(invalid)?;
                    if !specifier(&i[0]) || !import_type(&i[1]) {
                        return Err(invalid());
                    }
                }
                let mut locals = Vec::new();
                for item in list(&module["exports"])? {
                    let i = item.as_array().filter(|i| i.len() == 2).ok_or_else(invalid)?;
                    let name = export_name(&i[0]).ok_or_else(invalid)?;
                    let l = local(&i[1]).ok_or_else(invalid)?;
                    if !exported.insert(name) || imported.contains(l) {
                        return Err(invalid());
                    }
                    if !locals.contains(&l) {
                        locals.push(l);
                    }
                }
                if module["scope"].is_null() {
                    if module_scopes.contains_key(&(index as u64)) {
                        return Err(invalid());
                    }
                    let values = list(&module["values"])?;
                    if values.len() != locals.len() {
                        return Err(invalid());
                    }
                    for (item, l) in values.iter().zip(&locals) {
                        let i = item.as_array().filter(|i| i.len() == 2).ok_or_else(invalid)?;
                        if i[0].as_str() != Some(*l) {
                            return Err(invalid());
                        }
                        value(&i[1], false)?;
                    }
                } else {
                    let scope = reference(&module["scope"], &|t| t == types::ENVIRONMENT)?;
                    if module_scopes.get(&(index as u64)) != Some(&scope) || module.get("values").is_some() {
                        return Err(invalid());
                    }
                    let bindings: HashSet<&str> = records[scope]["bindings"].as_array().ok_or_else(invalid)?
                        .iter().filter_map(|b| b[0].as_str()).collect();
                    if !locals.iter().all(|l| bindings.contains(l)) || bindings.iter().any(|b| imported.contains(b)) {
                        return Err(invalid());
                    }
                }
            }
            _ => return Err(invalid()),
        }
    }
    // (every module scope and import.meta is of a module listed)
    if module_scopes.keys().any(|&i| modules[i as usize]["scope"].as_u64() != Some(module_scopes[&i] as u64)) {
        return Err(invalid());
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

    // A window's own state (task 5da5c: the page's, then each frame's): its globals (own properties of
    // the window), global lexical bindings (declared names), the runtime bindings the "save" rules
    // saved, its clock, and its runtime tables.
    let window_state = |state: &Value, frame: bool| -> Result<WindowChecked, Error> {
        // Globals: own properties of the window; lexical bindings: declared names.
        let globals = state["globals"].as_array().ok_or_else(invalid)?;
        properties(&state["globals"])?;
        if globals.iter().any(|g| STAGING.contains(&g[0].as_str().unwrap_or_default())) {
            return Err(invalid());
        }
        let lexicals = state["lexicals"].as_array().filter(|l| l.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
        // (the names to declare with `let` before the graph; a const binding, [name, value, true], is
        // declared after it: task a6bb2; one not initialized yet, [name, null, "uninitialized"], before
        // it by a script that throws first: task 602f2)
        let mut lexical_names = Vec::new();
        let mut const_names = Vec::new();
        let mut dead_names = Vec::new();
        let mut all_names = HashSet::new();
        for binding in lexicals {
            let pair = binding.as_array()
                .filter(|p| p.len() == 2 || (p.len() == 3 && (p[2] == true || (p[2] == "uninitialized" && p[1].is_null()))))
                .ok_or_else(invalid)?;
            let name = pair[0].as_str().filter(|n| binding_name(n)).ok_or_else(invalid)?;
            if !all_names.insert(name) {
                return Err(invalid());
            }
            if pair.len() == 2 {
                value(&pair[1], false)?;
                lexical_names.push(name.to_string())
            } else if pair[2] == true {
                value(&pair[1], false)?;
                const_names.push(name.to_string())
            } else {
                dead_names.push(name.to_string())
            }
        }

        // The runtime bindings the "save" rules saved: [key, primitive], each key once, and the clock.
        let runtime = state["runtime"].as_array().filter(|r| r.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
        let mut keys = HashSet::new();
        for item in runtime {
            let pair = item.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
            let key = pair[0].as_str().filter(|k| k.len() <= MAX_NAME_BYTES && keys.insert(*k)).ok_or_else(invalid)?;
            let name = runtime_rule_name(key);
            let rules = RUNTIME_RULES.iter().chain(if frame { FRAME_RULES } else { &[] });
            if !rules.clone().any(|&(rule, policy)| policy == "save" && rule == name) ||
                !(pair[1].is_boolean() || pair[1].is_number() || pair[1].as_str().is_some_and(|s| s.len() <= MAX_NAME_BYTES))
            {
                return Err(invalid());
            }
        }
        let clock = match &state["clock"] {
            Value::Null => None,
            v => Some(v.as_f64().filter(|c| c.is_finite() && *c >= 0.0).ok_or_else(invalid)?),
        };

        // The runtime tables (task 0f662): [name, class, entries], a "nodes" rule's name each once; an
        // entry's key a node record, its value a primitive or a record ("v") or a plain object's
        // primitive properties ("o"); a set's entries the key alone.
        let tables = state["tables"].as_array().filter(|t| t.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
        let mut names = HashSet::new();
        for table in tables {
            let table = table.as_array().filter(|t| t.len() == 3).ok_or_else(invalid)?;
            let name = table[0].as_str().filter(|n| names.insert(*n)).ok_or_else(invalid)?;
            // (task b7da4) an "objects" table: weak, keyed by any record, its plain values may hold records
            // (task cdad1) a "list": a strong Set of records, in order
            let (objects, list) = match RUNTIME_RULES.iter().find(|&&(rule, _)| rule == name).map(|&(_, policy)| policy) {
                Some("nodes") => (false, false),
                Some("objects") => (true, false),
                Some("list") => (false, true),
                // (task 9f3f1) a "data" table: a strong Map, [key, "d", [[name, primitive]...]] by string keys
                Some("data") => {
                    let entries = table[2].as_array().filter(|e| table[1] == "Map" && e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    let mut keys = HashSet::new();
                    for item in entries {
                        let item = item.as_array().filter(|i| i.len() == 3 && i[1] == "d").ok_or_else(invalid)?;
                        let key = item[0].as_str().filter(|k| k.len() <= MAX_STRING_BYTES).ok_or_else(invalid)?;
                        if !keys.insert(key) {
                            return Err(invalid());
                        }
                        properties_primitive(&item[2], &value)?;
                    }
                    continue;
                }
                // (task cdad1) a "named" table: a strong Map, [key, "n", record] by string keys
                Some("named") => {
                    let entries = table[2].as_array().filter(|e| table[1] == "Map" && e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    let mut keys = HashSet::new();
                    for item in entries {
                        let item = item.as_array().filter(|i| i.len() == 3 && i[1] == "n").ok_or_else(invalid)?;
                        let key = item[0].as_str().filter(|k| k.len() <= MAX_STRING_BYTES).ok_or_else(invalid)?;
                        if !keys.insert(key) {
                            return Err(invalid());
                        }
                        reference(&item[2], &|_| true)?;
                    }
                    continue;
                }
                _ => return Err(invalid()),
            };
            let set = match table[1].as_str() {
                Some("Set") if list => true,
                _ if list => return Err(invalid()),
                Some("Map" | "WeakMap") if !objects || table[1] == "WeakMap" => false,
                Some("Set" | "WeakSet") if !objects || table[1] == "WeakSet" => true,
                _ => return Err(invalid()),
            };
            let entries = table[2].as_array().filter(|e| e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
            let mut keys = HashSet::new();
            for item in entries {
                let item = item.as_array().ok_or_else(invalid)?;
                let key = reference(item.first().unwrap_or(&Value::Null), &|t| objects || list || t == types::NODE)?;
                if !keys.insert(key) || item.len() != if set { 1 } else { 3 } {
                    return Err(invalid());
                }
                if set {
                    continue;
                }
                match item[1].as_str() {
                    Some("v") => value(&item[2], false)?,
                    Some("o") if objects => properties_records(&item[2], &value)?,
                    Some("o") => properties_primitive(&item[2], &value)?,
                    _ => return Err(invalid()),
                }
                // (a value is a record, not a path: the loader takes it from the made objects)
                if item[2].get(0) == Some(&json!("i")) {
                    return Err(invalid());
                }
            }
        }
        // The session history (task 0f663): null, or the document's URL, the current index, the scroll
        // restoration mode, the entries [url, the state's encoding as JSON or null, scroll offsets or
        // null, another document's, rewritten by script, its key, id and navigation state for the Navigation API, or nulls, and for one of a frame's earlier
        // documents (task b7b43553) that document's origin, a space and its JSON, else null], the current one this
        // document's at its URL, and null or the
        // object made of the current state, which has an encoding unless that is null. (bridge.js's restoreHistory checks the origins.)
        match &state["history"] {
            Value::Null => {}
            Value::Object(history) => {
                if history.len() != 5 {
                    return Err(invalid());
                }
                let url = history.get("url").and_then(Value::as_str).filter(|u| !u.is_empty() && u.len() <= MAX_STRING_BYTES);
                let entries = history.get("entries").and_then(Value::as_array).filter(|e| !e.is_empty() && e.len() <= MAX_ENTRIES);
                let index = history.get("index").and_then(Value::as_u64).map(|i| i as usize);
                let mode = history.get("scrollRestoration").and_then(Value::as_str);
                let (Some(url), Some(entries), Some(index), Some("auto" | "manual")) = (url, entries, index, mode) else {
                    return Err(invalid());
                };
                for entry in entries {
                    let entry = entry.as_array().filter(|e| e.len() == 9).ok_or_else(invalid)?;
                    if !entry[0].as_str().is_some_and(|u| !u.is_empty() && u.len() <= MAX_STRING_BYTES) || !entry[3..5].iter().all(Value::is_boolean) {
                        return Err(invalid());
                    }
                    if !entry[1].is_null() && !entry[1].as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES && serde_json::from_str::<Value>(s).is_ok()) {
                        return Err(invalid());
                    }
                    if !entry[5..].iter().all(|v| v.is_null() || v.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES)) ||
                        entry[7].as_str().is_some_and(|s| serde_json::from_str::<Value>(s).is_err()) {
                        return Err(invalid());
                    }
                    if entry[8].as_str().is_some_and(|s| entry[3] != json!(true) || !s.split_once(' ').is_some_and(|(_, doc)| serde_json::from_str::<Value>(doc).is_ok_and(|d| d.is_object()))) {
                        return Err(invalid());
                    }
                    match &entry[2] {
                        Value::Null => {}
                        Value::Array(offsets) if offsets.len() == 2 && offsets.iter().all(Value::is_number) => {}
                        _ => return Err(invalid()),
                    }
                }
                let current = entries.get(index).and_then(Value::as_array).ok_or_else(invalid)?;
                if current[0].as_str() != Some(url) || current[3] != json!(false) {
                    return Err(invalid());
                }
                match history.get("made") {
                    Some(Value::Null) => {}
                    Some(made) if !current[1].is_null() || made == &json!(["z"]) => value(made, false)?,
                    _ => return Err(invalid()),
                }
            }
            _ => return Err(invalid()),
        }
        // (task 9f3f1) The focused element: null, or [a node record or null, its number]
        match &state["focus"] {
            Value::Null => {}
            Value::Array(focus) if focus.len() == 2 && focus[1].as_u64().is_some_and(|n| n <= 1 << 53) => {
                if focus[0] != json!(["z"]) {
                    let r = focus[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                    reference(&r[1], &|t| t == types::NODE)?;
                }
            }
            _ => return Err(invalid()),
        }
        // (task 15e1b) The built-ins the page changed: each a bootstrap path with all the object's own
        // properties, its prototype and extensibility (and `types` when its primitives are kept as the
        // fresh window has them); the window's own, ["%Window%"], with its changed seed properties and
        // the names it deleted. restore.js resolves every path before it changes any.
        let builtins = state["builtins"].as_array().filter(|b| b.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
        for change in builtins {
            let change = change.as_object().ok_or_else(invalid)?;
            let target = change.get("path").filter(|p| path(p)).ok_or_else(invalid)?;
            properties(change.get("props").ok_or_else(invalid)?)?;
            if *target == json!(["%Window%"]) {
                let deleted = change.get("deleted").and_then(Value::as_array).filter(|d| d.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
                let mut names = HashSet::new();
                for prop in change["props"].as_array().into_iter().flatten() {
                    names.insert(prop[0].to_string());
                }
                if change.len() != 3 || !deleted.iter().all(|d| d.as_str().is_some_and(|n| n.len() <= MAX_NAME_BYTES) && names.insert(d.to_string())) {
                    return Err(invalid());
                }
            } else {
                prototype(change.get("proto").ok_or_else(invalid)?, false)?;
                let types = change.get("types");
                if !change.get("extensible").is_some_and(Value::is_boolean) || !(types.is_none() || types == Some(&Value::Bool(true))) ||
                    change.len() != 4 + usize::from(types.is_some())
                {
                    return Err(invalid());
                }
            }
        }
        Ok(WindowChecked { lexicals: lexical_names, consts: const_names, dead: dead_names, runtime: Value::Array(runtime.clone()), tables: Value::Array(tables.clone()), clock })
    };
    let top = window_state(graph, false)?;
    let mut frame_states = Vec::new();
    for frame in frames {
        let checked = window_state(frame, true)?;
        // its document's URL, and its bootstrap: the globals made since its baseline and their hashes
        let url = frame["url"].as_str().filter(|u| !u.is_empty() && u.len() <= MAX_STRING_BYTES).ok_or_else(invalid)?;
        let lazy = frame["bootstrap"]["lazy"].as_array().ok_or_else(invalid)?;
        let hashes = frame["bootstrap"]["hashes"].as_object().ok_or_else(invalid)?;
        if lazy.len() > MAX_PROPERTIES || hashes.len() != lazy.len() || !lazy.iter().all(|name| {
            name.as_str().is_some_and(|name| name.len() <= MAX_NAME_BYTES && hashes.get(name).is_some_and(Value::is_string))
        }) {
            return Err(invalid());
        }
        let made = made_hashes(&frame["bootstrap"]["made"], lazy).ok_or_else(invalid)?;
        match &frame["selection"] {
            Value::Null => {}
            Value::Object(selection) => {
                let fields = ["type", "text", "anchor", "anchorOffset", "focus", "focusOffset", "range"];
                if selection.len() != fields.len() {
                    return Err(invalid());
                }
                for field in fields {
                    value(selection.get(field).ok_or_else(invalid)?, false)?;
                }
            }
            _ => return Err(invalid()),
        }
        frame_states.push(FrameChecked { url: url.to_string(), lazy: Value::Array(lazy.clone()), hashes: Value::Object(hashes.clone()), made, window: checked });
    }
    // The event handler tables (task 994bc): [target, [[name, kind, payload]...]], each target once (a
    // node, an EventTarget, an object an EventTarget constructor branded, or the window), each name
    // once; kind "v" a function or object, a path, or null or undefined; "raw" [body, element node].
    let handlers = graph["handlers"].as_array().filter(|h| h.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut handler_targets = HashSet::new();
    for item in handlers {
        let item = item.as_array().filter(|i| i.len() == 2).ok_or_else(invalid)?;
        let target = item[0].as_array().filter(|t| t.len() == 2 || t.len() == 3).ok_or_else(invalid)?;
        let key = match target[0].as_str() {
            // (a frame window, task 5da5c)
            Some("i") if target.len() == 3 && target[1] == json!(["%Window%"]) => Some(count + realm_of(&target[2])? as usize),
            _ if target.len() == 3 => return Err(invalid()),
            Some("r") => {
                let id = reference(&target[1], &|t| {
                    t == types::NODE || t == types::EVENT_TARGET || t == types::OBJECT || t == types::ABORT_SIGNAL
                })?;
                if types_of[id] == types::OBJECT && records[id].get("brand").is_none() {
                    return Err(invalid());
                }
                Some(id)
            }
            Some("i") if target[1] == json!(["%Window%"]) => None,
            _ => return Err(invalid()),
        };
        if !handler_targets.insert(key) {
            return Err(invalid());
        }
        let entries = item[1].as_array().filter(|e| e.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
        let mut names = HashSet::new();
        for entry in entries {
            let entry = entry.as_array().filter(|e| e.len() == 3).ok_or_else(invalid)?;
            handler_name(&entry[0])?;
            if !names.insert(entry[0].as_str()) {
                return Err(invalid());
            }
            match entry[1].as_str() {
                Some("v") => {
                    let v = entry[2].as_array().ok_or_else(invalid)?;
                    if !matches!(v.first().and_then(Value::as_str), Some("u" | "z")) {
                        value(&entry[2], true)?;
                    } else if v.len() != 1 {
                        return Err(invalid());
                    }
                }
                Some("raw") => {
                    let raw = entry[2].as_array().filter(|r| r.len() == 2).ok_or_else(invalid)?;
                    if !raw[0].as_str().is_some_and(|b| b.len() <= MAX_STRING_BYTES) {
                        return Err(invalid());
                    }
                    reference(&raw[1], &|t| t == types::NODE)?;
                }
                _ => return Err(invalid()),
            }
        }
    }
    // The tab's sessionStorage: [origin, [[key, value]...]], each origin once.
    let session = graph["session"].as_array().filter(|s| s.len() <= MAX_PROPERTIES).ok_or_else(invalid)?;
    let mut origins = HashSet::new();
    for origin in session {
        let origin = origin.as_array().filter(|o| o.len() == 2).ok_or_else(invalid)?;
        let name = origin[0].as_str().filter(|n| n.len() <= MAX_NAME_BYTES && origins.insert(*n)).ok_or_else(invalid)?;
        let _ = name;
        let items = origin[1].as_array().filter(|i| i.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
        for item in items {
            let pair = item.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
            if !pair.iter().all(|s| s.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES)) {
                return Err(invalid());
            }
        }
    }

    // The window's Selection (task 67c73): null, or its slots as values.
    match &graph["selection"] {
        Value::Null => {}
        Value::Object(selection) => {
            let fields = ["type", "text", "anchor", "anchorOffset", "focus", "focusOffset", "range"];
            if selection.len() != fields.len() {
                return Err(invalid());
            }
            for field in fields {
                value(selection.get(field).ok_or_else(invalid)?, false)?;
            }
        }
        _ => return Err(invalid()),
    }

    // The observers in the order they were made (task e39c6): each observer record once.
    let order = graph["observers"].as_array().ok_or_else(invalid)?;
    let mut listed = order.iter().map(|v| reference(v, &|t| t == types::MUTATION_OBSERVER)).collect::<Result<Vec<_>, _>>()?;
    listed.sort_unstable();
    if listed != observer_ids {
        return Err(invalid());
    }

    // (task 80601) The ResizeObservers and IntersectionObservers each window's document registered:
    // [[realm, [object record...]]...], each realm once, each observer once among a kind's lists.
    // (task 40d2c) `mediaQueries`: the media query lists with a `change` listener, in the same form.
    for key in ["resizeObservers", "intersectionObservers", "mediaQueries"] {
        let lists = graph[key].as_array().filter(|l| l.len() as u64 <= frame_count + 1).ok_or_else(invalid)?;
        let (mut realms, mut seen) = (HashSet::new(), HashSet::new());
        for entry in lists {
            let e = entry.as_array().filter(|e| e.len() == 2).ok_or_else(invalid)?;
            e[0].as_u64().filter(|&realm| realm <= frame_count && realms.insert(realm)).ok_or_else(invalid)?;
            let list = e[1].as_array().filter(|l| !l.is_empty() && l.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
            for v in list {
                let id = reference(v, &|t| t == types::OBJECT)?;
                if !seen.insert(id) {
                    return Err(invalid());
                }
            }
        }
    }

    // (task 7858b) The animations in effect, in their order: object records, each once.
    let mut animation_ids = HashSet::new();
    for v in graph["animations"].as_array().filter(|l| l.len() <= MAX_ENTRIES).ok_or_else(invalid)? {
        let id = reference(v, &|t| t == types::OBJECT)?;
        if !animation_ids.insert(id) {
            return Err(invalid());
        }
    }

    // (task 80601) The scheduler's queued postTask tasks: {order, list: [[realm, order, priority,
    // scheduled, callback, signal (an AbortSignal record or null), promise (a record or null)]...]},
    // each order once and below the loop's next.
    let web = graph["webTasks"].as_object().ok_or_else(invalid)?;
    let web_next = web.get("order").and_then(Value::as_u64).filter(|&n| n <= 1 << 53).ok_or_else(invalid)?;
    let web_list = web.get("list").and_then(Value::as_array).filter(|l| l.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut web_orders = HashSet::new();
    let mut web_promises = HashSet::new();
    for task in web_list {
        let t = task.as_array().filter(|t| t.len() == 7).ok_or_else(invalid)?;
        // (task 750b8) the task's promise the page sees: a pending promise `new Promise` makes, one
        // task's only
        if !t[6].is_null() {
            let r = t[6].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
            let id = reference(&r[1], &|ty| ty == types::PROMISE)?;
            if records[id]["pending"] != true || records[id]["made"] != "executor" || !web_promises.insert(id) {
                return Err(invalid());
            }
        }
        t[0].as_u64().filter(|&realm| realm <= frame_count).ok_or_else(invalid)?;
        t[1].as_u64().filter(|&o| o >= 1 && o <= web_next && web_orders.insert(o)).ok_or_else(invalid)?;
        // (task cdad1) a priority, or the task's own signal, a TaskSignal it follows
        let follows = !t[2].is_string() && t[2] == t[5] && !t[5].is_null();
        if !(t[2].as_str().is_some_and(|p| ["user-blocking", "user-visible", "background"].contains(&p)) || follows) || !t[3].is_boolean() {
            return Err(invalid());
        }
        value(&t[4], true)?;
        if !t[5].is_null() {
            let signal = t[5].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
            reference(&signal[1], &|ty| ty == types::ABORT_SIGNAL)?;
        }
    }
    let mut delayed = HashSet::new();

    // (task 06b7b) A promise made by a reaction is made by one, and its makers' chain ends at a promise
    // made otherwise (no cycle).
    for &id in &reaction_made {
        let mut at = id;
        let mut steps = 0;
        while let Some(&parent) = promise_parents.get(&at) {
            at = parent;
            steps += 1;
            if steps > count {
                return Err(invalid());
            }
        }
        if steps == 0 || records[at]["made"] == "reaction" {
            return Err(invalid());
        }
    }

    // Custom element definitions (task e39c6): [name, constructor, five callbacks (an object or null),
    // observed attribute names, three flags, and for a form-associated one four form callbacks (task
    // fddfa)], names unique; elements [node ID, definition index, a control's state key if any] by
    // node, each once; keyed [node ID, state key, flags] by node, each once (task 4b303).
    let ce = graph["customElements"].as_object().ok_or_else(invalid)?;
    let definitions = ce.get("definitions").and_then(Value::as_array).filter(|d| d.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut names = HashSet::new();
    for definition in definitions {
        let d = definition.as_array().filter(|d| d.len() == 11 || (d.len() == 15 && d[8] == json!(true))).ok_or_else(invalid)?;
        let name = d[0].as_str().filter(|n| n.len() <= MAX_NAME_BYTES && n.contains('-') && names.insert(*n)).ok_or_else(invalid)?;
        let _ = name;
        value(&d[1], true)?;
        for callback in d[2..7].iter().chain(&d[11..]) {
            if *callback != json!(["z"]) {
                value(callback, true)?;
            }
        }
        let observed = d[7].as_array().filter(|o| o.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
        if !observed.iter().all(|n| n.as_str().is_some_and(|n| n.len() <= MAX_NAME_BYTES)) || !d[8..11].iter().all(Value::is_boolean) {
            return Err(invalid());
        }
    }
    // (task 06b7b) the whenDefined promises waiting: [name, promise made "whenDefined"], each once,
    // for a name not defined
    let waiting = ce.get("whenDefined").and_then(Value::as_array).filter(|w| w.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut listed = HashSet::new();
    for entry in waiting {
        let pair = entry.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
        pair[0].as_str().filter(|n| n.len() <= MAX_NAME_BYTES && n.contains('-') && names.insert(*n)).ok_or_else(invalid)?;
        let promise = reference(&pair[1], &|t| t == types::PROMISE)?;
        if !when_defined_made.contains(&promise) || !listed.insert(promise) {
            return Err(invalid());
        }
    }
    if listed.len() != when_defined_made.len() {
        return Err(invalid());
    }
    let elements = ce.get("elements").and_then(Value::as_array).filter(|e| e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut last = 0;
    for element in elements {
        let pair = element.as_array().filter(|p| p.len() == 2 || (p.len() == 3 && p[2].as_str().is_some_and(|k| k.len() <= MAX_NAME_BYTES))).ok_or_else(invalid)?;
        let node = pair[0].as_u64().filter(|&n| n > last && n <= u64::from(u32::MAX)).ok_or_else(invalid)?;
        last = node;
        pair[1].as_u64().filter(|&i| (i as usize) < definitions.len()).ok_or_else(invalid)?;
    }
    let keyed = ce.get("keyed").and_then(Value::as_array).filter(|e| e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut last = 0;
    for element in keyed {
        let item = element.as_array().filter(|p| p.len() == 3 && p[1].as_str().is_some_and(|k| !k.is_empty() && k.len() <= MAX_NAME_BYTES * 3)).ok_or_else(invalid)?;
        last = item[0].as_u64().filter(|&n| n > last && n <= u64::from(u32::MAX)).ok_or_else(invalid)?;
        item[2].as_u64().filter(|&f| f <= 7).ok_or_else(invalid)?;
    }

    // The window's blob: URLs (task e39c6): [url, bytes, type, origin], each URL once, a File's with its
    // name and lastModified (task b34d8).
    let urls = graph["blobURLs"].as_array().filter(|u| u.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut seen = HashSet::new();
    for entry in urls {
        let e = entry.as_array().filter(|e| e.len() == 4 || e.len() == 6).ok_or_else(invalid)?;
        if e.len() == 6 && !(e[4].as_str().is_some_and(|n| n.len() <= MAX_NAME_BYTES * 3) && e[5].is_number()) {
            return Err(invalid());
        }
        let url = e[0].as_str().filter(|u| u.starts_with("blob:") && u.len() <= MAX_STRING_BYTES && seen.insert(*u)).ok_or_else(invalid)?;
        let _ = url;
        let bytes = e[1].as_array().filter(|b| b.len() <= MAX_BUFFER_BYTES).ok_or_else(invalid)?;
        if !bytes.iter().all(|b| b.as_u64().is_some_and(|b| b <= 255)) {
            return Err(invalid());
        }
        if !e[2].as_str().is_some_and(|t| t.len() <= MAX_NAME_BYTES) || !e[3].as_str().is_some_and(|o| !o.is_empty() && o.len() <= MAX_NAME_BYTES) {
            return Err(invalid());
        }
    }

    // (task 355af) where the ports are, [id, "page" or a worker's id], and the ports a worker sent out
    let routes = graph["portRoutes"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let port_id = |id: &Value| id.as_str().is_some_and(|id| !id.is_empty() && id.len() <= MAX_NAME_BYTES);
    for route in routes {
        let pair = route.as_array().filter(|p| p.len() == 2 && port_id(&p[0])).ok_or_else(invalid)?;
        if pair[1] != "page" && !pair[1].as_u64().is_some_and(|id| (id as usize) < MAX_WORKER_IDS) {
            return Err(invalid());
        }
    }
    // (task 355af) the hub's nested workers: [tag, id, parent's id, ended], tags once each
    let nested = graph["nestedWorkers"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut nested_tags = HashSet::new();
    for entry in nested {
        let n = entry.as_array().filter(|n| n.len() == 4 && port_id(&n[0])).ok_or_else(invalid)?;
        let id = |v: &Value| v.as_u64().is_some_and(|id| (id as usize) < MAX_WORKER_IDS);
        if !id(&n[1]) || !id(&n[2]) || !n[3].is_boolean() || !nested_tags.insert(n[0].as_str().unwrap().to_string()) {
            return Err(invalid());
        }
    }
    let shipped = graph["portsOut"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    if !shipped.iter().all(port_id) {
        return Err(invalid());
    }
    // (task 64af4) the ports whose other end is in another runtime
    let remote_ports = graph["remotePorts"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    if !remote_ports.iter().all(port_id) {
        return Err(invalid());
    }
    // (task 64af4) the frames whose documents run in other runtimes: [the driver's id, the frame
    // element's node record, its size and whether it prefers a dark scheme, the realm of the window that opened it], each id once
    let remote = graph["remoteFrames"].as_array().filter(|r| r.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut remote_ids = HashSet::new();
    for entry in remote {
        let e = entry.as_array().filter(|e| e.len() == 4).ok_or_else(invalid)?;
        e[0].as_u64().filter(|&id| id <= MAX_FRAME_ID && remote_ids.insert(id)).ok_or_else(invalid)?;
        let el = e[1].as_array().filter(|r| r.len() == 2 && r[0] == "r").and_then(|r| r[1].as_u64()).ok_or_else(invalid)?;
        if (el as usize) >= count || types_of[el as usize] != types::NODE {
            return Err(invalid());
        }
        e[2].as_array().filter(|s| s.len() == 3 && s[2].is_boolean() && s[..2].iter().all(|n| n.as_f64().is_some_and(|n| (0.0..=1e6).contains(&n)))).ok_or_else(invalid)?;
        e[3].as_u64().filter(|&realm| realm <= frame_count).ok_or_else(invalid)?;
    }
    // (task 64af4) the root windows: [the driver's frame id, a frame window's realm, its context],
    // each id and realm once
    let roots = graph["rootWindows"].as_array().filter(|r| r.len() <= MAX_WINDOWS).ok_or_else(invalid)?;
    let (mut root_ids, mut root_realms) = (HashSet::new(), HashSet::new());
    for entry in roots {
        let e = entry.as_array().filter(|e| e.len() == 3).ok_or_else(invalid)?;
        e[0].as_u64().filter(|&id| id <= MAX_FRAME_ID && root_ids.insert(id)).ok_or_else(invalid)?;
        e[1].as_u64().filter(|&realm| realm >= 1 && realm <= frame_count && root_realms.insert(realm)).ok_or_else(invalid)?;
        e[2].as_str().filter(|c| c.len() <= MAX_NAME_BYTES).ok_or_else(invalid)?;
    }

    // The page's timers (task e39c6): {next, list: [[id, saved]...]}, ids rising below `next`; each
    // a page function, a string handler's source, an animation frame's callback or AbortSignal.timeout's
    // signal, with its arguments and its times on the page's clock.
    let timers = graph["timers"].as_object().ok_or_else(invalid)?;
    let next = timers.get("next").and_then(Value::as_u64).filter(|&n| n >= 1 && n <= 1 << 53).ok_or_else(invalid)?;
    let list = timers.get("list").and_then(Value::as_array).filter(|l| l.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
    let mut last = 0;
    let mut deliveries = HashSet::new();
    for item in list {
        let pair = item.as_array().filter(|p| p.len() == 2).ok_or_else(invalid)?;
        let id = pair[0].as_u64().filter(|&id| id > last && id < next).ok_or_else(invalid)?;
        last = id;
        let saved = &pair[1];
        let number = |key: &str| saved[key].as_f64().filter(|n| n.is_finite() && *n >= 0.0).ok_or_else(invalid);
        for key in ["at", "delay", "every", "nesting", "priority", "order"] {
            number(key)?;
        }
        if !saved["timeout"].is_boolean() {
            return Err(invalid());
        }
        let args = saved["args"].as_array().filter(|a| a.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
        for arg in args {
            value(arg, false)?;
        }
        let no_callback = saved["callback"] == json!(["u"]);
        match saved["kind"].as_str() {
            Some("function") => value(&saved["callback"], true)?,
            Some("frame") => value(&saved["callback"], false)?,
            Some("string") => {
                let source = saved["source"].as_array().filter(|s| s.len() == 3).ok_or_else(invalid)?;
                if !no_callback
                    || !source[0].as_str().is_some_and(|c| c.len() <= MAX_SOURCE_BYTES)
                    || !source[1].as_str().is_some_and(|f| f.len() <= MAX_STRING_BYTES)
                    || !source[2].is_u64()
                {
                    return Err(invalid());
                }
            }
            // (task 355af) a message from a worker's parent, in the worker: its envelope's JSON
            Some("workerMessage") => {
                let message = saved["message"].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                if !no_callback || !message.is_some_and(|m| m.is_object()) || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 355af) what a worker handed over, for a saved Worker: the item's JSON
            Some("workerItem") => {
                let worker = reference(&saved["worker"], &|t| t == types::OBJECT)?;
                let item = saved["item"].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                if !no_callback || records[worker].get("worker").is_none() || !item.is_some_and(|i| i.is_object()) || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 355af) a message for a saved port that came from another thread: its JSON
            Some("portMessage") => {
                let port = reference(&saved["port"], &|t| t == types::OBJECT)?;
                let message = saved["message"].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                if !no_callback || records[port].get("port").is_none() || !message.is_some_and(|m| m.is_object()) || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task e991ef19) a started port's next delivery: the port, which has a message, once each
            Some("portDelivery") => {
                let port = reference(&saved["port"], &|t| t == types::OBJECT)?;
                let state = records[port].get("port").ok_or_else(invalid)?;
                let empty = state[2].as_str().and_then(|m| serde_json::from_str::<Vec<Value>>(m).ok()).is_none_or(|m| m.is_empty());
                if !no_callback || state[3] != true || state[4] != false || empty || !deliveries.insert(port)
                    || saved["every"] != 0 || saved["timeout"] != false
                {
                    return Err(invalid());
                }
            }
            // (task 64af4) a message for a port from its other end in another runtime: the driver's
            // framePort (JSON), its port's id and the message
            Some("framePort") => {
                let message = saved["message"].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                if !no_callback || !message.is_some_and(|m| port_id(&m["id"]) && m["message"].is_object()) || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 64af4) a message of another runtime, as the driver handed it over (JSON), and
            // whether it arrived (its dispatch is queued) or not yet
            Some("frameMessage") => {
                let message = saved["message"].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                if !no_callback || !message.is_some_and(|m| m.is_object()) || !saved["arrived"].is_boolean() || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 355af) a window message not delivered yet: its envelope's JSON, the target and
            // caller origins, the caller window (a path into a window's bootstrap)
            Some("windowMessage") => {
                let message = saved["message"].as_str().filter(|m| m.len() <= MAX_STRING_BYTES).and_then(|m| serde_json::from_str::<Value>(m).ok());
                let origins = saved["origins"].as_array().filter(|o| o.len() == 2 && o.iter().all(|o| o.as_str().is_some_and(|o| o.len() <= MAX_NAME_BYTES)));
                let caller = saved["caller"].as_array().is_some_and(|c| c.first() == Some(&json!("i")) && c.get(1).and_then(|p| p.get(0)) == Some(&json!("%Window%")));
                if !no_callback || !message.is_some_and(|m| m.is_object()) || origins.is_none() || !caller || saved["every"] != 0 {
                    return Err(invalid());
                }
                value(&saved["caller"], false)?;
            }
            // (task 80601) an idle request's idle task (`idle`) or its timeout's: the request's handle
            // and the page's callback, never repeating
            Some("idle") => {
                value(&saved["callback"], true)?;
                let handle = saved["handle"].as_u64().filter(|&h| h >= 1 && h <= 1 << 53);
                if handle.is_none() || !saved["idle"].is_boolean() || saved["every"] != 0 || saved["timeout"] != true {
                    return Err(invalid());
                }
            }
            // (task 80601) a dispatched postTask task's runnable (it runs the scheduler's next task)
            Some("webTask") => {
                if !no_callback || saved["every"] != 0 || saved["timeout"] != false {
                    return Err(invalid());
                }
            }
            // (task 80601) a delayed postTask task's timer: a task not dispatched yet, once
            Some("webTaskDelay") => {
                let task = saved["task"].as_u64().map(|t| t as usize).filter(|&t| t < web_list.len()).ok_or_else(invalid)?;
                if !no_callback || saved["every"] != 0 || saved["timeout"] != false || web_list[task][3] != false || !delayed.insert(task) {
                    return Err(invalid());
                }
            }
            // (task 7858b) a running animation's finish task: the animation, never repeating
            Some("animationFinish") => {
                reference(&saved["animation"], &|t| t == types::OBJECT)?;
                if !no_callback || saved["every"] != 0 || saved["timeout"] != false {
                    return Err(invalid());
                }
            }
            // (task 7858b) the task of an animation's finish event (its currentTime and timelineTime,
            // each a number or null) or cancel event (no init)
            Some("animationEvent") => {
                reference(&saved["animation"], &|t| t == types::OBJECT)?;
                let time = |v: &Value| v.is_null() || v.as_f64().is_some_and(f64::is_finite);
                let init_ok = match saved["type"].as_str() {
                    Some("finish") => saved["init"].as_array().is_some_and(|i| i.len() == 2 && i.iter().all(time)),
                    Some("cancel") => saved["init"].is_null(),
                    _ => false,
                };
                if !init_ok || !no_callback || saved["every"] != 0 || saved["timeout"] != false {
                    return Err(invalid());
                }
            }
            // (task 80601) a document's IntersectionObserver entries queued for delivery: a task of
            // the runtime's own, made again from nothing saved
            Some("intersections") => {
                if !no_callback || saved["every"] != 0 || saved["timeout"] != false {
                    return Err(invalid());
                }
            }
            // (task 750b8) an event the runtime fires: [target (a record or a window), type, init entries
            // [[key, value]...] with unique keys or null, interface]
            Some("event") => {
                let e = saved["event"].as_array().filter(|e| e.len() == 4).ok_or_else(invalid)?;
                value(&e[0], true)?;
                let init_ok = e[2].is_null()
                    || e[2].as_array().is_some_and(|entries| {
                        let mut keys = HashSet::new();
                        entries.len() <= MAX_ENTRIES
                            && entries.iter().all(|entry| {
                                entry.as_array().is_some_and(|p| {
                                    p.len() == 2
                                        && p[0].as_str().is_some_and(|k| k.len() <= MAX_NAME_BYTES && keys.insert(k.to_string()))
                                        && value(&p[1], false).is_ok()
                                })
                            })
                    });
                if !e[1].as_str().is_some_and(|t| t.len() <= MAX_NAME_BYTES)
                    || !matches!(e[3].as_str(), Some("Event" | "HashChangeEvent" | "TrackEvent" | "CloseEvent"))
                    || !init_ok
                    || !no_callback
                    || saved["every"] != 0
                {
                    return Err(invalid());
                }
            }
            // (task 3c5e4) an image's load or error: [element, its request (a record), type]; a details
            // toggle: [details, old state, new state, dropped]; a text control's selectionchange: [element]
            Some("image") => {
                let i = saved["image"].as_array().filter(|i| i.len() == 3).ok_or_else(invalid)?;
                let node = |v: &Value| -> Result<(), Error> {
                    let r = v.as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                    reference(&r[1], &|t| t == types::NODE).map(|_| ())
                };
                node(&i[0])?;
                let r = i[1].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|_| true)?;
                if !matches!(i[2].as_str(), Some("load" | "error")) || !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 3c5e4) a FileReader's step: [reader, read number, start|progress|end]; a Blob read's
            // hop: [Blob, text|arrayBuffer|bytes, resolving function, 0|1]
            Some("readerStep") => {
                let t = saved["readerStep"].as_array().filter(|t| t.len() == 3).ok_or_else(invalid)?;
                let r = t[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|_| true)?;
                if !t[1].is_u64() || !matches!(t[2].as_str(), Some("start" | "progress" | "end")) || !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            Some("blobRead") => {
                let t = saved["blobRead"].as_array().filter(|t| t.len() == 4).ok_or_else(invalid)?;
                let b = t[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&b[1], &|_| true)?;
                let r = t[2].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|t| t == types::RESOLVER)?;
                if !matches!(t[1].as_str(), Some("text" | "arrayBuffer" | "bytes")) || !matches!(t[3].as_u64(), Some(0 | 1)) || !no_callback ||
                    saved["every"] != 0
                {
                    return Err(invalid());
                }
            }
            Some("toggle") => {
                let t = saved["toggle"].as_array().filter(|t| t.len() == 6).ok_or_else(invalid)?;
                let r = t[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|t| t == types::NODE)?;
                let state = |v: &Value| matches!(v.as_str(), Some("open" | "closed"));
                let source = t[5].as_array().ok_or_else(invalid)?;
                if source.len() == 2 && source[0] == "r" {
                    reference(&source[1], &|t| t == types::NODE)?;
                } else if source.first().and_then(Value::as_str) != Some("z") {
                    return Err(invalid());
                }
                if !state(&t[1]) || !state(&t[2]) || !t[3].is_boolean() || !matches!(t[4].as_str(), Some("details" | "popover" | "dialog")) || !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            Some("selectionchange") => {
                let t = saved["selectionchange"].as_array().filter(|t| t.len() == 1).ok_or_else(invalid)?;
                let r = t[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|t| t == types::NODE)?;
                if !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 9f3f1) a storage event: [key, old value, new value, url], strings or null but the
            // url; a navigation: its pending record's [[key, primitive]...] or null
            Some("storage") => {
                let t = saved["storage"].as_array().filter(|t| t.len() == 4).ok_or_else(invalid)?;
                let text = |v: &Value| v.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES);
                if !t[..3].iter().all(|v| v.is_null() || text(v)) || !text(&t[3]) || !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 9f3f1) an inserted module script's run: [element]; a frame's load: [frame element,
            // its HTML or null, url, its turn among the frame's navigations]
            // (task 9f3f1) the end of a SourceBuffer's append: [SourceBuffer, token]; of a remove: [SourceBuffer]
            Some("sourceBufferAppend") | Some("sourceBufferRemove") => {
                let kind = saved["kind"].as_str().unwrap_or_default();
                let t = saved[kind].as_array().filter(|t| t.len() == if kind == "sourceBufferAppend" { 2 } else { 1 }).ok_or_else(invalid)?;
                for item in t {
                    let r = item.as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                    reference(&r[1], &|t| t == types::OBJECT)?;
                }
                if !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            Some("insertedModule") | Some("moduleRun") | Some("writtenLoad") => {
                let kind = saved["kind"].as_str().unwrap_or_default();
                let t = saved[kind].as_array().filter(|t| t.len() == 1).ok_or_else(invalid)?;
                let r = t[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|t| t == types::NODE)?;
                if !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            Some("frameLoad") => {
                let t = saved["frameLoad"].as_array().filter(|t| t.len() == 4).ok_or_else(invalid)?;
                let r = t[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|t| t == types::NODE)?;
                let text = |v: &Value| v.as_str().is_some_and(|s| s.len() <= MAX_STRING_BYTES);
                if !(t[1].is_null() || text(&t[1])) || !text(&t[2]) || !t[3].is_u64() || !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            Some("navigate") => {
                if !saved["navigate"].is_null() {
                    let entries = saved["navigate"].as_array().filter(|e| e.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                    let mut keys = HashSet::new();
                    for entry in entries {
                        let entry = entry.as_array().filter(|e| e.len() == 2).ok_or_else(invalid)?;
                        let key = entry[0].as_str().filter(|k| k.len() <= MAX_NAME_BYTES && *k != "__proto__").ok_or_else(invalid)?;
                        if !keys.insert(key) || entry[1].get(0) == Some(&json!("r")) || entry[1].get(0) == Some(&json!("i")) {
                            return Err(invalid());
                        }
                        value(&entry[1], false)?;
                    }
                }
                if !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 30f05) a permission or geolocation answer: [call site, the answer (plain data), the
            // page's side: up to three values]
            Some("permission") => {
                let p = saved["permission"].as_array().filter(|p| p.len() == 3).ok_or_else(invalid)?;
                let args = p[2].as_array().filter(|a| a.len() <= 3).ok_or_else(invalid)?;
                for arg in args {
                    value(arg, false)?;
                }
                if !matches!(p[0].as_str(), Some("query" | "storage" | "persist" | "geolocation" | "requestNotification"))
                    || !p[1].is_object()
                    || !plain_data(&p[1], 0)
                    || !no_callback
                    || saved["every"] != 0
                {
                    return Err(invalid());
                }
            }
            // (task 750b8) a promise the runtime settles: [its resolving function, the value]
            Some("settle") => {
                let s = saved["settle"].as_array().filter(|s| s.len() == 2).ok_or_else(invalid)?;
                let r = s[0].as_array().filter(|r| r.len() == 2 && r[0] == "r").ok_or_else(invalid)?;
                reference(&r[1], &|t| t == types::RESOLVER)?;
                value(&s[1], false)?;
                if !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            // (task 750b8) a page callback the runtime calls: [callback, [arguments]]
            Some("call") => {
                let c = saved["call"].as_array().filter(|c| c.len() == 2).ok_or_else(invalid)?;
                value(&c[0], true)?;
                let args = c[1].as_array().filter(|a| a.len() <= MAX_ENTRIES).ok_or_else(invalid)?;
                for arg in args {
                    value(arg, false)?;
                }
                if !no_callback || saved["every"] != 0 {
                    return Err(invalid());
                }
            }
            Some("native") => {
                let signal = reference(&saved["signal"], &|t| t == types::ABORT_SIGNAL)?;
                // (a timeout of the browser's own: not a page timer, never repeating)
                if !no_callback || records[signal]["aborted"] != false || saved["every"] != 0 || saved["timeout"] != true {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }

    if heap_named != heap_cells {
        return Err(invalid());
    }
    Ok(Checked {
        workers: worker_ids.into_iter().chain(shared_ids).collect(),
        lexicals: top.lexicals,
        consts: top.consts,
        dead: top.dead,
        sources,
        runtime: top.runtime,
        tables: top.tables,
        clock: top.clock,
        frames: frame_states,
        heap_cells,
    })
}
