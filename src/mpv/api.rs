//! Binding to the system's libmpv, loaded at run time.

use super::player::{Backend, Decoders, Event, MpvTrack};
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;

pub(super) const FORMAT_NONE: c_int = 0;
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const FORMAT_NODE: c_int = 6;
const FORMAT_NODE_ARRAY: c_int = 7;
const FORMAT_NODE_MAP: c_int = 8;

const EVENT_NONE: c_int = 0;
const EVENT_GET_PROPERTY_REPLY: c_int = 3;
const EVENT_COMMAND_REPLY: c_int = 5;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;
const EVENT_SEEK: c_int = 20;
const EVENT_PLAYBACK_RESTART: c_int = 21;
const EVENT_PROPERTY_CHANGE: c_int = 22;

const END_FILE_EOF: c_int = 0;
const END_FILE_ERROR: c_int = 4;

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RawProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
union NodeValue {
    string: *const c_char,
    flag: c_int,
    int64: i64,
    double: f64,
    list: *const RawList,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawNode {
    value: NodeValue,
    format: c_int,
}

#[repr(C)]
struct RawList {
    len: c_int,
    values: *const RawNode,
    keys: *const *const c_char,
}

/// Opaque `mpv_handle`.
#[repr(C)]
pub(super) struct RawHandle {
    _private: [u8; 0],
}
/// Opaque `mpv_render_context`.
#[repr(C)]
pub(super) struct RawRender {
    _private: [u8; 0],
}

#[repr(C)]
pub(super) struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

macro_rules! functions {
    ($($(#[$doc:meta])* $name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// Function pointers into libmpv, valid while the library stays loaded.
        pub struct Lib {
            $($(#[$doc])* pub(super) $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _library: Library,
        }
        impl Lib {
            unsafe fn bind(library: Library) -> Result<Lib, libloading::Error> {
                // SAFETY: the signatures below are those of mpv/client.h and mpv/render.h.
                unsafe {
                    Ok(Lib {
                        $($name: *library.get(concat!(stringify!($name), "\0").as_bytes())?,)*
                        _library: library,
                    })
                }
            }
        }
    };
}

functions! {
    mpv_create: fn() -> *mut RawHandle;
    mpv_initialize: fn(*mut RawHandle) -> c_int;
    mpv_terminate_destroy: fn(*mut RawHandle);
    mpv_set_option_string: fn(*mut RawHandle, *const c_char, *const c_char) -> c_int;
    mpv_set_property_string: fn(*mut RawHandle, *const c_char, *const c_char) -> c_int;
    mpv_observe_property: fn(*mut RawHandle, u64, *const c_char, c_int) -> c_int;
    mpv_get_property_async: fn(*mut RawHandle, u64, *const c_char, c_int) -> c_int;
    mpv_command_async: fn(*mut RawHandle, u64, *const *const c_char) -> c_int;
    mpv_command_node_async: fn(*mut RawHandle, u64, *const c_void) -> c_int;
    mpv_wait_event: fn(*mut RawHandle, f64) -> *const c_void;
    mpv_render_context_create: fn(*mut *mut RawRender, *mut RawHandle, *mut RenderParam) -> c_int;
    mpv_render_context_set_update_callback: fn(*mut RawRender, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    mpv_render_context_update: fn(*mut RawRender) -> u64;
    mpv_render_context_render: fn(*mut RawRender, *mut RenderParam) -> c_int;
    mpv_render_context_free: fn(*mut RawRender);
}

impl Lib {
    pub fn load() -> Result<Arc<Lib>, String> {
        let names: &[&str] = if cfg!(windows) {
            &["libmpv-2.dll", "mpv-2.dll"]
        } else if cfg!(target_os = "macos") {
            &["libmpv.2.dylib", "/opt/homebrew/lib/libmpv.2.dylib", "/usr/local/lib/libmpv.2.dylib"]
        } else {
            &["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
        };
        let mut error = String::new();
        for name in names {
            // SAFETY: loading libmpv runs only its own initializers.
            match unsafe { Library::new(*name).and_then(|library| Lib::bind(library)) } {
                Ok(lib) => return Ok(Arc::new(lib)),
                Err(failure) => error = failure.to_string(),
            }
        }
        Err(format!("Could not load libmpv. Install mpv 0.35 or newer. ({error})"))
    }
}

/// An mpv instance. Destroyed once neither the player nor the renderer uses it.
pub struct Core {
    pub(super) lib: Arc<Lib>,
    pub(super) handle: *mut RawHandle,
}

impl Drop for Core {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and this is its last use.
        unsafe { (self.lib.mpv_terminate_destroy)(self.handle) }
    }
}

/// Options shared by every player.
const COMMON: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    ("terminal", "no"),
    ("config", "no"),
    ("input-default-bindings", "no"),
    ("input-vo-keyboard", "no"),
    ("osc", "no"),
    ("idle", "yes"),
    ("keep-open", "no"),
    ("hwdec", "no"),
    ("audio-channels", "stereo"),
];

const AUDIO: &[(&str, &str)] = &[("vo", "null"), ("vid", "no"), ("loop-file", "inf")];

const VIDEO: &[(&str, &str)] = &[
    // The controller owns episode transitions, including cancellation and session
    // reporting. Hold the end of a file until it explicitly advances the playlist.
    ("keep-open", "always"),
    ("keep-open-pause", "no"),
    ("prefetch-playlist", "yes"),
    // Keep downloading continuously, with room for large UHD streams and cached
    // backward seeks. These are ceilings, not upfront allocations.
    ("cache", "yes"),
    ("cache-secs", "3600"),
    ("demuxer-max-bytes", "1GiB"),
    ("demuxer-max-back-bytes", "256MiB"),
    ("demuxer-hysteresis-secs", "0"),
    ("cache-pause", "yes"),
    ("cache-pause-initial", "yes"),
    ("cache-pause-wait", "5"),
    // Video is drawn on the interface thread, which must never wait for a frame's due time.
    ("video-timing-offset", "0"),
];

const OBSERVED: &[(&str, c_int)] = &[
    ("time-pos", FORMAT_DOUBLE),
    ("duration", FORMAT_DOUBLE),
    ("pause", FORMAT_FLAG),
    ("paused-for-cache", FORMAT_FLAG),
    ("demuxer-cache-time", FORMAT_DOUBLE),
    ("demuxer-cache-state", FORMAT_NODE),
    ("cache-buffering-state", FORMAT_INT64),
    ("cache-speed", FORMAT_INT64),
    ("video-params/aspect", FORMAT_DOUBLE),
    ("video-params/w", FORMAT_INT64),
    ("video-params/h", FORMAT_INT64),
    ("video-params/pixelformat", FORMAT_STRING),
    ("video-codec", FORMAT_STRING),
    ("hwdec-current", FORMAT_STRING),
    ("container-fps", FORMAT_DOUBLE),
    ("estimated-vf-fps", FORMAT_DOUBLE),
    ("video-bitrate", FORMAT_DOUBLE),
    ("audio-codec-name", FORMAT_STRING),
    ("audio-params/channel-count", FORMAT_INT64),
    ("audio-params/samplerate", FORMAT_INT64),
    ("audio-bitrate", FORMAT_DOUBLE),
    ("frame-drop-count", FORMAT_INT64),
    ("decoder-frame-drop-count", FORMAT_INT64),
    ("avsync", FORMAT_DOUBLE),
    ("track-list", FORMAT_NODE),
    ("aid", FORMAT_NONE),
    ("sid", FORMAT_NONE),
    ("eof-reached", FORMAT_FLAG),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    /// Loops one audio file, for theme songs.
    Audio,
}

pub struct Mpv {
    core: Rc<Core>,
}

impl Mpv {
    /// `overrides` are applied last; tests use them to avoid real devices.
    pub fn new(lib: &Arc<Lib>, kind: Kind, overrides: &[(&str, &str)]) -> Result<Mpv, String> {
        // SAFETY: plain constructor call; a null result is handled.
        let handle = unsafe { (lib.mpv_create)() };
        if handle.is_null() {
            return Err("Could not create libmpv.".into());
        }
        let core = Rc::new(Core { lib: lib.clone(), handle });
        let specific = if kind == Kind::Audio { AUDIO } else { VIDEO };
        for (name, value) in COMMON.iter().chain(specific).chain(overrides) {
            let (name, value) = (text(name), text(value));
            // Options an older mpv does not know keep its default behaviour.
            // SAFETY: the handle and both strings are valid for the call.
            unsafe { (lib.mpv_set_option_string)(handle, name.as_ptr(), value.as_ptr()) };
        }
        // SAFETY: the handle is valid and not yet initialized.
        if unsafe { (lib.mpv_initialize)(handle) } < 0 {
            return Err("Could not initialize libmpv.".into());
        }
        for &(name, format) in OBSERVED {
            // Looping theme songs never end, and must not be treated as finished.
            if kind == Kind::Audio && name == "eof-reached" {
                continue;
            }
            // SAFETY: as above.
            unsafe { (lib.mpv_observe_property)(handle, 0, text(name).as_ptr(), format) };
        }
        Ok(Mpv { core })
    }

    pub fn core(&self) -> Rc<Core> {
        self.core.clone()
    }

    /// Finds the decoder setting this mpv accepts. Must run before a renderer is attached.
    pub fn decoders(&self) -> Decoders {
        if !cfg!(target_os = "linux") {
            return Decoders::SAFE;
        }
        let set = |value: &str| {
            let (name, value) = (text("hwdec"), text(value));
            // SAFETY: the handle and both strings are valid for the call.
            unsafe { (self.core.lib.mpv_set_property_string)(self.core.handle, name.as_ptr(), value.as_ptr()) >= 0 }
        };
        let accepted = set(Decoders::LINUX.hardware);
        set("no");
        if accepted { Decoders::LINUX } else { Decoders::LINUX_SINGLE }
    }
}

/// Values with an interior NUL cannot be expressed to mpv and become empty.
fn text(value: &str) -> CString {
    CString::new(value).unwrap_or_default()
}

fn string_node(value: &CStr) -> RawNode {
    RawNode { value: NodeValue { string: value.as_ptr() }, format: FORMAT_STRING }
}

impl Backend for Mpv {
    fn command(&mut self, args: &[&str], request: u64) -> bool {
        let args: Vec<CString> = args.iter().map(|arg| text(arg)).collect();
        let mut pointers: Vec<*const c_char> = args.iter().map(|arg| arg.as_ptr()).collect();
        pointers.push(ptr::null());
        // SAFETY: a null-terminated array of valid strings, copied by mpv before returning.
        unsafe { (self.core.lib.mpv_command_async)(self.core.handle, request, pointers.as_ptr()) >= 0 }
    }

    fn append(&mut self, url: &str, request: u64) -> bool {
        // Named arguments avoid the positional change in mpv 0.38's loadfile. File-local
        // defaults prevent a resumed episode's start position and tracks from leaking.
        let options = [(c"start", c"0"), (c"aid", c"auto"), (c"sid", c"auto"), (c"sub-delay", c"0")];
        let option_keys = options.map(|(key, _)| key.as_ptr());
        let option_values = options.map(|(_, value)| string_node(value));
        let option_list =
            RawList { len: options.len() as c_int, values: option_values.as_ptr(), keys: option_keys.as_ptr() };
        let url = text(url);
        let keys = [c"name", c"url", c"flags", c"options"].map(CStr::as_ptr);
        let values = [
            string_node(c"loadfile"),
            string_node(&url),
            string_node(c"append"),
            RawNode { value: NodeValue { list: &option_list }, format: FORMAT_NODE_MAP },
        ];
        let list = RawList { len: keys.len() as c_int, values: values.as_ptr(), keys: keys.as_ptr() };
        let command = RawNode { value: NodeValue { list: &list }, format: FORMAT_NODE_MAP };
        // SAFETY: every node, list, and string outlives the call, and mpv copies them.
        unsafe { (self.core.lib.mpv_command_node_async)(self.core.handle, request, (&raw const command).cast()) >= 0 }
    }

    fn request_tracks(&mut self, generation: u64) {
        // SAFETY: valid handle and static string.
        unsafe {
            (self.core.lib.mpv_get_property_async)(self.core.handle, generation, c"track-list".as_ptr(), FORMAT_NODE)
        };
    }

    fn poll(&mut self) -> Option<Event> {
        // SAFETY: a zero timeout never blocks. The event stays valid until the next call,
        // and `convert` copies everything it needs.
        unsafe {
            let event = &*(self.core.lib.mpv_wait_event)(self.core.handle, 0.0).cast::<RawEvent>();
            (event.id != EVENT_NONE).then(|| convert(event))
        }
    }
}

unsafe fn convert(event: &RawEvent) -> Event {
    // SAFETY: mpv documents the type behind `data` for each event ID.
    unsafe {
        match event.id {
            EVENT_FILE_LOADED => Event::FileLoaded,
            EVENT_SEEK => Event::Seek,
            EVENT_PLAYBACK_RESTART => Event::PlaybackRestart,
            EVENT_COMMAND_REPLY => Event::CommandReply { request: event.reply_userdata, ok: event.error >= 0 },
            EVENT_END_FILE => match *event.data.cast::<c_int>() {
                END_FILE_EOF => Event::EndOfFile { failed: false },
                END_FILE_ERROR => Event::EndOfFile { failed: true },
                _ => Event::Closed,
            },
            EVENT_GET_PROPERTY_REPLY if event.error >= 0 && !event.data.is_null() => {
                let property = &*event.data.cast::<RawProperty>();
                match node(property) {
                    // Only the track list is ever requested.
                    Some(list) => Event::Tracks { generation: Some(event.reply_userdata), tracks: tracks(list) },
                    None => Event::Other,
                }
            }
            EVENT_PROPERTY_CHANGE => property(&*event.data.cast::<RawProperty>()),
            _ => Event::Other,
        }
    }
}

unsafe fn node(property: &RawProperty) -> Option<&RawNode> {
    // SAFETY: a node-format property points to a node.
    (property.format == FORMAT_NODE && !property.data.is_null()).then(|| unsafe { &*property.data.cast::<RawNode>() })
}

unsafe fn property(property: &RawProperty) -> Event {
    // SAFETY: `data` holds the type named by `format`, checked before each read.
    unsafe {
        let has = |format: c_int| property.format == format && !property.data.is_null();
        let double = has(FORMAT_DOUBLE).then(|| *property.data.cast::<f64>());
        let int = has(FORMAT_INT64).then(|| *property.data.cast::<i64>());
        let flag = has(FORMAT_FLAG).then(|| *property.data.cast::<c_int>() != 0);
        let text_value = || -> Option<String> {
            if !has(FORMAT_STRING) {
                return None;
            }
            let ptr = *property.data.cast::<*const c_char>();
            (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
        };
        match CStr::from_ptr(property.name).to_bytes() {
            b"time-pos" => double.map_or(Event::Other, Event::Position),
            b"duration" => double.map_or(Event::Other, Event::Duration),
            b"pause" => flag.map_or(Event::Other, Event::Pause),
            b"paused-for-cache" => flag.map_or(Event::Other, Event::PausedForCache),
            b"eof-reached" => flag.map_or(Event::Other, Event::EofReached),
            b"demuxer-cache-time" => Event::BufferedUntil(double),
            b"cache-buffering-state" => int.map_or(Event::Other, Event::BufferPercent),
            b"cache-speed" => Event::CacheSpeed(int),
            b"video-params/aspect" => double.map_or(Event::Other, Event::Aspect),
            b"video-params/w" => int.map_or(Event::Other, Event::VideoWidth),
            b"video-params/h" => int.map_or(Event::Other, Event::VideoHeight),
            b"video-params/pixelformat" => Event::PixelFormat(text_value().unwrap_or_default()),
            b"video-codec" => Event::VideoCodec(text_value().unwrap_or_default()),
            b"hwdec-current" => Event::HwdecCurrent(text_value().unwrap_or_default()),
            b"container-fps" => double.map_or(Event::Other, Event::ContainerFps),
            b"estimated-vf-fps" => double.map_or(Event::Other, Event::EstimatedFps),
            b"video-bitrate" => double.map_or(Event::Other, Event::VideoBitrate),
            b"audio-codec-name" => Event::AudioCodec(text_value().unwrap_or_default()),
            b"audio-params/channel-count" => int.map_or(Event::Other, Event::AudioChannels),
            b"audio-params/samplerate" => int.map_or(Event::Other, Event::AudioSampleRate),
            b"audio-bitrate" => double.map_or(Event::Other, Event::AudioBitrate),
            b"frame-drop-count" => int.map_or(Event::Other, Event::DroppedVo),
            b"decoder-frame-drop-count" => int.map_or(Event::Other, Event::DroppedDecoder),
            b"avsync" => double.map_or(Event::Other, Event::AvSync),
            b"aid" | b"sid" => Event::TrackSelected,
            b"demuxer-cache-state" => {
                let mut complete = false;
                let mut fw_bytes = 0i64;
                if let Some(state) = node(property) {
                    for (key, value) in entries(state) {
                        match (key, value.format) {
                            ("eof", FORMAT_FLAG) => complete = value.value.flag != 0,
                            ("fw-bytes", FORMAT_INT64) => fw_bytes = value.value.int64.max(0),
                            _ => {}
                        }
                    }
                }
                Event::CacheState { complete, fw_bytes }
            }
            b"track-list" => match node(property) {
                Some(list) => Event::Tracks { generation: None, tracks: tracks(list) },
                None => Event::Other,
            },
            _ => Event::Other,
        }
    }
}

/// The key/value pairs of a map node, or nothing for any other node.
unsafe fn entries(node: &RawNode) -> Vec<(&str, &RawNode)> {
    if node.format != FORMAT_NODE_MAP {
        return Vec::new();
    }
    // SAFETY: a map node's list has `len` keys and values.
    unsafe {
        let list = &*node.value.list;
        (0..list.len as usize)
            .map(|i| (CStr::from_ptr(*list.keys.add(i)).to_str().unwrap_or(""), &*list.values.add(i)))
            .collect()
    }
}

unsafe fn tracks(node: &RawNode) -> Vec<MpvTrack> {
    if node.format != FORMAT_NODE_ARRAY {
        return Vec::new();
    }
    // SAFETY: an array node's list has `len` values; unions are read as their format says.
    unsafe {
        let list = &*node.value.list;
        let track = |i: usize| {
            let mut track = MpvTrack::default();
            for (key, value) in entries(&*list.values.add(i)) {
                match (key, value.format) {
                    ("selected", FORMAT_FLAG) => track.selected = value.value.flag != 0,
                    ("external", FORMAT_FLAG) => track.external = value.value.flag != 0,
                    ("id", FORMAT_INT64) => track.id = Some(value.value.int64),
                    ("ff-index", FORMAT_INT64) => track.stream_index = Some(value.value.int64),
                    ("type", FORMAT_STRING) => track.kind = string(value),
                    ("title", FORMAT_STRING) => track.title = string(value),
                    ("lang", FORMAT_STRING) => track.language = string(value),
                    _ => {}
                }
            }
            track
        };
        (0..list.len as usize).map(track).collect()
    }
}

unsafe fn string(node: &RawNode) -> String {
    // SAFETY: the caller checked that this is a string node.
    unsafe { CStr::from_ptr(node.value.string).to_string_lossy().into_owned() }
}
