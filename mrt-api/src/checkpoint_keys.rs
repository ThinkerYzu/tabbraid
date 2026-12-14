// The protected key store for persistent page checkpoints (task 7cf87; mrt-js src/checkpoint): the
// material of the Web Crypto keys a saved page holds, kept in the profile's partition store instead
// of the page image. An image carries only each key's handle, an opaque random name; restoring the
// page takes the material back from here. A key is filed under its partition (this store's file:
// site, top-level site, foreign-ancestor bit) and its origin, so a page of another partition or
// origin cannot take it even with the handle, and the image on disk never holds a non-extractable
// key's material. The store is on disk, so a key outlives the API process and the runtime that
// saved it.
//
// A request: {op: "checkpointKeys", call, origin, ...}
//   keep {materials: [JWK...]}: files each material under a new handle; {handles: [...]}
//   take {handles: [...]}: {materials: [...]} in the same order, or {missing: [handles]} when one is
//     not this origin's in this partition (another partition's, dropped, never kept)
//   drop {handles: [...]}: forgets them, as an embedder does with the image they belong to; null

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::store::Store;

/// The most keys one call names, and the largest material: the bounds of the image's key records.
pub const MAX_KEYS: usize = 4096;
pub const MAX_MATERIAL_BYTES: usize = 64 * 1024;

fn new_handle() -> String {
    crate::prims::random(16).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn handle(req: &Value, store: &Store) -> Result<Value, String> {
    let origin = req.get("origin").and_then(Value::as_str).filter(|o| !o.is_empty()).ok_or("mrt-api: checkpointKeys without an origin")?;
    let db = &store.conn;
    let err = |e: rusqlite::Error| format!("mrt-api: checkpointKeys: {e}");
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS checkpoint_keys (handle TEXT PRIMARY KEY, origin TEXT NOT NULL, material TEXT NOT NULL)",
    )
    .map_err(err)?;
    let list = |name: &str| -> Result<Vec<Value>, String> {
        let items = req.get(name).and_then(Value::as_array).ok_or(format!("mrt-api: checkpointKeys without {name}"))?;
        if items.len() > MAX_KEYS {
            return Err(format!("mrt-api: checkpointKeys: more than {MAX_KEYS} {name}"));
        }
        Ok(items.clone())
    };
    let handles = || -> Result<Vec<String>, String> {
        list("handles")?.into_iter().map(|h| h.as_str().map(str::to_string).ok_or("mrt-api: checkpointKeys: a handle is not a string".to_string())).collect()
    };
    match req.get("call").and_then(Value::as_str).unwrap_or("") {
        "keep" => {
            let materials = list("materials")?;
            let mut out = Vec::with_capacity(materials.len());
            for material in materials {
                if !material.is_object() {
                    return Err("mrt-api: checkpointKeys: a material is not a JWK".into());
                }
                let text = material.to_string();
                if text.len() > MAX_MATERIAL_BYTES {
                    return Err("mrt-api: checkpointKeys: material too large".into());
                }
                let handle = new_handle();
                db.execute("INSERT INTO checkpoint_keys (handle, origin, material) VALUES (?1, ?2, ?3)", params![handle, origin, text])
                    .map_err(err)?;
                out.push(handle);
            }
            Ok(json!({ "handles": out }))
        }
        "take" => {
            let mut materials = vec![];
            let mut missing = vec![];
            for handle in handles()? {
                let row: Option<String> = db
                    .query_row("SELECT material FROM checkpoint_keys WHERE handle = ?1 AND origin = ?2", params![handle, origin], |r| r.get(0))
                    .optional()
                    .map_err(err)?;
                match row.and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
                    Some(material) => materials.push(material),
                    None => missing.push(handle),
                }
            }
            Ok(if missing.is_empty() { json!({ "materials": materials }) } else { json!({ "missing": missing }) })
        }
        "drop" => {
            for handle in handles()? {
                db.execute("DELETE FROM checkpoint_keys WHERE handle = ?1 AND origin = ?2", params![handle, origin]).map_err(err)?;
            }
            Ok(Value::Null)
        }
        call => Err(format!("mrt-api: checkpointKeys: no call {call:?}")),
    }
}

#[cfg(test)]
mod tests {
    use crate::store::Stores;
    use serde_json::{Value, json};

    fn dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mrt-api-checkpoint-keys-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A call in the partition (`site`, `top`) of a process whose stores are in `dir`.
    fn call(dir: &std::path::Path, site: &str, top: &str, req: Value) -> Value {
        let mut stores = Stores::default();
        stores.open_in(dir, site, top, false);
        super::handle(&req, stores.get(site, top, false).unwrap()).unwrap()
    }

    #[test]
    fn keys_outlive_the_process_and_stay_in_their_partition_and_origin() {
        let dir = dir("partition");
        let (site, other) = ("https://a.test", "https://b.test");
        let jwk = json!({ "kty": "oct", "k": "AAAAAAAAAAAAAAAAAAAAAA", "ext": true });
        let kept = call(&dir, site, site, json!({ "call": "keep", "origin": "https://a.test", "materials": [jwk] }));
        let handle = kept["handles"][0].as_str().unwrap().to_string();
        assert_eq!(handle.len(), 32);
        // each call opens the stores afresh, as a restarted API process does
        let take = json!({ "call": "take", "origin": "https://a.test", "handles": [handle] });
        assert_eq!(call(&dir, site, site, take.clone()), json!({ "materials": [jwk] }));
        // the same site under another top-level site: another partition, another file
        assert_eq!(call(&dir, site, other, take.clone()), json!({ "missing": [handle] }));
        // another origin of the same partition
        let sub = json!({ "call": "take", "origin": "https://sub.a.test", "handles": [handle] });
        assert_eq!(call(&dir, site, site, sub), json!({ "missing": [handle] }));
        // repeated restores take it again; drop forgets it
        assert_eq!(call(&dir, site, site, take.clone()), json!({ "materials": [jwk] }));
        call(&dir, site, site, json!({ "call": "drop", "origin": "https://a.test", "handles": [handle] }));
        assert_eq!(call(&dir, site, site, take), json!({ "missing": [handle] }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_what_it_cannot_file() {
        let dir = dir("refuse");
        let site = "https://a.test";
        let mut stores = Stores::default();
        stores.open_in(&dir, site, site, false);
        let store = stores.get(site, site, false).unwrap();
        assert!(super::handle(&json!({ "call": "keep", "materials": [{}] }), store).is_err());
        assert!(super::handle(&json!({ "call": "keep", "origin": site, "materials": ["raw"] }), store).is_err());
        let big = json!({ "kty": "oct", "k": "A".repeat(super::MAX_MATERIAL_BYTES) });
        assert!(super::handle(&json!({ "call": "keep", "origin": site, "materials": [big] }), store).is_err());
        assert!(super::handle(&json!({ "call": "take", "origin": site, "handles": [1] }), store).is_err());
        assert!(super::handle(&json!({ "call": "other", "origin": site }), store).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
