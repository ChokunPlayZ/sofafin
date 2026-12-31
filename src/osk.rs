//! Steam's on-screen keyboard, asked for through `steam://` links.
//!
//! Steam does not say whether its keyboard is showing. Requests run one at a time, so that a
//! late "close" cannot hide a keyboard that was asked for after it.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

/// Mode 0 is a single line: Enter also closes the keyboard. Text arrives as ordinary key
/// presses. Without a position, Steam uses the bottom of the screen.
const OPEN: &str = "steam://open/keyboard?XPosition=0&YPosition=0&Width=0&Height=0&Mode=0";
const CLOSE: &str = "steam://close/keyboard";
/// Hands a link to a running Steam, and fails when Steam is not running. Steam's own launch
/// script uses it. It is many times faster than the desktop's link openers.
const REMOTE: &str = ".steam/root/ubuntu12_32/steam-runtime/amd64/usr/bin/steam-runtime-steam-remote";
/// Seconds in which asking again changes nothing, as Steam can still be opening the keyboard.
const OPENING: f64 = 1.5;
/// A link opener that takes longer than this no longer holds up the next request.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Open,
    /// Close it first, in case Steam still counts it as open.
    Reopen,
    Close,
}

pub struct Keyboard {
    requests: Sender<Request>,
    failures: Receiver<()>,
    /// When it was last asked for, until its field is left.
    asked: Option<f64>,
}

impl Keyboard {
    pub fn new() -> Keyboard {
        Keyboard::with(launch)
    }

    /// `launch` opens a link and returns whether that worked.
    fn with(launch: impl Fn(&str) -> bool + Send + 'static) -> Keyboard {
        let (requests, queue) = mpsc::channel();
        let (failed, failures) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(first) = queue.recv() {
                // Only the newest of the requests that came in meanwhile still matters.
                let request = queue.try_iter().fold(first, newest);
                if request != Request::Open {
                    launch(CLOSE);
                }
                if request != Request::Close && !launch(OPEN) && failed.send(()).is_err() {
                    return;
                }
            }
        });
        Keyboard { requests, failures, asked: None }
    }

    /// Records requests instead of sending them to Steam.
    #[cfg(test)]
    pub fn recorded() -> (Keyboard, Receiver<Request>) {
        let (requests, queue) = mpsc::channel();
        (Keyboard { requests, failures: mpsc::channel().1, asked: None }, queue)
    }

    pub fn show(&mut self, now: f64) {
        let request = match self.asked {
            Some(asked) if now - asked < OPENING => return,
            Some(_) => Request::Reopen,
            None => Request::Open,
        };
        self.asked = Some(now);
        let _ = self.requests.send(request);
    }

    pub fn hide(&mut self) {
        if self.asked.take().is_some() {
            let _ = self.requests.send(Request::Close);
        }
    }

    /// Whether the keyboard was asked for in the current field. It may have been closed since.
    pub fn asked(&self) -> bool {
        self.asked.is_some()
    }

    /// Whether opening it has failed since the last call.
    pub fn failed(&self) -> bool {
        self.failures.try_iter().count() > 0
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Keyboard::new()
    }
}

/// What is left to do for two requests in a row.
fn newest(_: Request, next: Request) -> Request {
    match next {
        Request::Close => Request::Close,
        Request::Open | Request::Reopen => Request::Reopen,
    }
}

/// Asks Steam directly, else tries the system's link openers until one works.
fn launch(url: &str) -> bool {
    let remote = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(REMOTE)).map(|path| {
        let mut command = Command::new(path);
        command.arg(url);
        command
    });
    let openers = open::commands(url);
    remote.into_iter().filter(|_| cfg!(target_os = "linux")).chain(openers).any(|command| run(command, PATIENCE))
}

/// Runs a link opener. One that is still busy after `patience` counts as working.
fn run(mut command: Command, patience: Duration) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Steam loads its overlay into everything a game starts. Link openers are scripts that
    // start dozens of programs, which it slows down from a moment to seconds or minutes.
    command.env_remove("LD_PRELOAD");
    let Ok(mut child) = command.spawn() else { return false };
    let deadline = Instant::now() + patience;
    loop {
        match child.try_wait() {
            // Explorer reports failure even when it worked.
            Ok(Some(status)) => return status.success() || cfg!(windows),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                thread::spawn(move || child.wait());
                return true;
            }
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_again_reopens_it_but_not_while_it_opens() {
        let (mut keyboard, requests) = Keyboard::recorded();
        keyboard.hide();
        keyboard.show(10.0);
        keyboard.show(10.5);
        assert!(keyboard.asked());
        keyboard.show(20.0);
        keyboard.hide();
        keyboard.hide();
        assert!(!keyboard.asked());
        keyboard.show(20.1);
        let requests: Vec<Request> = requests.try_iter().collect();
        assert_eq!(requests, [Request::Open, Request::Reopen, Request::Close, Request::Open]);
    }

    #[test]
    fn links_open_in_order_and_failures_are_reported() {
        let (opened, links) = mpsc::channel();
        let mut keyboard = Keyboard::with(move |url| {
            opened.send(url.to_owned()).unwrap();
            false
        });
        let next = || links.recv_timeout(Duration::from_secs(10)).unwrap();
        keyboard.show(0.0);
        assert_eq!(next(), OPEN);
        keyboard.show(5.0);
        assert_eq!([next(), next()], [CLOSE, OPEN]);
        keyboard.hide();
        assert_eq!(next(), CLOSE);
        assert!(keyboard.failed());
        assert!(!keyboard.failed());
    }

    #[test]
    fn requests_that_wait_are_merged() {
        let merged = |requests: &[Request]| requests.iter().copied().reduce(newest).unwrap();
        assert_eq!(merged(&[Request::Open]), Request::Open);
        assert_eq!(merged(&[Request::Open, Request::Reopen, Request::Reopen]), Request::Reopen);
        assert_eq!(merged(&[Request::Close, Request::Open]), Request::Reopen);
        assert_eq!(merged(&[Request::Open, Request::Close]), Request::Close);
    }

    #[cfg(unix)]
    #[test]
    fn link_openers_run_without_steams_overlay() {
        let script = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]).env("LD_PRELOAD", "");
            command
        };
        assert!(run(script("test -z \"${LD_PRELOAD+set}\""), PATIENCE));
        assert!(!run(script("exit 3"), PATIENCE));
        assert!(!run(Command::new("/no/such/opener"), PATIENCE));
        let start = Instant::now();
        assert!(run(script("sleep 3"), Duration::from_millis(50)), "a busy opener is left alone");
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
