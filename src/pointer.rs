//! Hides the mouse pointer while nobody uses it.
//!
//! Slint changes the pointer only when the mouse moves, so it cannot hide one that lies still.
//! In Steam's gaming mode a visible pointer also makes the system draw the screen in another
//! way, which changes the colors of some screens.

use crate::ui::MainWindow;
use slint::ComponentHandle;
use slint::winit_030::winit::event::{ElementState, WindowEvent};
use slint::winit_030::{EventResult, WinitWindowAccessor};
use std::cell::RefCell;
use std::rc::Rc;

/// Seconds without movement before the pointer hides.
const HIDE_AFTER: f64 = 3.0;
/// Pixels a hidden pointer must move to appear. A mouse that lies still can send small movements.
const WAKE_DISTANCE: f64 = 8.0;

struct Pointer {
    position: Option<(f64, f64)>,
    /// Where the pointer was when it last counted as moved.
    anchor: Option<(f64, f64)>,
    used: bool,
    dismissed: bool,
    last_use: f64,
    visible: bool,
    /// Slint may have shown the pointer again.
    touched: bool,
}

impl Pointer {
    fn new() -> Pointer {
        Pointer {
            position: None,
            anchor: None,
            used: false,
            dismissed: false,
            last_use: f64::NEG_INFINITY,
            visible: true,
            touched: true,
        }
    }

    fn moved(&mut self, x: f64, y: f64) {
        self.touched = true;
        self.position = Some((x, y));
        // The first position only says where the pointer is.
        let (from_x, from_y) = *self.anchor.get_or_insert((x, y));
        if (x - from_x).hypot(y - from_y) >= WAKE_DISTANCE {
            self.used();
        }
    }

    fn used(&mut self) {
        self.touched = true;
        self.anchor = self.position;
        self.used = true;
        self.dismissed = false;
    }

    /// Another device was used.
    fn dismiss(&mut self) {
        self.anchor = self.position;
        self.used = false;
        self.dismissed = true;
    }

    /// Returns what to tell the window, if anything.
    fn tick(&mut self, now: f64, may_hide: bool) -> Option<bool> {
        if std::mem::take(&mut self.used) {
            self.last_use = now;
        }
        if std::mem::take(&mut self.dismissed) {
            self.last_use = f64::NEG_INFINITY;
        }
        let visible = !may_hide || now - self.last_use < HIDE_AFTER;
        let changed = std::mem::replace(&mut self.visible, visible) != visible;
        if changed && !visible {
            self.anchor = self.position;
        }
        (std::mem::take(&mut self.touched) || changed).then_some(visible)
    }
}

/// Watches one window's pointer.
pub struct PointerHider(Rc<RefCell<Pointer>>);

impl PointerHider {
    pub fn new(window: &MainWindow) -> PointerHider {
        let pointer = Rc::new(RefCell::new(Pointer::new()));
        let shared = pointer.clone();
        window.window().on_winit_window_event(move |_, event| {
            let mut pointer = shared.borrow_mut();
            match event {
                WindowEvent::CursorMoved { position, .. } => pointer.moved(position.x, position.y),
                WindowEvent::MouseInput { .. } | WindowEvent::MouseWheel { .. } => pointer.used(),
                WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => pointer.dismiss(),
                _ => {}
            }
            EventResult::Propagate
        });
        PointerHider(pointer)
    }

    /// A gamepad was used.
    pub fn dismiss(&self) {
        self.0.borrow_mut().dismiss();
    }

    pub fn tick(&self, window: &MainWindow, now: f64, may_hide: bool) {
        let window = window.window();
        // The window opens after the first ticks.
        if !window.has_winit_window() {
            return;
        }
        let visible = self.0.borrow_mut().tick(now, may_hide);
        if let Some(visible) = visible {
            window.with_winit_window(|window| window.set_cursor_visible(visible));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_when_it_lies_still() {
        let mut pointer = Pointer::new();
        assert_eq!(pointer.tick(0.0, true), Some(false), "hidden until it is used");
        pointer.moved(100.0, 100.0);
        assert_eq!(pointer.tick(1.0, true), Some(false), "the first position is not a movement");
        pointer.moved(120.0, 100.0);
        assert_eq!(pointer.tick(2.0, true), Some(true));
        assert_eq!(pointer.tick(4.9, true), None);
        assert_eq!(pointer.tick(5.1, true), Some(false));
        assert_eq!(pointer.tick(6.0, true), None);
    }

    #[test]
    fn small_movements_do_not_wake_it() {
        let mut pointer = Pointer::new();
        pointer.moved(100.0, 100.0);
        for step in 0..100 {
            pointer.moved(100.0 + f64::from(step % 3), 101.0);
            assert_eq!(pointer.tick(f64::from(step), true), Some(false), "Slint may have shown it");
        }
        // Slow movement adds up.
        for step in 0..10 {
            pointer.moved(100.0 + f64::from(step), 100.0);
        }
        assert_eq!(pointer.tick(200.0, true), Some(true));
    }

    #[test]
    fn other_devices_hide_it_at_once() {
        let mut pointer = Pointer::new();
        pointer.moved(0.0, 0.0);
        pointer.moved(50.0, 0.0);
        assert_eq!(pointer.tick(1.0, true), Some(true));
        pointer.dismiss();
        assert_eq!(pointer.tick(1.1, true), Some(false));
        pointer.used();
        assert_eq!(pointer.tick(1.2, true), Some(true), "a click shows it");
    }

    #[test]
    fn stays_in_a_window_on_the_desktop() {
        let mut pointer = Pointer::new();
        assert_eq!(pointer.tick(0.0, false), Some(true));
        pointer.dismiss();
        assert_eq!(pointer.tick(100.0, false), None);
        assert_eq!(pointer.tick(101.0, true), Some(false), "going fullscreen hides it");
        assert_eq!(pointer.tick(102.0, false), Some(true));
    }
}
