//! A small Jellyfin library, and a stage that runs the application against it.

use crate::controller::Controller;
use crate::http::Request;
use crate::mpv::Player;
use crate::mpv::player::{Decoders, Event};
use crate::settings::Settings;
use crate::shell::{Key, Shell};
use crate::testing::{FakeMpv, FakeNetwork, Fixture, TempDir};
use serde_json::{Value, json};

pub const SERVER: &str = "http://media.test/jellyfin";
const MINUTE: i64 = 600_000_000;

pub fn movie(n: usize) -> Value {
    const TITLES: [&str; 8] = [
        "The Long Way Home",
        "Marrow",
        "A Quiet Signal",
        "Low Season",
        "The Ninth Floor",
        "Glasshouse",
        "The Cartographer's Daughter and the Sea",
        "Embers",
    ];
    let images = if n % 8 == 1 { json!({ "Primary": "p" }) } else { json!({ "Primary": "p", "Logo": "l" }) };
    json!({
        "Id": format!("movie{n}"), "Name": TITLES[n % 8], "Type": "Movie", "ProductionYear": 2010 + n,
        "RunTimeTicks": 100 * MINUTE, "OfficialRating": "PG-13", "CommunityRating": 7.4,
        "Genres": ["Drama", "Mystery"], "PrimaryImageAspectRatio": 0.667,
        "Overview": "After a storm closes the only road north, a retired ferry captain agrees to guide a stranger across \
                     the frozen sound, and finds that both of them have reasons not to arrive.",
        "ImageTags": images, "BackdropImageTags": ["b"],
        "ImageBlurHashes": { "Primary": { "p": "LEHV6nWB2yk8pyo0adR*.7kCMdnj" }, "Backdrop": { "b": "LEHV6nWB2yk8pyo0adR*.7kCMdnj" } },
        "UserData": { "Played": n % 5 == 4, "IsFavorite": n % 3 == 0 },
    })
}

pub fn episode(season: usize, n: usize) -> Value {
    const TITLES: [&str; 6] = ["Landfall", "The Pilot Book", "Neap Tide", "Low Water", "Dead Reckoning", "Slack"];
    json!({
        "Id": format!("s{season}e{n}"), "Name": TITLES[(n - 1) % 6], "Type": "Episode", "SeriesName": "Salt Meridian",
        "SeriesId": "series1", "SeasonId": format!("season{season}"), "ParentIndexNumber": season, "IndexNumber": n,
        "RunTimeTicks": 40 * MINUTE, "ImageTags": { "Primary": "p" }, "PrimaryImageAspectRatio": 1.78,
        "ParentLogoItemId": "series1", "ParentLogoImageTag": "l", "ParentBackdropItemId": "series1", "ParentBackdropImageTags": ["b"],
        "Overview": "The crew find the harbour empty and the tide going the wrong way.",
        "UserData": {
            "Played": season == 1 && n < 3,
            "PlaybackPositionTicks": if (season, n) == (1, 3) { 10 * MINUTE } else { 0 },
        },
    })
}

pub fn series() -> Value {
    let person = |name: &str, role: &str| json!({ "Name": name, "Role": role, "Id": name, "Type": "Actor", "PrimaryImageTag": "p" });
    json!({
        "Id": "series1", "Name": "Salt Meridian", "Type": "Series", "ProductionYear": 2023, "OfficialRating": "TV-14",
        "CommunityRating": 8.6, "Genres": ["Drama", "Adventure"], "IsFolder": true,
        "Overview": "Three generations of harbour pilots keep the same secret about the water beyond the breakwater.",
        "ImageTags": { "Primary": "p", "Logo": "l" }, "BackdropImageTags": ["b"], "UserData": { "IsFavorite": true },
        "People": [person("Ines Okafor", "Marit"), person("Theo Lindqvist", "Harbourmaster"), person("Ravi Anand", "Director")],
    })
}

pub fn items(items: Vec<Value>) -> Value {
    json!({ "TotalRecordCount": items.len(), "Items": items })
}

/// `count` numbered films, served in pages like a real library.
fn page(request: &Request, count: usize) -> Value {
    let start: usize = request.param("StartIndex").parse().unwrap_or(0);
    let limit: usize = request.param("Limit").parse().unwrap_or(count);
    json!({ "TotalRecordCount": count, "Items": (start..count.min(start + limit)).map(movie).collect::<Vec<_>>() })
}

fn playback(id: &str) -> Value {
    json!({
        "PlaySessionId": format!("session-{id}"),
        "MediaSources": [{
            "Id": format!("source-{id}"), "Name": "1080p", "SupportsDirectPlay": true, "SupportsTranscoding": true,
            "TranscodingUrl": "/videos/x/master.m3u8", "Container": "mkv", "DefaultAudioStreamIndex": 1,
            "MediaStreams": [
                { "Type": "Video", "Index": 0, "Codec": "hevc", "Width": 1920, "Height": 1080 },
                { "Type": "Audio", "Index": 1, "DisplayTitle": "English 5.1", "Language": "eng" },
                { "Type": "Audio", "Index": 2, "DisplayTitle": "Commentary", "Language": "eng" },
                { "Type": "Subtitle", "Index": 3, "DisplayTitle": "English", "Language": "eng" },
            ],
        }],
    })
}

/// The library's answer to a request.
pub fn respond(request: &Request) -> Value {
    let path = request.path().strip_prefix("/jellyfin").unwrap_or(request.path());
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match parts[..] {
        ["Users", "Me"] => json!({ "Id": "user", "Name": "Robin" }),
        ["Users", "AuthenticateByName"] => json!({ "AccessToken": "token", "User": { "Id": "user", "Name": "Robin" } }),
        ["Users", _, "Views"] => items(vec![
            json!({ "Id": "movies", "Name": "Movies", "Type": "CollectionFolder", "CollectionType": "movies", "IsFolder": true }),
            json!({ "Id": "shows", "Name": "Shows", "Type": "CollectionFolder", "CollectionType": "tvshows", "IsFolder": true }),
            json!({ "Id": "music", "Name": "Music", "Type": "CollectionFolder", "CollectionType": "music", "IsFolder": true }),
        ]),
        ["Users", _, "Items", "Resume"] => {
            let mut film = movie(1);
            film["UserData"]["PlaybackPositionTicks"] = json!(60 * MINUTE);
            items(vec![episode(1, 3), film, movie(6)])
        }
        ["Users", _, "Items"] => match request.param("SortBy").as_str() {
            "DateCreated" if request.param("ParentId") == "shows" => items(vec![series()]),
            "DateCreated" if request.param("StartIndex").is_empty() => items((0..16).map(movie).collect()),
            _ if request.param("SearchTerm") == "nothing" => items(Vec::new()),
            _ if !request.param("SearchTerm").is_empty() => page(request, 5),
            _ if !request.param("NameStartsWith").is_empty() => page(request, 4),
            _ => page(request, 150),
        },
        ["Users", _, "Items", "series1"] => series(),
        ["Users", _, "Items", id] | ["Items", id] => {
            let mut item = match id.strip_prefix("movie") {
                Some(n) => movie(n.parse().unwrap()),
                None => episode(id[1..2].parse().unwrap(), id[3..].parse().unwrap()),
            };
            item["Chapters"] = (0..6)
                .map(|n| json!({ "Name": format!("Chapter {}", n + 1), "StartPositionTicks": n * 6 * MINUTE }))
                .collect();
            item["People"] = series()["People"].clone();
            item["MediaSources"] = playback(id)["MediaSources"].clone();
            item
        }
        ["Shows", "NextUp"] => items(vec![episode(1, 4)]),
        ["Shows", _, "Seasons"] => items(
            (1..=2)
                .map(|n| json!({ "Id": format!("season{n}"), "Name": format!("Season {n}"), "Type": "Season" }))
                .collect(),
        ),
        ["Shows", _, "Episodes"] => match request.param("StartItemId").as_str() {
            "" => {
                let season = request.param("SeasonId")[6..].parse().unwrap();
                items((1..=6).map(|n| episode(season, n)).collect())
            }
            "s2e6" => items(vec![episode(2, 6)]),
            id => {
                let (season, n) = (id[1..2].parse().unwrap(), id[3..].parse().unwrap());
                items(vec![episode(season, n), if n == 6 { episode(season + 1, 1) } else { episode(season, n + 1) }])
            }
        },
        ["Items", id, "PlaybackInfo"] => playback(id),
        ["Items", _, "ThemeSongs"] => items(vec![json!({ "Id": "song" })]),
        ["MediaSegments", _] => json!({ "Items": [
            { "Type": "Intro", "StartTicks": 60 * 10_000_000i64, "EndTicks": 120 * 10_000_000i64 },
        ] }),
        _ => json!({}),
    }
}

pub struct Stage {
    pub shell: Shell,
    pub network: FakeNetwork,
    pub mpv: FakeMpv,
    pub theme: FakeMpv,
    pub now: f64,
    pub _directory: TempDir,
}

impl Stage {
    /// Signed out, with nothing requested yet.
    pub fn new<R: Into<Fixture>>(respond: impl FnMut(&Request) -> R + 'static) -> Stage {
        Stage::with_settings(respond, |_| {})
    }

    pub fn with_settings<R: Into<Fixture>>(
        respond: impl FnMut(&Request) -> R + 'static,
        prepare: impl FnOnce(&mut Settings),
    ) -> Stage {
        let directory = TempDir::new();
        let mut settings = Settings::open_in(directory.path());
        settings.put("server", SERVER);
        prepare(&mut settings);
        let (network, mpv, theme) = (FakeNetwork::new(respond), FakeMpv::default(), FakeMpv::default());
        let player = Player::new(Box::new(mpv.clone()), Decoders::LINUX, true);
        let theme_player = Player::new(Box::new(theme.clone()), Decoders::SAFE, true);
        let app = Controller::new(settings, player, theme_player, Box::new(network.clone()));
        Stage { shell: Shell::new(app), network, mpv, theme, now: 0.0, _directory: directory }
    }

    /// Signed in, with the home page loaded.
    pub fn home() -> Stage {
        Stage::home_with(|request| FakeNetwork::json(respond(request)))
    }

    pub fn home_with<R: Into<Fixture>>(respond: impl FnMut(&Request) -> R + 'static) -> Stage {
        let mut stage = Stage::with_settings(respond, |settings| {
            settings.put("accessToken", "token");
            settings.put("userId", "user");
        });
        stage.shell.app.start();
        stage.run(0.1);
        stage
    }

    /// Lets time pass, in frames.
    pub fn run(&mut self, seconds: f64) {
        let end = self.now + seconds;
        while self.now < end {
            self.step();
        }
    }

    pub fn step(&mut self) {
        self.now += 0.016;
        self.network.advance(self.now);
        self.shell.tick(self.now);
    }

    pub fn press(&mut self, key: Key) {
        self.shell.key(key, false);
        self.run(0.05);
    }

    pub fn keys(&mut self, keys: &[Key]) {
        for &key in keys {
            self.press(key);
        }
    }

    /// Finishes loading the current file.
    pub fn loaded(&mut self) {
        self.mpv.push(Event::FileLoaded);
        self.mpv.push(Event::PlaybackRestart);
        self.run(0.05);
    }

    pub fn at(&mut self, position: f64, duration: f64) {
        self.mpv.push(Event::Duration(duration));
        self.mpv.push(Event::Position(position));
        self.run(0.05);
    }
}
