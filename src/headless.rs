//! Draws the interface into memory, for tests, screenshots, and machines without a display.

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{PhysicalSize, PlatformError, Rgb8Pixel, SharedPixelBuffer};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// A window that exists only in memory, with a clock that is moved by hand.
pub struct Headless {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
}

struct Backend {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
}

impl Platform for Backend {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
    fn duration_since_start(&self) -> Duration {
        self.now.get()
    }
}

impl Headless {
    /// Must run before the first window is created on this thread.
    pub fn new(width: u32, height: u32) -> Headless {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        let backend = Backend { window: window.clone(), now: now.clone() };
        slint::platform::set_platform(Box::new(backend)).expect("this thread has no window system yet");
        window.set_size(PhysicalSize::new(width, height));
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        Headless { window, now }
    }

    pub fn resize(&self, width: u32, height: u32) {
        self.window.set_size(PhysicalSize::new(width, height));
    }

    pub fn dispatch(&self, event: WindowEvent) {
        self.window.dispatch_event(event);
    }

    /// Moves the clock and runs animations and deferred handlers up to it.
    pub fn advance(&self, now: f64) {
        self.now.set(Duration::from_secs_f64(now));
        slint::platform::update_timers_and_animations();
    }

    pub fn capture(&self) -> SharedPixelBuffer<Rgb8Pixel> {
        let size = self.window.size();
        let mut picture = SharedPixelBuffer::<Rgb8Pixel>::new(size.width, size.height);
        self.window.request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(picture.make_mut_slice(), size.width as usize);
        });
        picture
    }

    pub fn save(&self, path: &std::path::Path) -> Result<(), String> {
        let picture = self.capture();
        let format = image::ExtendedColorType::Rgb8;
        image::save_buffer(path, picture.as_bytes(), picture.width(), picture.height(), format)
            .map_err(|error| format!("Could not save {}: {error}", path.display()))
    }
}
