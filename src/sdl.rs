//! Gamepads through SDL2, loaded at run time. Without SDL2 the keyboard still works.

use crate::input::PadEvent;
use crate::shell::Key;
use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

const INIT_GAMECONTROLLER: u32 = 0x2000;
const AXIS_MOTION: u32 = 0x650;
const BUTTON_DOWN: u32 = 0x651;
const BUTTON_UP: u32 = 0x652;
const DEVICE_ADDED: u32 = 0x653;
const DEVICE_REMOVED: u32 = 0x654;

/// `SDL_Event`, with the fields shared by controller button and axis events.
#[repr(C, align(8))]
struct RawEvent {
    kind: u32,
    timestamp: u32,
    which: i32,
    /// Button or axis number.
    control: u8,
    _padding: [u8; 3],
    axis_value: i16,
    _rest: [u8; 110],
}

macro_rules! functions {
    ($($name:ident: $type:ty;)*) => {
        #[allow(non_snake_case)]
        struct Functions { $($name: $type,)* _library: Library }
        impl Functions {
            /// # Safety
            /// The library must be SDL2.
            unsafe fn bind(library: Library) -> Result<Functions, libloading::Error> {
                // SAFETY: the types match SDL2's headers.
                unsafe { Ok(Functions { $($name: *library.get(stringify!($name))?,)* _library: library }) }
            }
        }
    };
}

functions! {
    SDL_SetHint: unsafe extern "C" fn(*const c_char, *const c_char) -> c_int;
    SDL_InitSubSystem: unsafe extern "C" fn(u32) -> c_int;
    SDL_QuitSubSystem: unsafe extern "C" fn(u32);
    SDL_PollEvent: unsafe extern "C" fn(*mut RawEvent) -> c_int;
    SDL_NumJoysticks: unsafe extern "C" fn() -> c_int;
    SDL_IsGameController: unsafe extern "C" fn(c_int) -> c_int;
    SDL_GameControllerOpen: unsafe extern "C" fn(c_int) -> *mut c_void;
    SDL_GameControllerClose: unsafe extern "C" fn(*mut c_void);
    SDL_GameControllerGetAttached: unsafe extern "C" fn(*mut c_void) -> c_int;
    SDL_GameControllerGetJoystick: unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    SDL_JoystickInstanceID: unsafe extern "C" fn(*mut c_void) -> i32;
}

pub struct Gamepad {
    sdl: Functions,
    controller: *mut c_void,
}

impl Gamepad {
    pub fn open() -> Option<Gamepad> {
        let names: &[&str] = if cfg!(windows) {
            &["SDL2.dll"]
        } else if cfg!(target_os = "macos") {
            &["libSDL2-2.0.0.dylib", "/opt/homebrew/lib/libSDL2-2.0.0.dylib", "/usr/local/lib/libSDL2-2.0.0.dylib"]
        } else {
            &["libSDL2-2.0.so.0", "libSDL2.so"]
        };
        // SAFETY: loading SDL2 runs only its own initializers.
        let sdl = names.iter().find_map(|name| unsafe { Library::new(*name).and_then(|l| Functions::bind(l)).ok() })?;
        let hint = |name: &CStr| {
            // SAFETY: both strings are valid for the call.
            unsafe { (sdl.SDL_SetHint)(name.as_ptr(), c"1".as_ptr()) };
        };
        hint(c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS");
        hint(c"SDL_NO_SIGNAL_HANDLERS");
        // SAFETY: called once, on the thread that polls.
        if unsafe { (sdl.SDL_InitSubSystem)(INIT_GAMECONTROLLER) } != 0 {
            return None;
        }
        let mut gamepad = Gamepad { sdl, controller: ptr::null_mut() };
        gamepad.refresh();
        Some(gamepad)
    }

    pub fn connected(&self) -> bool {
        !self.controller.is_null()
    }

    /// Keeps the current controller while it is attached, otherwise takes the first one.
    /// Returns whether it changed.
    fn refresh(&mut self) -> bool {
        // SAFETY: SDL is initialized, and `controller` is null or open.
        unsafe {
            if !self.controller.is_null() {
                if (self.sdl.SDL_GameControllerGetAttached)(self.controller) != 0 {
                    return false;
                }
                (self.sdl.SDL_GameControllerClose)(self.controller);
                self.controller = ptr::null_mut();
            }
            for index in 0..(self.sdl.SDL_NumJoysticks)() {
                if (self.sdl.SDL_IsGameController)(index) != 0 {
                    self.controller = (self.sdl.SDL_GameControllerOpen)(index);
                    if !self.controller.is_null() {
                        break;
                    }
                }
            }
        }
        true
    }

    pub fn poll(&mut self) -> Option<PadEvent> {
        loop {
            let mut event = RawEvent {
                kind: 0,
                timestamp: 0,
                which: 0,
                control: 0,
                _padding: [0; 3],
                axis_value: 0,
                _rest: [0; 110],
            };
            // SAFETY: the buffer is at least as large as `SDL_Event`.
            if unsafe { (self.sdl.SDL_PollEvent)(&mut event) } == 0 {
                return None;
            }
            match event.kind {
                DEVICE_ADDED | DEVICE_REMOVED if self.refresh() => return Some(PadEvent::Changed),
                BUTTON_DOWN | BUTTON_UP if self.is_current(event.which) => {
                    if let Some(key) = button(event.control) {
                        return Some(PadEvent::Button(key, event.kind == BUTTON_DOWN));
                    }
                }
                AXIS_MOTION if self.is_current(event.which) => match event.control {
                    0 => return Some(PadEvent::StickX(event.axis_value)),
                    1 => return Some(PadEvent::StickY(event.axis_value)),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn is_current(&self, instance: i32) -> bool {
        // SAFETY: the controller is open while it is not null.
        !self.controller.is_null()
            && unsafe {
                (self.sdl.SDL_JoystickInstanceID)((self.sdl.SDL_GameControllerGetJoystick)(self.controller)) == instance
            }
    }
}

impl Drop for Gamepad {
    fn drop(&mut self) {
        // SAFETY: matches the calls made in `open` and `refresh`.
        unsafe {
            if !self.controller.is_null() {
                (self.sdl.SDL_GameControllerClose)(self.controller);
            }
            (self.sdl.SDL_QuitSubSystem)(INIT_GAMECONTROLLER);
        }
    }
}

/// `SDL_GameControllerButton`, by position: 0 is the lower face button.
fn button(number: u8) -> Option<Key> {
    Some(match number {
        0 => Key::Accept,
        1 => Key::Back,
        2 => Key::Extra,
        3 => Key::Search,
        4 => Key::Info,
        6 => Key::Settings,
        9 => Key::PreviousTab,
        10 => Key::NextTab,
        11 => Key::Up,
        12 => Key::Down,
        13 => Key::Left,
        14 => Key::Right,
        _ => return None,
    })
}
