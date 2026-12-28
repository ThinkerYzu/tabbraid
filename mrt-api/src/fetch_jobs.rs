//! Finite live HTTP fetches whose completion must not block the runtime (B185), and image loads
//! (op "image", B218), which share their connection limits as Gecko's image loads do; and the
//! HTTP viewer's loads for its copy (op "media", B367), in a queue of their own. A frame's document
//! (a fetch with `navigate` and `frame`, B367) is a job too, served as the inline request is.
//! A large body comes after its start, in pieces (`bodyFollows`, then `body` calls, task 32239a8a).
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use serde_json::{Value, json};
use crate::{fetch, image, store::Stores};

// Workers at once, in all and per host (Firefox's max-persistent-connections-per-server).
// Starts beyond them wait in a queue, as Firefox's connection manager queues them (B206).
const LIMIT: usize = 16;
const HOST_LIMIT: usize = 6;
// Handles a page may hold before a start is refused; only a page that never polls gets here.
const PENDING_LIMIT: usize = 4096;
// The keepalive requests under way at once, of one origin and in all, before the next one is refused
// (dom.fetchKeepalive.request_limit_per_origin and total_request_limit). Firefox counts all of the
// browser's; here each API process counts its own.
const KEEPALIVE_ORIGIN_LIMIT: usize = 256;
const KEEPALIVE_LIMIT: usize = 2048;
type Owner = (String, String, bool, String, Option<DirectOwner>);
type DirectOwner = (String, String); // connection token and operation
fn owner(req: &Value, connection: Option<&str>) -> Owner {
    let text = |k: &str| req[k].as_str().unwrap_or("").to_owned();
    (text("site"), text("top"), req["ancestor"].as_bool().unwrap_or(false), text("origin"), connection.map(|token| (token.to_owned(), text("op"))))
}
/// Whose keepalive requests count together: an origin's. Each opaque origin is one of its own, so
/// those of a direct connection, which is one runtime's, are told apart by it.
fn keepalive_origin(req: &Value, connection: Option<&str>) -> String {
    match req["origin"].as_str().unwrap_or("") {
        "null" => format!("null {}", connection.unwrap_or("")),
        origin => origin.to_owned(),
    }
}
fn host(req: &Value) -> String {
    let url = url::Url::parse(req["url"].as_str().unwrap_or(""));
    url.ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
}
type Answer = Result<Value, String>;
struct Job {
    owner: Owner,
    // Set when a worker takes the request; a queued job does not expire.
    started: Arc<OnceLock<Instant>>,
    answer: Arc<Mutex<mpsc::Receiver<Answer>>>,
}
/// The keepalive requests under way, by the origin that sent them (FetchService's
/// mPendingKeepAliveRequestsPerOrigin).
type KeepaliveCounts = Arc<Mutex<HashMap<String, usize>>>;
/// The place of one keepalive request in the counts, given back when it is dropped.
struct KeepalivePlace {
    counts: KeepaliveCounts,
    origin: String,
}
impl KeepalivePlace {
    /// A place for a request of `origin`, or None when a limit is reached (DoesExceedsKeepaliveResourceLimits).
    fn take(counts: &KeepaliveCounts, origin: String) -> Option<KeepalivePlace> {
        let mut by_origin = counts.lock().unwrap();
        if by_origin.values().sum::<usize>() >= KEEPALIVE_LIMIT || by_origin.get(&origin).is_some_and(|n| *n >= KEEPALIVE_ORIGIN_LIMIT) {
            return None;
        }
        *by_origin.entry(origin.clone()).or_default() += 1;
        Some(KeepalivePlace { counts: counts.clone(), origin })
    }
}
impl Drop for KeepalivePlace {
    fn drop(&mut self) {
        let mut by_origin = self.counts.lock().unwrap();
        if let Some(n) = by_origin.get_mut(&self.origin) {
            *n -= 1;
            if *n == 0 { by_origin.remove(&self.origin); }
        }
    }
}
/// A started request that still waits for the rest of its body.
struct Upload {
    request: Request,
    /// when its start or its last piece came
    heard: Instant,
}
/// How long after its start a job's answer is kept for a page that does not ask for it, and how long an
/// unfinished body is kept after its last piece.
const ABANDONED: Duration = Duration::from_secs(125);
struct Request {
    id: String,
    host: String,
    request: Value,
    started: Arc<OnceLock<Instant>>,
    queued: Instant,
    send: mpsc::Sender<Answer>,
    keepalive: Option<KeepalivePlace>,
    /// a share of Jobs::outliving, for a request that is sent even when its page has gone
    outlives: Option<Arc<()>>,
}
/// Whether the request is sent even when its page has gone: a keepalive fetch (FetchInstance::Cancel
/// leaves it alone) or a beacon (`noBody`; SendBeaconInternal gives it a load group of its own).
fn outlives_page(req: &Value) -> bool {
    req["op"] == "fetch" && (req["keepalive"] == true || req["noBody"] == true)
}
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Request>,
    running: usize,
    by_host: HashMap<String, usize>,
}
impl Queue {
    fn has_room(&self, host: &str) -> bool {
        self.running < LIMIT && self.by_host.get(host).copied().unwrap_or(0) < HOST_LIMIT
    }
    fn take(&mut self, request: &Request) {
        self.running += 1;
        *self.by_host.entry(request.host.clone()).or_default() += 1;
    }
    fn release(&mut self, host: &str) {
        self.running -= 1;
        if let Some(n) = self.by_host.get_mut(host) {
            *n -= 1;
            if *n == 0 { self.by_host.remove(host); }
        }
    }
    /// The oldest waiting request whose host has room, counted as running.
    fn next(&mut self) -> Option<Request> {
        let i = self.waiting.iter().position(|r| self.has_room(&r.host))?;
        let request = self.waiting.remove(i)?;
        self.take(&request);
        Some(request)
    }
}
#[derive(Default)]
pub struct Jobs {
    jobs: HashMap<String, Job>,
    uploads: HashMap<String, Upload>,
    queue: Arc<Mutex<Queue>>,
    // The viewer's copy's loads (op "media", B367): counted apart, so that the copy's images, which
    // only the viewer makes, never hold up the page's own fetches and images.
    viewer_queue: Arc<Mutex<Queue>>,
    keepalive: KeepaliveCounts,
    // Shared with each request, waiting or running, that outlives its page: its count tells how many.
    outliving: Arc<()>,
    // The workers' connection pools (B222), made at the first start; each worker takes a share.
    net: Option<fetch::Net>,
}
/// Runs one worker: fetches `first`, then the queued requests it frees room for, until none can start.
///
/// The caller has already counted `first` as running; `net` is its share of the jobs' connection pools.
fn work(queue: Arc<Mutex<Queue>>, first: Request, stores: Arc<Mutex<Stores>>, mut net: fetch::Net) {
    let mut shared = stores;
    let mut current = first;
    loop {
        let _ = current.started.set(Instant::now());
        if std::env::var_os("MRT_NET_TRACE").is_some() {
            eprintln!("net-trace job {} {} waited {:.0} ms", current.request["op"], &current.request["url"].as_str().unwrap_or("")[..current.request["url"].as_str().unwrap_or("").len().min(90)], current.queued.elapsed().as_secs_f64() * 1000.0);
        }
        let result = if current.request["op"] == "image" {
            image::live(&current.request, &mut net, &mut shared, Duration::from_secs(120))
        } else if current.request["op"] == "media" {
            // (its own deadline and reply, as the op answered inline: a pending reply after 5 s)
            fetch::media(&current.request, &mut net, &mut shared)
        } else if current.request["navigate"] == true && current.request["frame"] == true {
            // (destination iframe, the navigation's deadline and errors, as served inline)
            fetch::handle(&current.request, &mut net, &mut shared)
        } else {
            fetch::live(&current.request, &mut net, &mut shared, Duration::from_secs(120)).map(|mut value| {
                // Real time passed while the page was running, not virtual replay time.
                value["took"] = json!(0);
                value
            })
        };
        // (before the page can see the answer, and send the next one)
        current.keepalive = None;
        let _ = current.send.send(result);
        let mut queue = queue.lock().unwrap();
        queue.release(&current.host);
        match queue.next() { Some(next) => current = next, None => return }
    }
}
impl Jobs {
    /// Drops the workers' idle connections (the `trim` op): the next start makes new pools; a
    /// running worker keeps its share until it ends.
    pub fn drop_idle(&mut self) {
        self.net = None;
    }

    pub fn handle(&mut self, req: &Value, stores: &Arc<Mutex<Stores>>) -> Result<Value, String> {
        self.handle_owned(req, stores, None)
    }

    /// Forgets the jobs of a closed connection. Its waiting requests are dropped, but for those that
    /// outlive their page: they are still sent, and nobody gets the answer.
    pub fn disconnect(&mut self, connection: &str) {
        let ids: std::collections::HashSet<_> = self.jobs.iter()
            .filter(|(_, job)| job.owner.4.as_ref().is_some_and(|(token, _)| token == connection))
            .map(|(id, _)| id.clone())
            .collect();
        self.jobs.retain(|id, _| !ids.contains(id));
        self.uploads.retain(|id, _| !ids.contains(id));
        // (the viewer's media loads on the launcher's connection wait in their own queue, task 2b7f7)
        for queue in [&self.queue, &self.viewer_queue] {
            queue.lock().unwrap().waiting.retain(|request| request.outlives.is_some() || !ids.contains(&request.id));
        }
    }

    /// Drops every waiting request that does not outlive its page, as all pages of this process have gone.
    pub fn leave(&mut self) {
        self.uploads.clear();
        for queue in [&self.queue, &self.viewer_queue] {
            queue.lock().unwrap().waiting.retain(|request| request.outlives.is_some());
        }
    }

    /// How many requests that outlive their page wait or run.
    pub fn outliving(&self) -> usize {
        Arc::strong_count(&self.outliving) - 1
    }

    /// Runs `request` now, or queues it until its host has room.
    fn run(&mut self, request: Request, stores: &Arc<Mutex<Stores>>) -> Result<(), String> {
        let shared = if request.request["op"] == "media" { &self.viewer_queue } else { &self.queue }.clone();
        let mut queue = shared.lock().unwrap();
        if !queue.has_room(&request.host) {
            queue.waiting.push_back(request);
            return Ok(());
        }
        queue.take(&request);
        let host = request.host.clone();
        let (jobs, stores) = (shared.clone(), stores.clone());
        let net = self.net.get_or_insert_with(fetch::Net::from_env).share();
        let worker = std::thread::Builder::new().name(format!("fetch-{}", request.id))
            .spawn(move || work(jobs, request, stores, net));
        worker.map(|_| ()).map_err(|e| {
            queue.release(&host);
            format!("mrt-api: fetch worker: {e}")
        })
    }

    pub fn handle_owned(&mut self, req: &Value, stores: &Arc<Mutex<Stores>>, connection: Option<&str>) -> Answer {
        match req["call"].as_str().unwrap_or("") {
            "start" => {
                // Abandoned delivery handles expire after the bounded worker deadline.
                self.uploads.retain(|id, upload| {
                    let kept = upload.heard.elapsed() < ABANDONED;
                    if !kept { self.jobs.remove(id); }
                    kept
                });
                self.jobs.retain(|_, j| j.started.get().is_none_or(|t| t.elapsed() < ABANDONED));
                if self.jobs.len() >= PENDING_LIMIT {
                    return Err("mrt-api: live fetch capacity exceeded".into());
                }
                // Do not reuse an old request's id after the API process restarts.
                // Strings also avoid JSON/JavaScript's 53-bit integer precision limit.
                let id = loop {
                    let id = format!("{:032x}", rand::random::<u128>());
                    if !self.jobs.contains_key(&id) { break id; }
                };
                let (send, answer) = mpsc::channel();
                let started = Arc::new(OnceLock::new());
                let counted = req["op"] == "fetch" && req["keepalive"] == true;
                let keepalive = if counted { KeepalivePlace::take(&self.keepalive, keepalive_origin(req, connection)) } else { None };
                let refused = counted && keepalive.is_none();
                let request = Request { id: id.clone(), host: host(req), request: req.clone(), started: started.clone(), queued: Instant::now(), send, keepalive, outlives: outlives_page(req).then(|| self.outliving.clone()) };
                if refused {
                    // (a job all the same: the page sees the error in a later task, as in Firefox)
                    let _ = started.set(Instant::now());
                    let _ = request.send.send(Err(format!("{} (too many keepalive requests)", fetch::NETWORK_ERROR)));
                } else if req["op"] == "fetch" && req["bodyFollows"] == true {
                    self.uploads.insert(id.clone(), Upload { request, heard: Instant::now() });
                } else {
                    self.run(request, stores)?;
                }
                self.jobs.insert(id.clone(), Job { owner: owner(req, connection), started, answer: Arc::new(Mutex::new(answer)) });
                Ok(json!({"job": id, "pending": true}))
            }
            // The next piece of a request's body, text or base64; the `last` one sends the request.
            // (each piece but the last is a multiple of 3 bytes, so its base64 has no padding)
            "body" => {
                let id = req["id"].as_str().ok_or("mrt-api: missing fetch id")?;
                self.receiver(id, req, connection)?;
                let upload = self.uploads.get_mut(id).ok_or("mrt-api: the fetch job waits for no body")?;
                upload.heard = Instant::now();
                for key in ["body", "bodyBase64"] {
                    let Some(piece) = req[key].as_str() else { continue };
                    match &mut upload.request.request[key] {
                        Value::String(body) => body.push_str(piece),
                        body => *body = json!(piece),
                    }
                }
                if req["last"] == true && let Some(Upload { mut request, .. }) = self.uploads.remove(id) {
                    request.queued = Instant::now();
                    if let Err(e) = self.run(request, stores) {
                        self.jobs.remove(id);
                        return Err(e);
                    }
                }
                Ok(json!({"job": id, "pending": true}))
            }
            "poll" | "cancel" => {
                let id = req["id"].as_str().ok_or("mrt-api: missing fetch id")?;
                let answer = self.receiver(id, req, connection)?;
                if req["call"] == "cancel" {
                    self.jobs.remove(id);
                    self.uploads.remove(id);
                    for queue in [&self.queue, &self.viewer_queue] { queue.lock().unwrap().waiting.retain(|r| r.id != id); }
                    return Ok(Value::Null);
                }
                let result = receive(&answer, req);
                self.finish_poll(id, result)
            }
            _ => Err("mrt-api: unknown fetch job operation".into()),
        }
    }

    fn receiver(&self, id: &str, req: &Value, connection: Option<&str>) -> Result<Receiver, String> {
        let job = self.jobs.get(id).ok_or("mrt-api: unknown fetch job")?;
        if job.owner != owner(req, connection) {
            return Err("mrt-api: wrong fetch owner".into());
        }
        Ok(job.answer.clone())
    }

    fn finish_poll(&mut self, id: &str, result: Poll) -> Answer {
        match result {
            Ok(result) => { self.jobs.remove(id); result }
            Err(mpsc::TryRecvError::Empty) => Ok(json!({"job": id, "pending": true})),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.jobs.remove(id);
                Err("mrt-api: fetch worker ended without a response".into())
            }
        }
    }
}

type Receiver = Arc<Mutex<mpsc::Receiver<Answer>>>;
type Poll = Result<Answer, mpsc::TryRecvError>;

fn receive(answer: &Receiver, req: &Value) -> Poll {
    let mut wait = Duration::from_millis(req["wait"].as_u64().unwrap_or(0).min(50));
    if wait.is_zero() {
        return answer.lock().unwrap().try_recv();
    }
    let start = Instant::now();
    let answer = answer.lock().unwrap();
    wait = wait.saturating_sub(start.elapsed());
    answer.recv_timeout(wait).map_err(|e| match e {
        mpsc::RecvTimeoutError::Timeout => mpsc::TryRecvError::Empty,
        mpsc::RecvTimeoutError::Disconnected => mpsc::TryRecvError::Disconnected,
    })
}

pub fn handle_shared(jobs: &Mutex<Jobs>, req: &Value, stores: &Arc<Mutex<Stores>>, connection: Option<&str>) -> Answer {
    if req["call"] != "poll" || req["wait"].as_u64().unwrap_or(0) == 0 {
        return jobs.lock().unwrap().handle_owned(req, stores, connection);
    }
    let id = req["id"].as_str().ok_or("mrt-api: missing fetch id")?;
    let answer = jobs.lock().unwrap().receiver(id, req, connection)?;
    let result = receive(&answer, req);
    let mut jobs = jobs.lock().unwrap();
    jobs.receiver(id, req, connection)?;
    jobs.finish_poll(id, result)

}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(call: &str) -> Value {
        json!({"call":call,"id":"test","site":"http://localhost","top":"http://localhost","origin":"http://localhost"})
    }
    fn pending(jobs: &mut Jobs) -> mpsc::Sender<Result<Value,String>> {
        let (send, answer) = mpsc::channel();
        jobs.jobs.insert("test".into(), Job { owner: owner(&request("poll"), None), started: Arc::new(OnceLock::new()), answer: Arc::new(Mutex::new(answer)) });
        send
    }
    #[test]
    fn completion_is_owned_and_consumed_once() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let send = pending(&mut jobs);
        assert_eq!(jobs.handle(&request("poll"), &stores).unwrap()["pending"], true);
        for field in ["site", "top", "origin", "ancestor"] {
            let mut wrong = request("poll");
            wrong[field] = if field == "ancestor" { json!(true) } else { json!("http://other") };
            assert!(jobs.handle(&wrong, &stores).is_err());
        }
        send.send(Ok(json!({"status":200,"body":"late bytes"}))).unwrap();
        assert_eq!(jobs.handle(&request("poll"), &stores).unwrap()["body"], "late bytes");
        assert!(jobs.handle(&request("poll"), &stores).is_err());
    }
    #[test]
    fn a_poll_waits_for_the_answer_only_as_asked() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let send = pending(&mut jobs);
        let mut poll = request("poll");
        poll["wait"] = json!(10_000);
        let t = Instant::now();
        assert_eq!(jobs.handle(&poll, &stores).unwrap()["pending"], true);
        // (capped at 50 ms)
        assert!(t.elapsed() >= Duration::from_millis(45) && t.elapsed() < Duration::from_secs(2));
        let late = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(5)); send.send(Ok(json!({"status":200}))).unwrap(); });
        assert_eq!(jobs.handle(&poll, &stores).unwrap()["status"], 200);
        late.join().unwrap();
    }
    #[test]
    fn cancellation_and_dead_worker_settle() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let send = pending(&mut jobs);
        jobs.handle(&request("cancel"), &stores).unwrap();
        assert!(send.send(Ok(Value::Null)).is_err());
        assert!(jobs.handle(&request("poll"), &stores).is_err());
        drop(pending(&mut jobs));
        assert!(jobs.handle(&request("poll"), &stores).unwrap_err().contains("worker ended"));
    }
    #[test]
    fn a_body_in_pieces_is_sent_whole_after_the_last() {
        use std::io::{BufRead, BufReader, Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let mut stream = BufReader::new(server.accept().unwrap().0);
            let (mut line, mut length) = (String::new(), 0);
            while stream.read_line(&mut line).unwrap() > 2 {
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = n.trim().parse().unwrap(); }
                line.clear();
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            stream.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            body
        });
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let begin = |jobs: &mut Jobs| {
            let mut start = request("start");
            start["op"] = json!("fetch"); start["method"] = json!("POST"); start["mode"] = json!("no-cors");
            start["url"] = json!(format!("http://127.0.0.1:{port}/")); start["bodyFollows"] = json!(true);
            jobs.handle(&start, &stores).unwrap()["job"].clone()
        };
        let piece = |id: &Value, data: &str, last: bool| {
            let mut body = request("body");
            body["id"] = id.clone(); body["bodyBase64"] = json!(data); body["last"] = json!(last);
            body
        };
        let id = begin(&mut jobs);
        assert_eq!(jobs.handle(&piece(&id, "YWJj", false), &stores).unwrap()["pending"], true);
        let mut wrong = piece(&id, "eHh4", true); wrong["origin"] = json!("http://other");
        assert!(jobs.handle(&wrong, &stores).is_err());
        assert_eq!(jobs.queue.lock().unwrap().running, 0);
        jobs.handle(&piece(&id, "/w==", true), &stores).unwrap();
        assert!(jobs.handle(&piece(&id, "YWJj", true), &stores).unwrap_err().contains("waits for no body"));
        poll_until_done(&mut jobs, &stores, &id).unwrap();
        assert_eq!(served.join().unwrap(), b"abc\xff");
        // canceled, or its page gone for long: the pieces go too
        let id = begin(&mut jobs);
        let mut cancel = request("cancel"); cancel["id"] = id.clone();
        jobs.handle(&cancel, &stores).unwrap();
        assert!(jobs.uploads.is_empty() && jobs.handle(&piece(&id, "YWJj", true), &stores).is_err());
        let id = begin(&mut jobs);
        jobs.uploads.get_mut(id.as_str().unwrap()).unwrap().heard -= ABANDONED;
        let other = begin(&mut jobs);
        assert_eq!((jobs.uploads.len(), jobs.jobs.len()), (1, 1));
        assert!(jobs.uploads.contains_key(other.as_str().unwrap()));
    }
    fn poll_until_done(jobs: &mut Jobs, stores: &Arc<Mutex<Stores>>, id: &Value) -> Result<Value, String> {
        let mut poll = request("poll"); poll["id"] = id.clone();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = jobs.handle(&poll, stores);
            if !result.as_ref().is_ok_and(|v| v["pending"] == true) { return result; }
            assert!(Instant::now() < deadline, "job {id} never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    // A server that answers each connection only once `release` lets it.
    fn held_server(release: mpsc::Receiver<()>) -> String {
        use std::net::TcpListener;
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let release = Arc::new(Mutex::new(release));
        std::thread::spawn(move || for socket in listener.incoming() {
            let (mut socket, release) = (socket.unwrap(), release.clone());
            std::thread::spawn(move || {
                let mut bytes = [0;2048]; let _ = socket.read(&mut bytes);
                let _ = release.lock().unwrap().recv();
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            });
        });
        url
    }
    fn live_start(url: &str) -> Value {
        let mut start = request("start");
        start["url"] = json!(url); start["mode"] = json!("no-cors"); start["credentials"] = json!("omit");
        start
    }
    #[test]
    fn direct_connections_own_jobs_and_disconnect_removes_only_their_work() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let jobs = Mutex::new(Jobs::default());
        let (release, held) = mpsc::channel();
        let url = held_server(held);
        let start = live_start(&url);
        let ids: Vec<_> = (0..HOST_LIMIT + 2)
            .map(|i| handle_shared(&jobs, &start, &stores, Some(if i == HOST_LIMIT + 1 { "next" } else { "old" }))
                .unwrap()["job"].clone())
            .collect();
        let mut poll = request("poll");
        poll["id"] = ids[0].clone();
        assert!(handle_shared(&jobs, &poll, &stores, Some("next")).unwrap_err().contains("wrong fetch owner"));
        assert!(handle_shared(&jobs, &poll, &stores, None).is_err());
        let mut wrong_api = poll.clone();
        wrong_api["op"] = json!("image");
        assert!(handle_shared(&jobs, &wrong_api, &stores, Some("old")).unwrap_err().contains("wrong fetch owner"));
        jobs.lock().unwrap().disconnect("old");
        assert!(handle_shared(&jobs, &poll, &stores, Some("old")).unwrap_err().contains("unknown fetch job"));
        {
            let jobs = jobs.lock().unwrap();
            let queue = jobs.queue.lock().unwrap();
            assert_eq!(jobs.jobs.len(), 1);
            assert_eq!(queue.waiting.len(), 1);
            assert_eq!(queue.waiting[0].id, ids[HOST_LIMIT + 1].as_str().unwrap());
        }
        for _ in 0..HOST_LIMIT + 1 {
            release.send(()).unwrap();
        }
        assert_eq!(poll_until_owned_done(&jobs, &stores, &ids[HOST_LIMIT + 1])["type"], "opaque");
    }

    #[test]
    fn waiting_keepalive_requests_and_beacons_outlive_their_page() {
        // (task 2d53b32c)
        let stores = Arc::new(Mutex::new(Stores::default()));
        let jobs = Mutex::new(Jobs::default());
        let (release, held) = mpsc::channel();
        let mut plain = live_start(&held_server(held));
        plain["op"] = json!("fetch");
        let (mut keepalive, mut beacon) = (plain.clone(), plain.clone());
        keepalive["keepalive"] = json!(true);
        beacon["noBody"] = json!(true);
        let begin = |start: &Value| handle_shared(&jobs, start, &stores, Some("old")).unwrap()["job"].as_str().unwrap().to_owned();
        for _ in 0..HOST_LIMIT { begin(&plain); }
        begin(&plain);
        let kept = [begin(&keepalive), begin(&beacon)];
        // one that the page aborts is dropped
        let mut cancel = request("cancel");
        cancel["op"] = json!("fetch"); cancel["id"] = json!(begin(&keepalive));
        handle_shared(&jobs, &cancel, &stores, Some("old")).unwrap();
        let waiting = || jobs.lock().unwrap().queue.lock().unwrap().waiting.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        jobs.lock().unwrap().disconnect("old");
        assert_eq!(waiting(), kept);
        // a job with no connection of its own (MRT_DIRECT_FETCH=0) goes when the process is left
        handle_shared(&jobs, &plain, &stores, None).unwrap();
        jobs.lock().unwrap().leave();
        assert_eq!(waiting(), kept);
        assert_eq!(jobs.lock().unwrap().outliving(), 2);
        for _ in 0..HOST_LIMIT + 2 { release.send(()).unwrap(); }
        let deadline = Instant::now() + Duration::from_secs(5);
        while jobs.lock().unwrap().outliving() > 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn held_viewer_media_leaves_page_jobs_free_and_disconnect_clears_its_queue() {
        // (task 2b7f7) a viewer connection's media loads, all held by their server, fill the viewer
        // queue to its host limit and queue beyond it; a page fetch of the same host still runs,
        // and closing the viewer connection drops its queued loads
        let stores = Arc::new(Mutex::new(Stores::default()));
        let jobs = Mutex::new(Jobs::default());
        let (release, held) = mpsc::channel();
        let url = held_server(held);
        let mut media = live_start(&url);
        media["op"] = json!("media");
        let media_ids: Vec<_> = (0..HOST_LIMIT + 2)
            .map(|_| handle_shared(&jobs, &media, &stores, Some("viewer")).unwrap()["job"].clone())
            .collect();
        {
            let jobs = jobs.lock().unwrap();
            assert_eq!(jobs.viewer_queue.lock().unwrap().waiting.len(), 2);
            assert_eq!(jobs.queue.lock().unwrap().running, 0);
        }
        let fetch = live_start(&url);
        let id = handle_shared(&jobs, &fetch, &stores, Some("next")).unwrap()["job"].clone();
        assert_eq!(jobs.lock().unwrap().queue.lock().unwrap().running, 1, "the page's fetch did not wait behind the viewer's");
        let mut wrong = request("poll");
        wrong["op"] = json!("media");
        wrong["id"] = media_ids[0].clone();
        assert!(handle_shared(&jobs, &wrong, &stores, Some("next")).unwrap_err().contains("wrong fetch owner"));
        jobs.lock().unwrap().disconnect("viewer");
        assert!(jobs.lock().unwrap().viewer_queue.lock().unwrap().waiting.is_empty());
        for _ in 0..HOST_LIMIT + 1 {
            release.send(()).unwrap();
        }
        assert_eq!(poll_until_owned_done(&jobs, &stores, &id)["type"], "opaque");
    }

    fn poll_until_owned_done(jobs: &Mutex<Jobs>, stores: &Arc<Mutex<Stores>>, id: &Value) -> Value {
        let mut poll = request("poll");
        poll["id"] = id.clone();
        poll["wait"] = json!(20);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let value = handle_shared(jobs, &poll, stores, Some("next")).unwrap();
            if value["pending"] != true {
                return value;
            }
            assert!(Instant::now() < deadline);
        }
    }
    #[test]
    fn burst_beyond_the_workers_is_queued_not_refused() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let (release, held) = mpsc::channel();
        let url = held_server(held);
        let ids: Vec<Value> = (0..40).map(|_| jobs.handle(&live_start(&url), &stores).unwrap()["job"].clone()).collect();
        {
            let queue = jobs.queue.lock().unwrap();
            assert_eq!((queue.running, queue.waiting.len()), (HOST_LIMIT, 40 - HOST_LIMIT));
        }
        for _ in 0..40 { release.send(()).unwrap(); }
        // no-cors from another origin: each answer is an opaque response, not an error
        for id in &ids { assert_eq!(poll_until_done(&mut jobs, &stores, id).unwrap()["type"], "opaque"); }
        assert_eq!(jobs.queue.lock().unwrap().running, 0);
    }
    #[test]
    fn keepalive_requests_over_the_limit_are_refused() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let jobs = Mutex::new(Jobs::default());
        let (release, held) = mpsc::channel();
        let mut start = live_start(&held_server(held));
        start["op"] = json!("fetch"); start["keepalive"] = json!(true);
        let mut poll = request("poll");
        poll["op"] = json!("fetch"); poll["wait"] = json!(20);
        let begin = |start: &Value, connection: &str| handle_shared(&jobs, start, &stores, Some(connection)).unwrap()["job"].clone();
        let counts = || jobs.lock().unwrap().keepalive.lock().unwrap().clone();
        // two windows of an origin fill it together
        let ids: Vec<_> = (0..KEEPALIVE_ORIGIN_LIMIT).map(|i| begin(&start, if i % 2 == 0 { "next" } else { "other" })).collect();
        poll["id"] = begin(&start, "next");
        assert!(handle_shared(&jobs, &poll, &stores, Some("next")).unwrap_err().starts_with(fetch::NETWORK_ERROR));
        assert_eq!(counts()["http://localhost"], KEEPALIVE_ORIGIN_LIMIT);
        // one without keepalive, and one of another origin, are not refused
        let mut plain = start.clone(); plain["keepalive"] = json!(false);
        let mut elsewhere = start.clone(); elsewhere["origin"] = json!("http://localhost:1");
        begin(&plain, "next");
        begin(&elsewhere, "next");
        assert_eq!((counts().len(), counts()["http://localhost:1"]), (2, 1));
        // each opaque origin counts alone
        let mut opaque = start.clone(); opaque["origin"] = json!("null");
        begin(&opaque, "next");
        begin(&opaque, "other");
        assert_eq!(counts().len(), 4);
        // an answer gives its place back before the page sees it
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let answered = |id: &Value, connection: &str| {
            let mut poll = poll.clone(); poll["id"] = id.clone();
            handle_shared(&jobs, &poll, &stores, Some(connection)).unwrap()["pending"] != true
        };
        while !ids[..HOST_LIMIT].iter().enumerate().any(|(i, id)| answered(id, if i % 2 == 0 { "next" } else { "other" })) { assert!(Instant::now() < deadline); }
        assert_eq!(counts()["http://localhost"], KEEPALIVE_ORIGIN_LIMIT - 1);
        // those that a closed page leaves in the queue are still sent, and keep theirs
        jobs.lock().unwrap().disconnect("other");
        assert_eq!(counts()["http://localhost"], KEEPALIVE_ORIGIN_LIMIT - 1);
        for i in 0..KEEPALIVE_LIMIT { let _ = KeepalivePlace::take(&jobs.lock().unwrap().keepalive, i.to_string()).map(std::mem::forget); }
        assert_eq!(counts().values().sum::<usize>(), KEEPALIVE_LIMIT);
        for _ in 0..KEEPALIVE_ORIGIN_LIMIT + 4 { let _ = release.send(()); }
    }
    // A keep-alive server that counts the connections made to it.
    fn counting_server() -> (String, Arc<Mutex<usize>>) {
        use std::net::TcpListener;
        use std::io::{BufRead, BufReader, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let count = Arc::new(Mutex::new(0));
        let counted = count.clone();
        std::thread::spawn(move || for socket in listener.incoming() {
            *counted.lock().unwrap() += 1;
            let mut socket = socket.unwrap();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(socket.try_clone().unwrap());
                loop {
                    // one request's head (no body), then its answer on the same connection
                    let mut line = String::new();
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 { return; }
                        if line == "\r\n" { break; }
                    }
                    if socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").is_err() { return; }
                }
            });
        });
        (url, count)
    }
    #[test]
    fn jobs_in_turn_reuse_one_connection() {
        // (B222) each worker used to open its own connection: a TCP and TLS handshake per beacon or image
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let (url, count) = counting_server();
        for _ in 0..3 {
            let id = jobs.handle(&live_start(&url), &stores).unwrap()["job"].clone();
            poll_until_done(&mut jobs, &stores, &id).unwrap();
        }
        assert_eq!(*count.lock().unwrap(), 1);
        jobs.drop_idle();
        let id = jobs.handle(&live_start(&url), &stores).unwrap()["job"].clone();
        poll_until_done(&mut jobs, &stores, &id).unwrap();
        assert_eq!(*count.lock().unwrap(), 2);
    }
    #[test]
    fn a_busy_host_does_not_hold_another_hosts_request() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let (release, held) = mpsc::channel();
        let busy = held_server(held);
        for _ in 0..30 { jobs.handle(&live_start(&busy), &stores).unwrap(); }
        let other = jobs.handle(&live_start("data:text/plain,other"), &stores).unwrap()["job"].clone();
        assert_eq!(poll_until_done(&mut jobs, &stores, &other).unwrap()["body"], "other");
        drop(release);
    }
    #[test]
    fn cancelled_queued_job_never_starts() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        jobs.queue.lock().unwrap().running = LIMIT;
        let mut start = request("start"); start["url"] = json!("data:text/plain,x");
        let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
        assert_eq!(jobs.queue.lock().unwrap().waiting.len(), 1);
        let mut cancel = request("cancel"); cancel["id"] = id;
        jobs.handle(&cancel, &stores).unwrap();
        assert!(jobs.queue.lock().unwrap().waiting.is_empty());
    }
    #[test]
    fn pending_handles_stay_bounded() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        jobs.queue.lock().unwrap().running = LIMIT;
        let mut start = request("start"); start["url"] = json!("data:text/plain,x");
        for _ in 0..PENDING_LIMIT { jobs.handle(&start, &stores).unwrap(); }
        assert!(jobs.handle(&start, &stores).unwrap_err().contains("capacity"));
    }
    #[test]
    fn a_response_is_checked_against_the_integrity() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let (url, _) = counting_server();
        // the hashes of "ok" and of nothing
        let (good, bad) = ("sha256-Jok2eyBcFs4y7UIAlCuLix4mLfxw2byfvHfElpmk8d8=", "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
        let mut run = |url: &str, integrity: &str| {
            let mut start = live_start(url);
            start["integrity"] = json!(integrity);
            let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
            poll_until_done(&mut jobs, &stores, &id)
        };
        assert_eq!(run("data:,ok", good).unwrap()["status"], 200);
        assert_eq!(run("data:,ok", "sha1-AAAA").unwrap()["status"], 200);
        assert!(run("data:,ok", bad).unwrap_err().contains("integrity"));
        // (an opaque response is refused, whatever its hash)
        assert_eq!(run(&url, "").unwrap()["type"], "opaque");
        assert!(run(&url, good).unwrap_err().contains("integrity"));
        // a script's or a sheet's too, which without an integrity is given to its loader
        let mut load = |url: &str, dest: &str, more: Value| {
            let mut start = live_start(url);
            start["script"] = json!(true);
            start["dest"] = json!(dest);
            for (k, v) in more.as_object().unwrap() { start[k] = v.clone(); }
            let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
            poll_until_done(&mut jobs, &stores, &id)
        };
        for dest in ["script", "style"] {
            assert_eq!(load(&url, dest, json!({})).unwrap()["body"], "ok");
            assert!(load(&url, dest, json!({ "integrity": good })).unwrap_err().contains("integrity"));
        }
        assert_eq!(load("data:text/css,ok", "style", json!({ "integrity": good })).unwrap()["body"], "ok");
        assert!(load("data:text/css,ok", "style", json!({ "integrity": bad })).unwrap_err().contains("integrity"));
        assert!(load("data:text/javascript,ok", "script", json!({ "integrity": good })).unwrap_err().contains("integrity"));
        // (the server sends no Access-Control-Allow-Origin)
        assert!(load(&url, "script", json!({ "crossOrigin": "" })).is_err());
    }
    #[test]
    fn a_module_says_what_it_is_for_and_stays_a_cors_request() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m", listener.local_addr().unwrap());
        // (answers with the request's Sec-Fetch headers; only with ?cors may another origin read it)
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let lines: Vec<String> = BufReader::new(socket.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
                let of = |name: &str| lines.iter().find_map(|l| l.to_ascii_lowercase().strip_prefix(name).map(|v| v.trim().to_string())).unwrap_or_default();
                let body = format!("{} {}", of("sec-fetch-dest:"), of("sec-fetch-mode:"));
                let allow = if lines[0].contains("?cors") { "Access-Control-Allow-Origin: *\r\n" } else { "" };
                let _ = write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/javascript\r\n{allow}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        for (dest, sent) in [("script", "script"), ("json", "json"), ("worker", "worker"), ("image", "empty")] {
            let mut start = request("start");
            start["dest"] = json!(dest);
            start["url"] = json!(format!("{url}?cors"));
            let mut inline = start.clone();
            inline.as_object_mut().unwrap().remove("call");
            let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
            assert_eq!(poll_until_done(&mut jobs, &stores, &id).unwrap()["body"], format!("{sent} cors"));
            assert_eq!(fetch::handle(&inline, &mut fetch::Net::from_env(), &mut Stores::default()).unwrap()["body"], format!("{sent} cors"));
            // the document's connect-src is for a JSON module, not for scripts
            start["doc"] = json!({ "csp": [{ "connect": ["'none'"] }] });
            let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
            assert_eq!(poll_until_done(&mut jobs, &stores, &id).is_ok(), matches!(dest, "script" | "worker"));
            start["doc"] = Value::Null;
            start["url"] = json!(url);
            let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
            assert!(poll_until_done(&mut jobs, &stores, &id).is_err());
        }
    }
    #[test]
    fn real_job_delivers_bytes_and_errors() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        for url in ["data:text/plain;base64,/wBB", "unsupported://host/"] {
            let mut start = request("start");
            start["url"] = json!(url); start["bytes"] = json!(true);
            let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
            let mut poll = request("poll"); poll["id"] = id;
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let result = jobs.handle(&poll, &stores);
                if result.as_ref().is_ok_and(|v| v["pending"] == true) {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1)); continue;
                }
                if url.starts_with("data:") {
                    let r = result.unwrap(); assert_eq!(r["bodyBase64"], "/wBB"); assert_eq!(r["took"], 0);
                } else { assert!(result.is_err()); }
                break;
            }
        }
    }
    #[test]
    fn image_job_delivers_its_size() {
        // (B218) an image load as a live job: started and polled as a fetch, answered with the size
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let mut start = request("start");
        start["op"] = json!("image");
        start["url"] = json!("data:image/gif;base64,R0lGODlhAwACAIAAAP///wAAACH5BAEAAAAALAAAAAADAAIAAAICjF8AOw==");
        let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
        let mut poll = request("poll"); poll["op"] = json!("image"); poll["id"] = id;
        let deadline = Instant::now() + Duration::from_secs(2);
        let r = loop {
            let r = jobs.handle(&poll, &stores).unwrap();
            if r["pending"] != true { break r; }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(r, json!({"ok": true, "width": 3, "height": 2, "ms": 0}));
    }
    fn media_start(url: &str) -> Value {
        let mut start = request("start");
        start["op"] = json!("media"); start["kind"] = json!("image"); start["url"] = json!(url);
        start
    }
    #[test]
    fn media_job_delivers_the_bytes() {
        // (B367) the viewer's load for its copy, started and polled as a fetch, answered as `media`
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let id = jobs.handle(&media_start("data:image/gif;base64,R0lGODlhAQABAAAAACw="), &stores).unwrap()["job"].clone();
        let r = poll_until_done(&mut jobs, &stores, &id).unwrap();
        assert_eq!((r["status"].as_u64(), r["bodyBase64"].as_str()), (Some(200), Some("R0lGODlhAQABAAAAACw=")));
    }
    #[test]
    fn viewer_loads_do_not_take_the_pages_workers() {
        // (B367) Yahoo's copy loaded its ad frames' sync pixels through the page's API process, one
        // at a time and 1-3 s each, and the page's own fetch polls waited behind them
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let (release, held) = mpsc::channel();
        let url = held_server(held);
        for _ in 0..HOST_LIMIT + 2 { jobs.handle(&media_start(&url), &stores).unwrap(); }
        {
            let viewer = jobs.viewer_queue.lock().unwrap();
            assert_eq!((viewer.running, viewer.waiting.len()), (HOST_LIMIT, 2));
        }
        let page = jobs.handle(&live_start(&url), &stores).unwrap()["job"].clone();
        assert_eq!(jobs.queue.lock().unwrap().running, 1);
        for _ in 0..HOST_LIMIT + 3 { release.send(()).unwrap(); }
        assert_eq!(poll_until_done(&mut jobs, &stores, &page).unwrap()["type"], "opaque");
    }
    #[test]
    fn frame_document_job_is_a_navigation() {
        // (B367) a frame's document as a job: the inline request's answer, its document's bytes;
        // as a plain live fetch the same request would be destination empty
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut jobs = Jobs::default();
        let mut start = request("start");
        start["url"] = json!("data:text/html,<p>frame"); start["navigate"] = json!(true); start["frame"] = json!(true); start["bytes"] = json!(true);
        let id = jobs.handle(&start, &stores).unwrap()["job"].clone();
        let job = poll_until_done(&mut jobs, &stores, &id).unwrap();
        let mut inline = start.clone();
        inline.as_object_mut().unwrap().remove("call");
        let served = fetch::handle(&inline, &mut fetch::Net::from_env(), &mut Stores::default()).unwrap();
        assert_eq!(job["bodyBase64"], served["bodyBase64"]);
        assert_eq!(job["status"], 200);
    }
    #[test]
    fn decoded_response_is_bounded() {
        use std::net::TcpListener;
        use std::io::{Read, Write};
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&vec![0;16 * 1024 * 1024 + 1]).unwrap();
        let compressed = encoder.finish().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0;2048]; let _ = socket.read(&mut bytes);
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n", compressed.len()).unwrap();
            socket.write_all(&compressed).unwrap();
        });
        let mut req = request("start");
        req["url"] = json!(url); req["origin"] = json!(url.trim_end_matches('/'));
        req["credentials"] = json!("omit");
        let error = fetch::live(&req, &mut fetch::Net::from_env(), &mut Stores::default(), Duration::from_secs(2)).unwrap_err();
        assert!(error.contains("body limit"), "{error}");
        server.join().unwrap();
    }
    #[test]
    fn replaced_process_cannot_deliver_another_jobs_response() {
        let stores = Arc::new(Mutex::new(Stores::default()));
        let mut old = Jobs::default(); let mut replacement = Jobs::default();
        let mut start = request("start"); start["url"] = json!("data:text/plain,response");
        let previous = old.handle(&start, &stores).unwrap()["job"].clone();
        let current = replacement.handle(&start, &stores).unwrap()["job"].clone();
        assert_ne!(previous, current);
        let mut stale = request("poll"); stale["id"] = previous;
        assert!(replacement.handle(&stale, &stores).is_err());
    }
    #[test]
    fn finite_live_deadline_is_an_error() {
        use std::net::TcpListener;
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut bytes = [0;2048]; let _ = socket.read(&mut bytes);
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n");
            std::thread::sleep(Duration::from_millis(200));
            let _ = socket.write_all(b"late");
        });
        let mut req = request("start");
        req["url"] = json!(format!("http://127.0.0.1:{port}/"));
        req["mode"] = json!("no-cors"); req["credentials"] = json!("omit");
        let error = fetch::live(&req, &mut fetch::Net::from_env(), &mut Stores::default(), Duration::from_millis(50)).unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        server.join().unwrap();
    }
}
