//! Screen saver locks, against a fake service on a private D-Bus session.
//!
//! Run under `dbus-run-session` with `SOFAFIN_TEST_BUS=1`, so that a real desktop's
//! service is never replaced.

use crate::inhibit::Inhibitor;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, connection};

const SERVICE: &str = "org.freedesktop.ScreenSaver";
const PATH: &str = "/org/freedesktop/ScreenSaver";

#[derive(Default)]
struct Log {
    requests: usize,
    names: (String, String),
    active: BTreeSet<u32>,
    /// Released without having been issued by this service.
    unknown: usize,
    delay: Duration,
    refuse: bool,
}

struct ScreenSaver(Arc<Mutex<Log>>);

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    fn inhibit(&self, application: String, reason: String) -> zbus::fdo::Result<u32> {
        let (cookie, delay) = {
            let mut log = self.0.lock().unwrap();
            // The first cookie is 0, which is valid.
            let cookie = log.requests as u32;
            log.requests += 1;
            log.names = (application, reason);
            if log.refuse {
                return Err(zbus::fdo::Error::Failed("Inhibition unavailable".into()));
            }
            log.active.insert(cookie);
            (cookie, log.delay)
        };
        sleep(delay);
        Ok(cookie)
    }

    fn un_inhibit(&self, cookie: u32) {
        let mut log = self.0.lock().unwrap();
        if !log.active.remove(&cookie) {
            log.unknown += 1;
        }
    }
}

struct Service {
    log: Arc<Mutex<Log>>,
    bus: Connection,
}

impl Service {
    fn start() -> Service {
        let service = Service::hidden();
        service.bus.request_name(SERVICE).unwrap();
        service
    }

    /// Ready to answer, but without the well-known name.
    fn hidden() -> Service {
        let log = Arc::new(Mutex::new(Log::default()));
        let bus =
            connection::Builder::session().unwrap().serve_at(PATH, ScreenSaver(log.clone())).unwrap().build().unwrap();
        Service { log, bus }
    }

    fn wait(&self, what: &str, done: impl Fn(&Log) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&self.log.lock().unwrap()) {
            assert!(Instant::now() < deadline, "timed out: {what}");
            sleep(Duration::from_millis(5));
        }
    }

    fn requests(&self) -> usize {
        self.log.lock().unwrap().requests
    }

    fn stop(self) {
        self.wait("every lock to be released", |log| log.active.is_empty());
        assert_eq!(self.log.lock().unwrap().unknown, 0);
        self.bus.release_name(SERVICE).unwrap();
    }
}

/// The scenarios share one well-known name, so they run in turn.
#[test]
fn locks_follow_playback() {
    if std::env::var_os("SOFAFIN_TEST_BUS").is_none() {
        eprintln!("skipped: needs a private D-Bus session");
        return;
    }
    pausing_and_exiting_release_the_lock();
    a_slow_service_ends_up_in_the_latest_state();
    a_service_can_appear_and_restart();
    a_refusal_is_tried_again();
}

fn pausing_and_exiting_release_the_lock() {
    let service = Service::start();
    let mut inhibitor = Inhibitor::new();
    inhibitor.set(false);
    for _ in 0..20 {
        inhibitor.set(true);
    }
    service.wait("the lock", |log| log.active.len() == 1);
    // Longer than the interval between checks.
    sleep(Duration::from_millis(300));
    assert_eq!(service.requests(), 1);
    assert_eq!(service.log.lock().unwrap().names, ("Sofafin".into(), "Playing video".into()));
    inhibitor.set(false);
    service.wait("pausing", |log| log.active.is_empty());
    inhibitor.set(true);
    service.wait("resuming", |log| log.active.len() == 1);
    drop(inhibitor);
    service.wait("exiting", |log| log.active.is_empty());
    service.stop();
}

fn a_slow_service_ends_up_in_the_latest_state() {
    let service = Service::start();
    service.log.lock().unwrap().delay = Duration::from_millis(150);
    let mut inhibitor = Inhibitor::new();
    inhibitor.set(true);
    service.wait("a request", |log| log.requests == 1);
    inhibitor.set(false);
    service.wait("the release of a late lock", |log| log.active.is_empty());
    inhibitor.set(true);
    service.wait("another request", |log| log.requests == 2);
    inhibitor.set(false);
    inhibitor.set(true);
    sleep(Duration::from_millis(400));
    assert_eq!((service.requests(), service.log.lock().unwrap().active.len()), (2, 1));
    drop(inhibitor);
    service.stop();
}

fn a_service_can_appear_and_restart() {
    let mut inhibitor = Inhibitor::new();
    inhibitor.set(true);
    sleep(Duration::from_millis(100));
    let first = Service::start();
    first.wait("a service that started later", |log| log.active.len() == 1);
    first.bus.release_name(SERVICE).unwrap();
    let second = Service::start();
    second.wait("its replacement", |log| log.active.len() == 1);
    drop(inhibitor);
    // The old cookie means nothing to the new service.
    second.stop();
    let old = first.log.lock().unwrap();
    assert!(old.active.is_empty() && old.unknown == 0);
}

fn a_refusal_is_tried_again() {
    let service = Service::start();
    service.log.lock().unwrap().refuse = true;
    let mut inhibitor = Inhibitor::new();
    inhibitor.set(true);
    service.wait("a refused request", |log| log.requests >= 1);
    service.log.lock().unwrap().refuse = false;
    service.wait("the lock", |log| log.active.len() == 1);
    drop(inhibitor);
    service.stop();
}
