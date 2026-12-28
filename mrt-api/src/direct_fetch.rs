//! The launcher's control pipe grants access to fetch and image jobs on a private Unix socket.
//!
//! The same socket hands a navigation's document to its new runtime: the launcher's fetch with
//! `hold` leaves the response bytes here, and the runtime takes them once over its granted
//! connection (MRT_DIRECT_DOCUMENT pilot, task b8ab4).
//!
//! With the MRT_DIRECT_WEBGL pilot (task f6d0a) a runtime's WebGL batches come here too and run on
//! the process's one WebGL thread, the same one the launcher's forwarded batches use. The runtime
//! sends each batch on to the launcher afterwards, for the viewer to draw.
//!
//! With the MRT_DIRECT_ENV pilot (task 3ff29) a runtime asks `env` here first: the launcher grants
//! the connection before the runtime starts, with the document's part of the reply in the grant.
//!
//! With the MRT_DIRECT_MEDIA pilot (task 2b7f7) the launcher itself is a client: a grant with role
//! `viewerMedia` is for the viewer's loads of the page's media and copy images (op `media`), whose
//! replies carry bytes the page itself may not read. Such a connection serves only those jobs, and
//! a runtime's connection never serves them.
//!
//! A runtime's synchronous API calls come here too, served by sync_api.rs as the launcher's
//! forwarded call is, in the grant's partition: `document.cookie` (task ba430), Web Crypto, whose
//! keys the two routes share (task 4ea38), localStorage (task fe183), IndexedDB, whose
//! connections and transactions the two routes share (task 9a797), and permissions and
//! navigator.storage (task 6a3e0).
//!
//! So do its WebSocket calls (task 8b043): open, poll, send and close, served by ws.rs from the
//! same connection table as the launcher's, in the grant's partition. The connections a channel
//! opened close (1001) when it ends.
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{env, fetch_jobs, store::Stores, surrogates, sync_api::{self, SyncState}, webgl::GlThread, ws::{self, Sockets}};

type Grants = Arc<Mutex<HashMap<String, (Instant, Value)>>>;

/// A navigation document waiting for its runtime: when it was fetched, the site and top-level site
/// it was fetched for, and the response bytes.
struct HeldDocument {
    time: Instant,
    site: Value,
    top: Value,
    bytes: Vec<u8>,
}

type HeldDocuments = Arc<Mutex<HashMap<String, HeldDocument>>>;

/// How long a held document waits for its runtime, and how many may wait at once.
const HOLD_LIMIT: Duration = Duration::from_secs(30);
const HOLD_CAPACITY: usize = 16;

pub struct DirectFetch(Grants, HeldDocuments);

impl DirectFetch {
    pub fn listen(
        path: &Path,
        jobs: Arc<Mutex<fetch_jobs::Jobs>>,
        stores: Arc<Mutex<Stores>>,
        sockets: Arc<Mutex<Sockets>>,
        gl: GlThread,
        sync: SyncState,
        net: ws::Network,
    ) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        let grants = Grants::default();
        let shared = grants.clone();
        let held = HeldDocuments::default();
        let shared_held = held.clone();
        std::thread::Builder::new()
            .name("direct-fetch".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    let (grants, held, jobs, stores, sockets, gl, sync, net) = (
                        shared.clone(),
                        shared_held.clone(),
                        jobs.clone(),
                        stores.clone(),
                        sockets.clone(),
                        gl.clone(),
                        sync.clone(),
                        net.clone(),
                    );
                    let _ = std::thread::Builder::new()
                        .name("fetch-client".into())
                        .spawn(move || serve(stream, &grants, &held, &jobs, &stores, &sockets, &gl, &sync, &net));
                }
            })?;
        Ok(Self(grants, held))
    }

    pub fn grant(&self, req: &Value) -> Result<Value, String> {
        let mut grants = self.0.lock().unwrap();
        grants.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(30));
        if grants.len() >= 4096 {
            return Err("mrt-api: direct fetch grant capacity exceeded".into());
        }
        let token = loop {
            let token = format!("{:032x}", rand::random::<u128>());
            if !grants.contains_key(&token) {
                break token;
            }
        };
        // (env and viewport: only in a grant made before the runtime started, MRT_DIRECT_ENV)
        // (role viewerMedia: the launcher's own connection for the viewer's media loads, task 2b7f7)
        let role = if req["role"] == "viewerMedia" { json!("viewerMedia") } else { Value::Null };
        // (ancestor: the launcher's foreign-ancestor bit for the runtime, task d74f0; every call on
        // the connection is in that partition, whatever the request says)
        let ancestor = req["ancestor"].as_bool().unwrap_or(false);
        let scope = json!({"site": req["site"], "top": req["top"], "ancestor": ancestor, "doc": req["doc"], "gen": req["gen"],
                           "env": req["env"], "viewport": req["viewport"], "role": role});
        grants.insert(token.clone(), (Instant::now(), scope));
        Ok(json!({"token": token}))
    }

    /// Keep a navigation fetch's response bytes for the runtime that will show them, in place of
    /// returning them to the launcher. Replaces `bodyBase64` and `body` in `reply` with `held`
    /// (the one-time id the runtime takes them by), `length`, and `head`: the text up to the
    /// first `<body` or `</head>`, which is all the launcher's CSP `<meta>` scan reads.
    pub fn hold(&self, req: &Value, reply: &mut Value) -> Result<(), String> {
        use base64::Engine;
        let bytes = match reply["bodyBase64"].as_str() {
            Some(encoded) => base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|e| format!("mrt-api: held document: {e}"))?,
            None => reply["body"].as_str().unwrap_or("").as_bytes().to_vec(),
        };
        let mut held = self.1.lock().unwrap();
        held.retain(|_, doc| doc.time.elapsed() < HOLD_LIMIT);
        if held.len() >= HOLD_CAPACITY {
            return Err("mrt-api: held document capacity exceeded".into());
        }
        let id = loop {
            let id = format!("{:032x}", rand::random::<u128>());
            if !held.contains_key(&id) {
                break id;
            }
        };
        let fields = reply
            .as_object_mut()
            .ok_or("mrt-api: held document: no response")?;
        fields.insert("head".into(), json!(head_text(&bytes)));
        fields.insert("length".into(), json!(bytes.len()));
        fields.insert("held".into(), json!(id));
        fields.insert("body".into(), Value::Null);
        fields.insert("bodyBase64".into(), Value::Null);
        held.insert(
            id,
            HeldDocument {
                time: Instant::now(),
                site: req["site"].clone(),
                top: req["top"].clone(),
                bytes,
            },
        );
        Ok(())
    }
}

/// A document's text up to its first `<body` (followed by whitespace or `>`) or `</head>`, read
/// as UTF-8 with replacement: the part mini_realsites.py's csp_policies scans for `<meta>` CSP.
fn head_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lower = text.to_ascii_lowercase();
    let at = lower.match_indices('<').map(|(i, _)| i).find(|&i| {
        let rest = &lower.as_bytes()[i..];
        if let Some(after) = rest.strip_prefix(b"<body") {
            return after
                .first()
                .is_some_and(|&c| c == b'>' || c.is_ascii_whitespace());
        }
        rest.strip_prefix(b"</head")
            .is_some_and(|after| after.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'>'))
    });
    text[..at.unwrap_or(text.len())].to_string()
}

/// The direct channel's `document` take: the held bytes for `req["id"]`, removed, when the
/// connection's grant is for the site and top-level site they were fetched for.
fn take_document(req: &Value, scope: &Value, held: &HeldDocuments) -> Result<Vec<u8>, String> {
    let id = req["id"].as_str().unwrap_or("");
    let mut held = held.lock().unwrap();
    let doc = held.get(id).ok_or("mrt-api: no such held document")?;
    if doc.site != scope["site"] || doc.top != scope["top"] {
        return Err("mrt-api: held document belongs to another partition".into());
    }
    let doc = held.remove(id).unwrap();
    if doc.time.elapsed() >= HOLD_LIMIT {
        return Err("mrt-api: held document expired".into());
    }
    Ok(doc.bytes)
}

fn send(stream: &mut impl Write, reply: Value) -> io::Result<()> {
    writeln!(stream, "{}", surrogates::write_line(reply.to_string()))
}

fn serve(
    stream: UnixStream,
    grants: &Grants,
    held: &HeldDocuments,
    jobs: &Mutex<fetch_jobs::Jobs>,
    stores: &Arc<Mutex<Stores>>,
    sockets: &Mutex<Sockets>,
    gl: &GlThread,
    sync: &SyncState,
    net: &ws::Network,
) {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    if stream
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(10)))
        .is_err()
        || !matches!(stream.by_ref().take(33).read_line(&mut line), Ok(33))
        || !line.ends_with('\n')
    {
        return;
    }
    let token = line.trim_end().to_string();
    let Some((issued, scope)) = grants.lock().unwrap().remove(&token) else {
        return;
    };
    if issued.elapsed() >= Duration::from_secs(30)
        || stream.get_ref().set_read_timeout(None).is_err()
        || stream
            .get_ref()
            .set_write_timeout(Some(Duration::from_secs(10)))
            .is_err()
    {
        return;
    }

    let Ok(writer) = stream.get_ref().try_clone() else {
        return;
    };
    let mut writer = BufWriter::new(writer);
    while {
        line.clear();
        matches!(stream.read_line(&mut line), Ok(n) if n != 0)
    } {
        let parsed: Result<Value, _> = serde_json::from_str(&surrogates::read_line(&line));
        if scope["role"] == "viewerMedia" {
            let reply = match parsed {
                Ok(req) => viewer_media(req, &scope, jobs, stores, &token),
                Err(e) => json!({"err": format!("mrt-api: bad direct media request: {e}")}),
            };
            if send(&mut writer, Value::Null)
                .and_then(|_| send(&mut writer, reply))
                .and_then(|_| writer.flush())
                .is_err()
            {
                break;
            }
            continue;
        }
        if let Some(req) = parsed
            .as_ref()
            .ok()
            .filter(|req| req["op"] == "document" && req["call"] == "take")
        {
            // A JSON header line, then the document's bytes as they are.
            let result = match take_document(req, &scope, held) {
                Ok(bytes) => send(&mut writer, Value::Null)
                    .and_then(|_| send(&mut writer, json!({"ok": {"length": bytes.len()}})))
                    .and_then(|_| writer.write_all(&bytes)),
                Err(error) => send(&mut writer, Value::Null)
                    .and_then(|_| send(&mut writer, json!({"err": error}))),
            };
            if result.and_then(|_| writer.flush()).is_err() {
                break;
            }
            continue;
        }
        let (report, reply) = match parsed {
            Ok(req) if req["op"] == "webgl" => (Value::Null, webgl(req, &scope, gl)),
            Ok(req) if req["op"] == "env" => environment(&req, &scope),
            Ok(req) if req["op"] == "ws" => websocket(req, &scope, stores, sockets, net, &token),
            Ok(req) if req["op"].as_str().is_some_and(|op| sync_api::OPS.contains(&op)) => {
                (Value::Null, synchronous(req, &scope, stores, sockets, sync, &token))
            }
            Ok(req) => dispatch(req, &scope, jobs, stores, sockets, &token),
            Err(e) => (
                Value::Null,
                json!({"err": format!("mrt-api: bad direct fetch request: {e}")}),
            ),
        };
        if send(&mut writer, report)
            .and_then(|_| send(&mut writer, reply))
            .and_then(|_| writer.flush())
            .is_err()
        {
            break;
        }
    }
    jobs.lock().unwrap().disconnect(&token);
    sockets.lock().unwrap().disconnect(&token);
    sync.disconnect(&token, stores);
}

/// Why the connection's grant does not cover the window a request names, or None when it does
/// (task 19e0d, DESIGN "Authorization for runtime IPC"). The runtime is untrusted and names its
/// global's `origin` itself; one connection serves all the runtime's windows, which are of the
/// grant's site, so a named origin must be of that site, as Gecko checks a content process's
/// principal against the site of its process. An opaque origin holds less and passes; so does a
/// request that names none, and a non-network one (file:). `document.cookie` names its document's
/// `url` instead: the same rule.
fn outside_grant(req: &Value, scope: &Value) -> Option<String> {
    // (permissions.rs refuses another site's origin itself, with the SecurityError the page sees)
    if req["op"] == "permissions" {
        return None;
    }
    let site = scope["site"].as_str().unwrap_or("");
    let of_site = |text: &str| match url::Url::parse(text) {
        // (a file: or other local document names no site's network data; Gecko's file: principal)
        Ok(url) if !matches!(url.scheme(), "http" | "https") => true,
        Ok(url) => crate::store::site_of(&url) == site || url.origin().ascii_serialization() == site,
        Err(_) => false,
    };
    if let Some(origin) = req["origin"].as_str().filter(|o| !o.is_empty() && *o != "null")
        && !of_site(origin)
    {
        return Some(format!("mrt-api: not authorized: origin {origin} is not of this connection's site"));
    }
    if req["op"] == "cookie"
        && let Some(url) = req["url"].as_str().filter(|u| !u.is_empty())
        && !of_site(url)
    {
        return Some("mrt-api: not authorized: the cookie's document is not of this connection's site".into());
    }
    None
}

/// A WebGL batch of the connection's document: run under the grant's site, top-level site and
/// document (whose policies govern the images its textures load), as the launcher's forwarded
/// batch is. No report: the runtime has the batch and sends it to the launcher itself. As on the
/// launcher's viewer route, there is no bridge generation check: a process that ended took its
/// contexts with it, and the batch answers them lost.
fn webgl(mut req: Value, scope: &Value, gl: &GlThread) -> Value {
    if let Some(error) = outside_grant(&req, scope) {
        return json!({"err": error});
    }
    if !sync_api::keeps_surrogates(&req["op"]) {
        surrogates::make_lossy(&mut req);
    }
    req["site"] = scope["site"].clone();
    req["top"] = scope["top"].clone();
    req["ancestor"] = scope["ancestor"].clone();
    req["doc"] = if req["docless"] == true {
        Value::Null
    } else {
        scope["doc"].clone()
    };
    match gl.run(req) {
        Ok(reply) => json!({"ok": reply}),
        Err(error) => json!({"err": error}),
    }
}

/// `env` of the connection's runtime (MRT_DIRECT_ENV, task 3ff29): the profile's entry for the
/// global's kind of context (env.rs) at the viewport the launcher granted, with the launcher's part
/// of the reply (its document's CSP, navigation state and viewer capabilities) over it, as the
/// launcher's serve_env adds them. A grant without them answers an error, and so does a profile
/// without the context: the runtime then asks the launcher, whose reply and error are the reference.
fn environment(req: &Value, scope: &Value) -> (Value, Value) {
    let Some(overlay) = scope["env"].as_object() else {
        return (Value::Null, json!({"err": "mrt-api: no environment granted"}));
    };
    let mut req = req.clone();
    req["viewport"] = scope["viewport"].clone();
    let reply = match env::handle(&req) {
        Ok(mut env) => {
            for (key, value) in overlay {
                env[key] = value.clone();
            }
            json!({"ok": env, "gen": scope["gen"]})
        }
        Err(error) => return (Value::Null, json!({"err": error})),
    };
    let report = json!({"env": {"secure": req["secure"], "isolated": req["isolated"], "ctx": req["ctx"]}});
    (report, reply)
}

/// A synchronous API call of the connection's runtime (sync_api.rs: document.cookie, task ba430;
/// Web Crypto, task 4ea38; localStorage, task fe183; IndexedDB, task 9a797; permissions and
/// navigator.storage, task 6a3e0), in the partition of
/// the grant's site and top-level site; `ancestor` is the request's, as on the launcher's route,
/// which passes the window's foreign-ancestor bit on. A call made for an older bridge generation
/// answers `bridgeNew`, as the launcher does. Only the launcher may copy a jar in (op cookie with a
/// `call`: sync); a crypto request always names its `call`. localStorage and IndexedDB keep a lone
/// surrogate, as on the launcher's route; their data are the request's origin's, within the
/// partition, and an IndexedDB call's events are its `client`'s (the global that made it), which
/// is released when the channel of its last call ends (`channel`, SyncState::disconnect). A
/// permissions call's `origin` must be of the grant's site (permissions.rs answers SecurityError
/// otherwise), and its `secure` is the global's, as the runtime sends it on either route. Each op
/// locks only its own state for the call: it never waits on the network. No report: the runtime
/// counts the calls for the launcher.
fn synchronous(mut req: Value, scope: &Value, stores: &Mutex<Stores>, sockets: &Mutex<Sockets>, sync: &SyncState, token: &str) -> Value {
    if !req["gen"].is_null() && req["gen"] != scope["gen"] {
        return json!({"bridgeNew": scope["gen"]});
    }
    if req["op"] == "cookie" && !req["call"].is_null() {
        return json!({"err": "mrt-api: the direct channel does not take this call", "gen": scope["gen"]});
    }
    if let Some(error) = outside_grant(&req, scope) {
        return json!({"err": error, "gen": scope["gen"]});
    }
    if !sync_api::keeps_surrogates(&req["op"]) {
        surrogates::make_lossy(&mut req);
    }
    req["site"] = scope["site"].clone();
    req["top"] = scope["top"].clone();
    req["ancestor"] = scope["ancestor"].clone();
    if req["op"] == "idb" {
        req["channel"] = json!(token);
    }
    // (the cookies a WebSocket's handshake set since the last request, as the stdin loop takes them;
    // the stores locked before the sockets, the order of every thread)
    {
        let mut stores = stores.lock().unwrap();
        sockets.lock().unwrap().take_cookies(&mut stores);
    }
    match sync_api::call(&req, stores, sync) {
        Some(Ok(value)) => json!({"ok": value, "gen": scope["gen"]}),
        Some(Err(error)) => json!({"err": error, "gen": scope["gen"]}),
        None => json!({"err": "mrt-api: no synchronous op", "gen": scope["gen"]}),
    }
}

/// A WebSocket call of the connection's runtime (task 8b043), in the partition of the grant's site
/// and top-level site, an open under the grant's document's policies (CSP connect-src and
/// upgrade-insecure-requests) unless a worker from the network made it, as the launcher adds them. A
/// call made for an older bridge generation answers `bridgeNew`. The handshake cookies already
/// answered are stored first, as for any request. An open's report carries what the launcher logs
/// for it and turns into page diagnostics: the URL, the first events' types, a constructor's
/// exception, an error. A poll has a report when it brings the end of a handshake that `open` did
/// not wait for: the events that name their URL, by connection.
fn websocket(mut req: Value, scope: &Value, stores: &Mutex<Stores>, sockets: &Mutex<Sockets>, net: &ws::Network, token: &str) -> (Value, Value) {
    if !req["gen"].is_null() && req["gen"] != scope["gen"] {
        return (Value::Null, json!({"bridgeNew": scope["gen"]}));
    }
    if let Some(error) = outside_grant(&req, scope) {
        return (Value::Null, json!({"err": error, "gen": scope["gen"]}));
    }
    if !sync_api::keeps_surrogates(&req["op"]) {
        surrogates::make_lossy(&mut req);
    }
    req["site"] = scope["site"].clone();
    req["top"] = scope["top"].clone();
    req["ancestor"] = scope["ancestor"].clone();
    req["doc"] = if req["docless"] == true { Value::Null } else { scope["doc"].clone() };
    {
        let mut stores = stores.lock().unwrap();
        sockets.lock().unwrap().take_cookies(&mut stores);
    }
    let reply = match ws::handle(&req, net, sockets, stores, Some(token)) {
        Ok(mut value) => {
            value.sort_all_objects();
            json!({"ok": value, "gen": scope["gen"]})
        }
        Err(error) => json!({"err": error, "gen": scope["gen"]}),
    };
    let ok = &reply["ok"];
    if req["call"] == "poll" {
        let ended: serde_json::Map<String, Value> = ok.as_object().into_iter().flatten()
            .filter_map(|(id, events)| {
                let e = events.as_array()?.iter().find(|e| e["url"].is_string())?;
                Some((id.clone(), json!([{"type": e["type"], "url": e["url"]}])))
            })
            .collect();
        if ended.is_empty() {
            return (Value::Null, reply);
        }
        return (json!({"request": {"op": "ws", "call": "poll", "t": req["t"]}, "reply": {"ok": ended}}), reply);
    }
    if req["call"] != "open" {
        return (Value::Null, reply);
    }
    let events: Vec<Value> = ok["events"].as_array().into_iter().flatten().map(|e| json!({"type": e["type"]})).collect();
    let mut outcome = json!({"ok": {"url": ok["url"], "id": ok["id"], "events": events, "throws": ok["throws"]}});
    if !reply["err"].is_null() {
        outcome = json!({"err": reply["err"]});
    }
    let report = json!({"request": {"op": "ws", "call": "open", "url": req["url"], "t": req["t"]}, "reply": outcome});
    (report, reply)
}

/// A viewer media load's job call on the launcher's `viewerMedia` connection (MRT_DIRECT_MEDIA,
/// task 2b7f7): start, poll (with `wait`, up to 50 ms) or cancel of an op `media` job, under the
/// grant's site, top-level site and document. The request's origin, referrer, crossOrigin, kind and
/// Range are the launcher's, as on the forwarded route; the job runs in the viewer's own queue.
/// The launcher has the request, so there is no report.
fn viewer_media(
    mut req: Value,
    scope: &Value,
    jobs: &Mutex<fetch_jobs::Jobs>,
    stores: &Arc<Mutex<Stores>>,
    token: &str,
) -> Value {
    if req["op"] != "media" || !matches!(req["call"].as_str(), Some("start" | "poll" | "cancel")) {
        return json!({"err": "mrt-api: a viewer media connection accepts media jobs only"});
    }
    if !sync_api::keeps_surrogates(&req["op"]) {
        surrogates::make_lossy(&mut req);
    }
    req["site"] = scope["site"].clone();
    req["top"] = scope["top"].clone();
    req["ancestor"] = scope["ancestor"].clone();
    req["doc"] = scope["doc"].clone();
    match fetch_jobs::handle_shared(jobs, &req, stores, Some(token)) {
        Ok(mut reply) => {
            reply.sort_all_objects();
            json!({"ok": reply})
        }
        Err(error) => json!({"err": error}),
    }
}

fn dispatch(
    mut req: Value,
    scope: &Value,
    jobs: &Mutex<fetch_jobs::Jobs>,
    stores: &Arc<Mutex<Stores>>,
    sockets: &Mutex<Sockets>,
    token: &str,
) -> (Value, Value) {
    let is_fetch = req["op"] == "fetch";
    if !(is_fetch || req["op"] == "image")
        || !(matches!(req["call"].as_str(), Some("start" | "poll" | "cancel")) || is_fetch && req["call"] == "body")
    {
        return (
            Value::Null,
            json!({"err": "mrt-api: direct channel accepts fetch and image jobs, WebGL batches, synchronous calls and WebSockets only"}),
        );
    }
    if !req["gen"].is_null() && req["gen"] != scope["gen"] {
        return (Value::Null, json!({"bridgeNew": scope["gen"]}));
    }
    if let Some(error) = outside_grant(&req, scope) {
        return (Value::Null, json!({"err": error, "gen": scope["gen"]}));
    }
    if !sync_api::keeps_surrogates(&req["op"]) {
        surrogates::make_lossy(&mut req);
    }
    // (only the launcher knows that the user agreed to send a form again: posted.rs)
    if let Some(fields) = req.as_object_mut() {
        fields.remove("postedForm");
        // (and what is above the runtime's frame: the grant says it, fetch.rs main_fetch)
        fields.remove("underOtherSite");
    }
    req["site"] = scope["site"].clone();
    req["top"] = scope["top"].clone();
    req["ancestor"] = scope["ancestor"].clone();
    req["doc"] = if req["docless"] == true {
        Value::Null
    } else {
        scope["doc"].clone()
    };
    // As for a forwarded start, make already completed WebSocket handshake cookies visible.
    let drain_cookies = req["call"] == "start" && !sockets.lock().unwrap().is_empty();
    if drain_cookies {
        let mut stores = stores.lock().unwrap();
        sockets.lock().unwrap().take_cookies(&mut stores);
    }
    let reply = match fetch_jobs::handle_shared(jobs, &req, stores, Some(token)) {
        Ok(mut reply) => {
            // Live fetch jobs report took=0. Match the launcher's fetch_reply shape.
            if let Some(fields) = reply
                .as_object_mut()
                .filter(|_| is_fetch)
                .filter(|fields| fields.get("pending") != Some(&Value::Bool(true)))
            {
                fields.shift_remove("took");
                fields.insert("ms".into(), json!(0));
            }
            reply.sort_all_objects();
            json!({"ok": reply, "gen": scope["gen"]})
        }
        Err(error) => json!({"err": error, "gen": scope["gen"]}),
    };
    let ok = &reply["ok"];
    let mut report = if (req["call"] == "poll" || req["call"] == "body") && ok["pending"] == true {
        Value::Null
    } else {
        json!({
            "request": {"op": req["op"], "call": req["call"], "url": req["url"], "id": req["id"],
                        "method": req["method"], "headers": req["headers"].as_array().map(|hs|
                            hs.iter().filter_map(|h| h[0].as_str().map(|name| [name, ""])).collect::<Vec<_>>()),
                        "script": req["script"], "t": req["t"]},
            "reply": {"err": reply["err"], "ok": {"job": ok["job"], "url": ok["url"], "pending": ok["pending"],
                                                 "status": ok["status"], "ms": ok["ms"], "ok": ok["ok"],
                                                 "width": ok["width"], "height": ok["height"]}}
        })
    };
    if !report.is_null() && reply.get("err").is_none() {
        report["reply"].as_object_mut().unwrap().shift_remove("err");
    }
    (report, reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held_reply(server: &DirectFetch, site: &str, body: &[u8]) -> Value {
        use base64::Engine;
        let req = json!({"site": site, "top": site});
        let mut reply = json!({"status": 200, "body": null,
                               "bodyBase64": base64::engine::general_purpose::STANDARD.encode(body)});
        server.hold(&req, &mut reply).unwrap();
        reply
    }

    #[test]
    fn held_documents_are_taken_once_by_their_own_partition() {
        let server = DirectFetch(Grants::default(), HeldDocuments::default());
        let body = b"<!doctype html><meta http-equiv=content-security-policy content=\"default-src 'self'\"><BODY class=x><p>\xff";
        let reply = held_reply(&server, "http://a.test", body);
        assert_eq!(
            (
                reply["body"].is_null(),
                reply["bodyBase64"].is_null(),
                reply["length"].as_u64()
            ),
            (true, true, Some(body.len() as u64))
        );
        assert_eq!(
            reply["head"],
            "<!doctype html><meta http-equiv=content-security-policy content=\"default-src 'self'\">"
        );
        let take = json!({"op": "document", "call": "take", "id": reply["held"]});
        let other = json!({"site": "http://b.test", "top": "http://b.test"});
        assert_eq!(
            take_document(&take, &other, &server.1).unwrap_err(),
            "mrt-api: held document belongs to another partition"
        );
        let own = json!({"site": "http://a.test", "top": "http://a.test"});
        assert_eq!(take_document(&take, &own, &server.1).unwrap(), body);
        assert_eq!(
            take_document(&take, &own, &server.1).unwrap_err(),
            "mrt-api: no such held document"
        );
    }

    #[test]
    fn held_documents_expire() {
        let server = DirectFetch(Grants::default(), HeldDocuments::default());
        let reply = held_reply(&server, "http://a.test", b"<p>late");
        let id = reply["held"].as_str().unwrap().to_string();
        server.1.lock().unwrap().get_mut(&id).unwrap().time -= HOLD_LIMIT;
        let own = json!({"site": "http://a.test", "top": "http://a.test"});
        assert_eq!(
            take_document(&json!({"id": id}), &own, &server.1).unwrap_err(),
            "mrt-api: held document expired"
        );
    }

    #[test]
    fn environment_puts_the_granted_document_part_over_the_profile() {
        // (no API_ENV in the test environment: the built-in desktop profile)
        let scope = json!({"gen": 3, "viewport": [640, 480],
                           "env": {"csp": [["require-trusted-types-for"]], "httpViewer": true, "innerWidth": 1}});
        let (report, reply) = environment(&json!({"op": "env", "secure": true, "isolated": false}), &scope);
        assert_eq!(reply["gen"], 3);
        assert_eq!(reply["ok"]["innerHeight"], 480);
        assert_eq!(reply["ok"]["innerWidth"], 1, "the launcher's part comes last");
        assert_eq!(reply["ok"]["httpViewer"], true);
        assert_eq!(reply["ok"]["navigator"]["userAgent"], env::DEFAULT_UA);
        assert_eq!(report["env"]["secure"], true);
        let (_, refused) = environment(&json!({"op": "env"}), &json!({"gen": 3, "env": null}));
        assert!(refused["err"].is_string());
        let (_, missing) = environment(&json!({"op": "env", "isolated": true}), &scope);
        assert!(missing["err"].is_string());
    }

    #[test]
    fn viewer_media_and_runtime_connections_serve_only_their_own_jobs() {
        // (task 2b7f7) the launcher's viewerMedia connection runs media jobs only; a runtime's
        // connection never does, since a media reply carries bytes the page may not read
        let path = std::env::temp_dir().join(format!("mrt-direct-test-{:032x}", rand::random::<u128>()));
        let stores = Arc::new(Mutex::new(Stores::default()));
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores, sockets, gl, SyncState::default(), ws::Network::from_env()).unwrap();
        let connect = |role: Value| {
            let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "role": role})).unwrap();
            let mut stream = UnixStream::connect(&path).unwrap();
            writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
            let reader = BufReader::new(stream.try_clone().unwrap());
            (stream, reader)
        };
        let ask = |(stream, reader): &mut (UnixStream, BufReader<UnixStream>), req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            serde_json::from_str::<Value>(&reply).unwrap()
        };
        let media = json!({"op": "media", "call": "start", "url": "http://127.0.0.1:1/v.mp4", "kind": "video", "origin": "http://a.test"});
        let mut runtime = connect(Value::Null);
        assert!(ask(&mut runtime, media.clone())["err"].as_str().unwrap().contains("fetch and image jobs"));
        let mut viewer = connect(json!("viewerMedia"));
        for refused in [json!({"op": "fetch", "call": "start", "url": "http://127.0.0.1:1/"}),
                        json!({"op": "image", "call": "start", "url": "http://127.0.0.1:1/"}),
                        json!({"op": "document", "call": "take", "id": "x"}), json!({"op": "env"}),
                        json!({"op": "webgl", "calls": []})] {
            assert!(ask(&mut viewer, refused)["err"].as_str().unwrap().contains("media jobs only"));
        }
        let job = ask(&mut viewer, media)["ok"]["job"].clone();
        let poll = json!({"op": "media", "call": "poll", "id": job, "origin": "http://a.test", "wait": 50});
        let deadline = Instant::now() + Duration::from_secs(10);
        let answer = loop {
            let reply = ask(&mut viewer, poll.clone());
            if reply["ok"]["pending"] != true {
                break reply;
            }
            assert!(Instant::now() < deadline);
        };
        // (a refused connection: the network error of a media load, as on the forwarded route)
        assert!(answer.get("err").is_some() || answer["ok"]["status"].is_number(), "{answer}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cookies_are_served_in_the_granted_partition() {
        // (task ba430) document.cookie over a runtime's connection: the grant's site, top-level
        // site and foreign-ancestor bit (task d74f0), whatever the request says; the same jar the
        // forwarded calls (sync_api::call) and fetches use
        let dir = std::env::temp_dir().join(format!("mrt-direct-cookie-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        let stores = Arc::new(Mutex::new(Stores::default()));
        for ancestor in [false, true] {
            stores.lock().unwrap().open_in(&dir, "http://a.test", "http://a.test", ancestor);
        }
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets, gl, SyncState::default(), ws::Network::from_env()).unwrap();
        let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "gen": 2})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut ask = |req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            assert_eq!(report.trim_end(), "null");
            serde_json::from_str::<Value>(&reply).unwrap()
        };
        let url = "http://a.test/page";
        assert_eq!(ask(json!({"op": "cookie", "url": url, "value": "a=1; Path=/", "gen": 2})), json!({"ok": null, "gen": 2}));
        // (another site named in the request: the grant's jar still, and no other store opened,
        // which would fail here with no API_STORE)
        let read = json!({"op": "cookie", "url": url, "site": "http://b.test", "top": "http://b.test"});
        assert_eq!(ask(read.clone()), json!({"ok": "a=1", "gen": 2}));
        // (a request's own ancestor bit does not move it to the foreign-ancestor jar)
        assert_eq!(ask(json!({"op": "cookie", "url": url, "ancestor": true})), json!({"ok": "a=1", "gen": 2}));
        assert_eq!(ask(json!({"op": "cookie", "url": url, "gen": 1})), json!({"bridgeNew": 2}));
        assert!(ask(json!({"op": "cookie", "call": "sync", "cookies": []}))["err"].is_string());
        // the forwarded route's dispatch sees the same jar, and a write there is read here
        let forwarded = json!({"op": "cookie", "url": url, "site": "http://a.test", "top": "http://a.test", "value": "b=2; Path=/"});
        assert_eq!(sync_api::call(&forwarded, &stores, &SyncState::default()).unwrap().unwrap(), Value::Null);
        assert_eq!(ask(read), json!({"ok": "a=1; b=2", "gen": 2}));
        // an ancestor grant (an A frame under a B frame in an A page): the foreign-ancestor jar,
        // even for a request that says otherwise, and the forwarded route's ancestor call sees it
        let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "ancestor": true, "doc": null, "gen": 2})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut ask = |req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            serde_json::from_str::<Value>(&reply).unwrap()
        };
        assert_eq!(ask(json!({"op": "cookie", "url": url, "ancestor": false})), json!({"ok": "", "gen": 2}));
        assert_eq!(ask(json!({"op": "cookie", "url": url, "value": "f=1; Path=/"})), json!({"ok": null, "gen": 2}));
        let forwarded = json!({"op": "cookie", "url": url, "site": "http://a.test", "top": "http://a.test", "ancestor": true});
        assert_eq!(sync_api::call(&forwarded, &stores, &SyncState::default()).unwrap().unwrap(), json!("f=1"));
        let first_party = json!({"op": "cookie", "url": url, "site": "http://a.test", "top": "http://a.test"});
        assert_eq!(sync_api::call(&first_party, &stores, &SyncState::default()).unwrap().unwrap(), json!("a=1; b=2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calls_naming_another_site_are_refused() {
        // (task 19e0d) the runtime names its global's origin and its document's URL itself: one of
        // another site than the grant's is refused before the call runs, and changes nothing; the
        // site's other origins, an opaque origin and a request naming none are served
        let dir = std::env::temp_dir().join(format!("mrt-direct-authz-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        let stores = Arc::new(Mutex::new(Stores::default()));
        stores.lock().unwrap().open_in(&dir, "http://a.test", "http://a.test", false);
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let jobs = Arc::new(Mutex::new(fetch_jobs::Jobs::default()));
        let server = DirectFetch::listen(&path, jobs, stores.clone(), sockets, gl, SyncState::default(), ws::Network::from_env()).unwrap();
        let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "gen": 2})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut ask = |req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            (serde_json::from_str::<Value>(&report).unwrap(), serde_json::from_str::<Value>(&reply).unwrap())
        };
        let refused = |reply: &Value| reply["err"].as_str().is_some_and(|e| e.contains("not authorized"));
        let storage = |origin: &str, call: &str, args: Value| json!({"op": "storage", "origin": origin, "area": "localStorage", "call": call, "args": args});
        // localStorage: another site's origin is refused and stores nothing
        let (_, reply) = ask(storage("http://b.test", "setItem", json!(["k", "v"])));
        assert!(refused(&reply), "{reply}");
        let (_, reply) = ask(storage("https://b.test:8443", "getItem", json!(["k"])));
        assert!(refused(&reply), "{reply}");
        let forwarded = json!({"op": "storage", "origin": "http://b.test", "area": "localStorage", "call": "length", "args": [],
                               "site": "http://a.test", "top": "http://a.test"});
        assert_eq!(sync_api::call(&forwarded, &stores, &SyncState::default()).unwrap().unwrap(), json!(0));
        // the grant's site, another origin of it, an opaque origin: served
        assert_eq!(ask(storage("http://a.test", "setItem", json!(["k", "v"]))).1, json!({"ok": true, "gen": 2}));
        assert_eq!(ask(storage("http://x.a.test", "length", json!([]))).1, json!({"ok": 0, "gen": 2}));
        assert!(!refused(&ask(storage("null", "length", json!([]))).1));
        // document.cookie names its document's URL
        let (_, reply) = ask(json!({"op": "cookie", "url": "http://b.test/", "value": "x=1; Path=/"}));
        assert!(refused(&reply), "{reply}");
        assert_eq!(ask(json!({"op": "cookie", "url": "http://a.test/"})).1, json!({"ok": "", "gen": 2}));
        // (permissions answer the page's SecurityError, permissions.rs's own check)
        let (_, reply) = ask(json!({"op": "permissions", "call": "query", "origin": "http://b.test", "desc": {"name": "geolocation"}, "secure": false}));
        assert_eq!(reply["ok"]["error"]["name"], "SecurityError", "{reply}");
        // IndexedDB, a fetch job and a WebSocket open: refused before they run (no job, no report,
        // no connection)
        for req in [
            json!({"op": "idb", "call": "databases", "origin": "http://b.test", "client": 1}),
            json!({"op": "fetch", "call": "start", "url": "http://b.test/x", "origin": "http://b.test", "method": "GET", "headers": []}),
            json!({"op": "ws", "call": "open", "url": "ws://b.test/", "origin": "http://b.test", "protocols": []}),
        ] {
            let (report, reply) = ask(req.clone());
            assert!(refused(&reply), "{req} -> {reply}");
            assert!(report.is_null(), "{req} -> {report}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_storage_is_served_in_the_granted_partition() {
        // (task fe183) localStorage over a runtime's connection: the grant's site and top-level site
        // whatever the request says, the request's foreign-ancestor bit and origin; the same store
        // the forwarded calls (sync_api::call) use; a lone surrogate kept, as on that route
        let dir = std::env::temp_dir().join(format!("mrt-direct-storage-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        let stores = Arc::new(Mutex::new(Stores::default()));
        for ancestor in [false, true] {
            stores.lock().unwrap().open_in(&dir, "http://a.test", "http://a.test", ancestor);
        }
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets, gl, SyncState::default(), ws::Network::from_env()).unwrap();
        let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "gen": 2})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        // (raw lines: serde_json takes no lone surrogate escape)
        let mut ask_line = |req: &str| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            assert_eq!(report.trim_end(), "null");
            reply.trim_end().to_string()
        };
        let mut ask_in = |origin: &str, call: &str, args: &str, extra: &str|
            ask_line(&format!(r#"{{"op":"storage","origin":"{origin}","area":"localStorage","call":"{call}","args":{args}{extra}}}"#));
        let mut ask = |call: &str, args: &str, extra: &str| ask_in("http://a.test", call, args, extra);
        assert_eq!(ask("setItem", r#"["k","v"]"#, r#","gen":2,"site":"http://b.test","top":"http://b.test""#), r#"{"ok":true,"gen":2}"#);
        assert_eq!(ask("setItem", r#"["s","\ud800x"]"#, ""), r#"{"ok":true,"gen":2}"#);
        assert_eq!(ask("getItem", r#"["s"]"#, ""), r#"{"ok":"\ud800x","gen":2}"#);
        assert_eq!(ask("items", "[16384]", ""), r#"{"ok":[["k","v"],["s","\ud800x"]],"gen":2}"#);
        // the grant's partition whatever ancestor bit the request names (task d74f0); another
        // origin of the site another area
        assert_eq!(ask("length", "[]", r#","ancestor":true"#), r#"{"ok":2,"gen":2}"#);
        assert_eq!(ask("length", "[]", r#","origin":"http://x.a.test""#), r#"{"ok":0,"gen":2}"#);
        // over the quota (5 MB of UTF-16 units): false, nothing stored
        let big = "x".repeat(5 * 1024 * 1024);
        assert_eq!(ask("setItem", &format!(r#"["big","{big}"]"#), ""), r#"{"ok":false,"gen":2}"#);
        assert_eq!(ask("getItem", r#"["big"]"#, ""), r#"{"ok":null,"gen":2}"#);
        assert_eq!(ask("getItem", r#"["k"]"#, r#","gen":1"#), r#"{"bridgeNew":2}"#);
        // the forwarded route's dispatch sees the same store, and its write is read here
        let forwarded = |call: &str, args: Value| json!({"op": "storage", "origin": "http://a.test", "area": "localStorage",
            "call": call, "args": args, "site": "http://a.test", "top": "http://a.test"});
        assert_eq!(sync_api::call(&forwarded("getItem", json!(["k"])), &stores, &SyncState::default()).unwrap().unwrap(), "v");
        sync_api::call(&forwarded("setItem", json!(["f", "1"])), &stores, &SyncState::default()).unwrap().unwrap();
        assert_eq!(ask("names", "[]", ""), r#"{"ok":["k","s","f"],"gen":2}"#);
        assert_eq!(ask("removeItem", r#"["k"]"#, ""), r#"{"ok":null,"gen":2}"#);
        assert_eq!(ask("clear", "[]", ""), r#"{"ok":null,"gen":2}"#);
        assert_eq!(sync_api::call(&forwarded("length", json!([])), &stores, &SyncState::default()).unwrap().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permissions_are_answered_in_the_granted_partition() {
        // (task 6a3e0) permissions and navigator.storage over a runtime's connection: the grant's
        // site and top-level site whatever the request says, so an origin of another site is refused
        // and a third-party partition does not read the profile's first-party decisions; the
        // request's secure bit; the same store as the forwarded calls (sync_api::call), so a
        // persist() granted on one route reads persisted on the other; no decision is ever written
        // for a prompt
        let dir = std::env::temp_dir().join(format!("mrt-direct-permissions-{:032x}", rand::random::<u128>()));
        let profile = dir.join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        {
            let db = rusqlite::Connection::open(profile.join("permissions.sqlite")).unwrap();
            db.execute_batch("CREATE TABLE moz_perms(origin TEXT,type TEXT,permission INT,expireType INT,expireTime INT);
                INSERT INTO moz_perms VALUES ('https://a.test','desktop-notification',1,0,0), ('https://a.test','geo',2,0,0),
                ('https://a.test','persistent-storage',1,0,0), ('https://b.test','desktop-notification',1,0,0);").unwrap();
        }
        let path = dir.join("socket");
        let stores = Arc::new(Mutex::new(Stores::default()));
        for top in ["https://a.test", "https://c.test"] {
            stores.lock().unwrap().open_in_profile(&dir.join("store"), "https://a.test", top, false, Some(&profile));
        }
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let sync = SyncState::default();
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets, gl, sync.clone(), ws::Network::from_env()).unwrap();
        let connect = |top: &str| {
            let grant = server.grant(&json!({"site": "https://a.test", "top": top, "doc": null, "gen": 2})).unwrap();
            let mut stream = UnixStream::connect(&path).unwrap();
            writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
            let reader = BufReader::new(stream.try_clone().unwrap());
            (stream, reader)
        };
        let ask = |(stream, reader): &mut (UnixStream, BufReader<UnixStream>), req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            assert_eq!(report.trim_end(), "null");
            serde_json::from_str::<Value>(&reply).unwrap()
        };
        let req = |call: &str, extra: Value| {
            let mut req = json!({"op": "permissions", "origin": "https://a.test", "secure": true, "call": call, "gen": 2});
            req.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            req
        };
        let mut first = connect("https://a.test");
        let query = |name: &str| req("query", json!({"desc": {"name": name}}));
        // the request's site and top are not the partition: the grant's are
        assert_eq!(ask(&mut first, req("query", json!({"desc": {"name": "notifications"}, "site": "https://b.test", "top": "https://b.test"}))),
                   json!({"ok": {"value": {"name": "notifications", "state": "granted"}, "ms": 0}, "gen": 2}));
        assert_eq!(ask(&mut first, query("geolocation"))["ok"]["value"]["state"], "denied");
        assert_eq!(ask(&mut first, query("camera"))["ok"]["value"]["state"], "prompt");
        assert_eq!(ask(&mut first, req("notification", json!({}))), json!({"ok": {"value": "granted", "ms": 0}, "gen": 2}));
        assert_eq!(ask(&mut first, req("geolocation", json!({})))["ok"]["value"], json!({"code": 1}));
        // another site's origin: refused, whatever the request names as its site
        assert_eq!(ask(&mut first, req("query", json!({"origin": "https://b.test", "site": "https://b.test", "desc": {"name": "notifications"}})))["ok"]["error"]["name"], "SecurityError");
        // an insecure context: notifications denied, navigator.storage refused
        assert_eq!(ask(&mut first, req("notification", json!({"secure": false})))["ok"]["value"], "denied");
        assert_eq!(ask(&mut first, req("estimate", json!({"secure": false})))["ok"]["error"]["name"], "SecurityError");
        assert_eq!(ask(&mut first, req("persisted", json!({})))["ok"]["value"], false);
        assert_eq!(ask(&mut first, req("persist", json!({})))["ok"]["value"], true);
        assert_eq!(ask(&mut first, req("query", json!({"desc": {"name": "nope"}})))["ok"]["error"]["name"], "TypeError");
        assert_eq!(ask(&mut first, req("persisted", json!({"gen": 1}))), json!({"bridgeNew": 2}));
        // the forwarded route reads the persist() the direct one made
        let forwarded = json!({"op": "permissions", "origin": "https://a.test", "secure": true, "call": "persisted",
                               "site": "https://a.test", "top": "https://a.test"});
        assert_eq!(sync_api::call(&forwarded, &stores, &sync).unwrap().unwrap()["value"], true);
        // a third-party partition: no first-party decision of the profile, so persist() prompts
        // (pending) and nothing is stored
        let mut third = connect("https://c.test");
        assert_eq!(ask(&mut third, query("notifications"))["ok"]["value"]["state"], "prompt");
        assert_eq!(ask(&mut third, req("requestNotification", json!({})))["ok"]["value"], "default");
        assert_eq!(ask(&mut third, req("persist", json!({})))["ok"], json!({"pending": true, "ms": 0}));
        assert_eq!(ask(&mut third, req("persisted", json!({})))["ok"]["value"], false);
        let mut stores = stores.lock().unwrap();
        let store = stores.get("https://a.test", "https://c.test", false).unwrap();
        let saved: i64 = store.conn.query_row("SELECT count(*) FROM permissions", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, 0);
        drop(stores);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn indexeddb_state_is_shared_by_both_transports() {
        // (task 9a797) IndexedDB over a runtime's connection: the grant's site and top-level site
        // whatever the request says, the request's foreign-ancestor bit, origin and client; the same
        // connections and transactions as the forwarded calls (sync_api::call), so an upgrade asked
        // on one route is blocked by a connection opened on the other, and each client takes its own
        // versionchange events; the page's property order and a lone surrogate kept
        let dir = std::env::temp_dir().join(format!("mrt-direct-idb-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        let stores = Arc::new(Mutex::new(Stores::default()));
        for ancestor in [false, true] {
            stores.lock().unwrap().open_in(&dir, "http://a.test", "http://a.test", ancestor);
        }
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let sync = SyncState::default();
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets, gl, sync.clone(), ws::Network::from_env()).unwrap();
        let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "gen": 2})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        // (raw lines: serde_json takes no lone surrogate escape)
        let mut ask_line = |req: &str| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            assert_eq!(report.trim_end(), "null");
            reply.trim_end().to_string()
        };
        let mut direct = |call: &str, rest: &str| {
            let line = ask_line(&format!(r#"{{"op":"idb","origin":"http://a.test","client":"c1","call":"{call}"{rest}}}"#));
            (serde_json::from_str::<Value>(&surrogates::read_line(&line)).unwrap(), line)
        };
        let forwarded = |call: &str, rest: Value| {
            let mut req = json!({"op": "idb", "origin": "http://a.test", "client": "c2", "call": call, "site": "http://a.test", "top": "http://a.test"});
            req.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            sync_api::call(&req, &stores, &sync).unwrap().unwrap()
        };
        // an upgrade on the direct route, with the request's site and top-level site ignored
        let (open, _) = direct("open", r#","name":"db","version":1,"site":"http://b.test","top":"http://b.test""#);
        assert_eq!(open["gen"], 2);
        let state = &open["ok"]["value"]["state"];
        assert_eq!(state["kind"], "upgradeneeded");
        let tx = state["tx"].to_string();
        direct("schema", &format!(r#","tx":{tx},"method":"createObjectStore","name":"s","options":{{}}"#));
        assert_eq!(direct("commit", &format!(r#","tx":{tx}"#)).0["ok"]["value"], json!({"complete": true}));
        let (done, _) = direct("openWait", &format!(r#","req":{}"#, open["ok"]["value"]["req"]));
        assert_eq!(done["ok"]["value"]["state"]["kind"], "success");
        let db1 = done["ok"]["value"]["state"]["db"]["id"].to_string();
        // a record whose properties are not in sorted order, with a lone surrogate
        let (tx, _) = direct("transaction", &format!(r#","db":{db1},"stores":["s"],"mode":"readwrite""#));
        let tx = tx["ok"]["value"]["tx"].to_string();
        let (put, _) = direct("request", &format!(r#","tx":{tx},"store":"s","method":"put","args":[{{"v":{{"z":1,"a":"\ud800x"}}}},{{"v":1}}]"#));
        assert!(put["ok"].get("throw").is_none(), "{put}");
        direct("commit", &format!(r#","tx":{tx}"#));
        // the forwarded route opens the same database at its version and reads the record
        let opened = forwarded("open", json!({"name": "db", "version": 1}));
        assert_eq!(opened["value"]["state"]["kind"], "success");
        let db2 = opened["value"]["state"]["db"]["id"].clone();
        let tx = forwarded("transaction", json!({"db": db2, "stores": ["s"], "mode": "readonly"}))["value"]["tx"].clone();
        let got = forwarded("request", json!({"tx": tx, "store": "s", "method": "get", "args": [{"v": 1}]}));
        assert_eq!(got["value"]["result"]["z"], 1);
        assert_eq!(got["value"]["result"].as_object().unwrap().keys().collect::<Vec<_>>(), ["z", "a"]);
        forwarded("commit", json!({"tx": tx}));
        // and the direct route's read keeps the order and the surrogate
        let (tx, _) = direct("transaction", &format!(r#","db":{db1},"stores":["s"],"mode":"readonly""#));
        let tx = tx["ok"]["value"]["tx"].to_string();
        let (_, raw) = direct("request", &format!(r#","tx":{tx},"store":"s","method":"get","args":[{{"v":1}}]"#));
        assert!(raw.contains(r#""result":{"z":1,"a":"\ud800x"}"#), "{raw}");
        direct("commit", &format!(r#","tx":{tx}"#));
        // an upgrade asked on the forwarded route waits for the direct route's connection. The
        // versionchange event is the direct client's, taken at its next call, and the upgrade is
        // blocked once both clients have run theirs
        let upgrade = forwarded("open", json!({"name": "db", "version": 2}));
        assert_eq!(upgrade["value"]["state"]["kind"], "pending");
        let req = upgrade["value"]["req"].clone();
        let versionchange = |events: &Value| events.as_array().unwrap().iter().map(|e| (e["db"].to_string(), e["type"].clone())).collect::<Vec<_>>();
        assert_eq!(versionchange(&upgrade["events"]), [(db2.to_string(), json!("versionchange"))]);
        let (poll, _) = direct("poll", "");
        assert_eq!(versionchange(&poll["ok"]["events"]), [(db1.clone(), json!("versionchange"))]);
        forwarded("versionchanged", json!({"db": db2, "req": req}));
        assert_eq!(forwarded("openWait", json!({"req": req}))["value"]["state"]["kind"], "pending");
        direct("versionchanged", &format!(r#","db":{db1},"req":{req}"#));
        assert_eq!(forwarded("openWait", json!({"req": req}))["value"]["state"]["kind"], "blocked");
        forwarded("close", json!({"db": db2}));
        assert_eq!(forwarded("openWait", json!({"req": req}))["value"]["state"]["kind"], "pending");
        direct("close", &format!(r#","db":{db1}"#));
        assert_eq!(forwarded("openWait", json!({"req": req}))["value"]["state"]["kind"], "upgradeneeded");
        // the grant's partition whatever ancestor bit the request names (task d74f0); another
        // origin of the site has no databases
        assert_eq!(direct("databases", r#","ancestor":true"#).0["ok"]["value"], json!([{"name": "db", "version": 1}]));
        assert_eq!(direct("databases", "").0["ok"]["value"], json!([{"name": "db", "version": 1}]));
        let (other, _) = direct("databases", r#","origin":"http://x.a.test""#);
        assert_eq!(other["ok"]["value"], json!([]));
        assert_eq!(direct("databases", r#","gen":1"#).0, json!({"bridgeNew": 2}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn indexeddb_clients_are_released_when_their_channel_ends() {
        // (task a3732feb) a killed runtime sends no release: the end of its channel closes its
        // connections and aborts its transactions, so that another window's upgrade goes on. A client
        // that went on over the launcher's route keeps its own.
        let dir = std::env::temp_dir().join(format!("mrt-direct-idb-end-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        let stores = Arc::new(Mutex::new(Stores::default()));
        stores.lock().unwrap().open_in(&dir, "http://a.test", "http://a.test", false);
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let sync = SyncState::default();
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets, gl, sync.clone(), ws::Network::from_env()).unwrap();
        let call = |client: &str, call: &str, rest: Value| {
            let mut req = json!({"op": "idb", "origin": "http://a.test", "client": client, "call": call});
            req.as_object_mut().unwrap().extend(rest.as_object().unwrap().clone());
            req
        };
        let forwarded = |mut req: Value| {
            req["site"] = json!("http://a.test");
            req["top"] = json!("http://a.test");
            sync_api::call(&req, &stores, &sync).unwrap().unwrap()["value"].clone()
        };
        let channel = || {
            let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "gen": 1})).unwrap();
            let mut stream = UnixStream::connect(&path).unwrap();
            writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
            let reader = BufReader::new(stream.try_clone().unwrap());
            (stream, reader)
        };
        let ask = |(stream, reader): &mut (UnixStream, BufReader<UnixStream>), req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            serde_json::from_str::<Value>(&reply).unwrap()["ok"]["value"].clone()
        };
        // two databases of version 1 with a store, each held by a client of its own channel
        let hold = |client: &str, name: &str| {
            let mut direct = channel();
            let open = ask(&mut direct, call(client, "open", json!({"name": name, "version": 1})));
            let tx = open["state"]["tx"].clone();
            ask(&mut direct, call(client, "schema", json!({"tx": tx, "method": "createObjectStore", "name": "s", "options": {}})));
            ask(&mut direct, call(client, "commit", json!({"tx": tx})));
            let done = ask(&mut direct, call(client, "openWait", json!({"req": open["req"]})));
            assert_eq!(done["state"]["kind"], "success");
            (direct, done["state"]["db"]["id"].clone())
        };
        let (mut killed, db) = hold("killed", "one");
        let (moved, kept) = hold("moved", "two");
        let tx = ask(&mut killed, call("killed", "transaction", json!({"db": db, "stores": ["s"], "mode": "readwrite"})))["tx"].clone();
        ask(&mut killed, call("killed", "request", json!({"tx": tx, "store": "s", "method": "put", "args": [{"v": 1}, {"v": 1}]})));
        forwarded(call("moved", "poll", json!({})));
        let upgrades: Vec<Value> = ["one", "two"].iter().map(|name| forwarded(call("asks", "open", json!({"name": name, "version": 2})))).collect();
        assert!(upgrades.iter().all(|u| u["state"]["kind"] == "pending"), "{upgrades:?}");
        let kind = |i: usize| forwarded(call("asks", "openWait", json!({"req": upgrades[i]["req"]})))["state"].clone();

        drop(moved);
        drop(killed);
        let end = Instant::now() + Duration::from_secs(10);
        let mut state = kind(0);
        while state["kind"] == "pending" && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
            state = kind(0);
        }
        assert_eq!(state["kind"], "upgradeneeded");
        // the write of the transaction that was open is not kept
        let count = forwarded(call("asks", "request", json!({"tx": state["tx"], "store": "s", "method": "count", "args": []})));
        assert_eq!(count["result"], 0, "{count}");
        // (its channel ended first, but may be handled last)
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(kind(1)["kind"], "pending");
        forwarded(call("moved", "close", json!({"db": kept})));
        assert_eq!(kind(1)["kind"], "upgradeneeded");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crypto_keys_are_shared_and_kept_by_the_granted_partition() {
        // (task 4ea38) Web Crypto over a runtime's connection: the grant's site and top-level site,
        // whatever the request says; one key table with the forwarded route (sync_api::call), so a
        // key imported on either is used on the other; another partition does not have it
        let dir = std::env::temp_dir().join(format!("mrt-direct-crypto-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        std::fs::create_dir_all(&dir).unwrap();
        let stores = Arc::new(Mutex::new(Stores::default()));
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let keys = SyncState::default();
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets, gl, keys.clone(), ws::Network::from_env()).unwrap();
        let grant = server.grant(&json!({"site": "http://a.test", "top": "http://a.test", "doc": null, "gen": 2})).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut ask = |req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            assert_eq!(report.trim_end(), "null");
            serde_json::from_str::<Value>(&reply).unwrap()
        };
        let raw = json!({"$b": "AAECAwQFBgcICQoLDA0ODw==", "$t": "Uint8Array"});
        let iv = json!({"$o": [["name", "AES-GCM"], ["iv", {"$b": "AAAAAAAAAAAAAAAA", "$t": "Uint8Array"}]]});
        let data = json!({"$b": "aGk=", "$t": "Uint8Array"});
        // a non-extractable key imported over the connection, naming another site
        let import = json!({"op": "crypto", "call": "importKey", "site": "http://b.test", "top": "http://b.test", "gen": 2,
                            "args": ["raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]], "keys": [], "newIds": ["t-1"]});
        let imported = ask(import);
        assert_eq!(imported["gen"], 2);
        assert_eq!(imported["ok"]["result"]["$key"]["extractable"], false);
        let encrypt = |site: &str| json!({"op": "crypto", "call": "encrypt", "site": site, "top": site,
                                          "args": [iv, {"$k": "t-1"}, data], "keys": ["t-1"], "newIds": []});
        let direct = ask(encrypt("http://b.test"));
        assert!(direct["ok"]["result"]["$b"].is_string(), "{direct}");
        // the forwarded route in the grant's partition has the key; in another partition it is missing
        let forwarded = sync_api::call(&encrypt("http://a.test"), &stores, &keys).unwrap().unwrap();
        assert_eq!(forwarded, direct["ok"]);
        assert_eq!(sync_api::call(&encrypt("http://b.test"), &stores, &keys).unwrap().unwrap(), json!({"missing": ["t-1"]}));
        // a key the forwarded route made is used over the connection
        let generate = json!({"op": "crypto", "call": "generateKey", "site": "http://a.test", "top": "http://a.test",
                              "args": [{"$o": [["name", "HMAC"], ["hash", "SHA-256"]]}, false, ["sign"]], "keys": [], "newIds": ["t-2"]});
        assert!(sync_api::call(&generate, &stores, &keys).unwrap().unwrap()["result"]["$key"]["material"].is_object());
        let sign = json!({"op": "crypto", "call": "sign", "args": ["HMAC", {"$k": "t-2"}, data], "keys": ["t-2"], "newIds": []});
        assert_eq!(ask(sign.clone())["ok"]["result"]["$b"].as_str().map(str::len), Some(44));
        // an older generation, then forget: every key of the partition gone, asked again by its material
        assert_eq!(ask(json!({"op": "crypto", "call": "token", "gen": 1})), json!({"bridgeNew": 2}));
        assert_eq!(ask(json!({"op": "crypto", "call": "forget"})), json!({"ok": null, "gen": 2}));
        assert_eq!(ask(sign), json!({"ok": {"missing": ["t-2"]}, "gen": 2}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A WebSocket server for the tests: `/slow` answers its 101 after 1.5 s, `/fail` with a 404,
    /// `/slow-fail` with one after 0.3 s;
    /// each 101 sets the cookie `ws=1`. The close code of each close frame a client sends goes to
    /// the receiver, as (path, code).
    fn ws_server() -> (u16, std::sync::mpsc::Receiver<(String, u16)>) {
        use base64::Engine;
        use sha1::Digest;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), tx) = (stream, tx.clone()) else { break };
                std::thread::spawn(move || {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap_or("").trim().to_string();
                    if path == "/slow-fail" {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    if path.ends_with("fail") {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        return;
                    }
                    if path == "/slow" {
                        std::thread::sleep(Duration::from_millis(1500));
                    }
                    let accept = base64::engine::general_purpose::STANDARD
                        .encode(sha1::Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
                    let _ = write!(stream, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nSet-Cookie: ws=1; Path=/\r\n\r\n");
                    // the client's frames: on a close frame, its code, and the close answered
                    let mut frame = [0u8; 6];
                    while stream.read_exact(&mut frame).is_ok() {
                        let len = (frame[1] & 0x7f) as usize;
                        let mut payload = vec![0u8; len];
                        if stream.read_exact(&mut payload).is_err() {
                            break;
                        }
                        let data: Vec<u8> = payload.iter().enumerate().map(|(i, b)| b ^ frame[2 + i % 4]).collect();
                        if frame[0] & 0x0f == 0x8 {
                            let _ = tx.send((path.clone(), data.get(..2).map_or(1005, |c| u16::from_be_bytes([c[0], c[1]]))));
                            let _ = stream.write_all(&[0x88, 2, data[0], data[1]]);
                            break;
                        }
                    }
                });
            }
        });
        (port, rx)
    }

    #[test]
    fn websockets_are_the_grant_s_and_close_with_their_channel() {
        // (task 8b043) WebSocket calls over a runtime's connection: the grant's partition; a held
        // handshake holds up no other client's document.cookie or poll; a channel's connections
        // close as going-away (1001) when it ends; the launcher's route sees the same table
        let dir = std::env::temp_dir().join(format!("mrt-direct-ws-{:032x}", rand::random::<u128>()));
        let path = dir.join("socket");
        let site = "http://127.0.0.1";
        let stores = Arc::new(Mutex::new(Stores::default()));
        stores.lock().unwrap().open_in(&dir, site, site, false);
        let sockets = Arc::new(Mutex::new(Sockets::default()));
        let gl = GlThread::spawn(stores.clone(), sockets.clone());
        let server = DirectFetch::listen(&path, Arc::new(Mutex::new(fetch_jobs::Jobs::default())), stores.clone(), sockets.clone(), gl, SyncState::default(), ws::Network::from_env()).unwrap();
        let connect = |site: &str| {
            let grant = server.grant(&json!({"site": site, "top": site, "doc": null, "gen": 2})).unwrap();
            let mut stream = UnixStream::connect(&path).unwrap();
            writeln!(stream, "{}", grant["token"].as_str().unwrap()).unwrap();
            let reader = BufReader::new(stream.try_clone().unwrap());
            (stream, reader)
        };
        let ask = |(stream, reader): &mut (UnixStream, BufReader<UnixStream>), req: Value| {
            writeln!(stream, "{req}").unwrap();
            let (mut report, mut reply) = (String::new(), String::new());
            reader.read_line(&mut report).unwrap();
            reader.read_line(&mut reply).unwrap();
            (serde_json::from_str::<Value>(&report).unwrap(), serde_json::from_str::<Value>(&reply).unwrap())
        };
        let (port, closes) = ws_server();
        let open = |path: &str| json!({"op": "ws", "call": "open", "url": format!("ws://127.0.0.1:{port}{path}"), "origin": site, "gen": 2});

        // the polls of a connection until one brings events: its report and the events
        let polled = |client: &mut (UnixStream, BufReader<UnixStream>), id: u64| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let (report, reply) = ask(client, json!({"op": "ws", "call": "poll", "ids": [id], "ages": [0]}));
                let events = reply["ok"][id.to_string()].clone();
                if events.as_array().is_some_and(|e| !e.is_empty()) {
                    return (report, events);
                }
                assert!(report.is_null(), "{report}");
                assert!(Instant::now() < deadline, "no event of connection {id}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        // a handshake the server holds for 1.5 s: open returns without it (B551), and
        // document.cookie and a poll answer meanwhile; a poll brings its open event, with a report
        let mut first = connect(site);
        let mut second = connect(site);
        let t = Instant::now();
        let (report, reply) = ask(&mut first, open("/slow"));
        let id = reply["ok"]["id"].as_u64().unwrap();
        assert_eq!(reply["ok"]["events"], json!([]), "{reply}");
        assert_eq!(report["request"]["call"], "open");
        assert_eq!(report["reply"]["ok"]["events"], json!([]));
        assert_eq!(ask(&mut second, json!({"op": "cookie", "url": "http://127.0.0.1/"})).1, json!({"ok": "", "gen": 2}));
        assert_eq!(ask(&mut second, json!({"op": "ws", "call": "poll", "ids": [id], "ages": [0]})), (Value::Null, json!({"ok": {id.to_string(): []}, "gen": 2})));
        assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
        let (report, events) = polled(&mut first, id);
        assert_eq!(events[0]["type"], "open", "{events}");
        assert_eq!(report["request"]["call"], "poll");
        assert_eq!(report["reply"]["ok"], json!({id.to_string(): [{"type": "open", "url": format!("ws://127.0.0.1:{port}/slow")}]}));
        // the handshake's cookie, in the page's jar for document.cookie on any route
        assert_eq!(ask(&mut second, json!({"op": "cookie", "url": "http://127.0.0.1/"})).1["ok"], "ws=1");
        assert_eq!(sync_api::call(&json!({"op": "cookie", "url": "http://127.0.0.1/", "site": site, "top": site}), &stores, &SyncState::default()).unwrap().unwrap(), "ws=1");
        // another document of the partition reaches it; another partition does not; nor an old generation
        assert_eq!(ask(&mut second, json!({"op": "ws", "call": "send", "id": id, "data": "hi"})).1, json!({"ok": null, "gen": 2}));
        let mut other = connect("http://localhost");
        assert_eq!(ask(&mut other, json!({"op": "ws", "call": "poll", "ids": [id], "ages": [0]})).1["ok"], json!({}));
        assert_eq!(ask(&mut other, json!({"op": "ws", "call": "close", "id": id})).1["err"], "ws: no such connection");
        assert_eq!(ask(&mut second, json!({"op": "ws", "call": "poll", "ids": [id], "gen": 1})).1, json!({"bridgeNew": 2}));
        // the launcher's route reaches any connection (its runtime's site and top-level site named)
        let forwarded = json!({"op": "ws", "call": "poll", "ids": [id], "ages": [0], "site": "http://localhost", "top": "http://localhost"});
        assert_eq!(ws::handle(&forwarded, &ws::Network::from_env(), &sockets, &stores, None).unwrap(), json!({id.to_string(): []}));
        // the channel that opened it ends: the server gets a close 1001, and a poll the close event
        drop(first);
        assert_eq!(closes.recv_timeout(Duration::from_secs(5)).unwrap(), ("/slow".to_string(), 1001));
        let deadline = Instant::now() + Duration::from_secs(5);
        let events = loop {
            let events = ask(&mut second, json!({"op": "ws", "call": "poll", "ids": [id], "ages": [0]})).1["ok"][id.to_string()].clone();
            if events.as_array().is_some_and(|e| !e.is_empty()) || Instant::now() > deadline {
                break events;
            }
        };
        assert_eq!(events[0]["type"], "close");
        assert_eq!(events[0]["code"], 1001);
        // a refused handshake: error, then close 1006, in the open's reply or a poll's, and in the
        // report of the one that has it
        for path in ["/fail", "/slow-fail"] {
            let (mut report, reply) = ask(&mut second, open(path));
            let id = reply["ok"]["id"].as_u64().unwrap();
            let mut events = reply["ok"]["events"].as_array().unwrap().clone();
            if path == "/slow-fail" {
                assert!(events.is_empty(), "{reply}");
            }
            if events.is_empty() {
                let (late, first) = polled(&mut second, id);
                assert_eq!(late["reply"]["ok"], json!({id.to_string(): [{"type": "error", "url": format!("ws://127.0.0.1:{port}{path}")}]}));
                (report, events) = (Value::Null, first.as_array().unwrap().clone());
            }
            // (the close is pushed just after the error: it may come with the next poll)
            if events.len() == 1 {
                events.extend(polled(&mut second, id).1.as_array().unwrap().clone());
            }
            let types: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
            assert_eq!(types, ["error", "close"]);
            assert_eq!(events[1]["code"], 1006);
            if !report.is_null() {
                assert_eq!(report["reply"]["ok"]["events"][0], json!({"type": "error"}));
            }
        }
        // a closed window's connections, on either route (task a02c9): another partition's release
        // does not reach them; their own channel's, or the launcher's, closes them as going away
        let mut third = connect(site);
        let id = ask(&mut third, open("/direct")).1["ok"]["id"].as_u64().unwrap();
        assert_eq!(ask(&mut other, json!({"op": "ws", "call": "release", "ids": [id]})).1["ok"], Value::Null);
        assert!(closes.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(ask(&mut third, json!({"op": "ws", "call": "release", "ids": [id]})).1["ok"], Value::Null);
        assert_eq!(closes.recv_timeout(Duration::from_secs(5)).unwrap(), ("/direct".to_string(), 1001));
        let net = ws::Network::from_env();
        let piped = |req: Value| ws::handle(&json!({"op": "ws", "site": site, "top": site, "origin": site, "secure": false, "url": format!("ws://127.0.0.1:{port}/piped"), "ids": req["ids"], "call": req["call"]}), &net, &sockets, &stores, None).unwrap();
        let id = piped(json!({"call": "open"}))["id"].as_u64().unwrap();
        piped(json!({"call": "release", "ids": [id]}));
        assert_eq!(closes.recv_timeout(Duration::from_secs(5)).unwrap(), ("/piped".to_string(), 1001));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn head_stops_at_body_or_head_end_only() {
        assert_eq!(
            head_text(b"<head><bodyx><title>t</title></HEAD  ><body>"),
            "<head><bodyx><title>t</title>"
        );
        assert_eq!(head_text(b"<p>no head"), "<p>no head");
        assert_eq!(head_text(b"<meta><body\n>"), "<meta>");
    }
}
