//! Playback state on top of an mpv instance.
//!
//! Every mpv call here is asynchronous: rendering shares this thread, and a synchronous
//! call could wait for a core that is itself waiting for the renderer.

use crate::playback::{AUTOMATIC, OFF};
use std::collections::{HashMap, VecDeque};
use url::Url;

pub const RENDERER_ERROR: &str = "Could not initialize the OpenGL video renderer.";
pub const STREAM_ERROR: &str = "mpv could not play this stream. Check the connection or try transcoding in Settings.";

/// The operations the player needs from mpv.
pub trait Backend {
    /// Queues a command. `request` identifies its [`Event::CommandReply`]; 0 means unobserved.
    fn command(&mut self, args: &[&str], request: u64) -> bool;
    /// Appends a file with neutral start, track, and delay options for prefetching.
    fn append(&mut self, url: &str, request: u64) -> bool;
    /// Requests an [`Event::Tracks`] carrying `generation`.
    fn request_tracks(&mut self, generation: u64);
    fn poll(&mut self) -> Option<Event>;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MpvTrack {
    pub kind: String,
    pub title: String,
    pub language: String,
    pub selected: bool,
    pub external: bool,
    pub id: Option<i64>,
    pub stream_index: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerStats {
    pub video_codec: String,
    pub video_width: i64,
    pub video_height: i64,
    pub pixel_format: String,
    pub hwdec_current: String,
    pub container_fps: f64,
    pub estimated_fps: f64,
    pub video_bitrate: f64,
    pub audio_codec: String,
    pub audio_channels: i64,
    pub audio_sample_rate: i64,
    pub audio_bitrate: f64,
    pub dropped_vo: i64,
    pub dropped_decoder: i64,
    pub avsync: f64,
    pub cache_bytes: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    FileLoaded,
    CommandReply {
        request: u64,
        ok: bool,
    },
    Seek,
    PlaybackRestart,
    /// Track list; `generation` is `None` for a change notification.
    Tracks {
        generation: Option<u64>,
        tracks: Vec<MpvTrack>,
    },
    /// The selected audio or subtitle track changed.
    TrackSelected,
    EndOfFile {
        failed: bool,
    },
    /// A file was stopped or replaced.
    Closed,
    Position(f64),
    Duration(f64),
    /// Width of the picture divided by its height.
    Aspect(f64),
    VideoWidth(i64),
    VideoHeight(i64),
    PixelFormat(String),
    VideoCodec(String),
    HwdecCurrent(String),
    ContainerFps(f64),
    EstimatedFps(f64),
    VideoBitrate(f64),
    AudioCodec(String),
    AudioChannels(i64),
    AudioSampleRate(i64),
    AudioBitrate(f64),
    DroppedVo(i64),
    DroppedDecoder(i64),
    AvSync(f64),
    Pause(bool),
    PausedForCache(bool),
    /// Timestamp up to which data is buffered.
    BufferedUntil(Option<f64>),
    /// Whether the demuxer has read the whole file into its cache.
    CacheComplete(bool),
    CacheState {
        complete: bool,
        fw_bytes: i64,
    },
    BufferPercent(i64),
    CacheSpeed(Option<i64>),
    EofReached(bool),
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    Changed,
    Loaded,
    Ended,
    Error(String),
}

/// How mpv should decode video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoders {
    pub hardware: &'static str,
}

impl Decoders {
    // auto/auto-safe can probe FFmpeg's Vulkan decoder, whose device creation aborts inside
    // Gamescope's injected WSI layer. The renderer uses OpenGL, so restrict Linux to
    // VA-API and NVDEC; mpv falls back to software.
    pub const LINUX: Decoders = Decoders { hardware: "vaapi,vaapi-copy,nvdec,nvdec-copy" };
    /// Older mpv releases accept a single decoder rather than a list.
    pub const LINUX_SINGLE: Decoders = Decoders { hardware: "vaapi-copy" };
    pub const SAFE: Decoders = Decoders { hardware: "auto-safe" };
}

pub struct Player {
    mpv: Box<dyn Backend>,
    decoders: Decoders,
    events: VecDeque<PlayerEvent>,
    /// A load waits here until the renderer exists.
    pending_url: Option<Url>,
    prefetch_url: Option<Url>,
    prefetch_queued: bool,
    load_prefetched: bool,
    prefetch_request: u64,
    start: f64,
    position: f64,
    offset: f64,
    duration: f64,
    /// Kept between files, because mpv reports it only when it changes.
    aspect: f64,
    buffered: f64,
    buffer_percent: i64,
    network_speed: Option<i64>,
    file_loading: bool,
    cache_loading: bool,
    seek_loading: bool,
    active: bool,
    paused: bool,
    ready: bool,
    network_stream: bool,
    has_frame: bool,
    fully_buffered: bool,
    seek_generation: u64,
    pending_seek: Option<u64>,
    audio: String,
    subtitle: String,
    /// Jellyfin stream index to mpv track ID.
    audio_ids: HashMap<i64, i64>,
    subtitle_ids: HashMap<i64, i64>,
    /// A chosen stream whose mpv track is not known yet.
    pending_audio: Option<i64>,
    pending_subtitle: Option<i64>,
    track_generation: u64,
    stats: PlayerStats,
}

impl Player {
    /// `ready` is false when a renderer must be attached before files can load.
    pub fn new(mpv: Box<dyn Backend>, decoders: Decoders, ready: bool) -> Player {
        Player {
            mpv,
            decoders,
            ready,
            events: VecDeque::new(),
            pending_url: None,
            prefetch_url: None,
            prefetch_queued: false,
            load_prefetched: false,
            // Kept apart from seek identifiers, which share the reply namespace.
            prefetch_request: 1 << 63,
            start: 0.0,
            position: 0.0,
            offset: 0.0,
            duration: 0.0,
            aspect: 16.0 / 9.0,
            buffered: 0.0,
            buffer_percent: 0,
            network_speed: None,
            file_loading: false,
            cache_loading: false,
            seek_loading: false,
            active: false,
            paused: false,
            network_stream: false,
            has_frame: false,
            fully_buffered: false,
            seek_generation: 0,
            pending_seek: None,
            audio: "Auto".into(),
            subtitle: "Off".into(),
            audio_ids: HashMap::new(),
            subtitle_ids: HashMap::new(),
            pending_audio: None,
            pending_subtitle: None,
            track_generation: 1,
            stats: PlayerStats::default(),
        }
    }

    pub fn active(&self) -> bool {
        self.active
    }
    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn loading(&self) -> bool {
        self.active && (self.file_loading || self.cache_loading || self.seek_loading)
    }
    pub fn has_frame(&self) -> bool {
        self.has_frame
    }
    pub fn fully_buffered(&self) -> bool {
        self.active && !self.file_loading && self.fully_buffered
    }
    pub fn position(&self) -> f64 {
        (self.position + self.offset).max(0.0)
    }
    /// Marks the current position at the end of the file before stopping (e.g. skipping final credits).
    pub fn mark_completed(&mut self) {
        if self.duration > 0.0 {
            self.position = self.position.max((self.duration - self.offset).max(0.0));
        }
    }
    pub fn duration(&self) -> f64 {
        self.duration
    }
    pub fn aspect(&self) -> f64 {
        self.aspect
    }
    pub fn buffered_position(&self) -> f64 {
        let position = self.position();
        (self.buffered + self.offset).clamp(position, position.max(self.duration))
    }
    pub fn buffer_percent(&self) -> i64 {
        self.buffer_percent
    }
    /// Bytes per second, when streaming and known.
    pub fn network_speed(&self) -> Option<i64> {
        self.network_speed.filter(|_| self.active && self.network_stream)
    }
    pub fn audio_track(&self) -> &str {
        &self.audio
    }
    pub fn subtitle_track(&self) -> &str {
        &self.subtitle
    }
    pub fn stats(&self) -> &PlayerStats {
        &self.stats
    }

    fn command(&mut self, args: &[&str]) -> bool {
        self.mpv.command(args, 0)
    }

    fn changed(&mut self) {
        if self.events.back() != Some(&PlayerEvent::Changed) {
            self.events.push_back(PlayerEvent::Changed);
        }
    }

    /// Clears everything that belongs to one file.
    fn reset(&mut self) {
        self.track_generation += 1;
        self.audio_ids.clear();
        self.subtitle_ids.clear();
        self.pending_audio = None;
        self.pending_subtitle = None;
        self.audio = "Auto".into();
        self.subtitle = "Off".into();
        self.pending_url = None;
        self.start = 0.0;
        self.position = 0.0;
        self.offset = 0.0;
        self.duration = 0.0;
        self.buffered = 0.0;
        self.buffer_percent = 0;
        self.network_speed = None;
        self.file_loading = false;
        self.cache_loading = false;
        self.seek_loading = false;
        self.active = false;
        self.paused = false;
        self.has_frame = false;
        self.fully_buffered = false;
        self.pending_seek = None;
        self.stats = PlayerStats::default();
    }

    pub fn load(&mut self, url: Url, start: f64, offset: f64, duration: f64, hardware: bool) {
        self.load_prefetched = self.prefetch_queued && self.prefetch_url.as_ref() == Some(&url) && start == 0.0;
        if self.load_prefetched {
            self.prefetch_url = None;
            self.prefetch_queued = false;
            self.prefetch_request += 1;
        } else {
            self.clear_prefetch();
        }
        self.reset();
        self.network_stream = matches!(url.scheme(), "http" | "https");
        self.pending_url = Some(url);
        self.start = start;
        self.position = start;
        self.offset = offset;
        self.duration = duration;
        self.active = true;
        self.file_loading = true;
        self.seek_loading = true;
        let decoders = if hardware { self.decoders.hardware } else { "no" };
        self.command(&["set", "hwdec", decoders]);
        self.command(&["set", "sub-delay", &format!("{:.3}", -offset)]);
        self.command(&["set", "aid", "auto"]);
        self.command(&["set", "sid", "auto"]);
        self.changed();
        if self.ready {
            self.load_pending();
        }
    }

    fn load_pending(&mut self) {
        let Some(url) = self.pending_url.take() else { return };
        // Set the start option separately: this works across mpv 0.38's loadfile argument change.
        let start = format!("{:.3}", self.start);
        self.command(&["set", "options/start", &start]);
        self.command(&["set", "pause", "no"]);
        if std::mem::take(&mut self.load_prefetched) {
            self.command(&["playlist-next", "force"]);
            self.command(&["playlist-clear"]);
        } else {
            self.command(&["loadfile", url.as_str(), "replace"]);
        }
        self.queue_prefetch();
    }

    /// Opens another file in the background, to be continued by a later `load` of the same URL.
    pub fn prefetch(&mut self, url: Url) {
        if !self.active || self.prefetch_url.as_ref() == Some(&url) {
            return;
        }
        self.clear_prefetch();
        self.prefetch_url = Some(url);
        if self.ready && self.pending_url.is_none() {
            self.queue_prefetch();
        }
    }

    fn queue_prefetch(&mut self) {
        let Some(url) = self.prefetch_url.as_ref().filter(|_| !self.prefetch_queued) else { return };
        self.prefetch_request += 1;
        self.prefetch_queued = self.mpv.append(url.as_str(), self.prefetch_request);
        if !self.prefetch_queued {
            self.prefetch_url = None;
        }
    }

    pub fn clear_prefetch(&mut self) {
        self.prefetch_request += 1;
        if std::mem::take(&mut self.prefetch_queued) {
            self.command(&["playlist-clear"]);
        }
        self.prefetch_url = None;
    }

    pub fn renderer_ready(&mut self) {
        self.ready = true;
        self.load_pending();
    }

    pub fn renderer_failed(&mut self) {
        self.ready = false;
        self.stop();
        self.events.push_back(PlayerEvent::Error(RENDERER_ERROR.into()));
    }

    pub fn stop(&mut self) {
        self.clear_prefetch();
        self.load_prefetched = false;
        self.reset();
        self.command(&["stop"]);
        self.changed();
    }

    pub fn toggle_pause(&mut self) {
        self.command(&["cycle", "pause"]);
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.command(&["set", "pause", if paused { "yes" } else { "no" }]) {
            self.paused = paused;
            self.changed();
        }
    }

    pub fn set_volume(&mut self, volume: i64) {
        self.command(&["set", "volume", &volume.clamp(0, 100).to_string()]);
    }

    pub fn seek(&mut self, seconds: f64) {
        if !self.active {
            return;
        }
        // Show feedback before mpv starts the network seek or decoder catch-up.
        self.seek_loading = true;
        self.buffer_percent = 0;
        self.fully_buffered = false;
        self.seek_generation += 1;
        self.pending_seek = Some(self.seek_generation);
        let target_raw = (seconds - self.offset).max(0.0);
        let target = format!("{target_raw:.3}");
        if self.mpv.command(&["seek", &target, "absolute+exact"], self.seek_generation) {
            self.position = target_raw;
        } else {
            self.pending_seek = None;
            self.seek_loading = false;
        }
        self.changed();
    }

    pub fn cycle_audio(&mut self) {
        self.command(&["cycle", "aid"]);
    }
    pub fn cycle_subtitle(&mut self) {
        self.command(&["cycle", "sid"]);
    }
    /// Adds a subtitle file. Without a title, mpv would name it after its URL.
    pub fn add_subtitle(&mut self, url: &Url, select: bool, title: &str, language: &str) {
        self.command(&["sub-add", url.as_str(), if select { "select" } else { "auto" }, title, language]);
    }

    /// Selects a stream by its Jellyfin index, [`AUTOMATIC`], or [`OFF`].
    pub fn select_audio(&mut self, index: i64) {
        self.pending_audio = self.select("aid", index);
        self.apply_track_selections();
    }
    pub fn select_subtitle(&mut self, index: i64) {
        self.pending_subtitle = self.select("sid", index);
        self.apply_track_selections();
    }

    /// Applies a symbolic choice, or returns the stream index to resolve against mpv's tracks.
    fn select(&mut self, property: &str, index: i64) -> Option<i64> {
        match index {
            OFF => self.command(&["set", property, "no"]),
            ..=AUTOMATIC => self.command(&["set", property, "auto"]),
            _ => {
                self.mpv.request_tracks(self.track_generation);
                return Some(index);
            }
        };
        None
    }

    fn apply_track_selections(&mut self) {
        if self.file_loading {
            return;
        }
        for (pending, ids, property) in
            [(&mut self.pending_audio, &self.audio_ids, "aid"), (&mut self.pending_subtitle, &self.subtitle_ids, "sid")]
        {
            if let Some(id) = pending.and_then(|index| ids.get(&index)) {
                self.mpv.command(&["set", property, &id.to_string()], 0);
                *pending = None;
            }
        }
    }

    fn update_tracks(&mut self, tracks: &[MpvTrack]) {
        if self.file_loading || !self.active {
            return;
        }
        self.audio_ids.clear();
        self.subtitle_ids.clear();
        self.audio = "Auto".into();
        self.subtitle = "Off".into();
        for track in tracks {
            let (ids, label) = match track.kind.as_str() {
                "audio" => (&mut self.audio_ids, &mut self.audio),
                "sub" => (&mut self.subtitle_ids, &mut self.subtitle),
                _ => continue,
            };
            if let (false, Some(stream), Some(id)) = (track.external, track.stream_index, track.id) {
                ids.insert(stream, id);
            }
            if track.selected {
                *label = if !track.title.is_empty() {
                    track.title.clone()
                } else if !track.language.is_empty() {
                    track.language.to_uppercase()
                } else {
                    "Default".into()
                };
            }
        }
        self.apply_track_selections();
    }

    /// Advances by at most one event, so the caller reacts before the next one is read.
    pub fn poll(&mut self) -> Option<PlayerEvent> {
        if let Some(event) = self.events.pop_front() {
            return Some(event);
        }
        let event = self.mpv.poll()?;
        Some(self.handle(event))
    }

    fn handle(&mut self, event: Event) -> PlayerEvent {
        match event {
            Event::FileLoaded if self.active => {
                self.file_loading = false;
                self.mpv.request_tracks(self.track_generation);
                return PlayerEvent::Loaded;
            }
            Event::CommandReply { request, ok } => {
                if request == self.prefetch_request && !ok {
                    // Speculative failures fall back to a normal load.
                    self.clear_prefetch();
                }
                if self.pending_seek == Some(request) {
                    self.pending_seek = None;
                    self.seek_loading &= ok;
                }
            }
            Event::Seek if self.active => {
                self.seek_loading = true;
                self.buffer_percent = 0;
            }
            Event::PlaybackRestart if self.pending_seek.is_none() => {
                self.seek_loading = false;
                self.has_frame |= self.active && !self.file_loading;
            }
            Event::Tracks { generation, tracks } => {
                if generation.is_none_or(|generation| generation == self.track_generation) {
                    self.update_tracks(&tracks);
                }
            }
            Event::TrackSelected => self.mpv.request_tracks(self.track_generation),
            Event::EndOfFile { failed } if self.active => return self.finish(failed),
            Event::EofReached(true) if self.active && !self.file_loading => return self.finish(false),
            Event::Position(value) if self.active => self.position = value,
            // A transcode started partway reports only its remaining length.
            Event::Duration(value) if self.active && self.offset == 0.0 => self.duration = value,
            Event::Aspect(value) if value.is_finite() && value > 0.0 => self.aspect = value,
            Event::VideoWidth(value) if self.active && value >= 0 => self.stats.video_width = value,
            Event::VideoHeight(value) if self.active && value >= 0 => self.stats.video_height = value,
            Event::PixelFormat(value) if self.active => self.stats.pixel_format = value,
            Event::VideoCodec(value) if self.active => self.stats.video_codec = value,
            Event::HwdecCurrent(value) if self.active => self.stats.hwdec_current = value,
            Event::ContainerFps(value) if self.active && value.is_finite() && value >= 0.0 => {
                self.stats.container_fps = value;
            }
            Event::EstimatedFps(value) if self.active && value.is_finite() && value >= 0.0 => {
                self.stats.estimated_fps = value;
            }
            Event::VideoBitrate(value) if self.active && value.is_finite() && value >= 0.0 => {
                self.stats.video_bitrate = value;
            }
            Event::AudioCodec(value) if self.active => self.stats.audio_codec = value,
            Event::AudioChannels(value) if self.active && value >= 0 => self.stats.audio_channels = value,
            Event::AudioSampleRate(value) if self.active && value >= 0 => self.stats.audio_sample_rate = value,
            Event::AudioBitrate(value) if self.active && value.is_finite() && value >= 0.0 => {
                self.stats.audio_bitrate = value;
            }
            Event::DroppedVo(value) if self.active && value >= 0 => self.stats.dropped_vo = value,
            Event::DroppedDecoder(value) if self.active && value >= 0 => self.stats.dropped_decoder = value,
            Event::AvSync(value) if self.active && value.is_finite() => self.stats.avsync = value,
            Event::BufferedUntil(value) => self.buffered = value.filter(|_| self.active).unwrap_or(0.0),
            Event::CacheComplete(value) => self.fully_buffered = self.active && value,
            Event::CacheState { complete, fw_bytes } => {
                self.fully_buffered = self.active && complete;
                self.stats.cache_bytes = if self.active { fw_bytes.max(0) } else { 0 };
            }
            Event::BufferPercent(value) if self.active => self.buffer_percent = value.clamp(0, 100),
            Event::CacheSpeed(value) => self.network_speed = value.filter(|&speed| self.active && speed >= 0),
            Event::Pause(value) => self.paused = self.active && value,
            Event::PausedForCache(value) => self.cache_loading = self.active && value,
            _ => {}
        }
        PlayerEvent::Changed
    }

    fn finish(&mut self, failed: bool) -> PlayerEvent {
        self.active = false;
        self.has_frame = false;
        self.file_loading = false;
        self.cache_loading = false;
        self.seek_loading = false;
        self.fully_buffered = false;
        self.pending_seek = None;
        self.network_speed = None;
        if !failed {
            if self.duration > 0.0 {
                self.position = self.position.max((self.duration - self.offset).max(0.0));
            }
            return PlayerEvent::Ended;
        }
        self.clear_prefetch();
        self.command(&["stop"]);
        PlayerEvent::Error(STREAM_ERROR.into())
    }
}
