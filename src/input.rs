//! Turns keyboard and gamepad events into interface keys.

use crate::shell::Key;
use slint::platform::Key as Code;

/// Seconds before a held direction repeats, and between repeats.
const FIRST_REPEAT: f64 = 0.35;
const NEXT_REPEAT: f64 = 0.095;
const DEAD_ZONE: f64 = 0.2;

/// The interface key for a key press. While text is being edited, only keys the field
/// itself has no use for are taken.
pub fn keyboard(text: &str, editing: bool) -> Option<Key> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    let is = |code: Code| c == char::from(code);
    let key = match c {
        _ if is(Code::UpArrow) || is(Code::Backtab) => Key::Up,
        _ if is(Code::DownArrow) || is(Code::Tab) => Key::Down,
        _ if is(Code::Return) => Key::Accept,
        _ if is(Code::Escape) => Key::Back,
        _ if is(Code::PageUp) => Key::PreviousTab,
        _ if is(Code::PageDown) => Key::NextTab,
        _ if is(Code::F1) => Key::Settings,
        _ if is(Code::F2) => Key::Keyboard,
        _ if is(Code::F11) => Key::Fullscreen,
        _ if editing => return None,
        _ if is(Code::LeftArrow) => Key::Left,
        _ if is(Code::RightArrow) => Key::Right,
        ' ' => Key::Extra,
        'f' | 'F' | '/' => Key::Search,
        'i' | 'I' => Key::Info,
        'n' | 'N' => Key::Stats,
        _ => return None,
    };
    Some(key)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadEvent {
    /// The controller in use was replaced or removed.
    Changed,
    Button(Key, bool),
    StickX(i16),
    StickY(i16),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Output {
    Key {
        key: Key,
        repeat: bool,
    },
    /// The select button was let go.
    Released,
    /// The controller went away with the select button held.
    Cancelled,
    /// Horizontal stick position for scrubbing, -1 to 1.
    Axis(f64),
}

/// Adds key repeat to a gamepad, and turns its left stick into arrow keys.
#[derive(Debug, Default)]
pub struct Mapper {
    held: Vec<(Key, f64)>,
    x: i32,
    y: i32,
    axis: f64,
    /// The stick scrubs the timeline instead of moving left and right.
    timeline: bool,
}

impl Mapper {
    pub fn set_timeline(&mut self, on: bool) {
        if self.timeline != on {
            self.timeline = on;
            self.held.retain(|(key, _)| !matches!(key, Key::Left | Key::Right));
            self.x = 0;
        }
    }

    pub fn event(&mut self, event: PadEvent, now: f64, active: bool, out: &mut Vec<Output>) {
        match event {
            PadEvent::Changed => {
                if self.held.iter().any(|(key, _)| *key == Key::Accept) {
                    out.push(Output::Cancelled);
                }
                self.held.clear();
                (self.x, self.y) = (0, 0);
                self.set_axis(0.0, out);
            }
            PadEvent::Button(key, down) => self.hold(key, down, now, active, out),
            PadEvent::StickX(value) => {
                self.steer_timeline(value, active, out);
                if !self.timeline {
                    self.x = self.steer(self.x, value, [Key::Left, Key::Right], now, active, out);
                }
            }
            PadEvent::StickY(value) => self.y = self.steer(self.y, value, [Key::Up, Key::Down], now, active, out),
        }
    }

    /// Reports how far the stick is pushed sideways, for scrubbing.
    pub fn steer_timeline(&mut self, value: i16, active: bool, out: &mut Vec<Output>) {
        let axis = (f64::from(value) / 32767.0).clamp(-1.0, 1.0);
        self.set_axis(if active && axis.abs() >= DEAD_ZONE { axis } else { 0.0 }, out);
    }

    /// Repeats held directions. Nothing reaches an inactive window.
    pub fn tick(&mut self, now: f64, active: bool, out: &mut Vec<Output>) {
        if !active {
            self.held.clear();
            self.set_axis(0.0, out);
            return;
        }
        for (key, due) in &mut self.held {
            if now >= *due && matches!(key, Key::Up | Key::Down | Key::Left | Key::Right) {
                *due = now + NEXT_REPEAT;
                out.push(Output::Key { key: *key, repeat: true });
            }
        }
    }

    fn set_axis(&mut self, axis: f64, out: &mut Vec<Output>) {
        if self.axis != axis {
            self.axis = axis;
            out.push(Output::Axis(axis));
        }
    }

    fn hold(&mut self, key: Key, down: bool, now: f64, active: bool, out: &mut Vec<Output>) {
        let held = self.held.iter().any(|(k, _)| *k == key);
        if down && !held {
            self.held.push((key, now + FIRST_REPEAT));
            if active {
                out.push(Output::Key { key, repeat: false });
            }
        } else if !down {
            if held && active && key == Key::Accept {
                out.push(Output::Released);
            }
            self.held.retain(|(k, _)| *k != key);
        }
    }

    /// The new direction of one stick axis. It takes more to leave the centre than to stay out.
    fn steer(&mut self, old: i32, value: i16, keys: [Key; 2], now: f64, active: bool, out: &mut Vec<Output>) -> i32 {
        let direction = match value {
            ..-16000 => -1,
            16001.. => 1,
            -9999..=9999 => 0,
            _ => old,
        };
        if direction != old {
            self.hold(keys[0], direction == -1, now, active, out);
            self.hold(keys[1], direction == 1, now, active, out);
        }
        direction
    }
}

/// Opens Steam's on-screen keyboard beside a field, given in window pixels.
pub fn steam_keyboard(x: f32, y: f32, width: f32, height: f32) -> String {
    let [x, y, width, height] = [x, y, width, height].map(|value| value.round().max(0.0) as i64);
    // Mode 0 is a single line. Steam sends ordinary key presses.
    format!("steam://open/keyboard?XPosition={x}&YPosition={y}&Width={width}&Height={height}&Mode=0")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key) -> Output {
        Output::Key { key, repeat: false }
    }
    fn again(key: Key) -> Output {
        Output::Key { key, repeat: true }
    }

    struct Pad(Mapper, bool);
    impl Pad {
        fn event(&mut self, event: PadEvent, now: f64) -> Vec<Output> {
            let mut out = Vec::new();
            self.0.event(event, now, self.1, &mut out);
            out
        }
        fn tick(&mut self, now: f64) -> Vec<Output> {
            let mut out = Vec::new();
            self.0.tick(now, self.1, &mut out);
            out
        }
    }

    #[test]
    fn directions_repeat_and_buttons_do_not() {
        let mut pad = Pad(Mapper::default(), true);
        assert_eq!(pad.event(PadEvent::Button(Key::Down, true), 0.0), [press(Key::Down)]);
        assert_eq!(pad.event(PadEvent::Button(Key::Accept, true), 0.0), [press(Key::Accept)]);
        assert_eq!(pad.tick(0.34), []);
        assert_eq!(pad.tick(0.36), [again(Key::Down)]);
        assert_eq!(pad.tick(0.40), []);
        assert_eq!(pad.tick(0.46), [again(Key::Down)]);
        assert_eq!(pad.event(PadEvent::Button(Key::Down, false), 0.5), []);
        assert_eq!(pad.event(PadEvent::Button(Key::Accept, false), 0.5), [Output::Released]);
        assert_eq!(pad.event(PadEvent::Button(Key::Accept, false), 0.5), []);
        pad.event(PadEvent::Button(Key::Accept, true), 0.5);
        assert_eq!(pad.event(PadEvent::Changed, 0.6), [Output::Cancelled]);
        assert_eq!(pad.tick(2.0), []);
    }

    #[test]
    fn stick_has_hysteresis_and_scrubs_the_timeline() {
        let mut pad = Pad(Mapper::default(), true);
        assert_eq!(pad.event(PadEvent::StickX(5000), 0.0), []);
        assert!(matches!(pad.event(PadEvent::StickX(12000), 0.0)[..], [Output::Axis(_)]));
        assert_eq!(pad.event(PadEvent::StickX(20000), 0.0)[1], press(Key::Right));
        // Still held between the two thresholds.
        assert!(matches!(pad.event(PadEvent::StickX(12000), 0.1)[..], [Output::Axis(_)]));
        assert_eq!(pad.tick(0.4), [again(Key::Right)]);
        assert_eq!(pad.event(PadEvent::StickX(0), 0.5), [Output::Axis(0.0)]);
        assert_eq!(pad.tick(2.0), []);

        pad.0.set_timeline(true);
        assert!(matches!(pad.event(PadEvent::StickX(-32768), 2.0)[..], [Output::Axis(-1.0)]));
        assert_eq!(pad.tick(9.0), []);
        assert_eq!(pad.event(PadEvent::StickY(-20000), 9.0), [press(Key::Up)]);
        assert_eq!(pad.event(PadEvent::Changed, 9.1), [Output::Axis(0.0)]);
        assert_eq!(pad.tick(20.0), []);
    }

    #[test]
    fn inactive_windows_receive_nothing() {
        let mut pad = Pad(Mapper::default(), false);
        assert_eq!(pad.event(PadEvent::Button(Key::Down, true), 0.0), []);
        assert_eq!(pad.event(PadEvent::StickX(20_000), 0.0), []);
        assert_eq!(pad.tick(1.0), []);
        pad.1 = true;
        assert_eq!(pad.tick(2.0), [], "a button held while away does not start repeating");
    }

    #[test]
    fn text_fields_keep_their_own_keys() {
        let text = |code: Code| char::from(code).to_string();
        assert_eq!(keyboard("f", false), Some(Key::Search));
        assert_eq!(keyboard("f", true), None);
        assert_eq!(keyboard(" ", true), None);
        assert_eq!(keyboard(&text(Code::LeftArrow), true), None);
        assert_eq!(keyboard(&text(Code::LeftArrow), false), Some(Key::Left));
        assert_eq!(keyboard(&text(Code::Escape), true), Some(Key::Back));
        assert_eq!(keyboard(&text(Code::Return), false), Some(Key::Accept));
        assert_eq!(keyboard("", false), None);
    }

    #[test]
    fn keyboard_link_describes_the_field() {
        assert_eq!(
            steam_keyboard(40.4, -3.0, 520.0, 52.0),
            "steam://open/keyboard?XPosition=40&YPosition=0&Width=520&Height=52&Mode=0"
        );
    }
}
