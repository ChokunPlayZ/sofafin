//! Signs in to a real server, looks around, and plays a title directly and transcoded.
//!
//! Opt-in: set `SOFAFIN_SERVER`, `SOFAFIN_USERNAME`, and `SOFAFIN_PASSWORD` to a disposable
//! account. Nothing secret is printed, and settings are kept in a temporary folder.
//! `SOFAFIN_TEST_ITEM` names the title to play by its id; otherwise an unwatched one is preferred.
//! `SOFAFIN_TEST_HEIGHT` sets the display height; `SOFAFIN_SCREENSHOTS` a folder for pictures.

use slint::ComponentHandle;
use sofafin::app::{self, App};
use sofafin::headless::Headless;
use sofafin::images::Images;
use sofafin::model::{Item, PlayOptions};
use sofafin::playback::Method;
use sofafin::settings::Settings;
use sofafin::shell::{Key, Screen, Shell};
use sofafin::ui::MainWindow;
use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, String>;

struct Check {
    app: Rc<RefCell<App>>,
    screen: Headless,
    started: Instant,
    pictures: Option<PathBuf>,
}

impl Check {
    fn step(&self) {
        let now = self.started.elapsed().as_secs_f64();
        self.app.borrow_mut().tick(now);
        self.screen.advance(now);
        std::thread::sleep(Duration::from_millis(8));
    }

    fn wait(&self, what: &str, seconds: u64, done: impl Fn(&Shell) -> bool) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            self.step();
            let app = self.app.borrow();
            if done(&app.shell) {
                return Ok(());
            }
            if !app.shell.app.message().is_empty() {
                return Err(format!("{what}: {}", app.shell.app.message()));
            }
            if Instant::now() > deadline {
                return Err(format!("{what}: timed out"));
            }
        }
    }

    fn press(&self, key: Key) {
        self.app.borrow_mut().key(key, false);
        self.step();
    }

    /// Saves a picture once its artwork has arrived.
    fn shoot(&self, name: &str) -> Result<()> {
        let Some(folder) = &self.pictures else { return Ok(()) };
        let deadline = Instant::now() + Duration::from_secs(10);
        let settled = Instant::now() + Duration::from_millis(500);
        while Instant::now() < settled || (!self.app.borrow().view.images_idle() && Instant::now() < deadline) {
            self.step();
        }
        // Drawing creates what is new on screen, which then fades in.
        self.screen.capture();
        let faded = Instant::now() + Duration::from_millis(500);
        while Instant::now() < faded {
            self.step();
        }
        self.screen.save(&folder.join(format!("{}.png", name.replace(' ', "-")))).map_err(|error| error.to_string())
    }

    fn play(&self, name: &str, quality: i64, method: Method) -> Result<()> {
        {
            let mut app = self.app.borrow_mut();
            let item = app.shell.app.detail().ok_or("no title is open")?.item.clone();
            app.shell.app.play(&item, false, PlayOptions { quality, ..PlayOptions::default() });
        }
        let playing = |shell: &Shell| {
            let player = &shell.app.player;
            player.has_frame() && !player.loading() && player.position() > 1.0
        };
        self.wait(name, 60, playing)?;
        if self.app.borrow().shell.app.play_method() != Some(method) {
            return Err(format!("{name}: the server chose another playback method"));
        }
        self.app.borrow_mut().shell.app.player.set_paused(true);
        self.app.borrow_mut().shell.app.seek_relative(30.0);
        self.wait("seeking", 60, |shell| {
            let player = &shell.app.player;
            !shell.app.playback_pending() && player.has_frame() && !player.loading() && player.position() > 25.0
        })?;
        if !self.app.borrow().shell.app.player.paused() {
            return Err("seeking did not keep the video paused".into());
        }
        self.press(Key::Down);
        self.shoot(name)?;
        self.app.borrow_mut().shell.app.stop_playback();
        self.wait("stopping", 10, |shell| shell.screen() == Screen::Title)?;
        println!("PASS: {name}, with a seek while paused");
        Ok(())
    }

    fn run(&self, server: &str, username: &str, password: &str) -> Result<()> {
        self.app.borrow_mut().shell.app.login(server, username, password, false);
        let home = |shell: &Shell| shell.screen() == Screen::Home && !shell.app.busy();
        self.wait("signing in", 30, home)?;
        let libraries = self.app.borrow().shell.app.libraries().len();
        println!("PASS: signed in; {libraries} video libraries");
        self.shoot("home")?;

        for number in 1..=libraries {
            self.press(Key::NextTab);
            self.wait("opening a library", 30, |shell| !shell.app.busy())?;
            self.shoot(&format!("library-{number}"))?;
        }
        println!("PASS: opened every library");
        self.press(Key::NextTab);
        self.wait("returning home", 30, home)?;

        // Any film or episode will do; a series opens one of its own. Playing moves the resume
        // point, so prefer a title that has none.
        let item = if let Some(id) = variable("SOFAFIN_TEST_ITEM") {
            Rc::new(Item { id, playable: true, ..Item::default() })
        } else {
            let app = self.app.borrow();
            let items: Vec<_> = app.shell.app.shelves().iter().flat_map(|shelf| &shelf.items).collect();
            let untouched = items.iter().find(|item| item.playable && !item.played && item.position_ticks == 0.0);
            let item = untouched.or(items.iter().find(|item| item.playable)).or(items.first());
            Rc::clone(item.ok_or("the account has nothing to play")?)
        };
        self.app.borrow_mut().shell.open_title(&item);
        self.wait("opening a title", 30, |shell| shell.play_target().is_some())?;
        self.shoot("title")?;
        let target = self.app.borrow().shell.play_target().expect("checked above");
        if target.id != item.id {
            self.app.borrow_mut().shell.open_title(&target);
            self.wait("opening an episode", 30, |shell| shell.app.detail().is_some_and(|detail| !detail.loading))?;
        }
        println!("PASS: opened a title");
        self.play("direct play", 0, Method::DirectPlay)?;
        self.play("transcoding", 8_000_000, Method::Transcode)
    }
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn main() -> ExitCode {
    let (Some(server), Some(username), Some(password)) =
        (variable("SOFAFIN_SERVER"), variable("SOFAFIN_USERNAME"), variable("SOFAFIN_PASSWORD"))
    else {
        eprintln!("Set SOFAFIN_SERVER, SOFAFIN_USERNAME, and SOFAFIN_PASSWORD to a disposable account.");
        return ExitCode::from(2);
    };
    let height = variable("SOFAFIN_TEST_HEIGHT").and_then(|height| height.parse().ok()).unwrap_or(1080);
    let folder = std::env::temp_dir().join(format!("sofafin-live-check-{}", std::process::id()));
    let result =
        check(height, &folder, variable("SOFAFIN_SCREENSHOTS").map(PathBuf::from), [&server, &username, &password]);
    let _ = std::fs::remove_dir_all(&folder);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("FAIL: {error}");
            ExitCode::FAILURE
        }
    }
}

fn check(height: u32, settings: &std::path::Path, pictures: Option<PathBuf>, account: [&str; 3]) -> Result<()> {
    let screen = Headless::new(height * 16 / 9, height);
    let (mut controller, _core) = app::controller(Settings::open_in(settings), &[("vo", "null"), ("ao", "null")])?;
    controller.player.renderer_ready();
    let window = MainWindow::new().map_err(|error| error.to_string())?;
    window.show().map_err(|error| error.to_string())?;
    let app = App::new(window, Shell::new(controller), Images::new(), None);
    let check = Check { app, screen, started: Instant::now(), pictures };
    let [server, username, password] = account;
    let result = check.run(server, username, password);
    // Leave no session or transcode behind, whatever happened.
    let mut app = check.app.borrow_mut();
    app.shell.app.stop_playback();
    app.shell.app.logout();
    app.shell.app.shut_down();
    result
}
