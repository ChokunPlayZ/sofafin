//! HTTP transport. Requests run on worker threads and complete on the caller's `poll`.

use crate::playback::same_origin;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, http};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_REDIRECTS: usize = 10;
const MAX_BODY: u64 = 256 * 1024 * 1024;
/// Matches the connection limit browsers and Qt use for one host.
const WORKERS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Delete,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    pub url: Url,
    pub body: Vec<u8>,
    /// Empty when the URL already carries its own credentials.
    pub authorization: String,
    /// Playback reports must reach the server in the order they were made.
    pub ordered: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    /// 0 when the server never answered.
    pub status: u16,
    pub failed: bool,
    pub body: Vec<u8>,
}

pub trait Transport {
    fn send(&mut self, id: u64, request: Request);
    fn poll(&mut self) -> Option<(u64, Response)>;
    /// Waits a bounded time for ordered requests, so closing the app still reports the stop.
    fn flush(&mut self, _limit: Duration) {}
}

pub fn agent() -> Agent {
    // Home servers often use a private authority that only the system knows.
    let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(TIMEOUT))
        .timeout_recv_response(Some(TIMEOUT))
        .timeout_per_read(Some(TIMEOUT))
        .timeout_per_write(Some(TIMEOUT))
        .user_agent(concat!("Sofafin/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// Performs a request, following redirects only while they stay on the same origin.
pub fn fetch(agent: &Agent, request: &Request) -> Response {
    let (mut method, mut url) = (request.method, request.url.clone());
    for _ in 0..=MAX_REDIRECTS {
        let Ok(mut response) = send_once(agent, request, method, &url) else {
            return Response { failed: true, ..Response::default() };
        };
        let status = response.status().as_u16();
        let failure = Response { status, failed: true, body: Vec::new() };
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response.headers().get(http::header::LOCATION).and_then(|value| value.to_str().ok());
            match location.and_then(|location| url.join(location).ok()) {
                Some(next) if same_origin(&next, &request.url) => url = next,
                _ => return failure,
            }
            if status == 303 || (status < 303 && method == Method::Post) {
                method = Method::Get;
            }
            continue;
        }
        return match response.body_mut().with_config().limit(MAX_BODY).read_to_vec() {
            Ok(body) => Response { status, failed: !(200..300).contains(&status), body },
            // A truncated body is a lost connection, not an answer from the server.
            Err(_) => Response { status: 0, ..failure },
        };
    }
    Response { failed: true, ..Response::default() }
}

fn send_once(
    agent: &Agent,
    request: &Request,
    method: Method,
    url: &Url,
) -> Result<http::Response<ureq::Body>, ureq::Error> {
    let name = match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Delete => "DELETE",
    };
    let mut builder = http::Request::builder().method(name).uri(url.as_str());
    if !request.authorization.is_empty() {
        builder = builder.header("Authorization", &request.authorization).header("Content-Type", "application/json");
    }
    if method == Method::Post {
        agent.run(builder.body(request.body.as_slice())?)
    } else {
        agent.run(builder.body(())?)
    }
}

pub struct HttpTransport {
    jobs: Sender<(u64, Request)>,
    ordered: Sender<(u64, Request)>,
    done: Receiver<(u64, Response, bool)>,
    ready: Vec<(u64, Response)>,
    ordered_pending: usize,
}

impl HttpTransport {
    pub fn new() -> HttpTransport {
        let agent = agent();
        let (done_tx, done) = mpsc::channel();
        let spawn = |workers: usize| {
            let (jobs, queue) = mpsc::channel::<(u64, Request)>();
            let queue = Arc::new(Mutex::new(queue));
            for _ in 0..workers {
                let (agent, queue, done) = (agent.clone(), queue.clone(), done_tx.clone());
                thread::spawn(move || {
                    loop {
                        let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        let Ok((id, request)) = job else { break };
                        if done.send((id, fetch(&agent, &request), request.ordered)).is_err() {
                            break;
                        }
                    }
                });
            }
            jobs
        };
        HttpTransport { jobs: spawn(WORKERS), ordered: spawn(1), done, ready: Vec::new(), ordered_pending: 0 }
    }

    fn accept(&mut self, (id, response, ordered): (u64, Response, bool)) -> (u64, Response) {
        self.ordered_pending -= usize::from(ordered);
        (id, response)
    }
}

impl Default for HttpTransport {
    fn default() -> HttpTransport {
        HttpTransport::new()
    }
}

impl Transport for HttpTransport {
    fn send(&mut self, id: u64, request: Request) {
        self.ordered_pending += usize::from(request.ordered);
        let lane = if request.ordered { &self.ordered } else { &self.jobs };
        // Workers only stop when this transport is dropped.
        let _ = lane.send((id, request));
    }

    fn poll(&mut self) -> Option<(u64, Response)> {
        if !self.ready.is_empty() {
            return Some(self.ready.remove(0));
        }
        let done = self.done.try_recv().ok()?;
        Some(self.accept(done))
    }

    fn flush(&mut self, limit: Duration) {
        let deadline = Instant::now() + limit;
        while self.ordered_pending > 0 {
            let Ok(done) = self.done.recv_timeout(deadline.saturating_duration_since(Instant::now())) else { return };
            let done = self.accept(done);
            self.ready.push(done);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::HttpServer;

    fn request(method: Method, url: &str) -> Request {
        let url = Url::parse(url).unwrap();
        Request {
            method,
            url,
            body: b"{}".to_vec(),
            authorization: "MediaBrowser Token=\"secret\"".into(),
            ordered: false,
        }
    }

    #[test]
    fn follows_redirects_only_on_the_same_origin() {
        let other = HttpServer::start(|_| HttpServer::reply(200, "stolen"));
        let foreign = format!("{}/steal", other.url());
        let server = HttpServer::start(move |request| match request.path.as_str() {
            "/local" => HttpServer::redirect(302, "/target"),
            "/foreign" => HttpServer::redirect(302, &foreign),
            "/loop" => HttpServer::redirect(302, "/loop"),
            "/target" => HttpServer::reply(200, &request.method),
            _ => HttpServer::reply(404, "missing"),
        });
        let agent = agent();
        let local = fetch(&agent, &request(Method::Post, &format!("{}/local", server.url())));
        assert_eq!((local.status, local.failed, local.body.as_slice()), (200, false, b"GET".as_slice()));
        let foreign = fetch(&agent, &request(Method::Get, &format!("{}/foreign", server.url())));
        assert!(foreign.failed);
        assert!(other.requests().is_empty(), "credentials must not reach another origin");
        assert!(fetch(&agent, &request(Method::Get, &format!("{}/loop", server.url()))).failed);
        let missing = fetch(&agent, &request(Method::Get, &format!("{}/x", server.url())));
        assert_eq!((missing.status, missing.failed), (404, true));
    }

    #[test]
    fn unreachable_server_reports_no_status() {
        // Port 9 (discard) is not listening on loopback.
        let response = fetch(&agent(), &request(Method::Get, "http://127.0.0.1:9/"));
        assert_eq!(response, Response { status: 0, failed: true, body: Vec::new() });
    }

    #[test]
    fn ordered_requests_complete_in_order_before_exit() {
        let server = HttpServer::start(|request| {
            if request.path == "/0" {
                thread::sleep(Duration::from_millis(80));
            }
            HttpServer::reply(200, "")
        });
        let mut transport = HttpTransport::new();
        for id in 0..4 {
            let mut request = request(Method::Post, &format!("{}/{id}", server.url()));
            request.ordered = true;
            transport.send(id, request);
        }
        let started = Instant::now();
        transport.flush(Duration::from_secs(30));
        let elapsed = started.elapsed();
        let paths: Vec<String> = server.requests().iter().map(|r| r.path.clone()).collect();
        let done: Vec<_> = std::iter::from_fn(|| transport.poll()).map(|(id, r)| (id, r.status)).collect();
        assert_eq!(done, [(0, 200), (1, 200), (2, 200), (3, 200)], "after {elapsed:?}, server saw {paths:?}");
        assert_eq!(paths, ["/0", "/1", "/2", "/3"]);
    }
}
