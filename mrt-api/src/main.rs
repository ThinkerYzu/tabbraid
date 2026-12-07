// mrt-api: an API process beside the bridge tab (SPEC decision 27; DESIGN "Phase 6: an API process
// beside the bridge tab"). The driver (bench/mini_realsites.py, API_PROCESS) starts one per site and
// sends it the runtime's forwarded calls of the kinds it serves, one JSON line each, as the runtime
// wrote them, with the site and the top-level site of the runtime that made the call added. Each
// reply is one JSON line, as the bridge tab's would be: {"ok": value} or {"err": message}.
//
// Nothing is global: every store is keyed by the request's site and top-level site (the partition
// key of Firefox's Total Cookie Protection), so one process can later serve several sites. The
// cookie jar and localStorage are on disk, one SQLite file per partition in API_STORE, seeded from
// the test profile in API_PROFILE (store.rs). fetch, XHR and script sources go to the network
// (fetch.rs), through API_PROXY when the run is a replay, and so do WebSockets (ws.rs) and the
// media element resources an HTTP viewer loads through the driver (`media`, fetch.rs, GAPS B172).
// Browser identity (env.rs) uses standalone defaults or an explicit API_ENV comparison profile. The page's WebGL
// contexts are real OpenGL ES contexts here (webgl.rs, GAPS B169).
//
// `mrt-api --site URL...` prints each URL's site (Services.eTLD.getSite's form, store.rs site_of),
// one a line, for a driver that has no Firefox to ask.

mod cookie;
mod crypto;
mod direct_fetch;
mod env;
mod fetch;
mod fetch_jobs;
mod gl;
mod image;
mod idb;
mod media;
mod permissions;
mod policy;
mod js;
mod prims;
mod prtime;
mod storage;
mod store;
mod surrogates;
mod sync_api;
mod webgl;
mod ws;

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[cfg(not(target_os = "macos"))]
unsafe extern "C" {
    fn malloc_trim(pad: usize) -> i32;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
}

/// The `trim` op, for the driver's memory measurement (BRIDGE_MEMORY, DESIGN "Phase 6"): what memory
/// pressure would take from the process. The stores' caches and the idle connections go, then glibc
/// gives its free pages back. The stores' contents, the crypto keys and open WebSockets stay.
fn trim(stores: &store::Stores, net: &mut fetch::Net, jobs: &mut fetch_jobs::Jobs) -> Value {
    stores.shrink();
    net.drop_idle();
    jobs.drop_idle();
    // SAFETY: malloc_trim only returns free heap memory to the system
    #[cfg(not(target_os = "macos"))]
    unsafe { malloc_trim(0) };
    #[cfg(target_os = "macos")]
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    Value::Null
}

fn main() {
    webgl::prefer_software();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--site") {
        for u in &args[1..] {
            println!("{}", url::Url::parse(u).map(|u| store::site_of(&u)).unwrap_or_default());
        }
        return;
    }
    if args.as_slice() == ["--default-env"] {
        println!("{}", env::defaults());
        return;
    }
    // the crypto keys of each partition (a site, under one top-level site), which the direct channel
    // uses too (sync_api.rs, task 4ea38); the cookie jars and localStorage, on disk, are the stores'
    let keys = sync_api::CryptoKeys::default();
    let shared_stores = std::sync::Arc::new(std::sync::Mutex::new(store::Stores::default()));
    let fetch_jobs = Arc::new(Mutex::new(fetch_jobs::Jobs::default()));
    let sockets = Arc::new(Mutex::new(ws::Sockets::default()));
    // the page's WebGL contexts (GAPS B169), on their own thread, made at the first `webgl` request
    let gl = webgl::GlThread::spawn(shared_stores.clone(), sockets.clone());
    let ws_net = ws::Network::from_env();
    let direct = std::env::var_os("API_FETCH_SOCKET").map(|path| {
        direct_fetch::DirectFetch::listen(path.as_ref(), fetch_jobs.clone(), shared_stores.clone(), sockets.clone(), gl.clone(), keys.clone(), ws_net.clone())
            .expect("mrt-api: direct fetch socket")
    });
    let mut databases = std::collections::HashMap::<(String, String, bool, String), idb::State>::new();
    let mut net = fetch::Net::from_env();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&surrogates::read_line(&line)) {
            Err(e) => json!({ "err": format!("mrt-api: bad request: {e}") }),
            Ok(mut req) => {
                // localStorage and IndexedDB keep a lone surrogate; the others see U+FFFD
                if !matches!(req.get("op").and_then(Value::as_str), Some("storage" | "idb")) {
                    surrogates::make_lossy(&mut req);
                }
                let field = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let (site, top) = (field("site"), field("top"));
                // a window whose site is the top-level site's but which has another site's frame
                // above it (the driver's `ancestor`): Gecko's partition key with the foreign-ancestor bit
                let ancestor = req.get("ancestor").and_then(Value::as_bool).unwrap_or(false);
                // A live job's poll or cancel reads only the job table (B222): it does not wait for
                // the stores, which a fetch worker may hold while it opens a partition's store or
                // writes the cookies a response set; the page's thread waits on this answer.
                let op = req.get("op").and_then(Value::as_str);
                if matches!(op, Some("fetch" | "image" | "media")) && matches!(req.get("call").and_then(Value::as_str), Some("poll" | "cancel")) {
                    let r = fetch_jobs::handle_shared(&fetch_jobs, &req, &shared_stores, None).map(|mut value| { value.sort_all_objects(); value });
                    let reply = match r { Ok(v) => json!({ "ok": v }), Err(e) => json!({ "err": e }) };
                    if writeln!(out, "{}", surrogates::write_line(reply.to_string())).and_then(|_| out.flush()).is_err() {
                        break;
                    }
                    continue;
                }
                // A batch runs on the WebGL thread, which takes the stores itself (task f6d0a)
                if op == Some("webgl") {
                    let reply = match gl.run(req) { Ok(v) => json!({ "ok": v }), Err(e) => json!({ "err": e }) };
                    if writeln!(out, "{}", surrogates::write_line(reply.to_string())).and_then(|_| out.flush()).is_err() {
                        break;
                    }
                    continue;
                }
                // the cookies a WebSocket's handshake set since the last request (the stores locked
                // before the sockets, the order of every thread: ws.rs, direct_fetch.rs)
                {
                    let mut stores = shared_stores.lock().unwrap();
                    sockets.lock().unwrap().take_cookies(&mut stores);
                }
                // A load that waits on the network takes the stores lock only while it reads or
                // writes a partition's cookies (task ba430): a document's direct channel serves
                // document.cookie from the same stores meanwhile.
                let inline_load = match op {
                    Some("fetch") if req.get("call").is_none() => Some(if req["hold"] == true {
                        direct.as_ref().ok_or("mrt-api: direct fetch disabled".to_string())
                            .and_then(|server| fetch::handle(&req, &mut net, &mut shared_stores.clone())
                                .and_then(|mut reply| server.hold(&req, &mut reply).map(|_| reply)))
                    } else {
                        fetch::handle(&req, &mut net, &mut shared_stores.clone())
                    }),
                    Some("media") if req.get("call").is_none() => Some(fetch::media(&req, &mut net, &mut shared_stores.clone())),
                    _ => None,
                };
                if let Some(r) = inline_load {
                    let reply = match r.map(|mut value| { value.sort_all_objects(); value }) {
                        Ok(v) => json!({ "ok": v }),
                        Err(e) => json!({ "err": e }),
                    };
                    if writeln!(out, "{}", surrogates::write_line(reply.to_string())).and_then(|_| out.flush()).is_err() {
                        break;
                    }
                    continue;
                }
                // A WebSocket call waits on the network without a lock (ws.rs; the direct channel
                // serves them too, task 8b043)
                if op == Some("ws") {
                    let reply = match ws::handle(&req, &ws_net, &sockets, &shared_stores, None).map(|mut value| { value.sort_all_objects(); value }) {
                        Ok(v) => json!({ "ok": v }),
                        Err(e) => json!({ "err": e }),
                    };
                    if writeln!(out, "{}", surrogates::write_line(reply.to_string())).and_then(|_| out.flush()).is_err() {
                        break;
                    }
                    continue;
                }
                // document.cookie and Web Crypto, as the direct channel serves them (sync_api.rs),
                // each holding only its own lock
                if let Some(r) = sync_api::call(&req, &shared_stores, &keys) {
                    let reply = match r.map(|mut value| { value.sort_all_objects(); value }) {
                        Ok(v) => json!({ "ok": v }),
                        Err(e) => json!({ "err": e }),
                    };
                    if writeln!(out, "{}", surrogates::write_line(reply.to_string())).and_then(|_| out.flush()).is_err() {
                        break;
                    }
                    continue;
                }
                let mut stores = shared_stores.lock().unwrap();
                let r = match req.get("op").and_then(Value::as_str) {
                    Some("storage") => stores.get(&site, &top, ancestor).and_then(|s| storage::handle(&req, s)),
                    Some("fetch") if req.get("call").is_some() => fetch_jobs.lock().unwrap().handle(&req, &shared_stores),
                    Some("env") => env::handle(&req),
                    Some("image") if req.get("call").is_some() => fetch_jobs.lock().unwrap().handle(&req, &shared_stores),
                    Some("image") => image::handle(&req, &mut net, &mut stores),
                    // the HTTP viewer's load for its copy as a job (B367): a slow image server must
                    // not hold this process, and with it the page's own requests, for seconds
                    Some("media") if req.get("call").is_some() => fetch_jobs.lock().unwrap().handle(&req, &shared_stores),
                    Some("idb") => stores.get(&site, &top, ancestor).and_then(|s| databases.entry((site.clone(),top.clone(),ancestor,field("origin"))).or_default().handle(&req,s)),
                    Some("mediaType") => Ok(media::handle()),
                    Some("permissions") => stores.get(&site, &top, ancestor).and_then(|s| permissions::handle(&req, s)),
                    Some("trim") => Ok(trim(&stores, &mut net, &mut fetch_jobs.lock().unwrap())),
                    Some("directFetchGrant") => direct.as_ref().ok_or("mrt-api: direct fetch disabled".into())
                        .and_then(|server| server.grant(&req)),
                    op => Err(format!("mrt-api: no op {op:?}")),
                };
                // Existing API replies used serde_json's sorted object order.
                // IndexedDB clone graphs must instead retain JS property order.
                let r = r.map(|mut value| { if req["op"] != "idb" { value.sort_all_objects(); } value });
                match r {
                    Ok(v) => json!({ "ok": v }),
                    Err(e) => json!({ "err": e }),
                }
            }
        };
        if writeln!(out, "{}", surrogates::write_line(reply.to_string())).and_then(|_| out.flush()).is_err() {
            break;
        }
    }
}
