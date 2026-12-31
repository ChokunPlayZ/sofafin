//! Draws every screen in memory, driven by the same events a window delivers.
//!
//! Set `SOFAFIN_SCREENSHOTS` to a folder to save what the tests see.

use super::fixture::{self, Stage};
use crate::app::App;
use crate::headless::Headless;
use crate::images::Images;
use crate::osk::{Keyboard, Request};
use crate::shell::{Dialog, Key, Screen, Setting, Shell};
use crate::testing::FakeNetwork;
use crate::ui::{MainWindow, Page, State, Zone};
use slint::platform::{Key as Code, WindowEvent};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A recognizable picture for each URL.
fn paint(url: &str) -> Option<Vec<u8>> {
    let seed = url.bytes().fold(7u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte.into()));
    let wide = url.contains("Backdrop") || url.contains("/Items/s");
    let (width, height) = if wide { (640, 360) } else { (320, 480) };
    if url.contains("/Images/Logo") {
        // Letters on a clear background, with empty edges.
        let logo = image::RgbaImage::from_fn(640, 240, |x, y| {
            let inside = (40..600).contains(&x) && (60..180).contains(&y) && x % 80 < 56;
            image::Rgba([240, 220, 160, if inside { 255 } else { 0 }])
        });
        let mut bytes = Cursor::new(Vec::new());
        logo.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        return Some(bytes.into_inner());
    }
    let base = [seed % 160 + 60, seed / 160 % 160 + 60, seed / 25_600 % 160 + 60];
    let picture = image::RgbImage::from_fn(width, height, |x, y| {
        let light = 1.0 - 0.6 * f64::from(y) / f64::from(height) + if (x / 40 + y / 40) % 2 == 0 { 0.08 } else { 0.0 };
        image::Rgb(base.map(|channel| (f64::from(channel) * light).min(255.0) as u8))
    });
    let mut bytes = Cursor::new(Vec::new());
    picture.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    Some(bytes.into_inner())
}

/// Each thread can have one window system, and the test runner may share its threads.
fn isolated(test: fn()) {
    if let Err(panic) = std::thread::spawn(test).join() {
        std::panic::resume_unwind(panic);
    }
}

struct Ui {
    app: Rc<RefCell<App>>,
    window: MainWindow,
    screen: Headless,
    network: FakeNetwork,
    mpv: crate::testing::FakeMpv,
    now: f64,
    _stage: Box<dyn std::any::Any>,
}

impl Ui {
    fn new(width: u32, height: u32, stage: Stage) -> Ui {
        let screen = Headless::new(width, height);
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        let Stage { shell, network, mpv, theme, now, _directory } = stage;
        let app = App::new(window.clone_strong(), shell, Images::with(Arc::new(paint)), None);
        let mut ui = Ui { app, window, screen, network, mpv, now, _stage: Box::new((theme, _directory)) };
        ui.run(0.5);
        ui
    }

    fn run(&mut self, seconds: f64) {
        let end = self.now + seconds;
        while self.now < end {
            self.now += 0.016;
            self.network.advance(self.now);
            self.app.borrow_mut().tick(self.now);
            self.screen.advance(self.now);
        }
    }

    fn shell<R>(&self, read: impl FnOnce(&Shell) -> R) -> R {
        read(&self.app.borrow().shell)
    }

    fn press(&mut self, key: Key) {
        self.app.borrow_mut().key(key, false);
        self.run(0.4);
    }

    /// A key press as the window system reports it.
    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.screen.dispatch(WindowEvent::KeyPressed { text: c.into() });
            self.screen.dispatch(WindowEvent::KeyReleased { text: c.into() });
            self.run(0.05);
        }
    }

    fn click(&mut self, x: f32, y: f32) {
        let position = slint::LogicalPosition::new(x, y);
        let button = slint::platform::PointerEventButton::Left;
        self.screen.dispatch(WindowEvent::PointerMoved { position });
        self.screen.dispatch(WindowEvent::PointerPressed { position, button });
        self.screen.dispatch(WindowEvent::PointerReleased { position, button });
        self.run(0.4);
    }

    fn state(&self) -> State<'_> {
        self.window.global::<State>()
    }

    /// Draws this very moment, as in the middle of an animation.
    fn shoot_now(&self, name: &str) {
        if let Some(folder) = std::env::var_os("SOFAFIN_SCREENSHOTS") {
            self.screen.save(&PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
        }
    }

    /// Waits for pictures, then draws. Every screen must contain something.
    fn shoot(&mut self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        self.run(0.3);
        while !self.app.borrow().view.images_idle() {
            assert!(Instant::now() < deadline, "pictures did not load");
            std::thread::sleep(Duration::from_millis(2));
            self.run(0.016);
        }
        // Drawing creates what is new on screen, which then fades in.
        self.screen.capture();
        self.run(0.5);
        let picture = self.screen.capture();
        let first = picture.as_slice()[0];
        assert!(picture.as_slice().iter().any(|pixel| *pixel != first), "{name} is blank");
        if let Some(folder) = std::env::var_os("SOFAFIN_SCREENSHOTS") {
            self.screen.save(&PathBuf::from(folder).join(format!("{name}.png"))).unwrap();
        }
    }
}

fn code(code: Code) -> String {
    char::from(code).to_string()
}

#[test]
fn onboarding_screens_render_all_steps() {
    isolated(|| {
        let stage = Stage::with_settings(
            |request| FakeNetwork::json(fixture::respond(request)),
            |settings| {
                settings.put("server", "");
            },
        );
        let mut ui = Ui::new(1280, 800, stage);
        assert_eq!(ui.state().get_page(), Page::Onboarding);
        ui.shoot("onboarding-welcome");
        ui.press(Key::Down);
        ui.press(Key::Accept);
        assert_eq!(ui.state().get_onboarding().step, 1);
        ui.shoot("onboarding-prefs");
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.press(Key::Accept);
        assert_eq!(ui.state().get_onboarding().step, 2);
        ui.shoot("onboarding-controls");
        ui.press(Key::Accept);
        assert_eq!(ui.state().get_page(), Page::SignIn);
    });
}

#[test]
fn sign_in_with_the_keyboard() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::new(|request| FakeNetwork::json(fixture::respond(request))));
        assert_eq!(ui.state().get_page(), Page::SignIn);
        assert_eq!(ui.state().get_server(), fixture::SERVER);
        ui.shoot("sign-in");
        ui.type_text(&code(Code::Tab));
        ui.type_text("robin");
        ui.type_text(&code(Code::Return));
        // F and Space are ordinary text here, not shortcuts.
        ui.type_text("f i");
        assert_eq!(ui.shell(|shell| shell.fields[1..].to_vec()), ["robin", "f i"]);
        assert!(ui.window.get_active());
        ui.type_text(&code(Code::Return));
        ui.type_text(&code(Code::DownArrow));
        ui.type_text(&code(Code::Return));
        ui.run(0.5);
        let login = ui.network.last("AuthenticateByName").unwrap().json();
        assert_eq!((login["Username"].as_str(), login["Pw"].as_str()), (Some("robin"), Some("f i")));
        assert_eq!(ui.shell(Shell::screen), Screen::Home);
        // Arrow keys work right away, without a click.
        ui.type_text(&code(Code::RightArrow));
        assert_eq!((ui.state().get_zone(), ui.state().get_index()), (Zone::Row, 1));
        assert!(ui.state().get_password().is_empty());
    });
}

#[test]
fn home_and_title_pages() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.shoot("home");
        ui.press(Key::Down);
        ui.press(Key::Down);
        for _ in 0..7 {
            ui.press(Key::Right);
        }
        ui.shoot("home-posters");
        ui.press(Key::Up);
        ui.press(Key::Up);
        ui.press(Key::Extra);
        ui.shoot("episode");
        for _ in 0..4 {
            ui.press(Key::Down);
        }
        ui.shoot("episode-cast");
        ui.press(Key::Back);
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.press(Key::Accept);
        assert_eq!(ui.shell(|shell| shell.titles[0].item.title.clone()), "Salt Meridian");
        ui.shoot("series");
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.shoot("series-episodes");
    });
}

#[test]
fn logos_replace_names_when_there_are_any() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.shoot("logo-episode");
        let lead = ui.state().get_lead();
        assert!(lead.logo != 0 && lead.logo_width <= 420.0 && lead.logo_height <= 104.0, "{lead:?}");
        ui.press(Key::Extra);
        ui.shoot("logo-episode-page");
        let lead = ui.state().get_lead();
        assert!(lead.logo != 0 && lead.facts.starts_with("Neap Tide"), "{lead:?}");
        ui.press(Key::Back);
        ui.press(Key::Right);
        ui.shoot("logo-none");
        let lead = ui.state().get_lead();
        assert_eq!((lead.logo, lead.title.as_str()), (0, "Marrow"));
    });
}

#[test]
fn library_search_settings_and_menus() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.press(Key::NextTab);
        ui.shoot("library");
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.press(Key::Down);
        ui.shoot("library-scrolled");
        ui.type_text("f");
        ui.type_text("salt");
        ui.run(0.6);
        assert_eq!(ui.network.last("/Users/user/Items").unwrap().param("SearchTerm"), "salt");
        ui.shoot("search");
        ui.type_text(&code(Code::Escape));
        ui.type_text(&code(Code::F1));
        ui.shoot("settings");
        ui.press(Key::Back);
        ui.press(Key::NextTab);
        ui.press(Key::Up);
        ui.press(Key::Up);
        ui.shoot("library-tools");
        ui.press(Key::Back);
        ui.press(Key::Back);
        ui.shoot("exit");
        assert_eq!(ui.state().get_zone(), Zone::Menu);
        // A click outside the dialog closes it.
        ui.click(20.0, 400.0);
        assert!(ui.shell(|shell| shell.popups.is_empty()));
    });
}

#[test]
fn playback_controls() {
    isolated(|| {
        use crate::mpv::player::Event;
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.press(Key::Accept);
        ui.press(Key::Accept);
        ui.shoot("player-loading");
        for event in [
            Event::FileLoaded,
            Event::PlaybackRestart,
            Event::Duration(2400.0),
            Event::Position(70.0),
            Event::BufferedUntil(Some(600.0)),
        ] {
            ui.mpv.push(event);
        }
        ui.run(0.2);
        while ui.state().get_zone() != Zone::Seek {
            ui.press(Key::Down);
        }
        ui.press(Key::Right);
        ui.shoot("player");
        assert_eq!(ui.state().get_zone(), Zone::Seek);
        ui.press(Key::Down);
        ui.press(Key::Right);
        ui.press(Key::Right);
        ui.press(Key::Accept);
        ui.shoot("player-audio");
        ui.press(Key::Back);
        ui.mpv.push(Event::Position(1000.0));
        ui.press(Key::Extra);
        ui.run(11.0);
        ui.shoot("player-paused");
    });
}

#[test]
fn the_video_moves_aside_for_the_next_episode() {
    isolated(|| {
        use crate::mpv::player::Event;
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.press(Key::Accept);
        ui.press(Key::Accept);
        for event in [
            Event::FileLoaded,
            Event::Aspect(2.0),
            Event::PlaybackRestart,
            Event::Duration(2400.0),
            Event::Position(2385.0),
        ] {
            ui.mpv.push(event);
        }
        ui.run(1.0);
        assert_eq!(ui.window.get_shrink(), 0.0);
        assert_eq!((ui.window.get_picture_width(), ui.window.get_picture_height()), (1280.0, 640.0));
        while !ui.shell(Shell::credits_screen) {
            ui.run(0.016);
        }
        // It glides there, rather than jumping.
        let mut steps = vec![0.0];
        while *steps.last().unwrap() < 1.0 {
            ui.run(0.016);
            steps.push(ui.window.get_shrink());
            if steps.len() == 6 {
                ui.shoot_now("credits-moving");
            }
        }
        assert!(steps.len() > 15 && steps.is_sorted(), "{steps:?}");
        assert!((ui.window.get_box_width() / ui.window.get_box_height() - 2.0).abs() < 0.01);
        ui.shoot("credits");
        assert_eq!(ui.state().get_prompt().title, "Low Water");
        ui.press(Key::Right);
        ui.shoot("credits-watch");
        // The texts stay until the page has faded away.
        ui.press(Key::Extra);
        assert_eq!(ui.state().get_prompt().heading, "Next episode");
        ui.app.borrow_mut().key(Key::Back, false);
        ui.run(0.1);
        assert!(ui.window.get_shrink() > 0.0 && !ui.state().get_prompt().title.is_empty());
        ui.run(1.0);
        assert_eq!(ui.window.get_shrink(), 0.0);
        assert!(ui.state().get_prompt().title.is_empty());

        // The picture is a button, too, on any screen.
        for (width, height) in [(1920, 1080), (640, 360), (320, 60)] {
            ui.screen.resize(width, height);
            ui.press(Key::Down);
            ui.press(Key::Up);
            ui.run(1.0);
            assert!(ui.shell(Shell::credits_screen));
            ui.shoot(&format!("credits-{width}"));
        }
        ui.screen.resize(1280, 800);
        ui.run(0.3);
        ui.click(1000.0, 150.0);
        assert!(ui.shell(|shell| !shell.credits_screen() && !shell.app.autoplay_next()));
    });
}

#[test]
fn pages_and_backdrops_fade() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.shoot("fade-home");
        let backdrop = |ui: &Ui| {
            let state = ui.state();
            if state.get_backdrop_second() { state.get_backdrop_b().art } else { state.get_backdrop_a().art }
        };
        let first = backdrop(&ui);
        assert_ne!(first, 0);
        // The old picture is kept while the new one fades in over it.
        let turn = ui.state().get_lead_turn();
        ui.press(Key::Right);
        ui.shoot("fade-second");
        assert_ne!(backdrop(&ui), first);
        assert_ne!(ui.state().get_lead_turn(), turn);
        assert!(ui.state().get_backdrop_a().art != 0 && ui.state().get_backdrop_b().art != 0);

        // Opening a page fades it in, and moving within it does not.
        let page = ui.state().get_page_turn();
        ui.app.borrow_mut().key(Key::Accept, false);
        ui.run(0.05);
        ui.shoot_now("fade-title-early");
        assert_ne!(ui.state().get_page_turn(), page);
        ui.press(Key::Down);
        assert_ne!(ui.state().get_page_turn(), page);
        ui.press(Key::Back);
        assert_eq!(ui.state().get_page_turn(), page);
        ui.press(Key::NextTab);
        assert_ne!(ui.state().get_page_turn(), page);
        ui.run(0.5);
        assert_eq!(backdrop(&ui), 0);
        ui.press(Key::NextTab);
        assert_eq!(ui.state().get_page_turn(), page);
    });
}

#[test]
fn pointer_reaches_what_it_points_at() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        // The second card of the first shelf.
        ui.click(500.0, 520.0);
        assert_eq!(ui.shell(Shell::screen), Screen::Title);
        assert_eq!(ui.shell(|shell| shell.titles[0].item.title.clone()), "Marrow");
        ui.press(Key::Back);
        let position = slint::LogicalPosition::new(640.0, 600.0);
        ui.screen.dispatch(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -60.0 });
        ui.run(0.3);
        assert_eq!(ui.state().get_row(), 1);
    });
}

#[test]
fn holding_opens_a_menu_with_any_device() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        let menu = |ui: &Ui| ui.shell(|shell| (shell.screen(), shell.dialog()));
        let opened = (Screen::Home, Some(Dialog::Item));
        // Enter, which repeats while it is held.
        let enter = || slint::SharedString::from(code(Code::Return));
        ui.screen.dispatch(WindowEvent::KeyPressed { text: enter() });
        ui.run(0.6);
        ui.screen.dispatch(WindowEvent::KeyPressRepeated { text: enter() });
        ui.screen.dispatch(WindowEvent::KeyReleased { text: enter() });
        ui.run(0.3);
        assert_eq!(menu(&ui), opened);
        ui.shoot("title-menu");
        ui.press(Key::Back);

        // A finger or mouse. Letting go does not close the menu or open the title.
        ui.shoot("title-menu-closed");
        let position = slint::LogicalPosition::new(500.0, 520.0);
        let button = slint::platform::PointerEventButton::Left;
        ui.screen.dispatch(WindowEvent::PointerMoved { position });
        ui.screen.dispatch(WindowEvent::PointerPressed { position, button });
        ui.run(0.3);
        assert_eq!(menu(&ui), (Screen::Home, None));
        ui.run(0.4);
        assert_eq!(menu(&ui), opened);
        ui.shoot("title-menu-pointer");
        ui.screen.dispatch(WindowEvent::PointerReleased { position, button });
        ui.run(0.7);
        assert_eq!(menu(&ui), opened);
        assert_eq!(ui.state().get_menu_title(), "Marrow");
        ui.press(Key::Back);
        ui.shoot("title-menu-closed");

        // Closed with another device while the finger is still down.
        ui.screen.dispatch(WindowEvent::PointerPressed { position, button });
        ui.run(0.7);
        assert_eq!(menu(&ui), opened);
        ui.press(Key::Back);
        ui.shoot("title-menu-closed");
        ui.run(1.0);
        ui.screen.dispatch(WindowEvent::PointerReleased { position, button });
        ui.run(0.3);
        assert_eq!(menu(&ui), (Screen::Home, None));
        // Dragged away, or into another window.
        ui.screen.dispatch(WindowEvent::PointerPressed { position, button });
        let away = slint::LogicalPosition::new(1200.0, 300.0);
        ui.screen.dispatch(WindowEvent::PointerMoved { position: away });
        ui.run(1.0);
        ui.screen.dispatch(WindowEvent::PointerReleased { position: away, button });
        assert_eq!(menu(&ui), (Screen::Home, None));
        ui.screen.dispatch(WindowEvent::PointerMoved { position });
        ui.screen.dispatch(WindowEvent::PointerPressed { position, button });
        ui.screen.dispatch(WindowEvent::WindowActiveChanged(false));
        ui.run(1.0);
        assert_eq!(menu(&ui), (Screen::Home, None));
        ui.screen.dispatch(WindowEvent::WindowActiveChanged(true));
        ui.run(1.0);
        ui.screen.dispatch(WindowEvent::PointerReleased { position, button });
        ui.run(0.3);
        assert_eq!(menu(&ui), (Screen::Home, None));

        let button = slint::platform::PointerEventButton::Right;
        ui.screen.dispatch(WindowEvent::PointerPressed { position, button });
        ui.screen.dispatch(WindowEvent::PointerReleased { position, button });
        ui.run(0.3);
        assert_eq!(menu(&ui), opened);
    });
}

#[test]
fn interface_fits_other_screens() {
    isolated(|| {
        let mut ui = Ui::new(1920, 1080, Stage::home());
        ui.shoot("tv-home");
        ui.press(Key::NextTab);
        ui.shoot("tv-library");
        ui.app.borrow_mut().shell.app.settings.set_ui_scale(1.5);
        ui.screen.resize(1280, 800);
        ui.run(0.3);
        assert!((ui.shell(|shell| shell.size.0) - 1280.0 / 1.5).abs() < 0.1);
        ui.shoot("large-library");
        ui.press(Key::PreviousTab);
        ui.shoot("large-home");
        ui.press(Key::Accept);
        ui.shoot("large-title");
        ui.press(Key::Settings);
        ui.shoot("large-settings");
    });
}

#[test]
fn small_windows_and_long_texts_stay_usable() {
    isolated(|| {
        let mut ui = Ui::new(
            1280,
            800,
            Stage::home_with(|request| {
                let mut value = fixture::respond(request);
                if request.path().ends_with("/Items/movie1") {
                    let streams = value["MediaSources"][0]["MediaStreams"].as_array_mut().unwrap();
                    for index in 4..60 {
                        let title = format!("Language {index}");
                        streams.push(serde_json::json!({ "Type": "Subtitle", "Index": index, "DisplayTitle": title }));
                    }
                }
                FakeNetwork::json(value)
            }),
        );
        ui.press(Key::Right);
        ui.press(Key::Accept);
        ui.app.borrow_mut().shell.open_dialog(Dialog::Info);
        ui.app.borrow_mut().shell.app.settings.set_ui_scale(1.5);
        ui.run(0.4);
        ui.shoot("long-info");
        let overflow = ui.state().get_menu_overflow();
        assert!(overflow > 500.0, "{overflow}");
        for _ in 0..100 {
            ui.app.borrow_mut().key(Key::Down, false);
            ui.run(0.02);
        }
        assert_eq!(ui.state().get_menu_scroll(), overflow);
        ui.shoot("long-info-end");
        // One press is enough to move back, also when more has come to fit since.
        ui.app.borrow_mut().shell.app.settings.set_ui_scale(1.0);
        ui.run(0.4);
        let smaller = ui.state().get_menu_overflow();
        assert!(smaller > 100.0 && smaller < overflow, "{smaller}");
        ui.press(Key::Up);
        assert!(ui.state().get_menu_scroll() < smaller);

        // Scrolling with a pointer does not hide the text of the dialog behind.
        ui.app.borrow_mut().shell.popups.clear();
        ui.app.borrow_mut().shell.open_dialog(Dialog::Options);
        ui.press(Key::Up);
        // The summary under the dialog's heading.
        let summary = |ui: &Ui| -> Vec<_> {
            let picture = ui.screen.capture();
            let rows = picture.as_slice().chunks(1280).skip(275).take(30);
            rows.flat_map(|row| row[350..600].to_vec()).collect()
        };
        let before = summary(&ui);
        ui.app.borrow_mut().shell.open_dialog(Dialog::Info);
        ui.press(Key::Up);
        let position = slint::LogicalPosition::new(640.0, 300.0);
        ui.screen.dispatch(WindowEvent::PointerMoved { position });
        for _ in 0..5 {
            ui.screen.dispatch(WindowEvent::PointerScrolled { position, delta_x: 0.0, delta_y: -100.0 });
            ui.run(0.1);
        }
        ui.shoot("long-info-wheel");
        ui.press(Key::Back);
        ui.screen.dispatch(WindowEvent::PointerExited);
        ui.run(0.5);
        ui.shoot("options-after-info");
        assert!(summary(&ui) == before, "the summary is scrolled away");
        ui.press(Key::Back);
        ui.app.borrow_mut().shell.open_dialog(Dialog::Info);
        ui.app.borrow_mut().shell.app.settings.set_ui_scale(1.5);
        ui.run(0.4);
        // The answer below the text can still be clicked.
        ui.click(426.0, 470.0);
        assert!(ui.shell(|shell| shell.popups.is_empty()));

        // Focus every row of a title page in windows too small for it.
        for (width, height) in [(1280, 800), (640, 240), (320, 60)] {
            ui.screen.resize(width, height);
            for key in [Key::Down, Key::Down, Key::Down, Key::Up, Key::Up, Key::Up] {
                ui.press(key);
            }
        }
    });
}

#[test]
fn theme_volume_follows_the_pointer() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        ui.press(Key::Settings);
        let row = ui.shell(|shell| shell.settings().iter().position(|&s| s == Setting::Volume).unwrap());
        let volume = |ui: &Ui| ui.shell(|shell| shell.app.settings.theme_song_volume());
        // The bar ends 84 pixels before the row does.
        let (right, y) = (352.0 + 872.0 - 84.0, 104.0 + 60.0 * row as f32 + 28.0);
        ui.click(right - 95.0, y);
        assert_eq!(volume(&ui), 50);
        ui.click(right - 190.0, y);
        assert_eq!(volume(&ui), 0);
        ui.click(right, y);
        assert_eq!(volume(&ui), 100);
    });
}

#[test]
fn update_popup_renders_markdown_and_scrolls() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        let notes = "\
## What's Changed

### Added

- Live **Stats for Nerds** playback overlay (toggle with `N` or via the player's Quality
  menu) showing play method, codecs, and bitrates.
- **Smart subtitle and audio track switching** across episodes with a Settings toggle.
- [Release details](https://github.com/ChokunPlayZ/sofafin/releases/tag/v0.2.0)

### Fixed

- Converted HTML `<br>`, `<p>`, and common entities into proper line breaks.
- Prevented overlapping timeline segment labels (`Credits` and `Preview`).

> Tested on CachyOS Linux in gamescope with all features working.

---

```sh
sofafin --fullscreen
```
";
        ui.app.borrow_mut().shell.update_checked(
            true,
            Some(crate::shell::UpdateOffer { version: "0.3.0".into(), notes: notes.into() }),
            None,
        );
        ui.press(Key::Up);
        assert_eq!(ui.shell(|shell| shell.dialog()), Some(Dialog::Update));
        assert!(ui.state().get_menu_blocks().row_count() >= 10, "markdown should render as structured blocks");
        ui.shoot("update-markdown");

        // Long release notes (e.g. full changelog) overflow and scroll with NextTab/PreviousTab (RB/LB).
        ui.app.borrow_mut().shell.popups.clear();
        ui.app.borrow_mut().shell.update_checked(
            true,
            Some(crate::shell::UpdateOffer {
                version: "0.3.0".into(),
                notes: include_str!("../../CHANGELOG.md").into(),
            }),
            None,
        );
        ui.press(Key::Up);
        let overflow = ui.state().get_menu_overflow();
        assert!(overflow > 100.0, "long release notes should overflow and scroll: {overflow}");
        ui.press(Key::NextTab);
        let scrolled = ui.state().get_menu_scroll();
        assert!(scrolled > 0.0, "NextTab/RB should scroll release notes");
        ui.shoot("update-markdown-scrolled");
        ui.press(Key::PreviousTab);
        assert!(ui.state().get_menu_scroll() < scrolled, "PreviousTab/LB should scroll back up");
    });
}

/// Connects a gamepad, and records what is asked of Steam's keyboard.
fn with_steam_keyboard(ui: &Ui) -> std::sync::mpsc::Receiver<Request> {
    let (keyboard, requests) = Keyboard::recorded();
    let mut app = ui.app.borrow_mut();
    app.osk = keyboard;
    app.shell.gamepad = true;
    requests
}

#[test]
fn a_gamepad_reaches_the_search_field() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::home());
        let requests = with_steam_keyboard(&ui);
        let asked = || requests.try_iter().collect::<Vec<_>>();
        for _ in 0..2 {
            ui.press(Key::Search);
            // Drawing creates the field.
            ui.shoot("search-gamepad");
            // Gamepad events are dropped while the window is not active.
            assert!(ui.window.get_active(), "the search field has the keyboard");
            assert_eq!(asked(), [Request::Open], "opening search shows the keyboard");
            ui.run(1.5);
            ui.press(Key::Accept);
            assert_eq!(asked(), [Request::Reopen], "A shows it again after it was closed");

            // Steam's keyboard takes the focus, types, and gives it back.
            ui.screen.dispatch(WindowEvent::WindowActiveChanged(false));
            ui.run(0.3);
            ui.type_text("river");
            ui.screen.dispatch(WindowEvent::WindowActiveChanged(true));
            ui.run(1.5);
            assert_eq!(asked(), []);
            ui.press(Key::Accept);
            assert_eq!(asked(), [Request::Reopen]);
            ui.type_text(&code(Code::Return));
            ui.shoot("search-gamepad");
            assert_eq!(ui.state().get_zone(), Zone::Grid);
            assert_eq!(asked(), [Request::Close], "leaving the field closes the keyboard");

            // Back in the field, A asks for a new one.
            ui.press(Key::Up);
            assert_eq!(ui.state().get_zone(), Zone::Tools);
            ui.press(Key::Accept);
            assert_eq!(asked(), [Request::Open]);
            while ui.shell(Shell::screen) != Screen::Home {
                ui.press(Key::Back);
            }
            assert_eq!(asked(), [Request::Close]);
            assert!(ui.window.get_active());
        }
    });
}

#[test]
fn sign_in_fields_stay_clear_of_steams_keyboard() {
    isolated(|| type_into_sign_in(1280, 800));
    isolated(|| type_into_sign_in(1920, 1080));
    isolated(|| type_into_sign_in(800, 480));
}

fn type_into_sign_in(width: u32, height: u32) {
    let mut ui = Ui::new(width, height, Stage::new(|request| FakeNetwork::json(fixture::respond(request))));
    let requests = with_steam_keyboard(&ui);
    while ui.state().get_index() > 0 {
        ui.press(Key::Up);
    }
    for field in 0..3 {
        assert_eq!(ui.state().get_index(), field);
        ui.shoot("sign-in-resting");
        ui.run(1.5);
        ui.press(Key::Accept);
        let _ = requests.try_iter().last().expect("A asks for the keyboard");
        ui.shoot(&format!("sign-in-keyboard-{width}-{field}"));
        let bottom = focused_field_bottom(&mut ui);
        assert!(bottom <= 0.36, "field {field} at {width}x{height} ends at {bottom}");
        assert!(ui.window.get_active());
        // Text goes to the field, and Enter moves on.
        ui.type_text("ab");
        assert!(ui.shell(|shell| shell.fields[field as usize].ends_with("ab")));
        if field < 2 {
            ui.type_text(&code(Code::Return));
        }
    }
    ui.press(Key::Down);
    assert_eq!(requests.try_iter().last(), Some(Request::Close));
    assert!(!ui.state().get_make_room());
    ui.shoot("sign-in-after-keyboard");
}

#[test]
fn the_sign_in_form_slides_out_of_the_way() {
    isolated(|| {
        let mut ui = Ui::new(1280, 800, Stage::new(|request| FakeNetwork::json(fixture::respond(request))));
        let _requests = with_steam_keyboard(&ui);
        while ui.state().get_index() != 2 {
            let key = if ui.state().get_index() < 2 { Key::Down } else { Key::Up };
            ui.press(key);
        }
        ui.shoot("sign-in-resting");
        let mut places = vec![focused_field_bottom(&mut ui)];
        ui.app.borrow_mut().key(Key::Accept, false);
        for _ in 0..30 {
            ui.run(0.016);
            places.push(focused_field_bottom(&mut ui));
        }
        let steps: Vec<f32> = places.windows(2).map(|pair| pair[0] - pair[1]).collect();
        let distance = places[0] - places[30];
        assert!(distance > 0.1, "{places:?}");
        assert!(steps.iter().all(|step| *step >= 0.0), "it never moves back: {places:?}");
        assert!(steps.iter().all(|step| *step < distance * 0.35), "it never jumps: {places:?}");
        assert_eq!(steps[25..], [0.0; 5], "it comes to rest");
    });
}

/// Where the white outline of the selected field ends, as a part of the window's height.
fn focused_field_bottom(ui: &mut Ui) -> f32 {
    let picture = ui.screen.capture();
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let white = |y: usize| {
        let row = &picture.as_slice()[y * width..(y + 1) * width];
        row.iter().filter(|pixel| pixel.r > 250 && pixel.g > 250 && pixel.b > 250).count() > width / 5
    };
    let last = (0..height).rev().find(|y| white(*y)).expect("an outline");
    last as f32 / height as f32
}
