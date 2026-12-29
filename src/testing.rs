//! Fixtures shared by the tests: temporary files, HTTP, and a scripted mpv.

use crate::http::{Method, Request, Response, Transport};
use crate::mpv::player::{Backend, Event};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{fs, thread};

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("sofafin-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Request {
    pub fn path(&self) -> &str {
        self.url.path()
    }
    pub fn param(&self, key: &str) -> String {
        self.url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned()).unwrap_or_default()
    }
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

pub struct Fixture {
    pub response: Response,
    /// Seconds of virtual time before the response arrives.
    pub delay: f64,
}

impl From<Response> for Fixture {
    fn from(response: Response) -> Fixture {
        Fixture { response, delay: 0.0 }
    }
}

type Respond = Box<dyn FnMut(&Request) -> Fixture>;

struct NetworkState {
    respond: Option<Respond>,
    requests: Vec<Request>,
    waiting: Vec<(f64, u64, Response)>,
    now: f64,
}

/// Answers API requests from a closure, on virtual time.
#[derive(Clone)]
pub struct FakeNetwork(Rc<RefCell<NetworkState>>);

impl FakeNetwork {
    pub fn new<R: Into<Fixture>>(mut respond: impl FnMut(&Request) -> R + 'static) -> FakeNetwork {
        let respond: Respond = Box::new(move |request| respond(request).into());
        FakeNetwork(Rc::new(RefCell::new(NetworkState {
            respond: Some(respond),
            requests: Vec::new(),
            waiting: Vec::new(),
            now: 0.0,
        })))
    }
    pub fn json(value: Value) -> Response {
        Response { status: 200, failed: false, body: value.to_string().into_bytes() }
    }
    pub fn status(status: u16) -> Response {
        Response { status, failed: status >= 400, body: Vec::new() }
    }
    pub fn requests(&self) -> Vec<Request> {
        self.0.borrow().requests.clone()
    }
    pub fn advance(&self, now: f64) {
        self.0.borrow_mut().now = now;
    }
    /// The most recent request whose path ends with `suffix`.
    pub fn last(&self, suffix: &str) -> Option<Request> {
        self.0.borrow().requests.iter().rev().find(|request| request.path().ends_with(suffix)).cloned()
    }
}

impl Transport for FakeNetwork {
    fn send(&mut self, id: u64, request: Request) {
        // The handler may inspect this network, so it runs without a borrow.
        let mut respond = self.0.borrow_mut().respond.take().expect("requests are not nested");
        let fixture = respond(&request);
        let mut state = self.0.borrow_mut();
        state.respond = Some(respond);
        let due = state.now + fixture.delay;
        state.waiting.push((due, id, fixture.response));
        state.requests.push(request);
    }
    fn poll(&mut self) -> Option<(u64, Response)> {
        let mut state = self.0.borrow_mut();
        let now = state.now;
        let index = state.waiting.iter().position(|(due, ..)| *due <= now)?;
        let (_, id, response) = state.waiting.remove(index);
        Some((id, response))
    }
}

#[derive(Default)]
pub struct MpvState {
    pub commands: Vec<Vec<String>>,
    pub events: VecDeque<Event>,
    /// Requests made with a non-zero identifier, by command name.
    pub observed: Vec<(String, u64)>,
    pub track_requests: Vec<u64>,
    pub reject_append: bool,
    paused: bool,
}

/// Records commands and plays back scripted events. Emulates pausing.
#[derive(Clone, Default)]
pub struct FakeMpv(pub Rc<RefCell<MpvState>>);

impl FakeMpv {
    pub fn push(&self, event: Event) {
        self.0.borrow_mut().events.push_back(event);
    }
    pub fn commands(&self) -> Vec<String> {
        self.0.borrow().commands.iter().map(|args| args.join(" ")).collect()
    }
    pub fn clear(&self) {
        self.0.borrow_mut().commands.clear();
    }
    pub fn has(&self, command: &str) -> bool {
        self.commands().iter().any(|c| c == command)
    }
    /// The URL of the last file loaded, if any.
    pub fn loaded(&self) -> Option<String> {
        self.0.borrow().commands.iter().rev().find(|args| args[0] == "loadfile").map(|args| args[1].clone())
    }
}

impl Backend for FakeMpv {
    fn command(&mut self, args: &[&str], request: u64) -> bool {
        let mut state = self.0.borrow_mut();
        state.commands.push(args.iter().map(|arg| arg.to_string()).collect());
        if request != 0 {
            state.observed.push((args[0].to_string(), request));
        }
        let paused = match args {
            ["cycle", "pause"] => Some(!state.paused),
            ["set", "pause", value] => Some(*value == "yes"),
            _ => None,
        };
        if let Some(paused) = paused {
            state.paused = paused;
            state.events.push_back(Event::Pause(paused));
        }
        true
    }
    fn append(&mut self, url: &str, request: u64) -> bool {
        let mut state = self.0.borrow_mut();
        state.commands.push(vec!["append".into(), url.into()]);
        state.observed.push(("append".into(), request));
        !state.reject_append
    }
    fn request_tracks(&mut self, generation: u64) {
        self.0.borrow_mut().track_requests.push(generation);
    }
    fn poll(&mut self) -> Option<Event> {
        self.0.borrow_mut().events.pop_front()
    }
}

#[derive(Clone, Debug)]
pub struct ServerRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
}

/// Withholds the rest of a body until released.
#[derive(Clone)]
pub struct Hold {
    pub after: usize,
    pub release: Arc<AtomicBool>,
}

#[derive(Clone, Default)]
pub struct ServerReply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub hold: Option<Hold>,
}

/// A real loopback server, for code that performs its own networking.
pub struct HttpServer {
    port: u16,
    requests: Arc<Mutex<Vec<ServerRequest>>>,
    closed: Arc<AtomicBool>,
}

impl HttpServer {
    pub fn start(respond: impl Fn(&ServerRequest) -> ServerReply + Send + Sync + 'static) -> HttpServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let (log, stop, respond) = (requests.clone(), closed.clone(), Arc::new(respond));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let (log, stop, respond) = (log.clone(), stop.clone(), respond.clone());
                thread::spawn(move || {
                    let _ = serve(stream, &log, &stop, &*respond);
                });
            }
        });
        HttpServer { port, requests, closed }
    }
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    pub fn requests(&self) -> Vec<ServerRequest> {
        self.requests.lock().unwrap().clone()
    }
    /// Stops accepting connections; clients that need the server again will fail.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
    pub fn reply(status: u16, body: impl AsRef<[u8]>) -> ServerReply {
        ServerReply { status, body: body.as_ref().to_vec(), ..ServerReply::default() }
    }
    pub fn redirect(status: u16, location: &str) -> ServerReply {
        ServerReply { status, headers: vec![("Location".into(), location.into())], ..ServerReply::default() }
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.close();
    }
}

fn serve(
    stream: TcpStream,
    log: &Mutex<Vec<ServerRequest>>,
    stop: &AtomicBool,
    respond: &dyn Fn(&ServerRequest) -> ServerReply,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else { return Ok(()) };
    let mut request = ServerRequest { method: method.into(), path: target.into(), headers: HashMap::new() };
    loop {
        line.clear();
        reader.read_line(&mut line)?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        request.headers.insert(name.to_lowercase(), value.trim().to_string());
    }
    let length = request.headers.get("content-length").and_then(|n| n.parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    log.lock().unwrap().push(request.clone());

    let reply = respond(&request);
    let mut writer = stream;
    let total = reply.body.len();
    let start = request
        .headers
        .get("range")
        .and_then(|range| range.strip_prefix("bytes=")?.split('-').next()?.parse::<usize>().ok())
        .filter(|&start| reply.status == 200 && start < total);
    let status = if start.is_some() { 206 } else { reply.status };
    write!(writer, "HTTP/1.1 {status} Fixture\r\nConnection: close\r\nAccept-Ranges: bytes\r\n")?;
    let from = start.unwrap_or(0);
    if start.is_some() {
        write!(writer, "Content-Range: bytes {from}-{}/{total}\r\n", total - 1)?;
    }
    for (name, value) in &reply.headers {
        write!(writer, "{name}: {value}\r\n")?;
    }
    write!(writer, "Content-Length: {}\r\n\r\n", total - from)?;
    let limit = reply.hold.as_ref().map_or(total, |hold| hold.after.min(total));
    if from < limit {
        writer.write_all(&reply.body[from..limit])?;
    }
    if let Some(hold) = reply.hold {
        while !hold.release.load(Ordering::Relaxed) {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(5));
        }
        writer.write_all(&reply.body[from.max(limit)..])?;
    }
    writer.flush()
}

impl Method {
    pub fn is_delete(self) -> bool {
        self == Method::Delete
    }
}
