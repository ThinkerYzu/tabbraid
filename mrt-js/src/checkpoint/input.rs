//! (task f65c5) How [`super::restore`] reads a published image: into a buffer (the default), or,
//! opt-in on Linux with `MRT_CHECKPOINT_INPUT=mmap`, through a read-only private mapping of the file.
//!
//! Both arms give the decoder the same bytes as one `&[u8]`; every check after the read is the same.
//! The mapped arm moves the cost of reading the file from the read itself (`open_read`) to the
//! first access to each page of the mapping: the digest check (`open_digest`), which reads every
//! byte in order.
//!
//! The image's lifetime: a save publishes by renaming a whole new file over the path (`publish`),
//! never by writing into the published one. A mapping holds the file it was made from, so a save
//! that publishes while a restore reads still leaves the restore the image it opened, whole. A
//! writer that changes the published file in place is not supported: bytes could change after the
//! digest check, which [`Input::changed`] catches afterwards by the file's identity, size and
//! times; and one that truncates it would fault the reader (SIGBUS) on the pages past the new end.
//!
//! (task bde1e) Opt-in with `MRT_CHECKPOINT_WARMUP=thread`, chosen apart from the input arm: a
//! mapping starts a thread that reads one byte of each page of the file, in order, while the restore
//! thread goes on to the digest check without waiting for it. The two race over the pages; each
//! page is read from the file once, by whichever gets there first. [`Mapping`]'s drop stops the
//! thread and joins it before unmapping, so the thread never reads past the mapping's life.

use super::{Error, MAX_IMAGE_BYTES};
use std::io::Read;
use std::path::Path;

/// Which way to read an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// Read the whole file into a buffer.
    Buffered,
    /// Map the file read-only and private; fall back to [`Arm::Buffered`] when it cannot be mapped.
    Mapped,
    /// A test fault: as [`Arm::Mapped`], but the mapping fails, so the read falls back.
    MappedFail,
}

impl Arm {
    /// The arm `MRT_CHECKPOINT_INPUT` selects: `mmap` (Linux only), `mmap-fail` (a test fault), or
    /// the buffered read for anything else and when unset.
    pub fn from_env() -> Arm {
        match std::env::var("MRT_CHECKPOINT_INPUT").as_deref() {
            Ok("mmap") if cfg!(target_os = "linux") => Arm::Mapped,
            Ok("mmap-fail") if cfg!(target_os = "linux") => Arm::MappedFail,
            _ => Arm::Buffered,
        }
    }
}

/// (task bde1e) Whether a mapped image's pages are read ahead on a thread of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warmup {
    Off,
    Thread,
}

impl Warmup {
    /// The warmup `MRT_CHECKPOINT_WARMUP` selects: `thread` (Linux only), or none for anything else
    /// and when unset. Only a mapping is warmed: with a buffered read it does nothing.
    pub fn from_env() -> Warmup {
        match std::env::var("MRT_CHECKPOINT_WARMUP").as_deref() {
            Ok("thread") if cfg!(target_os = "linux") => Warmup::Thread,
            _ => Warmup::Off,
        }
    }
}

/// (task bde1e) What a warmup thread did, read once it has stopped. Times are milliseconds since
/// the file was mapped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Warm {
    /// Pages read, one byte each, from the first.
    pub pages: usize,
    /// The mapping's pages: what `pages` is when the thread ran to the end.
    pub total: usize,
    /// When the thread read its first page.
    pub start_ms: f64,
    /// When it stopped: after the last page, or when it was told to stop.
    pub end_ms: f64,
    /// How long the restore thread waited for it to stop when releasing the mapping.
    pub wait_ms: f64,
    /// (task 44c63) The thread's own page faults while it read, minor and major (from the page
    /// cache, and from the disk), as [`thread_faults`] counts them.
    pub faults: (u64, u64),
}

/// (task 44c63) The calling thread's page faults so far, (minor, major), from
/// `getrusage(RUSAGE_THREAD)`; (0, 0) where that is not available. A major fault waited for the
/// disk; a minor one found the page in memory (the page cache, or a page the thread made).
pub fn thread_faults() -> (u64, u64) {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: getrusage writes one rusage into the zeroed struct it is given.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_THREAD, &mut usage) } == 0 {
            return (usage.ru_minflt as u64, usage.ru_majflt as u64);
        }
    }
    (0, 0)
}

/// An image's bytes, as read.
pub enum Input {
    Buffered(Vec<u8>),
    /// Read by the buffered arm after the mapped one could not map the file.
    Fallback(Vec<u8>),
    #[cfg(target_os = "linux")]
    Mapped(Mapping),
}

impl Input {
    /// How the bytes were read, as the restore's phase list records it (`open_input`): 0 buffered,
    /// 1 mapped, 2 buffered after a failed mapping.
    pub fn kind(&self) -> u8 {
        match self {
            Input::Buffered(_) => 0,
            #[cfg(target_os = "linux")]
            Input::Mapped(_) => 1,
            Input::Fallback(_) => 2,
        }
    }

    /// Whether the mapped file changed in place since it was mapped: its size or modification time
    /// (not its status-change time, which a save publishing over it changes by unlinking it). False
    /// for a buffer, whose bytes are the process's own.
    pub fn changed(&self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Input::Mapped(m) => stat(&m.file).is_none_or(|now| now != m.stat),
            _ => false,
        }
    }
}

impl Input {
    /// (task bde1e) Whether a warmup thread runs over these bytes (only a mapping's can).
    pub fn warming(&self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Input::Mapped(m) => m.warmer.is_some(),
            _ => false,
        }
    }

    /// (task bde1e) Stop a warmup thread, wait for it and say what it did; None when there was
    /// none. The bytes stay mapped until the input is dropped.
    pub fn stop_warmup(&mut self) -> Option<Warm> {
        match self {
            #[cfg(target_os = "linux")]
            Input::Mapped(m) => m.stop_warmup(),
            _ => None,
        }
    }
}

impl std::ops::Deref for Input {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Input::Buffered(bytes) | Input::Fallback(bytes) => bytes,
            #[cfg(target_os = "linux")]
            Input::Mapped(m) => m.bytes(),
        }
    }
}

/// Read the image at `path` with `arm`: at most [`MAX_IMAGE_BYTES`], refused as `image too large`
/// past that, `open failed` or `read failed` as the file allows.
pub fn read(path: &Path, arm: Arm) -> Result<Input, Error> {
    read_with(path, arm, Warmup::Off)
}

/// (task bde1e) [`read`], and with [`Warmup::Thread`] a mapping's pages read ahead on a thread.
pub fn read_with(path: &Path, arm: Arm, warmup: Warmup) -> Result<Input, Error> {
    let file = std::fs::File::open(path).map_err(|_| Error::Rejected("open failed"))?;
    #[cfg(target_os = "linux")]
    if arm != Arm::Buffered {
        match Mapping::new(&file, arm == Arm::MappedFail, warmup)? {
            Some(Some(mapping)) => return Ok(Input::Mapped(mapping)),
            // an empty file: no mapping, the same empty input the buffered read gives
            Some(None) => return Ok(Input::Buffered(Vec::new())),
            None => return buffered(file).map(Input::Fallback),
        }
    }
    let _ = (arm, warmup);
    buffered(file).map(Input::Buffered)
}

/// The buffered read, as `open` did it before task f65c5.
fn buffered(file: std::fs::File) -> Result<Vec<u8>, Error> {
    let mut input = Vec::new();
    file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut input).map_err(|_| Error::Rejected("read failed"))?;
    if input.len() as u64 > MAX_IMAGE_BYTES {
        return Err(Error::Rejected("image too large"));
    }
    Ok(input)
}

/// What [`Input::changed`] compares: device, inode, size and modification time in nanoseconds.
#[cfg(target_os = "linux")]
type Stat = (u64, u64, u64, i128);

#[cfg(target_os = "linux")]
fn stat(file: &std::fs::File) -> Option<Stat> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().ok()?;
    let ns = |s: i64, n: i64| s as i128 * 1_000_000_000 + n as i128;
    Some((m.dev(), m.ino(), m.size(), ns(m.mtime(), m.mtime_nsec())))
}

/// A read-only private mapping of a whole image file, unmapped when dropped. The file stays open
/// for [`Input::changed`].
#[cfg(target_os = "linux")]
pub struct Mapping {
    ptr: *mut libc::c_void,
    len: usize,
    file: std::fs::File,
    stat: Stat,
    /// (task bde1e) The warmup thread reading the pages, until it is stopped and joined.
    warmer: Option<Warmer>,
}

/// (task bde1e) A warmup thread and what it shares with the mapping's owner.
#[cfg(target_os = "linux")]
struct Warmer {
    thread: std::thread::JoinHandle<()>,
    shared: std::sync::Arc<WarmShared>,
    total: usize,
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct WarmShared {
    /// Set by the owner: read no further page.
    stop: std::sync::atomic::AtomicBool,
    pages: std::sync::atomic::AtomicUsize,
    /// Nanoseconds from the mapping to the first page read, and to the thread's end.
    start_ns: std::sync::atomic::AtomicU64,
    end_ns: std::sync::atomic::AtomicU64,
    /// (task 44c63) The thread's minor and major page faults over its reads.
    minflt: std::sync::atomic::AtomicU64,
    majflt: std::sync::atomic::AtomicU64,
}

/// (task bde1e) The mapping's address, for the warmup thread to read through. The thread is
/// joined before the mapping is unmapped, so the address stays readable while it runs.
#[cfg(target_os = "linux")]
struct Pages(*const u8, usize);
#[cfg(target_os = "linux")]
// SAFETY: read only, through volatile loads, while the owning Mapping keeps the range mapped.
unsafe impl Send for Pages {}

/// (task bde1e) The OS page size: the stride of the warmup's reads.
#[cfg(target_os = "linux")]
fn page_bytes() -> usize {
    // SAFETY: sysconf has no preconditions.
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if n > 0 { n as usize } else { 4096 }
}

/// (task bde1e) Where the warmup reads in `len` bytes of `page`-byte pages: the first byte of each,
/// lowest first; the last is in the final page, whole or not.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn page_starts(len: usize, page: usize) -> impl Iterator<Item = usize> {
    (0..len).step_by(page)
}

/// (task bde1e) Start a thread that reads the first byte of each page of `len` bytes at `ptr`,
/// lowest first and the final partial page included, until it ends or is told to stop. None when
/// the thread cannot be made (the restore goes on without it).
#[cfg(target_os = "linux")]
fn warm(ptr: *const u8, len: usize, mapped: std::time::Instant) -> Option<Warmer> {
    use std::sync::atomic::Ordering::Relaxed;
    let page = page_bytes();
    let total = len.div_ceil(page);
    let shared = std::sync::Arc::new(WarmShared::default());
    let theirs = shared.clone();
    let pages = Pages(ptr, len);
    let thread = std::thread::Builder::new()
        .name("checkpoint-warm".into())
        .spawn(move || {
            let pages = pages;
            let since = |t: std::time::Instant| t.duration_since(mapped).as_nanos() as u64;
            theirs.start_ns.store(since(std::time::Instant::now()), Relaxed);
            let before = thread_faults();
            for at in page_starts(pages.1, page) {
                if theirs.stop.load(Relaxed) {
                    break;
                }
                // SAFETY: `at` < len, inside the mapping, which outlives this thread (see Pages).
                // A volatile load: a real read of the page, not one the compiler may drop.
                unsafe { std::ptr::read_volatile(pages.0.add(at)) };
                theirs.pages.fetch_add(1, Relaxed);
            }
            let after = thread_faults();
            theirs.minflt.store(after.0 - before.0, Relaxed);
            theirs.majflt.store(after.1 - before.1, Relaxed);
            theirs.end_ns.store(since(std::time::Instant::now()), Relaxed);
        })
        .ok()?;
    Some(Warmer { thread, shared, total })
}

#[cfg(target_os = "linux")]
impl Mapping {
    /// Map `file`. `Ok(None)` when it cannot be (not a regular file, the mapping failed, or `fail`),
    /// for the caller to read it instead; `Ok(Some(None))` for an empty file; `image too large`
    /// past [`MAX_IMAGE_BYTES`], before any mapping.
    /// (task bde1e) With [`Warmup::Thread`], the warmup thread starts as soon as the file is mapped.
    fn new(file: &std::fs::File, fail: bool, warmup: Warmup) -> Result<Option<Option<Mapping>>, Error> {
        use std::os::fd::AsRawFd;
        let Ok(meta) = file.metadata() else { return Ok(None) };
        if !meta.file_type().is_file() {
            return Ok(None);
        }
        if meta.len() > MAX_IMAGE_BYTES {
            return Err(Error::Rejected("image too large"));
        }
        if meta.len() == 0 {
            return Ok(Some(None));
        }
        let Some(stat) = stat(file) else { return Ok(None) };
        let Ok(file) = file.try_clone() else { return Ok(None) };
        let len = meta.len() as usize;
        if fail {
            return Ok(None);
        }
        // SAFETY: a new mapping at an address the kernel picks; nothing else refers to it.
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, file.as_raw_fd(), 0) };
        if ptr == libc::MAP_FAILED {
            return Ok(None);
        }
        let warmer = match warmup {
            Warmup::Thread => warm(ptr as *const u8, len, std::time::Instant::now()),
            Warmup::Off => None,
        };
        Ok(Some(Some(Mapping { ptr, len, file, stat, warmer })))
    }

    /// (task bde1e) See [`Input::stop_warmup`].
    fn stop_warmup(&mut self) -> Option<Warm> {
        use std::sync::atomic::Ordering::Relaxed;
        let warmer = self.warmer.take()?;
        let asked = std::time::Instant::now();
        warmer.shared.stop.store(true, Relaxed);
        // (a thread that panicked read no further: what it counted stands)
        let _ = warmer.thread.join();
        let wait_ms = asked.elapsed().as_secs_f64() * 1000.0;
        let ms = |ns: &std::sync::atomic::AtomicU64| ns.load(Relaxed) as f64 / 1e6;
        Some(Warm {
            pages: warmer.shared.pages.load(Relaxed),
            total: warmer.total,
            start_ms: ms(&warmer.shared.start_ns),
            end_ms: ms(&warmer.shared.end_ns),
            wait_ms,
            faults: (warmer.shared.minflt.load(Relaxed), warmer.shared.majflt.load(Relaxed)),
        })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: `len` readable bytes mapped at `ptr` until drop. A file changed in place under the
        // mapping is outside the module's contract (see the module's comment).
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) }
    }
}

#[cfg(target_os = "linux")]
impl Drop for Mapping {
    fn drop(&mut self) {
        // (task bde1e) the warmup thread reads the mapping: stopped and joined before it goes
        self.stop_warmup();
        // SAFETY: the mapping made in `new`, unmapped once.
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

#[cfg(test)]
mod tests {
    use super::page_starts;

    /// (task bde1e) One read per page, in order, a partial final page included, none past the end.
    #[test]
    fn warmup_reads_each_page_once() {
        let page = 4096;
        for len in [1, page - 1, page, page + 1, 5 * page + 123, 6 * page] {
            let starts: Vec<usize> = page_starts(len, page).collect();
            assert_eq!(starts.len(), len.div_ceil(page), "{len}");
            assert!(starts.iter().enumerate().all(|(i, &at)| at == i * page && at < len), "{len}: {starts:?}");
        }
        assert_eq!(page_starts(0, page).count(), 0);
    }
}
