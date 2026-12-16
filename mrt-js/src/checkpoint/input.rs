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
    let file = std::fs::File::open(path).map_err(|_| Error::Rejected("open failed"))?;
    #[cfg(target_os = "linux")]
    if arm != Arm::Buffered {
        match Mapping::new(&file, arm == Arm::MappedFail)? {
            Some(Some(mapping)) => return Ok(Input::Mapped(mapping)),
            // an empty file: no mapping, the same empty input the buffered read gives
            Some(None) => return Ok(Input::Buffered(Vec::new())),
            None => return buffered(file).map(Input::Fallback),
        }
    }
    let _ = arm;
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
}

#[cfg(target_os = "linux")]
impl Mapping {
    /// Map `file`. `Ok(None)` when it cannot be (not a regular file, the mapping failed, or `fail`),
    /// for the caller to read it instead; `Ok(Some(None))` for an empty file; `image too large`
    /// past [`MAX_IMAGE_BYTES`], before any mapping.
    fn new(file: &std::fs::File, fail: bool) -> Result<Option<Option<Mapping>>, Error> {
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
        Ok(Some(Some(Mapping { ptr, len, file, stat })))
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
        // SAFETY: the mapping made in `new`, unmapped once.
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}
