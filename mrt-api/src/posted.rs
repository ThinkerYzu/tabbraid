// The answers to forms posted by a navigation (GAPS B526), kept for a Back to the document each made:
// Gecko finds such a document in its HTTP cache, by the POST's key in the session history entry, and
// never sends the POST again by itself (nsDocShell::DoURILoad, LOAD_ONLY_FROM_CACHE).
//
// Each is a file of API_POSTED, a folder of one run of the driver, which empties it. Its name is a
// random id, which the fetch's reply carries as `postedAnswer`. A later navigation request with that
// `postedAnswer` gets the kept reply, without the network, or the error NOT_KEPT. An answer sent with
// Cache-Control: no-store gets an id and no file.
//
// Without API_POSTED nothing is kept and no reply has an id.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::{Value, json};

pub const NOT_KEPT: &str = "mrt-api: the form's answer was not kept";
/// How many answers, and how many bytes of them, are kept: the oldest go first.
const MAX_FILES: usize = 128;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

fn folder() -> Option<PathBuf> {
    std::env::var_os("API_POSTED").filter(|p| !p.is_empty()).map(PathBuf::from)
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or("")
}

/// Whom an answer is for: a frame's under its page's top-level site, or a top-level document's.
fn scope(req: &Value) -> Value {
    if req["frame"] == true { req["top"].clone() } else { Value::Null }
}

/// Keeps `reply`, the answer to navigation `req`'s POST, and gives it its id.
pub fn keep(req: &Value, reply: &mut Value) {
    if let Some(dir) = folder() {
        keep_in(&dir, req, reply);
    }
}

/// The kept answer with the id `id` for navigation `req`, at the URL asked for.
pub fn kept(req: &Value, id: &str) -> Result<Value, String> {
    kept_in(&folder().ok_or(NOT_KEPT)?, req, id)
}

fn keep_in(dir: &Path, req: &Value, reply: &mut Value) {
    let id = format!("{:032x}", rand::random::<u128>());
    reply["postedAnswer"] = json!(id);
    let no_store = reply["headers"].as_array().into_iter().flatten().any(|h| {
        h[0].as_str().is_some_and(|k| k.eq_ignore_ascii_case("cache-control"))
            && h[1].as_str().unwrap_or("").split(',').any(|part| part.trim().eq_ignore_ascii_case("no-store"))
    });
    if no_store {
        return;
    }
    let mut answer = reply.clone();
    answer["took"] = json!(0);
    let text = json!({"url": without_fragment(reply["url"].as_str().unwrap_or("")), "scope": scope(req), "reply": answer}).to_string();
    // (one that cannot be written is one that was not kept)
    if let Err(e) = write(dir, &id, text.as_bytes()) {
        eprintln!("mrt-api: a form's answer was not kept: {e}");
    }
    trim(dir, MAX_FILES, MAX_BYTES);
}

fn write(dir: &Path, id: &str, text: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(id))?.write_all(text)
}

fn kept_in(dir: &Path, req: &Value, id: &str) -> Result<Value, String> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(NOT_KEPT.into());
    }
    let path = dir.join(id);
    let text = std::fs::read(&path).map_err(|_| NOT_KEPT)?;
    let mut entry: Value = serde_json::from_slice(&text).map_err(|_| NOT_KEPT)?;
    let url = req["url"].as_str().unwrap_or("");
    if entry["url"].as_str() != Some(without_fragment(url)) || entry["scope"] != scope(req) {
        return Err(NOT_KEPT.into());
    }
    // (used now: the driver's clearing of earlier documents and `trim` go by this time)
    let _ = std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(SystemTime::now()));
    entry["reply"]["url"] = json!(url);
    Ok(entry["reply"].take())
}

/// Removes the oldest answers until at most `files` files and `bytes` bytes are left.
fn trim(dir: &Path, files: usize, bytes: u64) {
    let Ok(list) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<_> = list.flatten().filter_map(|f| {
        let meta = f.metadata().ok()?;
        Some((meta.modified().ok()?, meta.len(), f.path()))
    }).collect();
    all.sort_by(|a, b| b.0.cmp(&a.0));
    let mut total = 0;
    for (i, (_, size, path)) in all.iter().enumerate() {
        total += size;
        if i >= files || total > bytes {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_kept_for_their_own_document() {
        let dir = std::env::temp_dir().join(format!("mrt-posted-{:032x}", rand::random::<u128>()));
        let frame = |url: &str, top: &str| json!({"url": url, "top": top, "frame": true, "navigate": true});
        let answer = |cache: &str| json!({"url": "http://a.test/x#one", "status": 200, "took": 9, "bodyBase64": "aGk=",
            "headers": [["Cache-Control", cache]]});
        let mut reply = answer("no-cache");
        keep_in(&dir, &frame("http://a.test/post", "http://top.test"), &mut reply);
        let id = reply["postedAnswer"].as_str().unwrap().to_string();
        // the same bytes each time, at the fragment asked for
        for url in ["http://a.test/x", "http://a.test/x#two"] {
            let again = kept_in(&dir, &frame(url, "http://top.test"), &id).unwrap();
            assert_eq!((&again["url"], &again["bodyBase64"], &again["postedAnswer"], &again["took"]), (&json!(url), &json!("aGk="), &json!(id), &json!(0)));
        }
        let document = json!({"url": "http://a.test/x", "top": "http://top.test", "navigate": true});
        for (req, id) in [(frame("http://a.test/y", "http://top.test"), id.as_str()), (frame("http://a.test/x", "http://b.test"), &id),
                          (document, &id), (frame("http://a.test/x", "http://top.test"), "../x"), (frame("http://a.test/x", "http://top.test"), &"0".repeat(32))] {
            assert_eq!(kept_in(&dir, &req, id), Err(NOT_KEPT.to_string()), "{req} {id}");
        }
        // no-store: an id and no answer
        let mut reply = answer("private, No-Store");
        keep_in(&dir, &frame("http://a.test/post", "http://top.test"), &mut reply);
        assert_eq!(kept_in(&dir, &frame("http://a.test/x", "http://top.test"), reply["postedAnswer"].as_str().unwrap()), Err(NOT_KEPT.to_string()));
        // the oldest go
        for _ in 0..3 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            keep_in(&dir, &frame("http://a.test/post", "http://top.test"), &mut answer(""));
        }
        trim(&dir, 3, u64::MAX);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        assert!(!dir.join(&id).exists());
        trim(&dir, 3, 0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir(&dir).unwrap();
    }
}
