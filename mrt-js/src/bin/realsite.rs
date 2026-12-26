//! realsite: stage 6, phase 1. A live site in the mini runtime, its network, cookies and storage
//! forwarded to Firefox through the bridge (DESIGN "The bridge, as built in phase 1").
//! usage: realsite <document.html> <url> [--console] [--timer-limit MS] [--max-flushes N] [--render]
//! Run by bench/mini_realsites.py: stdout and stdin are the bridge (one JSON line each way), so
//! nothing else may be printed on stdout. The measurements go back as the last request ("report").

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mrt_js::mrt_style::mrt_dom::{DocumentParser, Dom, Kind};
use mrt_js::{GlobalOptions, Page};
use mrt_js::procmem;

// the Rust heap counted apart from SpiderMonkey's and the C++ layer's malloc (GAPS A16)
#[global_allocator]
static ALLOC: procmem::CountingAlloc = procmem::CountingAlloc;

/// glibc's malloc statistics; everything in this process allocates through glibc malloc.
#[repr(C)]
#[derive(Default)]
struct MallInfo2 {
    arena: usize,
    ordblks: usize,
    smblks: usize,
    hblks: usize,
    hblkhd: usize,
    usmblks: usize,
    fsmblks: usize,
    uordblks: usize,
    fordblks: usize,
    keepcost: usize,
}

#[cfg(not(target_os = "macos"))]
unsafe extern "C" {
    // bionic's mallinfo is mallinfo2 (the same struct of size_t, malloc.h)
    #[cfg_attr(target_os = "android", link_name = "mallinfo")]
    fn mallinfo2() -> MallInfo2;
    #[cfg(not(target_os = "android"))]
    fn malloc_trim(pad: usize) -> i32;
    fn malloc_info(options: i32, stream: *mut std::ffi::c_void) -> i32;
    fn fopen(path: *const std::ffi::c_char, mode: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    fn fclose(stream: *mut std::ffi::c_void) -> i32;
    fn mallopt(param: i32, value: i32) -> i32;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut libc::malloc_zone_t, goal: usize) -> usize;
}

#[cfg(target_os = "macos")]
unsafe fn malloc_trim(_pad: usize) {
    // A null zone applies pressure relief to every registered zone.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
}

#[cfg(target_os = "macos")]
unsafe fn mallinfo2() -> MallInfo2 {
    let mut stats = std::mem::MaybeUninit::<libc::malloc_statistics_t>::uninit();
    unsafe { libc::malloc_zone_statistics(std::ptr::null_mut(), stats.as_mut_ptr()) };
    let stats = unsafe { stats.assume_init() };
    MallInfo2 {
        arena: stats.size_allocated,
        uordblks: stats.size_in_use,
        fordblks: stats.size_allocated.saturating_sub(stats.size_in_use),
        ..Default::default()
    }
}

/// Android's allocator (bionic's scudo) has no malloc_trim; M_PURGE_ALL gives its free pages back to
/// the kernel, which is what malloc_trim(0) is used for here.
#[cfg(target_os = "android")]
unsafe fn malloc_trim(_pad: usize) -> i32 {
    const M_PURGE_ALL: i32 = -104;
    unsafe { mallopt(M_PURGE_ALL, 0) }
}

/// MRT_MALLOC_INFO=FILE: where the malloc heap's free memory is, written to FILE.PID right after the
/// trimmed measurement: glibc's per-arena statistics (malloc_info's XML), then the thread count and a
/// walk of every arena (procmem::arena_walk), for telling which arena and which kind of free chunk
/// holds a run-to-run difference (GAPS A19), and what pins the pages that keep free bytes (GAPS B95).
#[cfg(not(target_os = "macos"))]
fn dump_malloc_info() {
    let Some(path) = std::env::var_os("MRT_MALLOC_INFO") else { return };
    // one file a process: a page's cross-origin frames run in realsites of their own
    let path = format!("{}.{}", path.to_string_lossy(), std::process::id());
    let Ok(c) = std::ffi::CString::new(path.as_bytes()) else { return };
    unsafe {
        let f = fopen(c.as_ptr(), c"w".as_ptr());
        if f.is_null() {
            return;
        }
        malloc_info(0, f);
        fclose(f);
    }
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let threads = status.lines().find(|l| l.starts_with("Threads:")).unwrap_or("").to_string();
    let w = procmem::arena_walk();
    let fill = w.free_by_fill.map(|b| b.to_string()).join(" ");
    let sparse: Vec<String> = (0..w.sparse_live.len())
        .filter(|&i| w.sparse_live[i].1 > 0)
        .map(|i| format!("{}:{}/{}", 16usize << i, w.sparse_live[i].0, w.sparse_live[i].1))
        .collect();
    let line = format!(
        "\n<!-- {threads} -->\n<!-- arenas: free {} free_resident {} free_in_used_pages {} resident {} unparsed_heaps {} top_resident {} unbinned_resident {} main_resident {} -->\n<!-- free_in_used_pages by page fill (free under 1/4, to 1/2, to 3/4, more): {fill} -->\n<!-- live bytes/pages on pages 3/4 free or more, by block size from: {} -->\n",
        w.free, w.free_resident, w.free_in_used_pages, w.resident, w.unparsed_heaps, w.top_resident, w.unbinned_resident, w.main_resident, sparse.join(" ")
    );
    let _ = std::fs::OpenOptions::new().append(true).open(&path).map(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
}

/// Sets glibc's M_ARENA_MAX before any thread starts: 1 unless MRT_ARENA_MAX=N says otherwise
/// (MRT_ARENA_MAX=0 keeps glibc's default, an arena per contending thread).
///
/// With 1 every thread allocates in the main arena, whose top chunk malloc_trim gives back; glibc's
/// default gives the page's thread an arena of its own, whose top malloc_trim leaves resident, 1 to
/// 30 MB that differ from run to run (GAPS A19; the default since the owner's SPEC decision 24).
#[cfg(not(target_os = "macos"))]
fn set_arena_max() {
    const M_ARENA_MAX: i32 = -8;
    let n = std::env::var("MRT_ARENA_MAX").ok().and_then(|v| v.parse::<i32>().ok()).unwrap_or(1);
    if n > 0 {
        unsafe { mallopt(M_ARENA_MAX, n) };
    }
}

fn mb(b: usize) -> f64 {
    b as f64 / 1048576.0
}

/// MRT_PAGEOUT=S, after the report: the phone's own compressed tier (task 6da8). Every private
/// anonymous mapping of this process is paged out with MADV_PAGEOUT, which on Android moves it into
/// zram, as Android's CachedAppOptimizer does to a cached app (`am compact`); `adb shell` cannot do
/// it to another process (process_madvise needs CAP_SYS_NICE), so the runtime does it to itself.
/// Then one line on stderr, `MRT_PAGEOUT {json}`: this process's smaps_rollup before and after (kB),
/// and the process stays S seconds, so that the harness can read zram's use (dumpsys meminfo; zram's
/// sysfs is closed to adb) while the pages are still in it.
#[cfg(not(target_os = "macos"))]
fn pageout(hold_s: u64) {
    pageout_now();
    std::thread::sleep(std::time::Duration::from_secs(hold_s));
}

/// The MADV_PAGEOUT of `pageout` without the hold: also asked for by an interactive driver's wait
/// answer (`pageout`, the background driver of task 9ccca), while the page stays hidden.
#[cfg(not(target_os = "macos"))]
fn pageout_now() {
    const MADV_PAGEOUT: i32 = 21;
    unsafe extern "C" {
        fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: i32) -> i32;
    }
    let rollup = || -> String {
        let text = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
        let fields: Vec<String> = text
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once(':')?;
                let kb = v.trim().strip_suffix(" kB")?.trim().parse::<u64>().ok()?;
                Some(format!("\"{}\":{kb}", k.trim()))
            })
            .collect();
        format!("{{{}}}", fields.join(","))
    };
    let before = rollup();
    let (mut ranges, mut bytes, mut failed) = (0, 0usize, 0);
    for line in std::fs::read_to_string("/proc/self/maps").unwrap_or_default().lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 || parts[4] != "0" || !parts[1].starts_with('r') || !parts[1].ends_with('p') {
            continue;
        }
        let path = parts.get(5).copied().unwrap_or("");
        if !(path.is_empty() || path.starts_with("[anon") || path.starts_with("[heap]") || path.starts_with("[stack")) {
            continue;
        }
        let Some((lo, hi)) = parts[0].split_once('-') else { continue };
        let (Ok(lo), Ok(hi)) = (usize::from_str_radix(lo, 16), usize::from_str_radix(hi, 16)) else { continue };
        ranges += 1;
        bytes += hi - lo;
        if unsafe { madvise(lo as *mut std::ffi::c_void, hi - lo, MADV_PAGEOUT) } != 0 {
            failed += 1;
        }
    }
    eprintln!(
        "MRT_PAGEOUT {{\"ranges\":{ranges},\"mapped_bytes\":{bytes},\"failed\":{failed},\"before\":{before},\"after\":{}}}",
        rollup()
    );
}

/// Unique memory (USS: Private_Clean + Private_Dirty) and PSS of this process, from smaps_rollup, as
/// bench/firefox_realsites.py reads Firefox's processes.
#[cfg(not(target_os = "macos"))]
fn uss_pss() -> (usize, usize) {
    let mut uss = 0;
    let mut pss = 0;
    for line in std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default().lines() {
        let mut it = line.split_whitespace();
        let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
        let kb: usize = v.parse().unwrap_or(0);
        match k {
            "Private_Clean:" | "Private_Dirty:" => uss += kb * 1024,
            "Pss:" => pss = kb * 1024,
            _ => {}
        }
    }
    (uss, pss)
}

#[cfg(target_os = "macos")]
fn uss_pss() -> (usize, usize) {
    (0, 0)
}

#[cfg(target_os = "macos")]
fn pageout_now() {
    eprintln!("MRT_PAGEOUT is unavailable on macOS");
}

#[cfg(target_os = "macos")]
fn pageout(_hold_s: u64) {
    pageout_now();
}

fn unique_memory() -> std::collections::BTreeMap<&'static str, usize> {
    #[cfg(not(target_os = "macos"))]
    return procmem::split_unique(procmem::thread_stack());
    #[cfg(target_os = "macos")]
    std::collections::BTreeMap::new()
}

/// The Rust heap and the whole malloc heap in use, in MB, at one step of the load.
fn step(name: &str) -> String {
    let m = unsafe { mallinfo2() };
    format!("{{\"step\":\"{name}\",\"rust_heap_mb\":{:.3},\"heap_mb\":{:.3}}}", mb(procmem::rust_heap()), mb(m.uordblks + m.hblkhd))
}

/// One turn of a merged event loop (DESIGN, "Cross-origin frames in runtimes of their own"): the
/// runtime tells the driver when its next task is due (none: it waits for messages) and the limit, and
/// the driver answers when it is this runtime's turn: go (after queueing the messages it hands over,
/// tasks at their senders' times) or finish. bridge.js reads the reply (__mrt.takeStep).
///
/// (task 5f15f) An answer that carries `checkpoint` instead saves the page at this step boundary,
/// as a wait's answer does on the real clock (take_checkpoint), and the step is asked again: the
/// driver holds the runtime there until every runtime of the page has saved.
fn take_turn(page: &mut Page, next: f64, limit: u32, checkpoints: Option<&Checkpoints>) -> bool {
    let next = if next < 0.0 { "null".to_string() } else { format!("{next}") };
    loop {
        let reply = page.bridge_raw(&format!("{{\"op\":\"step\",\"next\":{next},\"limit\":{limit}}}"));
        if take_checkpoint(page, &reply, checkpoints) {
            continue;
        }
        return page.eval_number(&format!("__mrt.takeStep({reply})"), "driver") == 1.0;
    }
}

/// The page's tasks (timers, and messages from frame runtimes) as they come due on the real clock,
/// until `limit` ms after the load event (Firefox's harness, bench/firefox_realsites.py, waits 15 s
/// once navigate returns at load), or 4 times `limit` from the start for a page that never loads;
/// one per evaluation so that the promise jobs each queues run before the next. It ends sooner when
/// no task is left. While the page has a cross-origin frame runtime, or is one (`frame`), each task
/// waits for its turn in the event loop the driver merges (still one task at a time, now each when
/// it is due); otherwise the runtime runs alone. A page prepared for checkpoints is saved at a
/// step whose answer asks for it (take_turn, task 5f15f). Returns how many ran.
fn run_tasks(page: &mut Page, limit: u32, frame: bool, checkpoints: Option<&Checkpoints>) -> usize {
    let start = page.eval_number("__mrt.clockNow()", "driver");
    let deadline = |page: &mut Page| -> u32 {
        let loaded = page.eval_number("__mrt.shared.loadedAt ?? -1", "driver");
        let at = if loaded >= 0.0 { loaded + limit as f64 } else { start + 4.0 * limit as f64 };
        at.min(u32::MAX as f64) as u32
    };
    // MRT_HIBERNATE_AT=MS: the runtime hibernates (Page::hibernate) once, before its first task due
    // at MS or later on the clock, and the page goes on; set against a run without it, the
    // page's final state shows whether it works after waking
    let mut hibernate_at: Option<f64> = std::env::var("MRT_HIBERNATE_AT").ok().and_then(|v| v.parse().ok());
    // MRT_WAKE_AT=MS: the hibernated page is shown again (Page::wake) before its first task due at
    // MS or later
    let mut wake_at: Option<f64> = std::env::var("MRT_WAKE_AT").ok().and_then(|v| v.parse().ok());
    // MRT_BRIDGE_DROP=MS: MS after hibernating, the page's bridge tab is dropped, as under memory
    // pressure (SPEC decision 14; DESIGN "Bridge recovery, as tested"): before the first task from then
    // on with no IndexedDB transaction of the page live nor an answer of Firefox awaited
    // (__mrt.indexedDBLive), or BRIDGE_DROP_WAIT_MS later, whatever is live then being lost with the
    // tab. The page's runtime asks; a frame runtime's bridge is the page's tab, dropped with it
    let drop: Option<f64> = if frame { None } else { std::env::var("MRT_BRIDGE_DROP").ok().and_then(|v| v.parse().ok()) };
    const BRIDGE_DROP_WAIT_MS: f64 = 5000.0;
    let mut drop_from: Option<f64> = None;
    // MRT_END_ON_CONSOLE=PREFIX: the run ends after the task that logs a console line starting with
    // PREFIX, as wptrunner ends a test once testharness.js reports (bench/wpt_run.py's `WPTRESULT `):
    // on the real clock the rest of the limit would be waited out
    let end_on: Option<String> = std::env::var("MRT_END_ON_CONSOLE").ok().filter(|p| !p.is_empty());
    // MRT_CHECKPOINT_AT=MS with MRT_CHECKPOINT_IMAGE=PATH (task 4726a, bench/wpt_run.py's
    // WPT_CHECKPOINT): on a page prepared for checkpoints, save it before its first task due at MS
    // or later, then become a fresh process made from the image (restore_by_exec)
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let mut checkpoint_at: Option<f64> = if frame || restoring_already() { None } else {
        std::env::var("MRT_CHECKPOINT_AT").ok().and_then(|v| v.parse().ok())
    };
    let mut seen = 0;
    let mut ran = 0;
    while ran < 50_000 {
        if let Some(prefix) = &end_on {
            let lines = page.console();
            let done = lines[seen.min(lines.len())..].iter().any(|l| l.starts_with(prefix.as_str()));
            seen = lines.len();
            if done {
                break;
            }
        }
        let next = page.eval_number("__mrt.nextTimerTime()", "driver");
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if let Some(at) = checkpoint_at {
            if next >= at {
                checkpoint_at = None;
                restore_by_exec(page, next, checkpoints);
            }
        }
        if let Some(at) = hibernate_at {
            if next >= at {
                page.hibernate();
                eprintln!("hibernated before the task at {next} ms");
                hibernate_at = None;
                if let Some(after) = drop {
                    drop_from = Some(next + after);
                }
            }
        }
        if let Some(from) = drop_from.filter(|from| next < 0.0 || next >= *from) {
            let live = page.eval_number("__mrt.indexedDBLive()", "driver");
            if live == 0.0 || next < 0.0 || next >= from + BRIDGE_DROP_WAIT_MS {
                page.eval("__mrt.dropBridge()", "driver");
                eprintln!("bridge dropped before the task at {next} ms ({live} IndexedDB transactions or answers live)");
                drop_from = None;
            }
        }
        if let Some(at) = wake_at {
            if hibernate_at.is_none() && next >= at {
                page.wake();
                eprintln!("woken before the task at {next} ms");
                wake_at = None;
            }
        }
        let stepped = frame || page.eval_number("__mrt.shared.crossFrames ? 1 : 0", "driver") == 1.0;
        let limit = deadline(page);
        if !stepped {
            if page.run_timers_stepwise(limit, 1) == 0 {
                break;
            }
        } else {
            let next = page.eval_number("__mrt.nextTimerTime()", "driver");
            if !take_turn(page, next, limit, checkpoints) {
                break;
            }
            page.run_timers_stepwise(u32::MAX, 1);
        }
        ran += 1;
    }
    ran
}

/// Runs the loaded page on the real clock until the driver says stop (realsite --interactive, SPEC
/// decision 25), for a page someone uses from the bridge tab. Returns how many tasks ran.
///
/// Each turn runs the timers due by now, one per evaluation as run_tasks does. When none is due the
/// runtime sends `wait` with its next timer's time (null for none) and the time now, and blocks on
/// the answer: the driver answers once that time comes, or sooner (it wakes the runtime at least
/// every 250 ms), with `stop` when the page is to be measured and the run ended. A page whose
/// cross-origin frames run in runtimes of their own gets their messages with the answers when the
/// driver runs those runtimes on the real clock too (an HTTP viewer's frames, or a bridge driver's
/// with MRT_FRAME_REAL_CLOCK=1); otherwise they run in the driver's merged loop (run_tasks),
/// and get no turn. The bridge tab's copy of the document is brought
/// up to date after a task at most every 100 ms, and before every wait. After 5 s without the owner's input the page gets a
/// shrinking GC and its free memory is given back (see `Upkeep`).
///
/// The answer to a wait carries the owner's input caught in the tab since (`events`), which become
/// tasks (bridge.js inputEvents), and what the tab's media elements did (`media`, bridge.js
/// mediaEvents). A page that keeps busy still asks for it at least every 50 ms: a
/// wait with `until` now, which the driver answers at once.
///
/// The answer also says whether the tab is hidden (task e83d): the page hibernates while it is and
/// wakes when it is shown (see `Hibernation`). Returns how many tasks ran, and the hibernations and
/// wakes as JSON objects.
fn run_interactive(page: &mut Page, checkpoints: Option<&Checkpoints>, parsing: bool) -> (usize, Vec<String>, String) {
    let mut hib = Hibernation::default();
    let mut upkeep = Upkeep::from_env();
    let mut profile = LoopProfile::from_env(page);
    let (ran, stopped) = run_interactive_loop(page, &mut hib, &mut upkeep, &mut profile, checkpoints, parsing);
    eprintln!("interactive: stopped after {ran} tasks, at {stopped:.0} ms");
    (ran, hib.log, format!("{{\"runs\":[{}],\"profile\":{}}}", upkeep.log.join(","), profile.to_json()))
}

fn run_interactive_loop(page: &mut Page, hib: &mut Hibernation, upkeep: &mut Upkeep, profile: &mut LoopProfile, checkpoints: Option<&Checkpoints>, mut parsing: bool) -> (usize, f64) {
    let mut ran = 0;
    let mut warned_frames = false;
    let mut asked = Instant::now();
    let started = Instant::now();
    let mut ready = false;
    loop {
        if parsing && !page.parser_waits() {
            parsing = !parse_on(page, true);
        }
        ready = ready || started.elapsed() >= READY_WITHIN || page.eval_number("__mrt.documentParsing() ? 1 : 0", "driver") != 1.0;
        let now = page.eval_number("__mrt.clockNow()", "driver");
        if !ready {
            if profile.task(page, now as u32) {
                ran += 1;
                profile.flush(page, false);
            } else {
                // (what it waits for is polled at least every 16 ms)
                let next = page.eval_number("__mrt.nextTimerTime()", "driver");
                let ms = if next < 0.0 { 5.0 } else { (next - now).clamp(1.0, 5.0) };
                profile.wait(|| std::thread::sleep(Duration::from_secs_f64(ms / 1000.0)));
            }
            continue;
        }
        if asked.elapsed().as_millis() >= 50 {
            profile.flush(page, false);
            let reply = profile.wait(|| page.bridge_raw(&format!("{{\"op\":\"wait\",\"until\":{now},\"now\":{now},\"busy\":true}}")));
            asked = Instant::now();
            if take_checkpoint(page, &reply, checkpoints) {
                continue;
            }
            profile.trace_input(page, &reply, now);
            if profile.input(|| take_input(page, &reply, hib, upkeep, now)) {
                page.eval("__mrt.mirrorCheck(); __mrt.mirrorStop()", "driver");
                return (ran, now);
            }
        }
        if profile.task(page, now as u32) {
            ran += 1;
            profile.flush(page, false);
            continue;
        }
        if !warned_frames && page.eval_number("__mrt.shared.crossFrames ? 1 : 0", "driver") == 1.0 {
            if std::env::var_os("VIEWER_HTTP").is_none() && std::env::var_os("MRT_FRAME_REAL_CLOCK").is_none() {
                eprintln!("interactive: the page has cross-origin frame runtimes, which get no turn on the real clock");
            }
            warned_frames = true;
        }
        profile.maybe_log(now);
        if upkeep.due() {
            let t = Instant::now();
            upkeep.run(page, now);
            profile.upkeep_ms += t.elapsed().as_secs_f64() * 1000.0;
        }
        profile.flush(page, true);
        let next = page.eval_number("__mrt.nextTimerTime()", "driver");
        let until = if next < 0.0 { "null".to_string() } else { format!("{next}") };
        let reply = profile.wait(|| page.bridge_raw(&format!("{{\"op\":\"wait\",\"until\":{until},\"now\":{now}}}")));
        asked = Instant::now();
        if take_checkpoint(page, &reply, checkpoints) {
            continue;
        }
        profile.trace_input(page, &reply, now);
        if profile.input(|| take_input(page, &reply, hib, upkeep, now)) {
            // the tab's copy checked, then its bookkeeping dropped before the page is measured
            page.eval("__mrt.mirrorCheck(); __mrt.mirrorStop()", "driver");
            return (ran, now);
        }
    }
}

/// The interactive page's upkeep while no one uses it (GAPS A22), as Firefox's content process
/// collects on its own once the user is inactive. Firefox's user goes inactive after 5 s without
/// input (dom.events.user_interaction_interval, the user-interaction-inactive notification), when
/// CCGCScheduler starts a shrinking GC (after compact_on_user_inactive_delay: 15 s on Nightly,
/// 300 s on release); its jemalloc gives freed pages back on its own all the time. glibc's malloc
/// does not, so here the page gets a shrinking GC and malloc_trim(0) (decision 14's pressure step,
/// without dropping anything) once it has had no input for `after`, then again every `every` while
/// it still has none, hibernated or not.
///
/// MRT_IDLE_GC_S (default 5; 0 turns the upkeep off) and MRT_IDLE_REPEAT_S (default 30) change the
/// two times. `log`: each run as a JSON object for the report.
struct Upkeep {
    after: Option<Duration>,
    every: Duration,
    last_input: Instant,
    last_run: Option<Instant>,
    log: Vec<String>,
}

impl Upkeep {
    fn from_env() -> Self {
        let secs = |name: &str, default: f64| std::env::var(name).ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(default);
        let after = secs("MRT_IDLE_GC_S", 5.0);
        Upkeep {
            after: (after > 0.0).then(|| Duration::from_secs_f64(after)),
            every: Duration::from_secs_f64(secs("MRT_IDLE_REPEAT_S", 30.0).max(1.0)),
            last_input: Instant::now(),
            last_run: None,
            log: Vec::new(),
        }
    }

    /// The owner's input came: the next run waits for `after` without input again.
    fn input(&mut self) {
        self.last_input = Instant::now();
        self.last_run = None;
    }

    fn due(&self) -> bool {
        match (self.after, self.last_run) {
            (None, _) => false,
            (Some(after), None) => self.last_input.elapsed() >= after,
            (Some(_), Some(last)) => last.elapsed() >= self.every,
        }
    }

    fn run(&mut self, page: &mut Page, now: f64) {
        let t = Instant::now();
        let uss_before = uss_pss().0;
        page.shrink_gc();
        let gc_ms = t.elapsed().as_secs_f64() * 1000.0;
        unsafe { malloc_trim(0) };
        let (ms, uss_after) = (t.elapsed().as_secs_f64() * 1000.0, uss_pss().0);
        eprintln!("interactive: idle upkeep at {now:.0} ms in {ms:.0} ms (GC {gc_ms:.0}): USS {:.1} -> {:.1} MB", mb(uss_before), mb(uss_after));
        self.log.push(format!("{{\"at\":{now:.0},\"ms\":{ms:.1},\"gc_ms\":{gc_ms:.1},\"uss_before_mb\":{:.3},\"uss_after_mb\":{:.3}}}", mb(uss_before), mb(uss_after)));
        self.last_run = Some(Instant::now());
    }
}

/// Where the interactive loop's time goes (GAPS A22): wall milliseconds in the page's tasks (its
/// timers and the runtime's own), in the bridge tab's copy (mirrorFlush), in taking the tab's input
/// (with the hibernations), in the waits for the driver (blocked until the next timer or input), in
/// the idle upkeep; and the process's CPU seconds over the loop. With MRT_TIMER_PROFILE=1, also by
/// timer (prelude.js lastTimerKey: its kind, delay and the start of its callback), the busiest
/// first.
struct LoopProfile {
    start: Instant,
    logged: Instant,
    cpu_start: f64,
    tasks: usize,
    tasks_ms: f64,
    mirror_flushes: usize,
    mirror_ms: f64,
    /// of those, the flushes that sent the tab something (a round trip to the driver), and their time
    mirror_sent: usize,
    mirror_sent_ms: f64,
    input_ms: f64,
    wait_ms: f64,
    upkeep_ms: f64,
    by_timer: Option<HashMap<String, (usize, f64)>>,
    /// MRT_LOOP_TRACE=1: on stderr, each task over 30 ms (MRT_LOOP_TRACE_MS), each flush over 30 ms or that sent the tab something, each wait
    /// that long, each wait answer with the owner's
    /// input, and each input task with how long after its input's arrival it ran (task 0f15b)
    trace: Option<Instant>,
    /// MRT_LOOP_TRACE_MS: the task, flush and wait length traced (default 30 ms)
    trace_ms: f64,
}

impl LoopProfile {
    fn from_env(page: &mut Page) -> Self {
        let trace = std::env::var_os("MRT_LOOP_TRACE").is_some();
        if trace {
            page.eval("__mrt.profileTimers()", "driver");
        }
        let by_timer = std::env::var_os("MRT_TIMER_PROFILE").is_some().then(|| {
            page.eval("__mrt.profileTimers()", "driver");
            HashMap::new()
        });
        LoopProfile {
            start: Instant::now(),
            logged: Instant::now(),
            cpu_start: cpu_s(),
            tasks: 0,
            tasks_ms: 0.0,
            mirror_flushes: 0,
            mirror_ms: 0.0,
            mirror_sent: 0,
            mirror_sent_ms: 0.0,
            input_ms: 0.0,
            wait_ms: 0.0,
            upkeep_ms: 0.0,
            by_timer,
            trace: trace.then(Instant::now),
            trace_ms: std::env::var("MRT_LOOP_TRACE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(30.0),
        }
    }

    /// One due task run (Page::run_timers_stepwise); false when none was due by `now`.
    fn task(&mut self, page: &mut Page, now: u32) -> bool {
        if self.trace.is_some() {
            mrt_js::take_task_times();
            mrt_js::take_native_times(0);
        }
        let t = Instant::now();
        if page.run_timers_stepwise(now, 1) != 1 {
            return false;
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        self.tasks += 1;
        self.tasks_ms += ms;
        if let Some(by) = self.by_timer.as_mut() {
            let e = by.entry(page.eval_string("__mrt.lastTimerKey()", "driver")).or_default();
            e.0 += 1;
            e.1 += ms;
        }
        if let Some(since) = self.trace {
            let key = page.eval_string("__mrt.lastTimerKey()", "driver");
            let late = page.eval_number("__mrt.lastTimerLate()", "driver");
            if ms > self.trace_ms || key.contains("inputGroups") {
                // what of the task was layout and bridge; the rest is the page's scripts and the DOM
                let tt = mrt_js::take_task_times();
                let split = format!(
                    "flushes {} {:.0} ms (attach {:.0} style {:.0} frames {:.0} reflow {:.0} boxes {:.0} state {:.0}), reads {} {:.0} ms, bridge {} {:.0} ms",
                    tt.flushes, tt.flush_ms, tt.attach_ms, tt.style_ms, tt.construct_ms, tt.reflow_ms, tt.boxes_ms, tt.state_ms, tt.reads, tt.read_ms, tt.bridge, tt.bridge_ms
                );
                eprintln!("trace {:.0}: task {ms:.0} ms, {late:.0} ms late, {split}: {key}", since.elapsed().as_secs_f64() * 1000.0);
                // and its costliest natives (the flushes, reads and bridge calls above are inside some)
                if ms > 100.0 {
                    eprintln!("trace   {}", mrt_js::take_native_times(12).replace('\n', "; "));
                }
            }
        }
        true
    }

    /// The bridge tab's copy brought up to date (bridge.js mirrorFlush: at most every 100 ms unless
    /// `force`).
    fn flush(&mut self, page: &mut Page, force: bool) {
        let t = Instant::now();
        let ops = page.eval_number(if force { "__mrt.mirrorFlush(true)" } else { "__mrt.mirrorFlush(false)" }, "driver");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        // (each flush that sends the tab something, to tell an update's wait for its flush from the
        // flush itself, task 9caa0)
        if let Some(since) = self.trace.filter(|_| ms > self.trace_ms || ops > 0.0) {
            eprintln!("trace {:.0}: flush {ms:.0} ms, {ops} ops", since.elapsed().as_secs_f64() * 1000.0);
        }
        self.mirror_flushes += 1;
        self.mirror_ms += ms;
        if ops > 0.0 {
            self.mirror_sent += 1;
            self.mirror_sent_ms += ms;
        }
    }

    fn wait<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let r = f();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        self.wait_ms += ms;
        if let Some(since) = self.trace.filter(|_| ms > self.trace_ms) {
            eprintln!("trace {:.0}: wait {ms:.0} ms", since.elapsed().as_secs_f64() * 1000.0);
        }
        r
    }

    /// MRT_LOOP_TRACE: a wait's answer that carries events, with their types
    fn trace_input(&self, page: &mut Page, reply: &str, now: f64) {
        if let Some(since) = self.trace {
            let types = page.eval_string(&format!("((({reply}).ok || {{}}).events || []).map(e => e.type).join(' ')"), "driver");
            if !types.is_empty() {
                eprintln!("trace {:.0}: input at clock {now:.0}: {types}", since.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }

    fn input<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let r = f();
        self.input_ms += t.elapsed().as_secs_f64() * 1000.0;
        r
    }

    /// Every 10 s, the totals so far on stderr (`interactive: profile at T ms {...}`, without the
    /// timers), so that a stretch of the run (the idle part) can be told apart.
    fn maybe_log(&mut self, now: f64) {
        if self.logged.elapsed().as_secs() >= 10 {
            self.logged = Instant::now();
            eprintln!("interactive: profile at {now:.0} ms {}", self.to_json_with(false));
        }
    }

    fn to_json(&self) -> String {
        self.to_json_with(true)
    }

    fn to_json_with(&self, with_timers: bool) -> String {
        let timers = self.by_timer.as_ref().filter(|_| with_timers).map_or(String::new(), |by| {
            let mut list: Vec<_> = by.iter().collect();
            list.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
            let list: Vec<String> = list.iter().take(30).map(|(k, (n, ms))| format!("{{\"timer\":{},\"runs\":{n},\"ms\":{ms:.1}}}", mrt_js::js_string(k))).collect();
            format!(",\"by_timer\":[{}]", list.join(","))
        });
        format!(
            "{{\"wall_s\":{:.1},\"cpu_s\":{:.2},\"tasks\":{},\"tasks_ms\":{:.0},\"mirror_flushes\":{},\"mirror_ms\":{:.0},\"mirror_sent\":{},\"mirror_sent_ms\":{:.0},\"input_ms\":{:.0},\"wait_ms\":{:.0},\"upkeep_ms\":{:.0}{timers}}}",
            self.start.elapsed().as_secs_f64(),
            cpu_s() - self.cpu_start,
            self.tasks,
            self.tasks_ms,
            self.mirror_flushes,
            self.mirror_ms,
            self.mirror_sent,
            self.mirror_sent_ms,
            self.input_ms,
            self.wait_ms,
            self.upkeep_ms
        )
    }
}

/// The process's user and system CPU time so far, seconds (/proc/self/stat).
#[cfg(not(target_os = "macos"))]
fn cpu_s() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat.rsplit_once(')').map_or("", |r| r.1).split_whitespace().collect();
    let ticks = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    (ticks(11) + ticks(12)) / 100.0
}

#[cfg(target_os = "macos")]
fn cpu_s() -> f64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return 0.0;
    }
    let usage = unsafe { usage.assume_init() };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1_000_000.0;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

/// The interactive page's hibernation as its bridge tab is hidden and shown (task e83d, the tab's
/// `visibilitychange` as the driver reports it in each wait's answer): `hidden` is the page's state,
/// `log` each hibernation and wake as a JSON object for the report.
#[derive(Default)]
struct Hibernation {
    hidden: bool,
    log: Vec<String>,
}

impl Hibernation {
    /// The page hibernated (Page::hibernate: style data, frames and layout threads dropped, the page
    /// a background tab) as Firefox would when its tab goes to the background; malloc's free memory
    /// then given back, as under memory pressure, so that the USS shows what went.
    fn hibernate(&mut self, page: &mut Page, now: f64) {
        let t = Instant::now();
        let (layouts, uss_before) = (page.layouts_live(), uss_pss().0);
        page.hibernate();
        unsafe { malloc_trim(0) };
        let (ms, uss_after) = (t.elapsed().as_secs_f64() * 1000.0, uss_pss().0);
        eprintln!("interactive: hibernated at {now:.0} ms in {ms:.0} ms: layout threads {layouts} -> {}, USS {:.1} -> {:.1} MB",
            page.layouts_live(), mb(uss_before), mb(uss_after));
        self.log.push(format!("{{\"hibernated_at\":{now:.0},\"ms\":{ms:.1},\"layouts_before\":{layouts},\"layouts_after\":{},\"uss_before_mb\":{:.3},\"uss_after_mb\":{:.3}}}",
            page.layouts_live(), mb(uss_before), mb(uss_after)));
        self.hidden = true;
    }

    /// The page shown again (Page::wake): visible, its throttled timeouts and animation frames due;
    /// its layout comes back from nothing at the first read, the first input's handlers or frame.
    fn wake(&mut self, page: &mut Page, now: f64, why: &str) {
        page.wake();
        eprintln!("interactive: woken at {now:.0} ms ({why})");
        self.log.push(format!("{{\"woken_at\":{now:.0},\"by\":\"{why}\"}}"));
        self.hidden = false;
    }
}

/// A wait's answer: the tab hidden or shown (the page hibernates or wakes), and its events given to
/// the page as tasks; true when the driver said stop. Input while hibernated (none should come from
/// a hidden tab) wakes the page first, and the owner's input puts off the idle upkeep. A driver
/// may also ask for a cleanup or a pageout now (`cleanup`, `pageout`), which do not wake it.
fn take_input(page: &mut Page, reply: &str, hib: &mut Hibernation, upkeep: &mut Upkeep, now: f64) -> bool {
    let hidden = page.eval_number(&format!("(({reply}).ok || {{}}).hidden ? 1 : 0"), "driver") == 1.0;
    let events = page.eval_number(&format!("((({reply}).ok || {{}}).events || []).length"), "driver");
    // the owner's own input, as Gecko's EventStateManager counts user activity: real mouse moves and
    // buttons, wheels, keys and touches, not the enter, leave, over and out events the page's own
    // changes cause under a still pointer
    let active = "/^(mouse(move|down|up)|pointer(move|down|up)|wheel|key|touch|drop$)/";
    if events > 0.0 && page.eval_number(&format!("((({reply}).ok || {{}}).events || []).filter(e => {active}.test(e.type)).length"), "driver") > 0.0 {
        upkeep.input();
    }
    // a driver control command (bench/runtime_control.py) wakes the page to run, but is not input
    let controls = if events > 0.0 {
        page.eval_number(&format!("((({reply}).ok || {{}}).events || []).filter(e => e.type === 'control').length"), "driver")
    } else {
        0.0
    };
    if hidden && !hib.hidden && events == 0.0 {
        hib.hibernate(page, now);
    } else if hib.hidden && (!hidden || events > 0.0) {
        hib.wake(page, now, if !hidden { "shown" } else if events == controls { "control" } else { "input" });
    }
    // the background driver's cleanup and pageout (task 9ccca): the idle upkeep's shrinking GC and
    // malloc_trim now, and MADV_PAGEOUT of the private anonymous memory now, each logged on stderr
    // (MRT_CLEANUP, MRT_PAGEOUT) for the driver to read. Neither is input: a hidden page stays hidden
    if page.eval_number(&format!("(({reply}).ok || {{}}).cleanup ? 1 : 0"), "driver") == 1.0 {
        upkeep.run(page, now);
        eprintln!("MRT_CLEANUP {}", upkeep.log.last().map_or("null", |s| s.as_str()));
    }
    if page.eval_number(&format!("(({reply}).ok || {{}}).pageout ? 1 : 0"), "driver") == 1.0 {
        pageout_now();
    }
    // HTTP attachment: wake first, synchronize geometry, then publish a full
    // snapshot. The driver gates input until the browser acknowledges it.
    let width = page.eval_number(&format!("(({reply}).ok || {{}}).viewport?.[0] || 0"), "driver") as i32;
    let height = page.eval_number(&format!("(({reply}).ok || {{}}).viewport?.[1] || 0"), "driver") as i32;
    if width > 0 && height > 0 {
        page.resize_viewport(width, height);
    }
    // (a frame runtime: the color scheme its frame element gives it)
    match page.eval_number(&format!("[false, true].indexOf((({reply}).ok || {{}}).prefersDark)"), "driver") as i32 {
        dark @ 0..=1 => page.set_prefers_dark(dark == 1),
        _ => {}
    }
    // Queue accepted input before snapshot/visibility bookkeeping so the old
    // node map survives until those tasks complete; snapshots defer to them.
    page.eval(&format!("__mrt.inputEvents((({reply}).ok || {{}}).events || [])"), "driver");
    page.eval(&format!("{{ const v = ({reply}).ok || {{}}; if (v.mediaBackend) __mrt.viewerMedia(v.mediaBackend); if (v.webgl) __mrt.webglViewer?.(v.webgl); if ('mirror' in v) __mrt.viewerMirror(v.mirror); if (v.snapshot) {{ void document.documentElement?.offsetWidth; __mrt.mirrorSnapshot(v.snapshot); }} }}"), "driver");
    // the tab's media events and answers (task 753cc): not input, so they wake nothing
    page.eval(&format!("__mrt.mediaEvents((({reply}).ok || {{}}).media || [])"), "driver");
    // messages and frame loads from the runtimes beside this one (HTTP viewer frames, B201)
    page.eval(&format!("{{ const m = (({reply}).ok || {{}}).messages; if (m && m.length) __mrt.takeMessages(m); }}"), "driver");
    page.eval_number(&format!("(({reply}).ok || {{}}).stop ? 1 : 0"), "driver") == 1.0
}

/// Whether this process was made from a checkpoint image (--restore): an image's page is not saved
/// again by MRT_CHECKPOINT_AT.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn restoring_already() -> bool {
    std::env::args().any(|a| a == "--restore")
}

/// (task 4726a) The page saved to MRT_CHECKPOINT_IMAGE before the task due at `next`, then this
/// process replaced by a new run of the same executable with `--restore` (exec: new addresses, a
/// new engine, the driver's pipes kept), so the rest of the page runs on the restored page. A page
/// the save refuses goes on here; either way stderr says which ("checkpoint: restoring by exec" or
/// "checkpoint: refused: <reason>"). Only a page whose frames all run in this runtime: a frame of
/// another runtime would need the driver's pause across runtimes (task 64af4).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn restore_by_exec(page: &mut Page, next: f64, checkpoints: Option<&Checkpoints>) {
    use std::os::unix::process::CommandExt;
    let (Some(c), Some(path)) = (checkpoints, std::env::var_os("MRT_CHECKPOINT_IMAGE")) else {
        eprintln!("checkpoint: refused: not prepared for checkpoints or no MRT_CHECKPOINT_IMAGE");
        return;
    };
    if page.eval_number("__mrt.shared.crossFrames ? 1 : 0", "driver") == 1.0 {
        eprintln!("checkpoint: refused: frames of other runtimes (the driver's pause, task 64af4)");
        return;
    }
    let path = std::path::PathBuf::from(path);
    match mrt_js::checkpoint::save(page, &path, &c.config) {
        Ok(report) => {
            eprintln!("checkpoint: restoring by exec before the task at {next} ms ({} records, {} bytes)", report.records, report.bytes);
            let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
            args.push("--restore".into());
            args.push(path.into_os_string());
            let error = std::process::Command::new("/proc/self/exe").args(args).env_remove("MRT_CHECKPOINT_AT").exec();
            eprintln!("checkpoint: exec failed: {error}");
            std::process::exit(1);
        }
        Err(e) => eprintln!("checkpoint: refused: {}", e.reason()),
    }
}

/// (task 64af4) How this runtime's page takes part in persistent checkpoints: the profile and
/// partition its images belong to, and the image it is made from, if any.
struct Checkpoints {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    config: mrt_js::checkpoint::Config,
    restore: Option<std::path::PathBuf>,
}

/// (task 64af4) The page made from a checkpoint image, set up as `run` sets up a loaded page (the
/// console, the flush budget, the window's prototype chain locked, a frame runtime's role), ready
/// for the interactive loop or the merged one (task 5f15f). None for a refused image, its reason on
/// stderr: the process then ends with status 4, having asked the driver nothing more.
static RESTORE_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(any(target_os = "linux", target_os = "android"))]
fn restored_page(path: &std::path::Path, config: &mrt_js::checkpoint::Config, echo: bool, max_flushes: usize, frame: bool) -> Option<Page> {
    let main_ms = MAIN_STARTED.get().map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
    let main_epoch_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0) - main_ms;
    let mut page = match mrt_js::checkpoint::restore(path, config) {
        Ok(page) => page,
        Err(e) => {
            eprintln!("realsite: checkpoint refused: {}", e.reason());
            RESTORE_REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
    };
    page.echo_console(echo);
    page.set_max_flushes(max_flushes);
    page.eval("__mrt.lockPrototypes()", "driver");
    if frame {
        page.eval("__mrt.becomeFrameRuntime()", "driver");
    }
    // (task c91fd) The restore's garbage given back before the page takes its first input: the
    // image's parse, the loader's scripts and the check's debugger realm are dead now, but the
    // restore's full GC leaves the JS heap's emptied arenas and the nursery at their peak, and glibc
    // keeps the freed malloc pages resident. The idle upkeep's cleanup (a shrinking GC, then
    // malloc_trim) would give them back only after 5 s without input; here it runs once, now.
    // MRT_RESTORE_CLEANUP=0 leaves it to the upkeep.
    let (uss_before, cleanup_ms) = if std::env::var("MRT_RESTORE_CLEANUP").as_deref() != Ok("0") {
        let (uss, t) = (uss_pss().0, Instant::now());
        page.shrink_gc();
        unsafe { malloc_trim(0) };
        (Some(uss), t.elapsed().as_secs_f64() * 1000.0)
    } else {
        (None, 0.0)
    };
    let phases = mrt_js::checkpoint::restore_phases();
    let uss = uss_pss().0;
    eprintln!(
        "realsite: restored from {} (main at {main_ms:.1} ms; {}; cleanup {cleanup_ms:.1} ms; USS {} MB)",
        path.display(),
        phases.iter().map(|(name, ms)| format!("{name} {ms:.1}")).collect::<Vec<_>>().join(", "),
        uss_before.map_or(format!("{:.1}", mb(uss)), |b| format!("{:.1} -> {:.1}", mb(b), mb(uss)))
    );
    // one line for a driver to read (bench/checkpoint_pages.py): the phases in ms
    let mut json = serde_json::json!({
        "main_epoch_ms": main_epoch_ms, "main_ms": main_ms, "cleanup_ms": cleanup_ms, "uss_after_kib": uss / 1024,
        "uss_before_cleanup_kib": uss_before.map(|b| b / 1024),
    });
    for (name, ms) in &phases {
        json[*name] = serde_json::json!(ms);
    }
    // (task 0dc13) the peak resident size as each phase closed
    for (name, kib) in mrt_js::checkpoint::restore_peaks() {
        json[format!("peak_{name}_kib")] = serde_json::json!(kib);
    }
    eprintln!("realsite: restore phases {json}");
    Some(page)
}

/// (task 64af4) A wait's answer that asks the page to save itself (`{"ok": {"checkpoint": PATH}}`):
/// saved at this task boundary (checkpoint::save publishes the image at PATH, or nothing), then the
/// outcome goes to the driver (`checkpointSaved`: the records and bytes, or the error). The page goes
/// on either way; the driver holds it at its next wait while the other runtimes save. False when
/// the answer asks nothing of the kind.
fn take_checkpoint(page: &mut Page, reply: &str, _checkpoints: Option<&Checkpoints>) -> bool {
    let Ok(answer) = serde_json::from_str::<serde_json::Value>(reply) else { return false };
    let Some(path) = answer["ok"]["checkpoint"].as_str() else { return false };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let outcome = match _checkpoints {
        None => serde_json::json!({ "op": "checkpointSaved", "path": path, "error": "not prepared for checkpoints" }),
        Some(c) => match mrt_js::checkpoint::save(page, std::path::Path::new(path), &c.config) {
            Ok(report) => {
                // (task 0dc13) where the save's pause went
                let phases = mrt_js::checkpoint::save_phases();
                eprintln!("realsite: save phases {}", serde_json::Value::Object(phases.iter().map(|(n, ms)| (n.to_string(), serde_json::json!(ms))).collect()));
                serde_json::json!({ "op": "checkpointSaved", "path": path, "records": report.records, "bytes": report.bytes })
            }
            Err(e) => serde_json::json!({ "op": "checkpointSaved", "path": path, "error": e.reason() }),
        },
    };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let outcome = serde_json::json!({ "op": "checkpointSaved", "path": path, "error": "persistent checkpoints are supported on Linux and Android" });
    page.bridge_raw(&outcome.to_string());
    true
}

/// Parse the page's document on, with its scripts, up to a script that is still loading (false: the
/// interactive loop goes on from there, B560) or to its end, then what follows the parse.
fn parse_on(page: &mut Page, interactive: bool) -> bool {
    page.run_awaited_script();
    while !page.parser_waits() {
        if page.parse_step() {
            if interactive {
                page.eval("__mrt.mirrorFlush(false)", "driver");
            }
            continue;
        }
        page.eval("__mrt.parsingDone()", "driver");
        // (parsingDone set readyState "interactive" before the deferred scripts, as Firefox does)
        // DOMContentLoaded, with the stylesheet links' events around it (bridge.js)
        page.eval("__mrt.domContentLoaded()", "driver");
        // readyState complete and load, now or once what the document started loading is done (bridge.js
        // documentLoaded: Gecko's onload blockers); a frame runtime's load then reaches its frame element
        // in the parent (bridge.js tells the driver, which passes it on)
        // (the load event's time on the clock: run_tasks counts its limit from it)
        page.eval("__mrt.documentLoaded(() => { __mrt.shared.loadedAt = __mrt.clockNow(); })", "driver");
        return true;
    }
    false
}

/// How long a document that waits for its scripts keeps the driver waiting for the loop's first
/// `wait`, which the driver takes as "the document is ready": page.navigate and runtime.open answer then,
/// and the viewer shows the new page. The page's tasks run meanwhile.
const READY_WITHIN: Duration = Duration::from_secs(2);

#[allow(clippy::too_many_arguments)]
fn run(html: String, encoding: String, url: String, content_type: Option<String>, content_language: Option<String>, global: GlobalOptions, echo: bool, timer_limit: u32, max_flushes: usize, render: bool, frame: Option<f64>, interactive: bool, checkpoints: Option<Checkpoints>) {
    let t0 = Instant::now();
    let mut steps = vec![step("start")];
    let restore = checkpoints.as_ref().and_then(|c| c.restore.clone());
    // the document starts empty: it is parsed at its scripts' pace below (Firefox's parser stops at
    // each script, which runs where the parser is); a response of an XML MIME type is an XML
    // document (HTML #read-xml), built by the XML parser
    let parser = match content_type.as_deref().and_then(mrt_js::mrt_style::mrt_dom::xml_document_flags) {
        // (an XMLDocument, as Gecko's nsContentDLF makes a loaded XML document with NS_NewXMLDocument)
        Some(flags) => DocumentParser::new_xml(&html, flags | mrt_js::mrt_style::mrt_dom::DOC_XML_INTERFACE, &url),
        None => DocumentParser::new(&html),
    };
    // the loads an HTML document's source asks for, fetched ahead and together as Firefox's
    // speculative parser fetches them (bridge.js prefetchParsed, B415)
    let preloads = match content_type.as_deref().and_then(mrt_js::mrt_style::mrt_dom::xml_document_flags) {
        Some(_) => Vec::new(),
        None => mrt_js::preload_scan::scan(&html),
    };
    drop(html);
    steps.push(step("parser_started"));
    // the document's encoding, and a +xml type that the CT_* bits record as application/xml
    let mut dom = Dom::new();
    if let Some(e) = mrt_js::mrt_style::mrt_dom::encoding::by_name(&encoding) {
        dom.set_encoding(mrt_js::mrt_style::mrt_dom::DOCUMENT, e);
    }
    dom.set_language_from_header(mrt_js::mrt_style::mrt_dom::DOCUMENT, content_language.as_deref().unwrap_or_default());
    let essence = content_type.as_deref().map(mrt_js::mrt_style::mrt_dom::loaded::essence).unwrap_or_default();
    if mrt_js::mrt_style::mrt_dom::xml_document_flags(&essence).is_some_and(|f| mrt_js::mrt_style::mrt_dom::CONTENT_TYPES[(f >> 1) as usize & 7] != essence) {
        dom.set_content_type(mrt_js::mrt_style::mrt_dom::DOCUMENT, &essence);
    }
    let mut page = match &restore {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        Some(path) => match restored_page(path, &checkpoints.as_ref().unwrap().config, echo, max_flushes, frame.is_some()) {
            Some(page) => page,
            None => return,
        },
        _ => Page::with_global(dom, &global),
    };
    // (a frame runtime, whose frame element gives its document a dark color scheme to prefer)
    if std::env::args().any(|a| a == "--prefers-dark") {
        page.set_prefers_dark(true);
    }
    // whether the parser stopped at a script that is still loading
    let mut parsing = false;
    if restore.is_none() {
        // (a page prepared for checkpoints gets its parser once its baseline is recorded: the census
        // refuses a page whose parser is active)
        let parser = if checkpoints.is_none() {
            page.begin_parse(parser);
            None
        } else {
            Some(parser)
        };
        page.echo_console(echo);
        page.enable_bridge();
        page.set_max_flushes(max_flushes);
        assert!(page.load_bridge(&url), "bridge.js threw");
        // (task 64af4) its baseline, before any page code: what a checkpoint compares the page against
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if checkpoints.is_some() {
            if let Err(e) = mrt_js::checkpoint::prepare(&mut page) {
                eprintln!("realsite: not prepared for checkpoints: {}", e.reason());
            }
        }
        if let Some(parser) = parser {
            page.begin_parse(parser);
        }
        if !preloads.is_empty() {
            page.eval(&format!("__mrt.prefetchParsed({})", serde_json::Value::Array(preloads)), "driver");
        }
        // the missing-API log only for a measurement run (bench/mini_realsites.py): its proxies sit in the
        // prototype chains, after EventTarget.prototype and navigator, where a script sees them (GAPS B141)
        if std::env::var_os("MRT_MISSING_LOG").is_some() {
            page.eval("__mrt.installMissingLog()", "driver");
        }
        // then the window's prototype chain is immutable (Web IDL)
        page.eval("__mrt.lockPrototypes()", "driver");
        // interactive: the page runs until the driver says stop
        if interactive {
            // the bridge tab shows the document as it is built and changed (bridge.js mirrorFlush); a
            // frame runtime's document is not copied there, nor any with MRT_NO_MIRROR=1 (a lean bridge
            // that renders nothing, SPEC decision 14: the background driver's default, task 9ccca)
            if std::env::var_os("VIEWER_HTTP").is_none() && frame.is_none() && std::env::var_os("MRT_NO_MIRROR").is_none() {
                page.eval("__mrt.mirrorStart()", "driver");
            }
        }
        // a frame runtime's load is a task of the merged loop, at its parent's time when the frame opened;
        // with --interactive (the HTTP viewer's frames, B201, or a bridge driver's with
        // MRT_FRAME_REAL_CLOCK=1, task 9ccca) it runs on the real clock beside the page's,
        // as Firefox's frame process does, and its messages come with its waits' answers
        if let (Some(_), true) = (frame, interactive) {
            page.eval("__mrt.becomeFrameRuntime()", "driver");
        } else if let Some(start) = frame {
            page.eval("__mrt.becomeFrameRuntime()", "driver");
            page.eval(&format!("__mrt.setClock({start})"), "driver");
            if !take_turn(&mut page, start, timer_limit, checkpoints.as_ref()) {
                return;
            }
        }

        // the document parsed with its scripts, then DOMContentLoaded and load, then the timers
        steps.push(step("bridge_loaded"));
        // MRT_EVAL_BEFORE=FILE: a script run before the page's own, for watching what they do
        if let Some(path) = std::env::var_os("MRT_EVAL_BEFORE") {
            let src = std::fs::read_to_string(&path).expect("MRT_EVAL_BEFORE: cannot read the file");
            page.eval(&src, "eval-before");
        }
        // (with live jobs, only in the interactive loop, the parser may stop at a script that is loading)
        parsing = !parse_on(&mut page, interactive);
        steps.push(step("scripts_run"));
    }
    let (timers, interactive_hibernations) = if interactive {
        let (ran, log, idle) = run_interactive(&mut page, checkpoints.as_ref(), parsing);
        (ran, format!(",\"interactive_hibernations\":[{}],\"interactive_idle\":{idle}", log.join(",")))
    } else {
        (run_tasks(&mut page, timer_limit, frame.is_some(), checkpoints.as_ref()), String::new())
    };
    steps.push(step("timers_run"));
    // MRT_EVAL_AFTER=FILE: a script run once the page has loaded, before it is measured; for looking
    // into a site (its console.log lines go to the console log)
    if let Some(path) = std::env::var_os("MRT_EVAL_AFTER") {
        let src = std::fs::read_to_string(&path).expect("MRT_EVAL_AFTER: cannot read the file");
        page.eval(&src, "eval-after");
    }
    page.trim();
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Firefox's page has gone idle by the time it is measured (its shrinking GC once the user is
    // inactive: the nursery shrunk, script sources compressed; GAPS A16); then the harness's two GCs
    steps.push(step("trimmed"));
    let idle_ms = if std::env::var_os("MRT_NO_IDLE_GC").is_some() { 0 } else { page.idle_gc() };
    steps.push(step("idle"));
    page.gc();
    let js = page.memory();
    let dom_bytes = {
        let m = unsafe { mallinfo2() };
        let before = m.uordblks + m.hblkhd;
        let copy = page.dom().clone();
        let m = unsafe { mallinfo2() };
        let bytes = (m.uordblks + m.hblkhd).saturating_sub(before);
        drop(copy);
        bytes
    };
    let heap = {
        let m = unsafe { mallinfo2() };
        m.uordblks + m.hblkhd
    };
    steps.push(step("measured"));
    let (uss, pss) = uss_pss();
    // the same after giving free heap pages back (Gecko's jemalloc purges by itself): what the page
    // holds, without what layout flushes and loading freed
    unsafe { malloc_trim(0) };
    let (uss_trimmed, pss_trimmed) = uss_pss();
    #[cfg(not(target_os = "macos"))]
    dump_malloc_info();
    // where the heap and the unique memory are (GAPS A16): the Rust heap, glibc's totals,
    // SpiderMonkey's whole runtime, and the unique memory split by mapping
    let memory = {
        let m = unsafe { mallinfo2() };
        let rust = procmem::rust_heap();
        let console: usize = page.console().iter().map(|l| l.capacity()).sum();
        let unique = unique_memory();
        let unique: Vec<String> = unique.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
        // the arena's arrays: removed nodes and replaced text stay in them (GAPS B10)
        let arena = {
            let d = page.dom();
            let h = d.heap_bytes();
            format!(
                "{{\"nodes\":{},\"nodes_bytes\":{},\"attrs\":{},\"attrs_bytes\":{},\"text_bytes\":{},\"names_bytes\":{}}}",
                d.nodes.len(),
                h.nodes,
                d.attrs.len(),
                h.attrs,
                h.text,
                h.names
            )
        };
        // each dedicated worker's runtime (W5), as Firefox reports each under workers/
        let workers = page.workers_memory().join(",");
        format!(
            "{{\"rust_heap\":{rust},\"dom\":{dom_bytes},\"workers\":[{workers}],\"dom_arena\":{arena},\"console\":{console},\"session_storage\":{},\"wrapper_cache\":{},\"mallinfo\":{{\"arena\":{},\"in_use\":{},\"free\":{},\"mmapped\":{},\"mmapped_blocks\":{},\"top_pad\":{}}},\"unique\":{{{}}},\"js\":{},\"steps\":[{}]}}",
            page.session_storage_bytes(),
            js.wrapper_cache,
            m.arena,
            m.uordblks,
            m.fordblks,
            m.hblkhd,
            m.hblks,
            m.keepcost,
            unique.join(","),
            page.memory_detail(),
            steps.join(",")
        )
    };
    // the style data kept between flushes (the parsed sheets, GAPS B41, the rule tables, the
    // elements' styles): computed results, as Firefox's style data, so they are in the totals above
    // and counted apart here, by dropping them; kept under MRT_EXIT_AFTER_REPORT, so that a heap
    // profiler sees them live at exit (kept_style_mb is then 0)
    let keep_live = std::env::var_os("MRT_EXIT_AFTER_REPORT").is_some();
    // MRT_HIBERNATE_CHECK=1: every document's boxes before hibernation (as hashes, so that they do not
    // weigh on the hibernated memory below), to check the wake against
    let check = std::env::var_os("MRT_HIBERNATE_CHECK").is_some() && !keep_live;
    let verbose = std::env::var("MRT_HIBERNATE_CHECK").as_deref() == Ok("verbose");
    let (before_hibernation, before_boxes, resizes_before) = if check {
        let all = page.flush_all();
        let hashes = box_hashes(&all);
        // MRT_HIBERNATE_CHECK=verbose keeps the boxes themselves, to name the elements that differ
        // (the hibernated memory then counts them)
        (hashes, if verbose { Some(all) } else { None }, page.resizes_pending())
    } else {
        (Vec::new(), None, false)
    };
    // then the page hibernates (DESIGN, "Hibernation of a frame (S6)"): the layout of every document
    // in the runtime, the page's and its frames', dropped; the boxes and the layout threads counted
    // apart from the style data
    let (kept_style_bytes, layout_cache_bytes) = if keep_live {
        (0, 0)
    } else {
        let before = procmem::rust_heap();
        page.drop_kept_style();
        let styled = procmem::rust_heap();
        page.hibernate();
        (before.saturating_sub(styled), styled.saturating_sub(procmem::rust_heap()))
    };
    // the DOM as saved (Dom::to_bytes), for measuring how well it compresses (DESIGN, "Compressing a
    // hibernated page"); the process's heap is read from outside by bench/heap_compress.py
    if let Ok(path) = std::env::var("MRT_DUMP_DOM") {
        std::fs::write(&path, page.dom().to_bytes()).unwrap();
    }
    let elements_all = page.dom().count_with_templates(Kind::Element);
    // what Firefox's DOM dump counts apart (`shadowRoots`, `shadowElements`)
    let (shadow_elements, shadow_roots) = page.dom().count_in_shadow_trees(Kind::Element);
    let elements = page.eval_number("document.querySelectorAll('*').length", "driver");
    let text_length = page.eval_number("document.documentElement ? document.documentElement.textContent.length : 0", "driver");
    let (bridge_calls, stale_reads, layout_panics) = page.bridge_stats();
    // the page's time spent waiting for the bridge's answers, kept off its clock (task 8586b)
    let bridge_wait_ms = page.eval_number("__mrt.bridgeWaitMs()", "driver");
    let layout_threads = page.layout_threads();
    // the linked-sheet cache, outside the page's state (SPEC decision 13): its text, counted apart
    let (linked_bytes, linked_sheets) = mrt_js::linked_sheets_bytes();
    let linked_sheets_mb = mb(linked_bytes);
    // the page under memory pressure (SPEC decision 14, GAPS A18): the style data and frames are
    // dropped (above), the garbage of the counting above collected and the free heap pages given
    // back; measured, not computed, as the allocator may keep pages it cannot give back. HEAP_SCAN's
    // compression scan (bench/heap_compress.py) reads the process in this state
    // (and the window scripts' stencils, a cache the next frame compiles again: counted live as
    // js.malloc.window_stencils above)
    if !keep_live {
        page.drop_window_stencils();
    }
    page.gc();
    unsafe { malloc_trim(0) };
    let (uss_pressure, _) = uss_pss();
    let pressure_unique = {
        let unique = unique_memory();
        let unique: Vec<String> = unique.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
        unique.join(",")
    };
    // the wake: every document laid out from nothing, which must give the boxes it had and queue no
    // `resize` (its size is the one it had)
    let hibernate_check = if check {
        let t = Instant::now();
        let asleep = procmem::rust_heap();
        let all = page.flush_all();
        let wake_ms = t.elapsed().as_secs_f64() * 1000.0;
        // what the wake's layout from nothing holds (style data, frames, layout caches, and the boxes
        // returned here), against kept_style_mb plus layout_cache_mb, which the flushes had built
        // (GAPS B43: whether the kept data grows with the number of flushes)
        let woken_bytes = procmem::rust_heap().saturating_sub(asleep);
        let after = box_hashes(&all);
        if let Some(before) = &before_boxes {
            for (doc, boxes) in before {
                let woken = all.get(doc);
                let mut ids: Vec<&u32> = boxes.keys().collect();
                ids.sort();
                for id in ids {
                    let b = woken.and_then(|w| w.get(id));
                    if b != Some(&boxes[id]) {
                        let tag = describe(page.dom(), *id);
                        eprintln!("hibernate check: document {doc} node {id} {tag}: {:?} -> {:?}", boxes[id], b);
                    }
                }
                if let Some(w) = woken {
                    for id in w.keys().filter(|id| !boxes.contains_key(id)) {
                        eprintln!("hibernate check: document {doc} node {id} {}: new after the wake {:?}", describe(page.dom(), *id), w[id]);
                    }
                }
            }
        }
        let differ: Vec<String> = before_hibernation
            .iter()
            .filter(|b| !after.contains(b))
            .map(|(doc, n, _)| format!("{{\"document\":{doc},\"boxes\":{n}}}"))
            .collect();
        format!(
            ",\"hibernate_check\":{{\"documents\":{},\"boxes\":{},\"documents_after\":{},\"differ\":[{}],\"hashes\":[{}],\"resizes_before\":{resizes_before},\"resizes\":{},\"wake_ms\":{wake_ms:.1},\"woken_mb\":{:.3}}}",
            before_hibernation.len(),
            before_hibernation.iter().map(|b| b.1).sum::<usize>(),
            after.len(),
            differ.join(","),
            before_hibernation.iter().map(|(d, n, h)| format!("[{d},{n},\"{h:016x}\"]")).collect::<Vec<_>>().join(","),
            page.resizes_pending(),
            mb(woken_bytes)
        )
    } else {
        String::new()
    };
    let measured = format!(
        "{{\"url\":{},\"origin\":{},\"secure_context\":{},\"cross_origin_isolated\":{},\"elements\":{elements},\"elements_all\":{elements_all},\"shadow_roots\":{shadow_roots},\"shadow_elements\":{shadow_elements},\"text_length\":{text_length},\"timers_run\":{timers},\"js_errors\":{},\"console_lines\":{},\"layout_flushes\":{},\"stale_layout_reads\":{stale_reads},\"layout_panics\":{layout_panics},\"layout_threads\":{layout_threads},\"bridge_requests\":{bridge_calls},\"bridge_wait_ms\":{bridge_wait_ms:.0},\"load_ms\":{load_ms:.0},\"idle_gc_wait_ms\":{idle_ms},\"dom_mb\":{:.3},\"js_realm_mb\":{:.3},\"js_zone_mb\":{:.3},\"js_mb\":{:.3},\"wrapper_cache_mb\":{:.3},\"heap_mb\":{:.3},\"uss_mb\":{:.3},\"pss_mb\":{:.3},\"uss_trimmed_mb\":{:.3},\"pss_trimmed_mb\":{:.3},\"linked_sheets\":{linked_sheets},\"linked_sheets_mb\":{linked_sheets_mb:.3},\"kept_style_mb\":{:.3},\"layout_cache_mb\":{:.3},\"uss_pressure_mb\":{:.3},\"memory\":{memory},\"memory_pressure\":{{\"unique\":{{{pressure_unique}}}}}{hibernate_check}{interactive_hibernations}}}",
        mrt_js::js_string(&url),
        mrt_js::js_string(&global.origin),
        global.secure_context,
        global.cross_origin_isolated,
        page.errors(),
        page.console().len(),
        page.flushes(),
        mb(dom_bytes),
        mb(js.realm.total()),
        mb(js.zone.total()),
        mb(js.realm.total() + js.zone.total()),
        mb(js.wrapper_cache),
        mb(heap),
        mb(uss),
        mb(pss),
        mb(uss_trimmed),
        mb(pss_trimmed),
        mb(kept_style_bytes),
        mb(layout_cache_bytes),
        mb(uss_pressure),
    );
    // the console as a JSON array of lines, to compare with Firefox's (GAPS B20, bench/compare_console.py)
    if let Ok(path) = std::env::var("MRT_DUMP_CONSOLE") {
        let lines: Vec<String> = page.console().iter().map(|l| mrt_js::js_string(l)).collect();
        std::fs::write(&path, format!("[{}]\n", lines.join(",\n"))).unwrap();
    }
    if render {
        page.eval("__mrt.render()", "driver");
    }
    page.eval(&format!("__mrt.report({measured})"), "driver");
    if let Some(hold_s) = std::env::var("MRT_PAGEOUT").ok().and_then(|v| v.parse::<u64>().ok()) {
        pageout(hold_s);
    }
    // for a heap profiler (heaptrack): what is still allocated at exit is what the page held when it
    // was measured
    if std::env::var_os("MRT_EXIT_AFTER_REPORT").is_some() {
        std::process::exit(0);
    }
}

/// An element for the hibernate check's messages: its tag, id and class.
fn describe(dom: &Dom, id: u32) -> String {
    format!("<{} id={:?} class={:?}>", dom.tag(id), dom.get_attribute(id, "id").unwrap_or(""), dom.get_attribute(id, "class").unwrap_or(""))
}

/// Each document's boxes as (document, element count, hash of every element's boxes in id order):
/// small enough to keep across a hibernation without counting in its memory.
fn box_hashes(all: &std::collections::BTreeMap<u32, std::collections::HashMap<u32, [f64; 8]>>) -> Vec<(u32, usize, u64)> {
    use std::hash::{Hash, Hasher};
    all.iter()
        .map(|(&doc, boxes)| {
            let mut ids: Vec<&u32> = boxes.keys().collect();
            ids.sort();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for id in ids {
                id.hash(&mut h);
                boxes[id].iter().for_each(|v| v.to_bits().hash(&mut h));
            }
            (doc, boxes.len(), h.finish())
        })
        .collect()
}

/// scheme://host[:port] of an http(s) URL, "null" (an opaque origin) for anything else.
fn origin_of(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return "null".into() };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
        return "null".into();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("").to_ascii_lowercase();
    let default_port = if matches!(scheme.as_str(), "https" | "wss") { ":443" } else { ":80" };
    format!("{scheme}://{}", host_port.strip_suffix(default_port).unwrap_or(&host_port))
}

/// Gecko's nsMixedContentBlocker::IsPotentiallyTrustworthyOrigin for the URLs a site can have:
/// https, wss and file are trustworthy a priori; http and ws only on a loopback host
/// (IsPotentiallyTrustworthyLoopbackURL: localhost, *.localhost, 127.0.0.0/8, [::1]). The pref
/// allowlist and .onion hosts (both off by default) are not looked at.
fn is_potentially_trustworthy(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    match scheme.to_ascii_lowercase().as_str() {
        "https" | "wss" | "file" => true,
        "http" | "ws" => {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            let host_port = authority.rsplit('@').next().unwrap_or("").to_ascii_lowercase();
            let host = if host_port.starts_with('[') {
                host_port.split(']').next().unwrap_or("").trim_start_matches('[').to_string()
            } else {
                host_port.split(':').next().unwrap_or("").to_string()
            };
            host == "localhost" || host.ends_with(".localhost") || host == "::1" || host.starts_with("127.")
        }
        _ => false,
    }
}

/// (task c91fd) When main began: the restore's phases are logged from it, and the wall-clock time
/// lets a driver tell how long the process took to reach main from its spawn.
#[cfg(any(target_os = "linux", target_os = "android"))]
static MAIN_STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn main() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    MAIN_STARTED.get_or_init(Instant::now);
    // before SpiderMonkey starts: its wasm signal handlers keep this one as the handler to chain to
    #[cfg(target_os = "linux")]
    crash_report::install();
    #[cfg(not(target_os = "macos"))]
    set_arena_max();
    watch_driver();
    let args: Vec<String> = std::env::args().collect();
    let usage = "usage: realsite <document.html> <url> [--console] [--timer-limit MS] [--max-flushes N] [--render] [--origin O] [--secure-context 0|1] [--cross-origin-isolated 0|1] [--viewport W H] [--prefers-dark] [--frame START_MS] [--interactive] [--content-type T] [--bytes]";
    let file = args.get(1).expect(usage).clone();
    let url = args.get(2).expect(usage).clone();
    let echo = args.iter().any(|a| a == "--console");
    // send the final DOM to the driver to be rendered in a Firefox tab (after the measurements)
    let render = args.iter().any(|a| a == "--render");
    let opt = |name: &str, default: usize| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(default);
    // 15 s after the load event, as long as Firefox's settle before it is measured
    let timer_limit = opt("--timer-limit", 15_000) as u32;
    // no flush budget by default: every layout read gets fresh boxes, as in Firefox. The budget was
    // 50 while each flush laid out the whole page (GAPS B16); it stays for debugging a page that
    // flushes too often
    let max_flushes = opt("--max-flushes", usize::MAX);
    // The page's global as Firefox makes its window's: the origin, secure context and cross-origin
    // isolation Firefox reports for the page (the driver reads them in the bridge tab); without
    // them, the origin and secure context are worked out from the URL, and the page is taken as not
    // cross-origin isolated (that needs COOP and COEP headers the runtime does not see)
    let text_opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let origin = text_opt("--origin").unwrap_or_else(|| origin_of(&url));
    let global = GlobalOptions {
        secure_context: text_opt("--secure-context").map_or_else(|| is_potentially_trustworthy(&url), |v| v == "1"),
        cross_origin_isolated: text_opt("--cross-origin-isolated").is_some_and(|v| v == "1"),
        origin,
    };
    // the viewport to lay out at: the bridge tab's (innerWidth, innerHeight), so the page sees the
    // window Firefox gives it (GAPS B28); 1489 by 844 without it
    if let Some(i) = args.iter().position(|a| a == "--viewport") {
        let size = |j: usize| args.get(i + j).and_then(|v| v.parse::<i32>().ok()).expect(usage);
        mrt_js::set_viewport(size(1), size(2));
    }
    // a cross-origin frame's runtime (SPEC decision 15): its tasks, its load among them, wait for their
    // turn in the event loop the driver merges, from its parent's time when the frame opened
    let frame = text_opt("--frame").map(|v| v.parse::<f64>().expect(usage));
    // run on the real clock until the driver says stop, for a page used from the bridge tab (SPEC
    // decision 25); a frame runtime is interactive only beside an HTTP viewer's page (B201), or beside
    // an interactive bridge page whose driver serves frame runtimes on the real clock
    // (MRT_FRAME_REAL_CLOCK=1, the background driver of task 9ccca)
    let interactive = args.iter().any(|a| a == "--interactive")
        && (frame.is_none() || std::env::var_os("VIEWER_HTTP").is_some() || std::env::var_os("MRT_FRAME_REAL_CLOCK").is_some());
    // the document response's Content-Type: an XML MIME type makes an XML document
    let content_type = text_opt("--content-type");
    // (its response's Content-Language, for :lang())
    let content_language = text_opt("--content-language");
    // --bytes: the file holds the response's bytes, decoded here as Gecko decodes a document (BOM,
    // the Content-Type's charset, a <meta>, chardetng's guess; B282); without it, UTF-8 text
    // --held-document ID: the API process holds the response's bytes (a viewer document,
    // MRT_DIRECT_DOCUMENT, tasks b8ab4 and 4df38), taken over the direct channel with the grant in
    // MRT_DOCUMENT_GRANT instead of read from the file; they are decoded as --bytes are
    let held = text_opt("--held-document");
    // (task 64af4) persistent checkpoints: --checkpoint-profile ID and --checkpoint-partition KEY
    // prepare the page so the driver can have it saved at a wait (`checkpoint` in the answer; the
    // interactive path) or at a step (the merged loop, task 5f15f); with --restore IMAGE too, the
    // page is made from that image instead of the document, and goes on where its source stopped,
    // in the loop it was saved in; (task ef234) saves write binary images, or with
    // --checkpoint-json JSON ones, to compare the formats (restore reads either)
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let checkpoints = match (text_opt("--checkpoint-profile"), text_opt("--checkpoint-partition")) {
        (Some(profile), Some(partition)) => Some(Checkpoints {
            config: mrt_js::checkpoint::Config {
                profile,
                partition,
                json: args.iter().any(|a| a == "--checkpoint-json"),
                ..Default::default()
            },
            restore: text_opt("--restore").map(std::path::PathBuf::from),
        }),
        _ => None,
    };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let checkpoints: Option<Checkpoints> = {
        if args.iter().any(|arg| matches!(arg.as_str(), "--checkpoint-profile" | "--checkpoint-partition" | "--checkpoint-json" | "--restore")) {
            eprintln!("realsite: persistent checkpoints are supported on Linux and Android");
            std::process::exit(4);
        }
        None
    };
    let restoring = checkpoints.as_ref().is_some_and(|c| c.restore.is_some());
    let raw = match &held {
        _ if restoring => Vec::new(),
        Some(id) => {
            let grant = std::env::var("MRT_DOCUMENT_GRANT").unwrap_or_default();
            let bytes = mrt_js::take_held_document(&grant, id).unwrap_or_else(|e| {
                eprintln!("realsite: held document: {e}");
                std::process::exit(3);
            });
            report_document_taken();
            bytes
        }
        None => std::fs::read(&file).unwrap(),
    };
    let (html, encoding) = if held.is_some() || args.iter().any(|a| a == "--bytes") {
        let (text, used) = mrt_js::mrt_style::mrt_dom::loaded::decode_page_bytes(&raw, content_type.as_deref().unwrap_or(""), &url);
        (text, used.name().to_string())
    } else {
        (String::from_utf8_lossy(&raw).into_owned(), "UTF-8".to_string())
    };
    drop(raw);
    // a thread with a big stack, as jscount: the page nests deeply, and the JS context belongs to it
    std::thread::Builder::new()
        .stack_size(2 << 30)
        .spawn(move || run(html, encoding, url, content_type, content_language, global, echo, timer_limit, max_flushes, render, frame, interactive, checkpoints))
        .unwrap()
        .join()
        .unwrap();
    mrt_js::shutdown();
    if RESTORE_REFUSED.load(std::sync::atomic::Ordering::Relaxed) {
        std::process::exit(4);
    }
}

/// End this process when its driver is gone (GAPS B448): a thread that sleeps until the other end of
/// stdin closes, gives the page's thread 2 s to find that out itself, and then exits.
///
/// Without it a page script that never returns outlived its driver: only the page's thread reads
/// stdin, and it was in the script. The driver keeps stdin open until this process has ended, so a
/// closed one means the driver died. A stdin that is no pipe (a file, /dev/null) never ends it.
fn watch_driver() {
    std::thread::Builder::new()
        .name("driver-watch".into())
        .stack_size(64 << 10)
        .spawn(|| {
            let mut stdin = libc::pollfd { fd: 0, events: 0, revents: 0 };
            // SAFETY: one valid pollfd, on this thread's stack
            while unsafe { libc::poll(&mut stdin, 1, -1) } <= 0 {
                if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return;
                }
            }
            if stdin.revents & libc::POLLHUP == 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
            // (not eprintln!, which panics when stderr is gone too)
            let _ = std::io::Write::write_all(&mut std::io::stderr(), b"realsite: the driver went away; exiting\n");
            // SAFETY: _exit runs no destructors, which would race the page's thread
            unsafe { libc::_exit(1) };
        })
        .expect("the driver-watch thread");
}

/// Tell the launcher that the held document was taken (task 4df38), when it passed a pipe for that.
///
/// MRT_DOCUMENT_READY_FD names the pipe's write end. The first document has no old document to keep,
/// so the launcher waits on this pipe before it starts the viewer: "taken" means the runtime goes on,
/// and a pipe closed empty (the take failed and this process exited) ends the run as a failed
/// document fetch does.
fn report_document_taken() {
    use std::io::Write;
    use std::os::fd::FromRawFd;
    let Some(fd) = std::env::var("MRT_DOCUMENT_READY_FD").ok().and_then(|v| v.parse::<i32>().ok()) else { return };
    // SAFETY: the launcher passed this descriptor for this one write; nothing else here uses it
    let mut pipe = unsafe { std::fs::File::from_raw_fd(fd) };
    let _ = pipe.write_all(b"taken\n");
}

/// A native crash's report on stderr (the driver's page.log), as Firefox's crash reporter keeps a
/// crashed content process's stack (B369, task e3538): a runtime that died of SIGSEGV after a wake
/// left nothing but its exit code, and its RLIMIT_CORE of 0 kept the system from saving a core.
/// The report is the signal, the fault address, the thread and the crashing thread's stack as
/// glibc's backtrace_symbols_fd prints it (`realsite(+0x...)` offsets, resolved with
/// `addr2line -fCe` or gdb's `info symbol` against the same build). The process then dies of the
/// same signal, so its exit status and the driver's account of it do not change.
#[cfg(target_os = "linux")]
mod crash_report {
    use std::ffi::{c_int, c_void};

    unsafe extern "C" {
        fn backtrace(buffer: *mut *mut c_void, size: c_int) -> c_int;
        fn backtrace_symbols_fd(buffer: *const *mut c_void, size: c_int, fd: c_int);
    }

    const SIGNALS: [c_int; 4] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGFPE];

    /// Install the handler for the fatal signals. Call it before SpiderMonkey starts: its wasm trap
    /// handler (WasmSignalHandlers.cpp) passes a fault outside wasm code to the handler it found.
    pub fn install() {
        unsafe {
            // the first backtrace loads libgcc_s, which allocates: done here, not in the handler
            let mut frames = [std::ptr::null_mut::<c_void>(); 4];
            backtrace(frames.as_mut_ptr(), frames.len() as c_int);
            for sig in SIGNALS {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = handler as *const () as usize;
                // (SA_ONSTACK: Rust's std gives each thread an alternate stack, for a stack overflow)
                action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(sig, &action, std::ptr::null_mut());
            }
        }
    }

    /// Write the report with write(2) only (no allocation, no locks), then die of `sig`.
    extern "C" fn handler(sig: c_int, info: *mut libc::siginfo_t, _context: *mut c_void) {
        unsafe {
            let mut line = Line::new();
            line.text(b"realsite: fatal signal ");
            line.decimal(sig as u64);
            line.text(b" (code ");
            let code = (*info).si_code;
            if code < 0 {
                line.text(b"-");
            }
            line.decimal(code.unsigned_abs() as u64);
            line.text(b") at address 0x");
            line.hex((*info).si_addr() as usize as u64);
            line.text(b" in thread ");
            line.decimal(libc::syscall(libc::SYS_gettid) as u64);
            line.text(b", stack:\n");
            line.write();
            let mut frames = [std::ptr::null_mut::<c_void>(); 64];
            let n = backtrace(frames.as_mut_ptr(), frames.len() as c_int);
            backtrace_symbols_fd(frames.as_ptr(), n, 2);
            // the default action, now: the fault (or the signal sent) kills the process with `sig`
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = libc::SIG_DFL;
            libc::sigaction(sig, &action, std::ptr::null_mut());
            libc::raise(sig);
        }
    }

    /// One line of the report, built on the stack.
    struct Line {
        bytes: [u8; 192],
        len: usize,
    }

    impl Line {
        fn new() -> Self {
            Line { bytes: [0; 192], len: 0 }
        }
        fn text(&mut self, text: &[u8]) {
            for &b in text {
                if self.len < self.bytes.len() {
                    self.bytes[self.len] = b;
                    self.len += 1;
                }
            }
        }
        fn digits(&mut self, mut value: u64, base: u64) {
            let mut buf = [0u8; 20];
            let mut i = buf.len();
            loop {
                i -= 1;
                buf[i] = b"0123456789abcdef"[(value % base) as usize];
                value /= base;
                if value == 0 {
                    break;
                }
            }
            self.text(&buf[i..]);
        }
        fn decimal(&mut self, value: u64) {
            self.digits(value, 10);
        }
        fn hex(&mut self, value: u64) {
            self.digits(value, 16);
        }
        fn write(&self) {
            unsafe { libc::write(2, self.bytes.as_ptr() as *const c_void, self.len) };
        }
    }
}
