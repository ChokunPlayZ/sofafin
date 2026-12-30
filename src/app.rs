//! Connects the window, input devices, video output, and interface state.

use crate::controller::Controller;
use crate::http::HttpTransport;
use crate::images::Images;
use crate::inhibit::Inhibitor;
use crate::input::{self, Mapper, Output, PadEvent};
use crate::mpv::api::{Kind, Lib, Mpv};
use crate::mpv::player::Decoders;
use crate::mpv::render::{Display, Renderer};
use crate::mpv::{Player, api::Core};
use crate::sdl::Gamepad;
use crate::settings::Settings;
use crate::shell::{Effect, Key, Screen, Shell, UpdateOffer};
use crate::steam::{SteamInfo, SteamInstaller};
use crate::ui::{MainWindow, State};
use crate::update::{self, Release, UpdateEvent, Updater};
use crate::view::{self, View};
use slint::{BorrowedOpenGLTextureBuilder, ComponentHandle, GraphicsAPI, Image, RenderingState};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const KEYBOARD_ERROR: &str =
    "Could not open the Steam keyboard. Start Steam and try again, or use a physical keyboard.";
/// Pointer wheel travel that counts as one step.
const WHEEL_STEP: f32 = 50.0;
/// Seconds between updates of a paused player, which only its clock and timers change.
const PAUSED_UPDATE: f64 = 0.25;

/// Starts libmpv. Files wait until a renderer is attached.
pub fn controller(settings: Settings, overrides: &[(&str, &str)]) -> Result<(Controller, Rc<Core>), String> {
    let lib = Lib::load()?;
    let video = Mpv::new(&lib, Kind::Video, overrides)?;
    let theme = Mpv::new(&lib, Kind::Audio, overrides)?;
    let (decoders, core) = (video.decoders(), video.core());
    let player = Player::new(Box::new(video), decoders, false);
    let theme_player = Player::new(Box::new(theme), Decoders::SAFE, true);
    Ok((Controller::new(settings, player, theme_player, Box::new(HttpTransport::new())), core))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Video {
    #[default]
    Waiting,
    Created,
    Ready,
    Failed,
}

pub struct App {
    pub shell: Shell,
    pub view: View,
    gamepad: Option<Gamepad>,
    mapper: Mapper,
    inhibitor: Inhibitor,
    video: Rc<Cell<Video>>,
    wheel: f32,
    /// Steam's keyboard was asked for, and opens once the text field is on screen.
    keyboard_wanted: bool,
    now: f64,
    /// State changed since the window was last updated.
    dirty: bool,
    updated: f64,
    updater: Option<Updater>,
    pending_release: Option<Release>,
    installed_exe: Option<PathBuf>,
    restart_exe: Option<PathBuf>,
    steam: Option<SteamInfo>,
    steam_installer: SteamInstaller,
}

impl App {
    pub fn new(window: MainWindow, shell: Shell, images: Images, gamepad: Option<Gamepad>) -> Rc<RefCell<App>> {
        let app = Rc::new(RefCell::new(App {
            shell,
            view: View::new(window.clone_strong(), images),
            gamepad,
            mapper: Mapper::default(),
            inhibitor: Inhibitor::new(),
            video: Rc::default(),
            wheel: 0.0,
            keyboard_wanted: false,
            now: 0.0,
            dirty: true,
            updated: 0.0,
            updater: None,
            pending_release: None,
            installed_exe: None,
            restart_exe: None,
            steam: None,
            steam_installer: SteamInstaller::new(),
        }));
        let state = window.global::<State>();
        macro_rules! on {
            ($register:ident, |$app:ident $(, $argument:ident)*| $body:expr) => {
                let weak = Rc::downgrade(&app);
                state.$register(move |$($argument),*| {
                    let Some(app) = weak.upgrade() else { return Default::default() };
                    let $app = &mut *app.borrow_mut();
                    $app.dirty = true;
                    $body
                });
            };
        }
        on!(on_key, |app, text, repeat, editing| app.keyboard(&text, repeat, editing));
        on!(on_key_released, |app, text| app.key_released(&text));
        on!(on_held, |app, zone, row, index| {
            // Letting go in another window goes unnoticed.
            if app.view.window().get_active() {
                app.shell.hold(zone, row.max(0) as usize, index.max(0) as usize);
            }
        });
        on!(on_edited, |app, field, text| app.shell.edited(view::field(field), &text));
        on!(on_clicked, |app, zone, row, index| app.shell.click(zone, row.max(0) as usize, index.max(0) as usize));
        on!(on_clicked_away, |app| app.shell.click_away());
        on!(on_seek, |app, fraction, done| app.shell.drag_seek(f64::from(fraction), done));
        on!(on_seek_cancelled, |app| app.shell.cancel_drag());
        on!(on_volume, |app, fraction| app.shell.set_theme_volume(f64::from(fraction)));
        on!(on_pointer_moved, |app| app.shell.pointer_moved());
        on!(on_wheel, |app, delta| app.scroll(delta));
        on!(on_open_link, |app, url| app.open_link(&url));
        on!(on_located, |app, x, y, width, height| app.open_keyboard(x, y, width, height));
        app
    }

    fn keyboard(&mut self, text: &str, repeat: bool, editing: bool) -> bool {
        let Some(key) = input::keyboard(text, editing) else { return false };
        match self.shell.field() {
            // Enter confirms the field, even while a gamepad is connected: Steam's keyboard
            // sends it, too.
            Some(field) if editing && key == Key::Accept => self.shell.submit(field),
            _ => self.shell.press(key, repeat),
        }
        true
    }

    fn key_released(&mut self, text: &str) {
        if input::keyboard(text, false) == Some(Key::Accept) {
            self.shell.release();
        }
    }

    pub fn key(&mut self, key: Key, repeat: bool) {
        self.dirty = true;
        self.shell.key(key, repeat);
    }

    fn scroll(&mut self, delta: f32) {
        if self.shell.screen() == Screen::Player && self.shell.popups.is_empty() {
            return;
        }
        self.wheel += delta;
        while self.wheel.abs() >= WHEEL_STEP {
            self.shell.key(if self.wheel > 0.0 { Key::Up } else { Key::Down }, false);
            self.wheel -= WHEEL_STEP.copysign(self.wheel);
        }
    }

    fn open_keyboard(&mut self, x: f32, y: f32, width: f32, height: f32) {
        let scale = self.view.scale();
        let url = input::steam_keyboard(x * scale, y * scale, width * scale, height * scale);
        if open::that_detached(url).is_err() {
            self.shell.app.notify(KEYBOARD_ERROR);
        }
    }

    fn open_link(&mut self, url: &str) {
        if url.starts_with("https://") || url.starts_with("http://") {
            let _ = open::that_detached(url);
        }
    }

    /// Returns the executable path queued for an in-place restart once the window closes.
    pub fn take_restart(&mut self) -> Option<PathBuf> {
        self.restart_exe.take()
    }

    pub fn enable_updater(&mut self, updater: Updater) {
        self.updater = Some(updater);
    }

    pub fn enable_steam(&mut self, info: SteamInfo) {
        let installed = info.installed || info.running_under_steam;
        self.shell.configure_steam(true, installed);
        self.steam = Some(info);
    }

    pub fn check_updates(&mut self, manual: bool) {
        if let Some(updater) = &mut self.updater {
            updater.check(manual);
        }
    }

    fn poll_updater(&mut self) {
        let Some(updater) = &mut self.updater else { return };
        while let Some(event) = updater.poll() {
            self.dirty = true;
            match event {
                UpdateEvent::Checked { manual, result } => match result {
                    Ok(Some(release)) => {
                        let offer = UpdateOffer { version: release.version.to_string(), notes: release.notes.clone() };
                        self.pending_release = Some(release);
                        self.shell.update_checked(manual, Some(offer), None);
                    }
                    Ok(None) => {
                        self.pending_release = None;
                        self.shell.update_checked(manual, None, None);
                    }
                    Err(error) => self.shell.update_checked(manual, None, Some(error)),
                },
                UpdateEvent::Installed { version, result } => match result {
                    Ok(exe) => {
                        self.installed_exe = Some(exe);
                        self.shell.update_installed(version, None);
                    }
                    Err(error) => self.shell.update_installed(version, Some(error)),
                },
            }
        }
    }

    fn poll_steam(&mut self) {
        while let Some(result) = self.steam_installer.poll() {
            self.dirty = true;
            self.shell.steam_finished(result);
        }
    }

    /// Advances everything. `now` is in seconds and never goes back.
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        self.poll_gamepad();
        self.poll_updater();
        self.poll_steam();
        match self.video.get() {
            Video::Created => {
                self.video.set(Video::Ready);
                self.shell.app.player.renderer_ready();
            }
            Video::Failed if self.shell.app.player.active() => self.shell.app.player.renderer_failed(),
            _ => {}
        }
        if !self.view.window().get_active() {
            // The button can be let go without anyone hearing of it.
            self.shell.cancel_hold();
        }
        self.dirty |= self.shell.tick(now);
        for effect in self.shell.effects() {
            match effect {
                Effect::Quit => {
                    let _ = slint::quit_event_loop();
                }
                Effect::SetFullscreen(on) => self.view.window().window().set_fullscreen(on),
                Effect::OpenKeyboard => self.keyboard_wanted = true,
                Effect::CheckUpdates { manual } => match &mut self.updater {
                    Some(updater) => updater.check(manual),
                    None => self.shell.update_checked(
                        manual,
                        None,
                        Some("Updates are not available in this session.".into()),
                    ),
                },
                Effect::InstallUpdate => match (&mut self.updater, self.pending_release.clone()) {
                    (Some(updater), Some(release)) => updater.install(release),
                    _ => self.shell.update_installed(String::new(), Some("No update is ready to install.".into())),
                },
                Effect::Restart => match update::resolve_restart_exe(self.installed_exe.as_deref()) {
                    Ok(exe) => {
                        self.restart_exe = Some(exe);
                        self.shell.app.shut_down();
                        let _ = slint::quit_event_loop();
                    }
                    Err(error) => self.shell.app.notify(&error),
                },
                Effect::InstallSteam => match self.steam.clone() {
                    Some(info) => {
                        let urls = self.shell.media_artwork_urls();
                        self.steam_installer.install(info, urls);
                    }
                    None => self.shell.steam_finished(Err("Steam was not found on this device.".into())),
                },
            }
        }
        let player = &self.shell.app.player;
        self.inhibitor.set(player.active() && !player.paused());
        if self.keyboard_wanted {
            let field = self.shell.field();
            let ready = field.is_some_and(|field| self.view.field_active(field));
            if ready {
                self.view.locate_field();
            }
            self.keyboard_wanted = field.is_some() && !ready;
        }
        self.dirty |= self.view.fit(&mut self.shell);
        self.dirty |= self.view.poll_images(now);
        self.shell.text_overflow = self.view.text_overflow();
        self.dirty |=
            self.shell.screen() == Screen::Player && (!self.shell.at_rest() || now - self.updated >= PAUSED_UPDATE);
        // A window without a size yet has no scale to choose pictures for.
        if self.dirty && self.view.scale() > 0.0 {
            self.dirty = false;
            self.updated = now;
            self.view.sync(&self.shell);
        }
        self.view.animate(now);
    }

    fn poll_gamepad(&mut self) {
        let Some(gamepad) = &mut self.gamepad else { return };
        let active = self.view.window().get_active();
        while let Some(event) = gamepad.poll() {
            self.dirty |= pad(&mut self.mapper, &mut self.shell, event, self.now, active);
        }
        let mut output = Vec::new();
        self.mapper.set_timeline(self.shell.scrubbing());
        self.mapper.tick(self.now, active, &mut output);
        self.dirty |= deliver(&mut self.shell, output);
        if self.shell.gamepad != gamepad.connected() {
            self.shell.gamepad = gamepad.connected();
            self.dirty = true;
        }
    }

    /// Draws mpv's video underneath the interface.
    pub fn attach_video(&mut self, core: Rc<Core>) {
        let drawn = self.view.watch_drawing();
        let window = self.view.window();
        let (weak, status) = (window.as_weak(), self.video.clone());
        let mut renderer: Option<Renderer> = None;
        let result = window.window().set_rendering_notifier(move |state, api| {
            // Also needed while the window is going away. mpv allows one renderer at a time.
            if matches!(state, RenderingState::RenderingSetup | RenderingState::RenderingTeardown) {
                if let Some(window) = weak.upgrade() {
                    window.global::<State>().set_video(Image::default());
                }
                renderer = None;
            }
            let (Some(window), GraphicsAPI::NativeOpenGL { get_proc_address }) = (weak.upgrade(), api) else { return };
            match state {
                RenderingState::RenderingSetup => {
                    let weak = weak.clone();
                    let redraw = Box::new(move || {
                        let _ = weak.upgrade_in_event_loop(|window| {
                            // The texture stays the same when mpv draws into it, but the interface
                            // keeps a copy with round corners. This makes it take a new one.
                            let state = window.global::<State>();
                            let video = state.get_video();
                            state.set_video(Image::default());
                            state.set_video(video);
                            window.window().request_redraw();
                        });
                    });
                    renderer = Renderer::new(core.clone(), get_proc_address, display(&window), redraw);
                    status.set(if renderer.is_some() { Video::Created } else { Video::Failed });
                }
                RenderingState::BeforeRendering => {
                    let state = window.global::<State>();
                    let playing = state.get_page() == crate::ui::Page::Player;
                    let Some(renderer) = renderer.as_mut() else { return };
                    let size = window.window().size();
                    let shrink = window.get_shrink();
                    let aside = window.get_aside();
                    if !aside {
                        // The interface must let go of the texture before it is freed.
                        state.set_video(Image::default());
                        renderer.release_texture();
                    }
                    if !playing {
                        return;
                    }
                    if !aside {
                        return renderer.render(get_proc_address, size.width, size.height);
                    }
                    // Large while it moves, then exactly as large as the box.
                    let scale = window.window().scale_factor();
                    let (width, height) = if shrink < 1.0 {
                        (window.get_picture_width(), window.get_picture_height())
                    } else {
                        (window.get_box_width(), window.get_box_height())
                    };
                    let (width, height) =
                        ((width * scale).round().max(1.0) as u32, (height * scale).round().max(1.0) as u32);
                    let Some((texture, new)) = renderer.render_to_texture(get_proc_address, width, height) else {
                        return state.set_video(Image::default());
                    };
                    if new {
                        // SAFETY: the texture belongs to this context, and outlives its use above.
                        let video = unsafe {
                            BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(texture, [width, height].into())
                        };
                        state.set_video(video.build());
                    }
                }
                RenderingState::AfterRendering => drawn.set(true),
                _ => {}
            }
        });
        if result.is_err() {
            self.video.set(Video::Failed);
        }
    }
}

/// Handles one gamepad event. Returns whether anything reached the interface.
pub(crate) fn pad(mapper: &mut Mapper, shell: &mut Shell, event: PadEvent, now: f64, active: bool) -> bool {
    let mut output = Vec::new();
    mapper.set_timeline(shell.scrubbing());
    if let PadEvent::StickX(value) = event {
        // Moving the stick can start scrubbing, and then it is not an arrow key as well.
        mapper.steer_timeline(value, active, &mut output);
        if deliver(shell, std::mem::take(&mut output)) {
            mapper.set_timeline(shell.scrubbing());
            mapper.event(event, now, active, &mut output);
            deliver(shell, output);
            return true;
        }
    }
    mapper.event(event, now, active, &mut output);
    deliver(shell, output)
}

fn deliver(shell: &mut Shell, output: Vec<Output>) -> bool {
    let any = !output.is_empty();
    for event in output {
        match event {
            Output::Key { key, repeat } => shell.press(key, repeat),
            Output::Released => shell.release(),
            Output::Cancelled => shell.cancel_hold(),
            Output::Axis(axis) => shell.stick(axis),
        }
    }
    any
}

fn display(window: &MainWindow) -> Display {
    use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
    let handle = window.window().window_handle();
    match handle.display_handle().map(|display| display.as_raw()) {
        Ok(RawDisplayHandle::Xlib(x11)) => Display::X11(x11.display.map_or(std::ptr::null_mut(), |d| d.as_ptr())),
        Ok(RawDisplayHandle::Wayland(wayland)) => Display::Wayland(wayland.display.as_ptr()),
        _ => Display::Other,
    }
}
