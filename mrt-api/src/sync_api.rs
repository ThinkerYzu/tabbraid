//! The synchronous API calls a page makes, served the same way on both transports: the stdin pipe
//! the launcher forwards calls on, and a document's direct channel (direct_fetch.rs, task ba430).
//!
//! A call here answers from the process's own state and never waits on the network, so its caller
//! holds a lock only for the call: `document.cookie` the stores, Web Crypto its partition's keys
//! (task 4ea38), localStorage the stores (task fe183). Permissions and IndexedDB are to join them
//! (tasks 6a3e0, 9a797).
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::{cookie, crypto, storage, store::Stores};

/// The ops `call` serves.
pub const OPS: &[&str] = &["cookie", "crypto", "storage"];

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

/// The answer to `req` for the partition its `site`, `top` and `ancestor` name, or None when its op
/// is not one of `OPS`. The caller has made the request lossy (all but `storage`, whose lone
/// surrogates localStorage keeps) and drained the WebSocket handshake cookies into `stores` (ws.rs
/// take_cookies), as for any request, and holds neither lock. Crypto keys are by site and
/// top-level site alone, as they were before this table was shared.
pub fn call(req: &Value, stores: &Mutex<Stores>, keys: &CryptoKeys) -> Option<Result<Value, String>> {
    let field = |k: &str| req[k].as_str().unwrap_or("");
    let ancestor = req["ancestor"].as_bool().unwrap_or(false);
    match req["op"].as_str()? {
        "cookie" => Some(stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| cookie::handle(req, s))),
        "storage" => Some(stores.lock().unwrap().get(field("site"), field("top"), ancestor).and_then(|s| storage::handle(req, s))),
        "crypto" => Some(crypto::handle(req, &mut keys.of(field("site"), field("top")).lock().unwrap())),
        _ => None,
    }
}
