// Cache Storage (window.caches and a worker's, Gecko's dom/cache), kept in the partition's SQLite
// file by origin, as Firefox keeps storage/default/<origin>/cache/. The page's side (bridge.js's
// CacheStorage and Cache) makes the checks and does the matching (ignoreSearch, ignoreMethod,
// Vary); this file only keeps the named caches and their entries, in the order they were added.
//
// A cache deleted by name loses its name but keeps its entries, as Gecko's does while a Cache object
// still refers to it ("doomed"); such caches are dropped when the store is next opened.
//
// A request: {op: "cache", call, origin, ...}:
//   keys                          -> the names, in the order they were made
//   open {name}                   -> the cache's id (made when absent)
//   has {name} / delete {name}    -> whether the name was there
//   entries {cache}               -> [{id, url, method, reqHeaders, status, statusText, type, respUrl,
//                                     redirected, respHeaders}], oldest first
//   bodies {cache, ids}           -> each entry's body as base64 (null for an unknown id)
//   put {cache, remove, add}      -> removes the entries `remove` and appends `add` (each an entry
//                                    without id, with `body` in base64), all or nothing
//   remove {cache, ids}           -> removes the entries

use base64::Engine;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::store::Store;

pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS cache_names (
       id INTEGER PRIMARY KEY AUTOINCREMENT, origin TEXT NOT NULL, name TEXT);
     CREATE UNIQUE INDEX IF NOT EXISTS cache_names_by_name ON cache_names (origin, name);
     CREATE TABLE IF NOT EXISTS cache_entries (
       id INTEGER PRIMARY KEY AUTOINCREMENT, cache INTEGER NOT NULL, meta TEXT NOT NULL, body BLOB NOT NULL);
     CREATE INDEX IF NOT EXISTS cache_entries_by_cache ON cache_entries (cache);
     DELETE FROM cache_entries WHERE cache IN (SELECT id FROM cache_names WHERE name IS NULL);
     DELETE FROM cache_names WHERE name IS NULL;";

pub fn handle(req: &Value, store: &Store) -> Result<Value, String> {
    let origin = req["origin"].as_str().ok_or("mrt-api: cache without an origin")?;
    let db = &store.conn;
    let err = |e: rusqlite::Error| format!("mrt-api: cache: {e}");
    let name = || req["name"].as_str().ok_or_else(|| "mrt-api: cache: no name".to_string());
    let named = |n: &str| -> Result<Option<i64>, String> {
        db.query_row("SELECT id FROM cache_names WHERE origin = ?1 AND name = ?2", params![origin, n], |r| r.get(0))
            .optional()
            .map_err(err)
    };
    // the cache `req.cache`, which must be this origin's (named or doomed)
    let cache = || -> Result<i64, String> {
        let id = req["cache"].as_i64().ok_or("mrt-api: cache: no cache id")?;
        let owner: Option<String> =
            db.query_row("SELECT origin FROM cache_names WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(err)?;
        match owner {
            Some(o) if o == origin => Ok(id),
            _ => Err(format!("mrt-api: cache: no cache {id} for {origin}")),
        }
    };
    let b64 = base64::engine::general_purpose::STANDARD;
    match req["call"].as_str().unwrap_or("") {
        "keys" => {
            let mut st = db.prepare_cached("SELECT name FROM cache_names WHERE origin = ?1 AND name IS NOT NULL ORDER BY id").map_err(err)?;
            let names: Vec<String> = st.query_map([origin], |r| r.get(0)).map_err(err)?.flatten().collect();
            Ok(json!(names))
        }
        "open" => {
            let n = name()?;
            if let Some(id) = named(n)? {
                return Ok(json!(id));
            }
            db.execute("INSERT INTO cache_names (origin, name) VALUES (?1, ?2)", params![origin, n]).map_err(err)?;
            Ok(json!(db.last_insert_rowid()))
        }
        "has" => Ok(json!(named(name()?)?.is_some())),
        "delete" => {
            let n = db.execute("UPDATE cache_names SET name = NULL WHERE origin = ?1 AND name = ?2", params![origin, name()?]).map_err(err)?;
            Ok(json!(n > 0))
        }
        "entries" => {
            let id = cache()?;
            let mut st = db.prepare_cached("SELECT id, meta FROM cache_entries WHERE cache = ?1 ORDER BY id").map_err(err)?;
            let rows = st.query_map([id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map_err(err)?;
            let mut out = Vec::new();
            for row in rows {
                let (entry, meta) = row.map_err(err)?;
                let mut meta: Value = serde_json::from_str(&meta).map_err(|e| format!("mrt-api: cache entry: {e}"))?;
                meta["id"] = json!(entry);
                out.push(meta);
            }
            Ok(Value::Array(out))
        }
        "bodies" => {
            let id = cache()?;
            let ids = req["ids"].as_array().cloned().unwrap_or_default();
            let mut out = Vec::new();
            for entry in ids {
                let body: Option<Vec<u8>> = db
                    .query_row("SELECT body FROM cache_entries WHERE id = ?1 AND cache = ?2", params![entry.as_i64().unwrap_or(-1), id], |r| r.get(0))
                    .optional()
                    .map_err(err)?;
                out.push(body.map(|b| json!(b64.encode(b))).unwrap_or(Value::Null));
            }
            Ok(Value::Array(out))
        }
        "put" | "remove" => {
            let id = cache()?;
            let tx = db.unchecked_transaction().map_err(err)?;
            let gone = if req["call"] == "put" { &req["remove"] } else { &req["ids"] };
            for entry in gone.as_array().map(Vec::as_slice).unwrap_or(&[]) {
                tx.execute("DELETE FROM cache_entries WHERE id = ?1 AND cache = ?2", params![entry.as_i64().unwrap_or(-1), id]).map_err(err)?;
            }
            for entry in req["add"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
                let mut meta = entry.clone();
                let body = match meta.as_object_mut().and_then(|m| m.remove("body")) {
                    Some(Value::String(s)) => b64.decode(s).map_err(|e| format!("mrt-api: cache body: {e}"))?,
                    _ => Vec::new(),
                };
                tx.execute("INSERT INTO cache_entries (cache, meta, body) VALUES (?1, ?2, ?3)", params![id, meta.to_string(), body]).map_err(err)?;
            }
            tx.commit().map_err(err)?;
            Ok(Value::Null)
        }
        call => Err(format!("mrt-api: cache: no call {call:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(store: &Store, req: Value) -> Value {
        handle(&req, store).unwrap()
    }

    // names in order, an entry kept across a reopen of the file, a deleted name's cache still usable
    // until the file is opened again
    #[test]
    fn caches_persist_and_doomed_caches_go() {
        let dir = std::env::temp_dir().join(format!("mrt-api-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let o = "https://a.test";
        let entry = json!({"url": "https://a.test/x", "method": "GET", "status": 200, "body": "aGk="});
        let (a, b);
        {
            let store = Store::open(&dir, "https://a.test", "https://a.test", false, None).unwrap();
            a = call(&store, json!({"call": "open", "origin": o, "name": "a"}));
            b = call(&store, json!({"call": "open", "origin": o, "name": "b"}));
            assert_eq!(call(&store, json!({"call": "open", "origin": o, "name": "a"})), a);
            assert_eq!(call(&store, json!({"call": "keys", "origin": o})), json!(["a", "b"]));
            assert_eq!(call(&store, json!({"call": "keys", "origin": "https://other.a.test"})), json!([]));
            call(&store, json!({"call": "put", "origin": o, "cache": a, "add": [entry]}));
            call(&store, json!({"call": "put", "origin": o, "cache": b, "add": [entry]}));
            assert!(handle(&json!({"call": "entries", "origin": "https://other.a.test", "cache": a}), &store).is_err());
            assert_eq!(call(&store, json!({"call": "delete", "origin": o, "name": "b"})), json!(true));
            assert_eq!(call(&store, json!({"call": "has", "origin": o, "name": "b"})), json!(false));
            assert_eq!(call(&store, json!({"call": "entries", "origin": o, "cache": b})).as_array().unwrap().len(), 1);
        }
        let store = Store::open(&dir, "https://a.test", "https://a.test", false, None).unwrap();
        let entries = call(&store, json!({"call": "entries", "origin": o, "cache": a}));
        assert_eq!(entries[0]["url"], "https://a.test/x");
        assert_eq!(call(&store, json!({"call": "bodies", "origin": o, "cache": a, "ids": [entries[0]["id"]]})), json!(["aGk="]));
        assert!(handle(&json!({"call": "entries", "origin": o, "cache": b}), &store).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
