#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use slint::ComponentHandle;
use sofafin::app::{self, App};
use sofafin::headless::Headless;
use sofafin::images::Images;
use sofafin::sdl::Gamepad;
use sofafin::settings::Settings;
use sofafin::shell::Shell;
use sofafin::steam;
use sofafin::ui::MainWindow;
use sofafin::update::{self, Updater};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Catches SIGTERM / SIGINT on Unix (e.g. Steam / gamescope "Exit Game") so playback
/// stop reports are flushed to Jellyfin before the process exits.
fn install_signal_handlers() {
    #[cfg(unix)]
    {
        const SIGINT: std::ffi::c_int = 2;
        const SIGTERM: std::ffi::c_int = 15;
        unsafe extern "C" {
            fn signal(sig: std::ffi::c_int, handler: extern "C" fn(std::ffi::c_int)) -> usize;
        }
        extern "C" fn on_signal(_sig: std::ffi::c_int) {
            QUIT_REQUESTED.store(true, Ordering::Relaxed);
        }
        // SAFETY: `on_signal` only sets an atomic flag, which is async-signal-safe.
        unsafe {
            signal(SIGINT, on_signal);
            signal(SIGTERM, on_signal);
        }
    }
}

const HELP: &str = "\
Native, controller-first Jellyfin client for Steam Deck and gamescope.

Usage: sofafin [options]

Options:
  -h, --help           Show this help.
  -v, --version        Show the version.
      --windowed       Start in a window.
      --fullscreen     Start fullscreen.
      --smoke-test     Load the interface without a display, then exit.
      --screenshot PATH
                       Save a picture of the interface (use with --smoke-test).
";

#[derive(Default)]
struct Options {
    fullscreen: Option<bool>,
    smoke_test: bool,
    screenshot: Option<PathBuf>,
}

fn main() -> ExitCode {
    let mut options = Options::default();
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("-h" | "--help") => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            Some("-v" | "--version") => {
                println!("Sofafin {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--windowed") => options.fullscreen = Some(false),
            Some("--fullscreen") => options.fullscreen = Some(true),
            Some("--smoke-test") => options.smoke_test = true,
            Some("--screenshot") => match arguments.next() {
                Some(path) => options.screenshot = Some(path.into()),
                None => return usage("--screenshot needs a path."),
            },
            _ => return usage(&format!("Unknown option: {}", argument.to_string_lossy())),
        }
    }
    let result = if options.smoke_test { smoke_test(&options) } else { run(&options).map(|()| ExitCode::SUCCESS) };
    result.unwrap_or_else(|error| {
        eprintln!("Sofafin: {error}");
        ExitCode::FAILURE
    })
}

fn usage(error: &str) -> ExitCode {
    eprintln!("{error}\n\n{HELP}");
    ExitCode::FAILURE
}

fn run(options: &Options) -> Result<(), String> {
    install_signal_handlers();
    let _ = slint::set_xdg_app_id("moe.ckl.sofafin");
    update::cleanup_old_binary();
    let settings = Settings::open();
    let auto_update = settings.auto_update();
    let fullscreen = options.fullscreen.unwrap_or(settings.fullscreen());
    let (controller, core) = app::controller(settings, &[])?;
    let window = MainWindow::new().map_err(|error| error.to_string())?;
    window.window().set_fullscreen(fullscreen);
    let app = App::new(window.clone_strong(), Shell::new(controller), Images::new(), Gamepad::open());
    app.borrow_mut().attach_video(core);
    app.borrow_mut().enable_updater(Updater::new());
    if let Some(info) = steam::detect() {
        app.borrow_mut().enable_steam(info);
    }
    app.borrow_mut().shell.app.start();
    if auto_update {
        app.borrow_mut().check_updates(false);
    }

    let started = Instant::now();
    let timer = slint::Timer::default();
    let ticking = app.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(16), move || {
        if QUIT_REQUESTED.load(Ordering::Relaxed) {
            let _ = slint::quit_event_loop();
            return;
        }
        ticking.borrow_mut().tick(started.elapsed().as_secs_f64());
    });
    let result = window.run().map_err(|error| error.to_string());
    drop(timer);
    let restart = app.borrow_mut().take_restart();
    app.borrow_mut().shell.app.shut_down();
    drop(app);
    drop(window);
    if let Some(exe) = restart {
        update::restart_with(&exe)?;
    }
    result
}

/// Loads everything the application needs, without opening a window or connecting anywhere.
fn smoke_test(options: &Options) -> Result<ExitCode, String> {
    let screen = Headless::new(1280, 800);
    let (controller, _) = app::controller(Settings::open(), &[("vo", "null"), ("ao", "null")])?;
    let window = MainWindow::new().map_err(|error| error.to_string())?;
    window.show().map_err(|error| error.to_string())?;
    let app = App::new(window, Shell::new(controller), Images::new(), None);
    for frame in 0..30 {
        let now = f64::from(frame) / 60.0;
        app.borrow_mut().tick(now);
        screen.advance(now);
        if frame == 0 {
            // Drawing creates what is on screen, which then fades in.
            screen.capture();
        }
    }
    if let Some(path) = &options.screenshot
        && let Err(error) = screen.save(path)
    {
        eprintln!("Sofafin: {error}");
        return Ok(ExitCode::from(2));
    }
    Ok(ExitCode::SUCCESS)
}
