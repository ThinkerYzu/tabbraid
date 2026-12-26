//! Dedicated and shared workers (DESIGN, "Workers: the build plan"; GAPS B85): each on a thread of
//! its own with a JS context of its own (Gecko's WorkerThread and WorkerJSContext), its global a
//! DedicatedWorkerGlobalScope or a SharedWorkerGlobalScope made by the C++ layer
//! (`mrt_js_new_worker`), with prelude.js and bridge.js run in it. A shared worker is one of the
//! runtime's like a dedicated one; bridge.js connects each of the page's SharedWorker objects to it
//! with a port.
//!
//! The page and its workers take turns: one task at a time, in the order of their virtual times
//! (SPEC decision 16's merged loop, inside one process). The page's task queue (prelude.js) counts a
//! worker's next task as one of its own; when it comes up, the page's thread hands it to the
//! worker's thread and waits for the task to end. So no two threads run script at once, and the
//! bridge's channel (stdout and stdin) is used by one thread at a time.
//!
//! A task that must wait for a server in the middle of a script (importScripts, a synchronous
//! XMLHttpRequest) gives its turn back meanwhile (`mrt_worker_give_turn`, B556): the page goes on,
//! and hands the worker its next turn when it is time to look for the answer.
//!
//! A persistent checkpoint of the page (task 355af) saves its dedicated workers too: each worker of a
//! page opted in records its own baseline before its script loads, and the save asks each live one
//! for its state at the page's task boundary (`Command::Checkpoint`), the pause they share. A restore
//! makes each again on a new thread under its old id, from its state, without loading its script.

use std::ffi::{c_char, c_void};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{GlobalOptions, Host, Page};

/// What the page's thread asks a worker's.
enum Command {
    /// A message for the worker (clone_codec.js's encoding), a task at this virtual time.
    Post(String, f64),
    /// Run the worker's task due first.
    Run,
    /// A GC of the worker's runtime with the page's (W5, Gecko's memory-pressure GC on workers):
    /// shrinking when the page goes idle (`true`, `Page::idle_gc`), else two full ones (`Page::gc`).
    Gc(bool),
    /// One shrinking GC, without the idle GC's wait (`Page::shrink_gc`).
    Shrink,
    /// The worker's JS runtime, as `Page::memory_detail` reports the page's.
    Memory,
    /// End the worker (`terminate()`, or the page going away).
    Terminate,
    /// (task 355af) Save the worker's state for its page's persistent checkpoint, at the page's task
    /// boundary (the worker waits for commands between its tasks, so it is at one too). The reply's
    /// `info` is the JSON {image} or {error}, and (task c9ec5) for a binary save the reply's `graph`
    /// the graph section. Reads only: the worker goes on either way.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Checkpoint(crate::checkpoint::GraphForm),
}

/// A worker's answer to each command.
struct Reply {
    /// Monotonic deadline of its next task; None when it waits only for messages.
    next: Option<Instant>,
    /// What it handed its parent meanwhile (`__mrtWorkerOut`): JSON texts bridge.js reads.
    out: Vec<String>,
    /// Its console lines meanwhile, for the page's console (Firefox's console shows workers' too).
    console: Vec<String>,
    /// It called `close()`, or its script failed to load: the thread has ended.
    closed: bool,
    /// The answer to `Gc` (the milliseconds the idle GC waited) or to `Memory` (a JSON object).
    info: String,
    /// (task c9ec5) The answer to a binary `Checkpoint`: the worker's graph section.
    graph: Option<Vec<u8>>,
}

/// What a worker was started with (task 355af): its config (bridge.js's JSON), its global's origin
/// and flags, and whether it is a shared worker. A persistent checkpoint saves it with the worker's
/// state and makes the worker again from it.
#[derive(Clone, Debug)]
pub(crate) struct WorkerStart {
    pub config: String,
    pub origin: String,
    pub secure: bool,
    pub isolated: bool,
    pub shared: bool,
}

/// A worker's own end of the two channels, in its Host: its loop (`worker_main`) and a task that
/// gives its turn back (`mrt_worker_give_turn`) both use it.
pub(crate) struct Turns {
    commands: Receiver<Command>,
    replies: Sender<Reply>,
    /// The messages that came while a script waited, for after its task.
    held: Vec<(String, f64)>,
    /// The worker was terminated while a script waited: it runs nothing more.
    ended: bool,
}

/// One worker's thread and the two channels to it.
struct WorkerThread {
    commands: Sender<Command>,
    replies: Receiver<Reply>,
    thread: Option<JoinHandle<()>>,
    next: Option<Instant>,
    start: WorkerStart,
}

impl WorkerThread {
    /// Send a command and wait for the worker to finish it. None if its thread has ended.
    fn ask(&mut self, command: Command) -> Option<Reply> {
        self.commands.send(command).ok()?;
        let reply = self.replies.recv().ok()?;
        self.next = reply.next;
        Some(reply)
    }

    fn join(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The workers of one runtime, by id (the index; an ended worker leaves None).
#[derive(Default)]
pub struct Workers {
    list: Vec<Option<WorkerThread>>,
}

impl Workers {
    pub fn count(&self) -> usize {
        self.list.len()
    }

    fn get(&mut self, id: usize) -> Option<&mut WorkerThread> {
        self.list.get_mut(id).and_then(|w| w.as_mut())
    }

    /// Ends a worker and waits for its thread. With `terminate`, a script that waits for a request
    /// cancels it first; without (the page goes away), the worker makes no more requests, which its
    /// driver may no longer answer.
    fn end(&mut self, id: usize, terminate: bool) {
        if let Some(WorkerThread { commands, thread, .. }) = self.list.get_mut(id).and_then(|w| w.take()) {
            if terminate {
                let _ = commands.send(Command::Terminate);
            }
            drop(commands);
            if let Some(thread) = thread {
                let _ = thread.join();
            }
        }
    }
}

impl Workers {
    /// A GC of every live worker (`Command::Gc`); the longest idle GC's wait, in ms.
    pub fn gc(&mut self, idle: bool) -> usize {
        let mut waited = 0;
        for w in self.list.iter_mut().flatten() {
            if let Some(reply) = w.ask(Command::Gc(idle)) {
                waited = waited.max(reply.info.parse().unwrap_or(0));
            }
        }
        waited
    }

    /// A shrinking GC of every live worker (`Command::Shrink`).
    pub fn shrink_gc(&mut self) {
        for w in self.list.iter_mut().flatten() {
            w.ask(Command::Shrink);
        }
    }

    /// Each live worker's runtime (`Command::Memory`), JSON objects. A worker whose script waits for
    /// a request is left out.
    pub fn memory(&mut self) -> Vec<String> {
        self.list.iter_mut().flatten().filter_map(|w| w.ask(Command::Memory)).map(|r| r.info).filter(|info| !info.is_empty()).collect()
    }

    /// (task 355af) The shared pause of a persistent checkpoint: each live worker saves its state
    /// (`Command::Checkpoint`) while the page's thread waits, as for any of its tasks. Returns, in id
    /// order, each live worker's id, start, image ({bootstrap}, and {graph} for a JSON save) and (task
    /// c9ec5) graph section for a binary save (`form`), and the length of the list (ended workers'
    /// ids stay taken). On the first refusal, its reason: nothing changed in any worker.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[allow(clippy::type_complexity)]
    pub(crate) fn checkpoint(&mut self, form: crate::checkpoint::GraphForm) -> Result<(Vec<(usize, WorkerStart, serde_json::Value, Option<Vec<u8>>)>, usize), String> {
        let mut saved = Vec::new();
        for (id, w) in self.list.iter_mut().enumerate() {
            // (a worker that called close() ended its thread: an ended one, as a terminated worker)
            let Some(w) = w.as_mut().filter(|w| w.thread.is_some()) else { continue };
            // (a module worker's graph is its own module loader's, which is not saved yet)
            let config: serde_json::Value = serde_json::from_str(&w.start.config).unwrap_or_default();
            if config["type"] != "classic" {
                return Err(format!("module worker (task {})", crate::checkpoint::FRAMES_TASK));
            }
            let reply = w.ask(Command::Checkpoint(form)).ok_or_else(|| "worker ended during the checkpoint".to_string())?;
            let mut result: serde_json::Value = serde_json::from_str(&reply.info).map_err(|_| "worker checkpoint failed".to_string())?;
            if let Some(error) = result["error"].as_str() {
                return Err(format!("worker: {error}"));
            }
            if form.binary && reply.graph.is_none() {
                return Err("worker checkpoint failed".into());
            }
            saved.push((id, w.start.clone(), result["image"].take(), reply.graph));
        }
        Ok((saved, self.list.len()))
    }

    /// (task 355af) Make a saved worker again under its id, from its start and image (validated by
    /// the page's loader): its thread, its global and JS half, then its state as the image has it. Its
    /// script does not run again. Err: why the worker could not be made; its thread has ended.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn restore(&mut self, id: usize, start: WorkerStart, image: Box<crate::checkpoint::Image>, echo: bool) -> Result<(), String> {
        if self.list.get(id).is_some_and(Option::is_some) {
            return Err("worker id taken".into());
        }
        let mut w = spawn(start, 0.0, echo, WorkerLoad::Checkpoint(image));
        let first = w.replies.recv().map_err(|_| "worker failed".to_string())?;
        if first.info != "ok" || first.closed {
            w.join();
            return Err(if first.info.is_empty() { "worker failed".into() } else { first.info });
        }
        w.next = first.next;
        while self.list.len() <= id {
            self.list.push(None);
        }
        self.list[id] = Some(w);
        Ok(())
    }

    /// (task 355af) Take the length of a restored page's list to the source's: ids of workers that
    /// had ended stay taken, so the next worker gets the id it would have had.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub(crate) fn reserve(&mut self, len: usize) {
        while self.list.len() < len {
            self.list.push(None);
        }
    }
}

enum WorkerLoad {
    Script {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        prepare: bool,
    },
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Checkpoint(Box<crate::checkpoint::Image>),
}

/// Start a worker's thread (`worker_main`), without waiting for its first reply.
fn spawn(start: WorkerStart, at: f64, echo: bool, load: WorkerLoad) -> WorkerThread {
    let (commands, worker_commands) = channel();
    let (worker_replies, replies) = channel();
    let for_thread = start.clone();
    // the main thread's size: SpiderMonkey has no stack quota set here (mrt_js_new does not set one)
    let thread = std::thread::Builder::new()
        .name("mrt-worker".into())
        .stack_size(8 << 20)
        .spawn(move || worker_main(for_thread, at, echo, load, worker_commands, worker_replies))
        .expect("a worker's thread");
    WorkerThread { commands, replies, thread: Some(thread), next: None, start }
}

impl Drop for Workers {
    fn drop(&mut self) {
        for id in 0..self.list.len() {
            self.end(id, false);
        }
    }
}

/// A worker's thread: its context and global, its JS half, then commands until it ends. The page's
/// thread waits for each reply, so this thread runs script only while the page's does not. A task
/// can reply before it ends (`mrt_worker_give_turn`).
/// A worker can record its baseline before loading its script. When restoring from a checkpoint,
/// the worker runs from the saved state and reports success or failure in the first reply.
fn worker_main(start: WorkerStart, at: f64, echo: bool, load: WorkerLoad, commands: Receiver<Command>, replies: Sender<Reply>) {
    let WorkerStart { config, origin, secure, isolated, shared } = start;
    let global = GlobalOptions { origin, secure_context: secure, cross_origin_isolated: isolated };
    let mut page = Page::new_worker(&global, shared);
    page.enable_bridge();
    page.echo_console(echo);
    page.load_worker_bridge();
    let mut info = String::new();
    match load {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        WorkerLoad::Checkpoint(image) => {
            match crate::checkpoint::restore_worker(&mut page, &image, &config) {
                Ok(()) => info = "ok".into(),
                Err(error) => {
                    let _ = replies.send(Reply { next: None, out: Vec::new(), console: Vec::new(), closed: true, info: error.reason(), graph: None });
                    return;
                }
            }
        }
        WorkerLoad::Script {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            prepare,
        } => {
            // (a worker whose baseline fails is refused when its page is saved: it has none)
            #[cfg(any(target_os = "linux", target_os = "android"))]
            if prepare {
                let _ = crate::checkpoint::prepare(&mut page);
            }
            // (the missing-API log only with MRT_MISSING_LOG, as realsite's for a window)
            let missing_log = std::env::var_os("MRT_MISSING_LOG").is_some();
            page.eval(&format!("__mrt.workerStart({}, {at}, {missing_log})", crate::js_string(&config)), "worker");
        }
    }
    page.host_mut().worker_turns = Some(Turns { commands, replies, held: Vec::new(), ended: false });
    let reply = |page: &mut Page, info: String, graph: Option<Vec<u8>>| {
        // Workers have no wait exchange to carry their final fetch diagnostics.
        page.host_mut().flush_direct_fetch_reports();
        let out = std::mem::take(&mut page.host_mut().worker_out);
        let closed = page.eval_number("__mrt.workerClosed() ? 1 : 0", "worker") == 1.0;
        let next = page.eval_number("__mrt.nextTimerTime()", "worker");
        let now = page.eval_number("__mrt.clockNow()", "worker");
        // Different globals exclude different bridge waits. Transfer a remaining delay,
        // not an absolute timestamp from the worker's local clock.
        let next = if closed || next < 0.0 || !next.is_finite() { None } else {
            Instant::now().checked_add(Duration::from_secs_f64(((next - now) / 1000.0).max(0.0)))
        };
        let console = std::mem::take(&mut page.host_mut().console);
        let _ = turns(page).replies.send(Reply { next, out, console, closed, info, graph });
        closed
    };
    if reply(&mut page, std::mem::take(&mut info), None) {
        return;
    }
    while let Ok(command) = turns(&mut page).commands.recv() {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let mut graph = None;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let graph = None;
        match command {
            Command::Post(data, at) => {
                page.eval(&format!("__mrt.workerReceive({}, {at})", crate::js_string(&data)), "worker");
            }
            Command::Run => {
                // Dispatch may be obsolete, or its clock may differ from the parent's.
                // Never sleep for a future timer while the parent waits for this reply.
                let now = page.eval_number("__mrt.clockNow()", "worker");
                page.eval_number(&format!("__mrt.runNextTimer({now})"), "worker");
            }
            Command::Gc(idle) => {
                info = if idle { page.idle_gc().to_string() } else { page.gc(); String::new() };
            }
            Command::Shrink => page.shrink_gc(),
            Command::Memory => {
                // the worker as Firefox's report names it (workers/workers(<site>)/worker(<url>)):
                // its config (URL, name, type), what it read that is not built (handed over as an
                // out item and taken back here), then its runtime
                page.eval("__mrtWorkerOut(__mrt.workerMissingAPIs())", "worker");
                let missing = page.host_mut().worker_out.pop().unwrap_or_else(|| "[]".into());
                info = format!("{{\"config\":{config},\"missing_apis\":{missing},\"js\":{}}}", page.memory_detail());
                // MRT_WORKER_CENSUS=SCRIPT (with MRT_WORKER_CENSUS_OUT=DIR): a census of the worker's
                // strings after its memory is taken (bench/worker_census.js, GAPS B89), one JSON file
                // a worker, named by its name
                if let (Some(script), Some(dir)) = (std::env::var_os("MRT_WORKER_CENSUS"), std::env::var_os("MRT_WORKER_CENSUS_OUT")) {
                    let src = std::fs::read_to_string(&script).expect("MRT_WORKER_CENSUS: cannot read the script");
                    page.eval(&format!("__mrtWorkerOut(__mrtDebuggerEval({}))", crate::js_string(&src)), "worker");
                    let census = page.host_mut().worker_out.pop().unwrap_or_default();
                    let name: String = worker_file_name(&config);
                    let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{name}.json")), census);
                }
            }
            #[cfg(any(target_os = "linux", target_os = "android"))]
            Command::Checkpoint(form) => {
                info = match crate::checkpoint::capture_worker(&mut page, form) {
                    Ok((image, bytes)) => {
                        graph = bytes;
                        serde_json::json!({ "image": image }).to_string()
                    }
                    Err(error) => serde_json::json!({ "error": error.reason() }).to_string(),
                };
            }
            Command::Terminate => return,
        }
        if turns(&mut page).ended {
            return;
        }
        for (data, at) in std::mem::take(&mut turns(&mut page).held) {
            page.eval(&format!("__mrt.workerReceive({}, {at})", crate::js_string(&data)), "worker");
        }
        if reply(&mut page, std::mem::take(&mut info), graph) {
            return;
        }
    }
}

fn turns(page: &mut Page) -> &mut Turns {
    page.host_mut().worker_turns.as_mut().expect("a worker's channels")
}

/// In a worker, in the middle of a task: gives the turn back to the page for `ms` milliseconds (B556).
///
/// The page's command is answered as if the task had ended, with what the script has posted so far,
/// and this thread waits for its next turn. No other task of the worker runs meanwhile, as in
/// Firefox: messages wait for the end of the task, and what would run script or collect garbage
/// beside the waiting script is skipped or refused.
///
/// Returns 0 when it is the worker's turn again; 1 when the worker was terminated, once, so that the
/// script can cancel its request; 2 from then on, and when the page has gone: no script may run.
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_give_turn(h: *mut c_void, ms: f64) -> i32 {
    let h = unsafe { host(h) };
    let out = std::mem::take(&mut h.worker_out);
    let console = std::mem::take(&mut h.console);
    let Some(turns) = h.worker_turns.as_mut().filter(|t| !t.ended) else { return 2 };
    let next = Instant::now().checked_add(Duration::from_secs_f64((ms / 1000.0).clamp(0.0, 60.0)));
    let answer = |info: String| Reply { next, out: Vec::new(), console: Vec::new(), closed: false, info, graph: None };
    let _ = turns.replies.send(Reply { out, console, ..answer(String::new()) });
    loop {
        let info = match turns.commands.recv() {
            Ok(Command::Run) => return 0,
            Ok(Command::Terminate) => {
                turns.ended = true;
                return 1;
            }
            Err(_) => {
                turns.ended = true;
                return 2;
            }
            Ok(Command::Post(data, at)) => {
                turns.held.push((data, at));
                String::new()
            }
            Ok(Command::Gc(_) | Command::Shrink | Command::Memory) => String::new(),
            #[cfg(any(target_os = "linux", target_os = "android"))]
            Ok(Command::Checkpoint(_)) => serde_json::json!({ "error": "in-flight network request" }).to_string(),
        };
        let _ = turns.replies.send(answer(info));
    }
}

unsafe fn host<'a>(p: *mut c_void) -> &'a mut Host {
    unsafe { &mut *(p as *mut Host) }
}

unsafe fn text<'a>(p: *const c_char, len: usize) -> &'a str {
    if len == 0 {
        return "";
    }
    unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(p as *const u8, len)) }
}

/// `new Worker()`, or a `new SharedWorker()` that no running shared worker matches (`shared`): a
/// worker thread for `config` (bridge.js's JSON), its global of `origin`; its script loads in its
/// first task, at `at`. Returns its id.
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_new(h: *mut c_void, config: *const c_char, config_len: usize, origin: *const c_char,
                             origin_len: usize, secure: i32, isolated: i32, at: f64, shared: i32) -> i32 {
    let h = unsafe { host(h) };
    let start = WorkerStart {
        config: unsafe { text(config, config_len) }.to_string(),
        origin: unsafe { text(origin, origin_len) }.to_string(),
        secure: secure != 0,
        isolated: isolated != 0,
        shared: shared != 0,
    };
    let mut w = spawn(start, at, h.echo_console, WorkerLoad::Script {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        prepare: h.checkpoint_workers,
    });
    // its first reply: set up, its script's load queued
    let first = w.replies.recv().ok();
    let id = h.workers.list.len();
    if let Some(first) = first {
        w.next = first.next;
        h.console.extend(first.console);
        h.worker_pending.push((id, first.out));
        if first.closed {
            w.join();
        }
    }
    h.workers.list.push(Some(w));
    id as i32
}

/// `postMessage` to a worker: a task at `at` in its queue. Nothing for a worker that has ended.
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_post(h: *mut c_void, id: f64, data: *const c_char, len: usize, at: f64) {
    let h = unsafe { host(h) };
    let data = unsafe { text(data, len) }.to_string();
    let id = id as usize;
    let Some(w) = h.workers.get(id) else { return };
    if let Some(reply) = w.ask(Command::Post(data, at)) {
        h.console.extend(reply.console);
        if !reply.out.is_empty() {
            h.worker_pending.push((id, reply.out));
        }
    }
}

/// The worker task due first, by monotonic deadline then id, translated to the parent clock.
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_next(h: *mut c_void, now: f64, at: *mut f64) -> i32 {
    let h = unsafe { host(h) };
    let mut best: Option<(usize, Instant)> = None;
    for (id, w) in h.workers.list.iter().enumerate() {
        if let Some(next) = w.as_ref().and_then(|w| w.next) {
            if best.is_none_or(|(_, t)| next < t) {
                best = Some((id, next));
            }
        }
    }
    match best {
        Some((id, t)) => {
            let wall = Instant::now();
            let delay = if t >= wall { t.duration_since(wall).as_secs_f64() }
                        else { -wall.duration_since(t).as_secs_f64() };
            // Keep overdue work overdue even if querying the parent clock took time.
            unsafe { *at = (now + delay * 1000.0).max(0.0) };
            id as i32
        }
        None => -1,
    }
}

/// Run worker `id`'s next task. Returns what it handed its parent since the last run, as a JSON array
/// text (each item a worker's JSON text, in order).
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_run(h: *mut c_void, id: f64, out: *mut *const c_char, out_len: *mut usize) {
    let h = unsafe { host(h) };
    let id = id as usize;
    if let Some(w) = h.workers.get(id) {
        if let Some(reply) = w.ask(Command::Run) {
            h.console.extend(reply.console);
            h.worker_pending.push((id, reply.out));
            if reply.closed {
                if let Some(w) = h.workers.get(id) {
                    w.join();
                    w.next = None;
                }
            }
        } else {
            // its thread ended (a panic): nothing more from it
            h.workers.end(id, false);
        }
    }
    let mut items = Vec::new();
    for (from, list) in std::mem::take(&mut h.worker_pending) {
        if from == id {
            items.extend(list);
        } else {
            h.worker_pending.push((from, list));
        }
    }
    let s = format!("[{}]", items.join(","));
    h.give_string(s, out, out_len);
}

/// `terminate()`: the worker's thread ends; what it handed over and was not delivered is dropped.
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_terminate(h: *mut c_void, id: f64) {
    let h = unsafe { host(h) };
    let id = id as usize;
    h.workers.end(id, true);
    h.worker_pending.retain(|(from, _)| *from != id);
}

/// In a worker: an item for its parent (bridge.js's JSON text), handed over when the task ends.
#[unsafe(no_mangle)]
extern "C" fn mrt_worker_out(h: *mut c_void, s: *const c_char, len: usize) {
    let h = unsafe { host(h) };
    h.worker_out.push(unsafe { text(s, len) }.to_string());
}

/// A worker's name from its config JSON (`"name":"..."`), for a file name; "worker" when it has none.
fn worker_file_name(config: &str) -> String {
    let name = config.split("\"name\":\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("");
    let clean: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    if clean.is_empty() { "worker".into() } else { clean }
}
