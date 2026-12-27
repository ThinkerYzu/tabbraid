//! The synchronous API calls a page makes, served the same way on both transports: the stdin pipe
//! the launcher forwards calls on, and a document's direct channel (direct_fetch.rs, task ba430).
//!
//! A call here answers from the process's own state and never waits on the network, so its caller
//! holds a lock only for the call: `document.cookie` the stores, Web Crypto its partition's keys
//! (task 4ea38), localStorage the stores (task fe183), IndexedDB the stores and then the database
//! table (task 9a797), permissions the stores (task 6a3e0), the checkpoint key store the stores (task 7cf87): a permissions call may copy the
//! profile's permissions.sqlite to a temporary file named by the process alone (permissions.rs
//! seed), so its calls must not run at once, which the stores lock gives.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::{cache, checkpoint_keys, cookie, crypto, idb, permissions, storage, store::Stores};

/// The ops `call` serves.
pub const OPS: &[&str] = &["cookie", "crypto", "storage", "idb", "permissions", "checkpointKeys", "cache"];

/// Whether `op`'s requests keep a lone surrogate: localStorage and IndexedDB store strings as the
/// page gave them; the others see U+FFFD (surrogates::make_lossy), on both transports.
pub fn keeps_surrogates(op: &Value) -> bool {
    matches!(op.as_str(), Some("storage" | "idb"))
}

/// The Web Crypto keys of each partition (a site, under one top-level site), by the runtime's ids:
/// one table for both transports, so a key imported on one is used on the other. A partition's keys
/// have a lock of their own: a slow operation (an RSA key's generation) holds no other partition,
/// and never the stores.
#[derive(Clone, Default)]
pub struct CryptoKeys(Arc<Mutex<HashMap<(String, String), Arc<Mutex<crypto::Keys>>>>>);

impl CryptoKeys {
    fn of(&self, site: &str, top: &str) -> Arc<Mutex<crypto::Keys>> {
        self.0.lock().unwrap().entry((site.to_string(), top.to_string())).or_default().clone()
    }
}

/// The IndexedDB state of each origin in each partition (its site, top-level site and
/// foreign-ancestor bit): the open connections, transactions, their queued requests and the
/// versionchange events not yet taken by their client (idb.rs State). One table for both
/// transports, so a transaction a window began on one route is the same transaction on the other,
/// and an upgrade on one waits for the connections opened on the other. Locked after the stores:
/// every call reads the partition's SQLite store.
#[derive(Clone, Default)]
pub struct Databases(Arc<Mutex<HashMap<(String, String, bool, String), idb::State>>>);

/// The state the synchronous calls share between the transports.
#[derive(Clone, Default)]
pub struct SyncState {
    pub keys: CryptoKeys,
    pub databases: Databases,
}

impl SyncState {
    /// The direct channel `channel` ended: its window or worker ended, or its whole runtime was
    /// killed and could send no `release` (task a3732feb). The IndexedDB clients whose last call came
    /// over it are released, as when a window goes (idb.rs `release`); otherwise their connections
    /// would block other windows' upgrades for ever. A client that has called over another route
    /// since then still lives, its channel only broke, and keeps what it has. The caller holds no lock.
    pub fn disconnect(&self, channel: &str, stores: &Mutex<Stores>) {
        let mut stores = stores.lock().unwrap();
        for ((site, top, ancestor, origin), state) in self.databases.0.lock().unwrap().iter_mut() {
            for client in state.clients_of(channel) {
                let req = json!({"op": "idb", "call": "release", "site": site, "top": top, "origin": origin, "client": client});
                if let Err(e) = stores.get(site, top, *ancestor).and_then(|s| state.handle(&req, s)) {
                    eprintln!("mrt-api: IndexedDB release of {origin}: {e}");
                }
            }
        }
    }
}

/// The answer to `req` for the partition its `site`, `top` and `ancestor` name, or None when its op
/// is not one of `OPS`. (`ancestor`: a window of the top-level site's site with another site's frame
/// above it, as the driver passes it on; Gecko's partition key with the foreign-ancestor bit.) The caller has made the request lossy (unless `keeps_surrogates`) and
/// drained the WebSocket handshake cookies into `stores` (ws.rs take_cookies), as for any request,
/// and holds no lock. Crypto keys are by site and top-level site alone, as they were before this
/// table was shared. Objects in the answer are sorted, as serde_json gave them before, but for
/// IndexedDB's: its clone graphs keep the page's property order.
pub fn call(req: &Value, stores: &Mutex<Stores>, state: &SyncState) -> Option<Result<Value, String>> {
    let field = |k: &str| req[k].as_str().unwrap_or("");
    let ancestor = req["ancestor"].as_bool().unwrap_or(false);
    let op = req["op"].as_str()?;
    let reply = match op {
        "cookie" => stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| cookie::handle(req, s)),
        "storage" => stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| storage::handle(req, s)),
        // Cache Storage (task 33941), by origin in the partition's file
        "cache" => stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| cache::handle(req, s)),
        "permissions" => stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| permissions::handle(req, s)),
        // the protected key store of persistent page checkpoints (task 7cf87), in the partition's file
        "checkpointKeys" => stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| checkpoint_keys::handle(req, s)),
        "crypto" => crypto::handle(req, &mut state.keys.of(field("site"), field("top")).lock().unwrap()),
        "idb" => {
            let mut stores = stores.lock().unwrap();
            stores.get(field("site"), field("top"), ancestor).and_then(|s| {
                let key = (field("site").to_string(), field("top").to_string(), ancestor, field("origin").to_string());
                state.databases.0.lock().unwrap().entry(key).or_default().handle(req, s)
            })
        }
        _ => return None,
    };
    Some(reply.map(|mut value| {
        if op != "idb" {
            value.sort_all_objects();
        }
        value
    }))
}
