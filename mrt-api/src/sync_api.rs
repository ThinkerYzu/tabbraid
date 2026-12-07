//! The synchronous API calls a page makes, served the same way on both transports: the stdin pipe
//! the launcher forwards calls on, and a document's direct channel (direct_fetch.rs, task ba430).
//!
//! A call here answers from the stores alone and never waits on the network, so its caller holds
//! the stores lock only for the call. `document.cookie` is the first; localStorage, permissions,
//! Web Crypto and IndexedDB are to join it (tasks fe183, 6a3e0, 4ea38, 9a797).
use serde_json::Value;

use crate::{cookie, store::Stores};

/// The ops `call` serves.
pub const OPS: &[&str] = &["cookie"];

/// The answer to `req` for the partition its `site`, `top` and `ancestor` name, or None when its op
/// is not one of `OPS`. The caller has made the request lossy and drained the WebSocket handshake
/// cookies into `stores` (ws.rs take_cookies), as for any request.
pub fn call(req: &Value, stores: &mut Stores) -> Option<Result<Value, String>> {
    let field = |k: &str| req[k].as_str().unwrap_or("");
    let ancestor = req["ancestor"].as_bool().unwrap_or(false);
    match req["op"].as_str()? {
        "cookie" => Some(stores.get(field("site"), field("top"), ancestor).and_then(|s| cookie::handle(req, s))),
        _ => None,
    }
}
