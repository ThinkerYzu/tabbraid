//! The launcher's control pipe grants access to fetch and image jobs on a private Unix socket.
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{fetch_jobs, store::Stores, surrogates, ws::Sockets};

type Grants = Arc<Mutex<HashMap<String, (Instant, Value)>>>;

pub struct DirectFetch(Grants);

impl DirectFetch {
    pub fn listen(
        path: &Path,
        jobs: Arc<Mutex<fetch_jobs::Jobs>>,
        stores: Arc<Mutex<Stores>>,
        sockets: Arc<Mutex<Sockets>>,
    ) -> io::Result<Self> {
        let listener = UnixListener::bind(path)?;
        let grants = Grants::default();
        let shared = grants.clone();
        std::thread::Builder::new()
            .name("direct-fetch".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    let (grants, jobs, stores, sockets) = (
                        shared.clone(),
                        jobs.clone(),
                        stores.clone(),
                        sockets.clone(),
                    );
                    let _ = std::thread::Builder::new()
                        .name("fetch-client".into())
                        .spawn(move || serve(stream, &grants, &jobs, &stores, &sockets));
                }
            })?;
        Ok(Self(grants))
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
        let scope =
            json!({"site": req["site"], "top": req["top"], "doc": req["doc"], "gen": req["gen"]});
        grants.insert(token.clone(), (Instant::now(), scope));
        Ok(json!({"token": token}))
    }
}

fn send(stream: &mut impl Write, reply: Value) -> io::Result<()> {
    writeln!(stream, "{}", surrogates::write_line(reply.to_string()))
}

fn serve(
    stream: UnixStream,
    grants: &Grants,
    jobs: &Mutex<fetch_jobs::Jobs>,
    stores: &Arc<Mutex<Stores>>,
    sockets: &Mutex<Sockets>,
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
        let (report, reply) = match serde_json::from_str(&surrogates::read_line(&line)) {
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
        || !matches!(req["call"].as_str(), Some("start" | "poll" | "cancel"))
    {
        return (
            Value::Null,
            json!({"err": "mrt-api: direct channel accepts fetch and image jobs only"}),
        );
    }
    if !req["gen"].is_null() && req["gen"] != scope["gen"] {
        return (Value::Null, json!({"bridgeNew": scope["gen"]}));
    }
    surrogates::make_lossy(&mut req);
    req["site"] = scope["site"].clone();
    req["top"] = scope["top"].clone();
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
    let mut report = if req["call"] == "poll" && ok["pending"] == true {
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
