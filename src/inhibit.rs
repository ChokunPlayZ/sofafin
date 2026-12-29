//! Keeps the screen on during playback, through the desktop's screen saver service.

#[cfg(target_os = "linux")]
pub use linux::Inhibitor;

/// Other systems have no `org.freedesktop.ScreenSaver`; mpv does not draw its own window
/// here, so nothing keeps the screen on for us.
#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub struct Inhibitor;

#[cfg(not(target_os = "linux"))]
impl Inhibitor {
    pub fn new() -> Inhibitor {
        Inhibitor
    }
    pub fn set(&mut self, _playing: bool) {}
}

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;
    use zbus::blocking::Connection;

    const SERVICE: &str = "org.freedesktop.ScreenSaver";
    const PATH: &str = "/org/freedesktop/ScreenSaver";
    /// How often to check that the service still holds the lock, or has appeared.
    const CHECK: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 5000 });

    /// D-Bus calls run on their own thread, in order, so a slow service neither delays the
    /// interface nor leaves a lock behind.
    #[derive(Default)]
    pub struct Inhibitor {
        playing: bool,
        thread: Option<(Sender<bool>, JoinHandle<()>)>,
    }

    impl Inhibitor {
        pub fn new() -> Inhibitor {
            Inhibitor::default()
        }

        pub fn set(&mut self, playing: bool) {
            if self.playing == playing {
                return;
            }
            self.playing = playing;
            let (sender, _) = self.thread.get_or_insert_with(|| {
                let (sender, receiver) = mpsc::channel();
                (sender, thread::spawn(move || run(&receiver)))
            });
            let _ = sender.send(playing);
        }
    }

    impl Drop for Inhibitor {
        fn drop(&mut self) {
            // The service releases locks of clients that disconnect, so exiting is enough
            // when it does not answer.
            if let Some((sender, thread)) = self.thread.take() {
                drop(sender);
                for _ in 0..50 {
                    if thread.is_finished() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    struct Lock {
        /// The service instance that issued the cookie. A restarted one can reuse cookies.
        owner: String,
        cookie: u32,
    }

    fn run(requests: &Receiver<bool>) {
        let Ok(bus) = Connection::session() else { return };
        let mut lock: Option<Lock> = None;
        let mut playing = false;
        loop {
            let request = if playing {
                requests.recv_timeout(CHECK)
            } else {
                requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let mut open = !matches!(request, Err(RecvTimeoutError::Disconnected));
            playing = request.unwrap_or(playing);
            // Only the latest request matters, and none once the app is closing.
            while open {
                match requests.try_recv() {
                    Ok(latest) => playing = latest,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => open = false,
                }
            }
            playing &= open;
            if playing {
                let owner = owner(&bus);
                if lock.as_ref().map(|lock| &lock.owner) != owner.as_ref() {
                    if let Some(old) = lock.take() {
                        release(&bus, &old);
                    }
                    lock = owner.and_then(|owner| inhibit(&bus, owner));
                }
            } else if let Some(lock) = lock.take() {
                release(&bus, &lock);
            }
            if !open {
                return;
            }
        }
    }

    /// Addressed to the instance that issued the cookie, which may be gone.
    fn release(bus: &Connection, lock: &Lock) {
        let _ = bus.call_method(Some(lock.owner.as_str()), PATH, Some(SERVICE), "UnInhibit", &lock.cookie);
    }

    fn owner(bus: &Connection) -> Option<String> {
        let bus_name = Some("org.freedesktop.DBus");
        let reply = bus.call_method(bus_name, "/org/freedesktop/DBus", bus_name, "GetNameOwner", &SERVICE).ok()?;
        reply.body().deserialize().ok()
    }

    fn inhibit(bus: &Connection, owner: String) -> Option<Lock> {
        let details = ("Sofafin", "Playing video");
        // An unavailable service must not interrupt playback.
        let reply = bus.call_method(Some(owner.as_str()), PATH, Some(SERVICE), "Inhibit", &details).ok()?;
        let cookie = reply.body().deserialize().ok()?;
        Some(Lock { owner, cookie })
    }
}
