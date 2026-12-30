//! Plays real files through libmpv, without video or sound output.
//!
//! Skipped when libmpv (or, for some tests, ffmpeg) is not installed. Set
//! `SOFAFIN_REQUIRE_MEDIA=1` to fail instead.

use super::fixture::{items, respond};
use crate::controller::Controller;
use crate::model::PlayOptions;
use crate::mpv::Player;
use crate::mpv::api::{Kind, Lib, Mpv};
use crate::mpv::player::{Decoders, PlayerEvent, STREAM_ERROR};
use crate::settings::Settings;
use crate::testing::{FakeMpv, FakeNetwork, Fixture, Hold, HttpServer, ServerReply, TempDir};
use serde_json::json;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};
use url::Url;

const SILENT: [(&str, &str); 2] = [("vo", "null"), ("ao", "null")];
/// Bytes of an episode the server sends before it is told to continue.
const HELD: usize = 160_044;

fn skip(missing: &str) {
    assert!(std::env::var_os("SOFAFIN_REQUIRE_MEDIA").is_none(), "{missing} is required");
    eprintln!("skipped: {missing} is not available");
}

fn mpv(overrides: &[(&str, &str)]) -> Option<Mpv> {
    match Lib::load() {
        Ok(lib) => Some(Mpv::new(&lib, Kind::Video, &[&SILENT, overrides].concat()).unwrap()),
        Err(_) => {
            skip("libmpv");
            None
        }
    }
}

fn ffmpeg(arguments: &[&str], output: &Path) -> bool {
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error"]).args(arguments).arg("-y").arg(output);
    match command.status() {
        Ok(status) => assert!(status.success(), "ffmpeg failed"),
        Err(_) => skip("ffmpeg"),
    }
    output.exists()
}

/// A minute of silence.
fn wav() -> Vec<u8> {
    let size: u32 = 60 * 16_000;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((size + 36).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 1].iter().flat_map(|n| n.to_le_bytes()));
    wav.extend([8000u32, 16_000].iter().flat_map(|n| n.to_le_bytes()));
    wav.extend([2u16, 16].iter().flat_map(|n| n.to_le_bytes()));
    wav.extend(b"data");
    wav.extend(size.to_le_bytes());
    wav.resize(wav.len() + size as usize, 0);
    wav
}

#[derive(Default)]
struct Seen {
    loaded: usize,
    ended: usize,
    errors: Vec<String>,
}

fn wait(player: &mut Player, seen: &mut Seen, what: &str, done: impl Fn(&Player, &Seen) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        while let Some(event) = player.poll() {
            match event {
                PlayerEvent::Loaded => seen.loaded += 1,
                PlayerEvent::Ended => seen.ended += 1,
                PlayerEvent::Error(error) => seen.errors.push(error),
                PlayerEvent::Changed => {}
            }
        }
        if done(player, seen) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn linux_never_probes_vulkan() {
    // Creating a Vulkan device aborts inside gamescope, and "auto" may try to.
    for decoders in [Decoders::LINUX, Decoders::LINUX_SINGLE] {
        let allowed = ["vaapi", "vaapi-copy", "nvdec", "nvdec-copy"];
        assert!(decoders.hardware.split(',').all(|decoder| allowed.contains(&decoder)));
    }
}

#[test]
fn plays_pauses_seeks_and_selects_tracks() {
    let Some(mpv) = mpv(&[]) else { return };
    let folder = TempDir::new();
    let clip = folder.path().join("clip.mp4");
    let sources = "-f lavfi -i testsrc2=size=64x64:rate=10 -f lavfi -i sine=frequency=400 -f lavfi -i sine=frequency=800 \
                   -map 0:v -map 1:a -map 2:a -t 3 -metadata:s:a:0 language=eng -metadata:s:a:1 language=fre -c:v mpeg4 -c:a aac";
    if !ffmpeg(&sources.split_whitespace().collect::<Vec<_>>(), &clip) {
        return;
    }
    let url = |path: &Path| Url::from_file_path(path).unwrap();
    let decoders = mpv.decoders();
    let mut player = Player::new(Box::new(mpv), decoders, true);
    let mut seen = Seen::default();
    player.load(url(&clip), 0.0, 0.0, 3.0, false);
    wait(&mut player, &mut seen, "playing", |p, _| p.has_frame() && p.position() > 0.2);
    assert_eq!(seen.loaded, 1);
    player.toggle_pause();
    wait(&mut player, &mut seen, "pausing", |p, _| p.paused());

    // Streams are chosen by their position in the file.
    player.select_audio(2);
    wait(&mut player, &mut seen, "second track", |p, _| p.audio_track() == "FRE");
    player.select_audio(1);
    wait(&mut player, &mut seen, "first track", |p, _| p.audio_track() == "ENG");
    let captions = folder.path().join("captions.srt");
    std::fs::write(&captions, "1\n00:00:00,000 --> 00:00:03,000\nTest subtitle\n").unwrap();
    player.select_subtitle(crate::playback::AUTOMATIC);
    player.add_subtitle(&url(&captions), true, "Thai - External", "tha");
    wait(&mut player, &mut seen, "subtitles", |p, _| p.subtitle_track() == "Thai - External");
    player.select_subtitle(crate::playback::OFF);
    wait(&mut player, &mut seen, "no subtitles", |p, _| p.subtitle_track() == "Off");

    player.seek(1.2);
    assert!(player.loading());
    wait(&mut player, &mut seen, "seeking", |p, _| p.position() >= 1.1 && !p.loading());
    for target in [0.4, 1.6, 0.8] {
        player.seek(target);
    }
    wait(&mut player, &mut seen, "last of several seeks", |p, _| !p.loading() && (p.position() - 0.8).abs() < 0.15);
    assert!(player.paused());
    player.stop();
    assert!(!player.active() && !player.has_frame() && player.position() == 0.0 && player.duration() == 0.0);

    // Without a usable decoder in hardware, this falls back to software.
    player.load(url(&clip), 1.0, 0.0, 3.0, true);
    wait(&mut player, &mut seen, "starting partway", |p, _| p.has_frame() && p.position() >= 0.9);
    player.seek(2.6);
    wait(&mut player, &mut seen, "the end", |_, seen| seen.ended == 1);
    assert!(!player.active() && seen.errors.is_empty());

    player.load(url(&folder.path().join("missing.mp4")), 0.0, 0.0, 3.0, false);
    wait(&mut player, &mut seen, "an error", |_, seen| !seen.errors.is_empty());
    assert_eq!((seen.ended, seen.errors[0].as_str()), (1, STREAM_ERROR));
}

#[test]
fn reports_buffering_and_reuses_what_was_downloaded() {
    let Some(mpv) = mpv(&[]) else { return };
    let release = Arc::new(AtomicBool::new(false));
    let hold = Hold { after: HELD, release: release.clone() };
    let server = HttpServer::start(move |_| ServerReply { hold: Some(hold.clone()), ..HttpServer::reply(200, wav()) });
    let mut player = Player::new(Box::new(mpv), Decoders::SAFE, true);
    let mut seen = Seen::default();
    player.load(format!("{}/clip.wav", server.url()).parse().unwrap(), 0.0, 0.0, 60.0, false);
    assert!(player.loading());
    wait(&mut player, &mut seen, "playing", |p, _| p.has_frame() && !p.loading());
    assert!(player.network_speed().is_some());
    player.set_paused(true);
    player.seek(45.0);
    let until = Instant::now() + Duration::from_millis(300);
    wait(&mut player, &mut seen, "a stalled seek", |_, _| Instant::now() > until);
    assert!(player.loading() && !player.fully_buffered());

    release.store(true, Ordering::Relaxed);
    wait(&mut player, &mut seen, "the seek", |p, _| !p.loading() && (p.position() - 45.0).abs() < 0.3);
    wait(&mut player, &mut seen, "the whole file", |p, _| p.buffered_position() >= 59.0);
    assert!(player.paused());
    let requests = server.requests().len();
    for target in [55.0, 46.0] {
        player.seek(target);
        wait(&mut player, &mut seen, "a cached seek", |p, _| !p.loading() && (p.position() - target).abs() < 0.3);
    }
    assert_eq!(server.requests().len(), requests);
}

/// A controller playing real streams from a server that withholds most of the first episode.
struct Cinema {
    app: Controller,
    network: FakeNetwork,
    server: HttpServer,
    release: Arc<AtomicBool>,
    status: Rc<Cell<u16>>,
    started: Instant,
    _folder: TempDir,
}

impl Cinema {
    /// `next` holds the files of the second episode; empty for a plain file.
    fn new(overrides: &[(&str, &str)], delay: f64, direct: bool, next: HashMap<String, Vec<u8>>) -> Option<Cinema> {
        let mpv = mpv(overrides)?;
        let release = Arc::new(AtomicBool::new(false));
        let hold = Hold { after: HELD, release: release.clone() };
        let server = HttpServer::start(move |request| {
            let path = request.path.split('?').next().unwrap();
            if !path.contains("s1e4") {
                return ServerReply { hold: Some(hold.clone()), ..HttpServer::reply(200, wav()) };
            }
            match next.get(path.rsplit('/').next().unwrap()) {
                Some(file) => HttpServer::reply(200, file),
                None => HttpServer::reply(200, wav()),
            }
        });
        let status = Rc::new(Cell::new(200));
        let answer = status.clone();
        let network = FakeNetwork::new(move |request| {
            let next = request.path().ends_with("/s1e4/PlaybackInfo");
            if next && answer.get() != 200 {
                return FakeNetwork::status(answer.get()).into();
            }
            let mut value = respond(request);
            if let Some(id) = request.path().strip_suffix("/PlaybackInfo").and_then(|path| path.rsplit('/').next()) {
                let source = &mut value["MediaSources"][0];
                source["TranscodingUrl"] = json!(format!("/videos/{id}/master.m3u8"));
                source["SupportsDirectPlay"] = json!(!next || direct);
            }
            if request.path().contains("/MediaSegments/") {
                value = items(Vec::new());
            }
            Fixture { response: FakeNetwork::json(value), delay: if next { delay } else { 0.0 } }
        });
        let folder = TempDir::new();
        let mut settings = Settings::open_in(folder.path());
        settings.put("server", &format!("{}/jellyfin", server.url()));
        settings.put("accessToken", "token");
        settings.put("userId", "user");
        settings.set_hardware_decoding(false);
        let player = Player::new(Box::new(mpv), Decoders::SAFE, true);
        let theme = Player::new(Box::new(FakeMpv::default()), Decoders::SAFE, true);
        let app = Controller::new(settings, player, theme, Box::new(network.clone()));
        let mut cinema = Cinema { app, network, server, release, status, started: Instant::now(), _folder: folder };
        cinema.app.start();
        cinema.wait("home", |cinema| !cinema.app.busy() && !cinema.app.shelves().is_empty());
        Some(cinema)
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Cinema) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let now = self.started.elapsed().as_secs_f64();
            self.network.advance(now);
            self.app.tick(now);
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            sleep(Duration::from_millis(5));
        }
    }

    fn pass(&mut self, milliseconds: u64) {
        let until = Instant::now() + Duration::from_millis(milliseconds);
        self.wait("time", |_| Instant::now() > until);
    }

    /// Plays the first episode and pauses it.
    fn play(&mut self, quality: i64) {
        let item = self.app.shelves()[0].items[0].clone();
        self.app.play(&item, false, PlayOptions { quality, ..PlayOptions::default() });
        self.wait("the first episode", |cinema| {
            cinema.app.player.has_frame() && !cinema.app.player.loading() && cinema.app.autoplay_next()
        });
        self.app.player.set_paused(true);
    }

    fn release(&self) {
        self.release.store(true, Ordering::Relaxed);
    }
    fn negotiated(&self) -> usize {
        self.network.requests().iter().filter(|request| request.path().ends_with("/s1e4/PlaybackInfo")).count()
    }
    fn streamed(&self) -> usize {
        self.server.requests().iter().filter(|request| request.path.contains("s1e4")).count()
    }
    fn reported(&self, event: &str, id: &str) -> usize {
        let matches =
            |request: &&crate::http::Request| request.path().ends_with(event) && request.json()["ItemId"] == id;
        self.network.requests().iter().filter(matches).count()
    }
    fn on_next(&self) -> bool {
        let player = &self.app.player;
        self.app.current_item().id == "s1e4" && player.has_frame() && !player.loading() && player.position() < 5.0
    }
}

fn hands_over(automatic: bool, transcode: bool) {
    let mut files = HashMap::new();
    if transcode {
        let folder = TempDir::new();
        let parts = folder.path().join("part%d.ts");
        let arguments =
            "-f lavfi -i sine=frequency=400 -t 12 -c:a aac -f hls -hls_time 2 -hls_list_size 0 -hls_segment_filename";
        let mut arguments: Vec<&str> = arguments.split_whitespace().collect();
        arguments.push(parts.to_str().unwrap());
        if !ffmpeg(&arguments, &folder.path().join("master.m3u8")) {
            return;
        }
        for file in std::fs::read_dir(folder.path()).unwrap().flatten() {
            files.insert(file.file_name().into_string().unwrap(), std::fs::read(file.path()).unwrap());
        }
    }
    let Some(mut cinema) = Cinema::new(&[], 0.0, !transcode, files) else { return };
    cinema.play(if transcode { 8_000_000 } else { 0 });
    cinema.pass(150);
    assert_eq!((cinema.negotiated(), cinema.streamed()), (0, 0), "this episode is still downloading");

    cinema.release();
    cinema.wait("the next episode's download", |cinema| cinema.app.player.fully_buffered() && cinema.streamed() > 0);
    // Let it finish. The change of episode must not need the server again.
    let mut streamed = 0;
    while streamed != cinema.streamed() {
        streamed = cinema.streamed();
        cinema.pass(1000);
    }
    assert_eq!((cinema.negotiated(), cinema.reported("Playing", "s1e4")), (1, 0));
    assert_eq!(cinema.app.current_item().id, "s1e3");
    cinema.server.close();
    if automatic {
        cinema.app.player.seek(59.7);
        cinema.app.player.set_paused(false);
    } else {
        cinema.app.play_next();
    }
    cinema.wait("the next episode", Cinema::on_next);
    assert_eq!((cinema.negotiated(), cinema.streamed()), (1, streamed));
    assert_eq!((cinema.reported("Playing/Stopped", "s1e3"), cinema.reported("Playing", "s1e4")), (1, 1));
    assert!(cinema.app.message().is_empty());
}

#[test]
fn next_file_continues_on_request() {
    hands_over(false, false);
}
#[test]
fn next_file_continues_by_itself() {
    hands_over(true, false);
}
#[test]
fn next_transcode_continues_on_request() {
    hands_over(false, true);
}
#[test]
fn next_transcode_continues_by_itself() {
    hands_over(true, true);
}

#[test]
fn a_full_cache_is_not_a_finished_download() {
    let Some(mut cinema) = Cinema::new(&[("demuxer-max-bytes", "64KiB")], 0.0, true, HashMap::new()) else { return };
    cinema.release();
    cinema.play(0);
    cinema.pass(700);
    assert!(!cinema.app.player.fully_buffered());
    assert_eq!((cinema.negotiated(), cinema.streamed()), (0, 0));
}

#[test]
fn unused_downloads_are_released_on_the_server() {
    for action in ["cancel", "stop", "quality", "other title"] {
        for delay in [0.0, 0.25] {
            let Some(mut cinema) = Cinema::new(&[], delay, false, HashMap::new()) else { return };
            cinema.play(0);
            cinema.release();
            cinema.wait("preparing the next episode", |cinema| {
                cinema.negotiated() == 1 && (delay > 0.0 || cinema.streamed() > 0)
            });
            match action {
                "cancel" => cinema.app.cancel_next(),
                "stop" => cinema.app.stop_playback(),
                "quality" => cinema.app.set_quality(4_000_000),
                _ => {
                    let other = cinema.app.shelves()[0].items[1].clone();
                    cinema.app.play(&other, false, PlayOptions::default());
                }
            }
            cinema.wait("its release", |cinema| {
                cinema
                    .network
                    .requests()
                    .iter()
                    .any(|request| request.method.is_delete() && request.param("PlaySessionId") == "session-s1e4")
            });
            if matches!(action, "cancel" | "stop") {
                assert_eq!(cinema.app.player.active(), action == "cancel");
            }
            assert_eq!(cinema.reported("Playing", "s1e4"), 0);
        }
    }
}

#[test]
fn a_failed_preparation_is_not_repeated() {
    let Some(mut cinema) = Cinema::new(&[], 0.0, true, HashMap::new()) else { return };
    cinema.status.set(500);
    cinema.play(0);
    cinema.release();
    cinema.wait("the failure", |cinema| cinema.negotiated() == 1);
    cinema.pass(250);
    assert!(cinema.app.message().is_empty() && !cinema.app.playback_pending());
    assert_eq!((cinema.negotiated(), cinema.streamed()), (1, 0));
    cinema.status.set(200);
    cinema.app.play_next();
    cinema.wait("the next episode", Cinema::on_next);
    assert_eq!(cinema.negotiated(), 2);
}
