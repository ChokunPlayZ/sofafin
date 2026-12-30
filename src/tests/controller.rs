//! Browsing, sessions, and playback negotiation, below the interface.

use super::fixture::{self, SERVER, Stage, episode, items, movie, respond};
use crate::controller::{FILTERS, SORTS};
use crate::http::Request;
use crate::model::{Item, PlayOptions};
use crate::mpv::player::{Event, MpvTrack};
use crate::playback::{AUTOMATIC, Method, OFF, SegmentKind};
use crate::testing::{FakeNetwork, Fixture};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn stub(id: &str, kind: &str) -> Item {
    Item {
        id: id.into(),
        kind: kind.into(),
        folder: kind == "Series",
        runtime: 2400.0,
        series_id: if kind == "Episode" { "series1".into() } else { String::new() },
        ..Item::default()
    }
}

fn transcode() -> PlayOptions {
    PlayOptions { quality: 8_000_000, ..PlayOptions::default() }
}

fn late(value: Value, delay: f64) -> Fixture {
    Fixture { response: FakeNetwork::json(value), delay }
}

/// Requests whose path ends with `suffix`.
fn sent(stage: &Stage, suffix: &str) -> Vec<Request> {
    stage.network.requests().into_iter().filter(|request| request.path().ends_with(suffix)).collect()
}

#[test]
fn sign_in_is_validated_and_only_remembered_on_request() {
    let mut stage = Stage::new(|request| FakeNetwork::json(respond(request)));
    for address in ["media.test", "ftp://media.test", "http://user:pw@media.test", "http://media.test/?a=b", ""] {
        stage.shell.app.login(address, "robin", "pw", false);
        assert!(stage.shell.app.message().contains("full server address"), "{address}");
    }
    stage.shell.app.login(SERVER, "  ", "pw", false);
    assert!(stage.shell.app.message().contains("username"));
    assert!(stage.network.requests().is_empty());

    stage.shell.app.login(SERVER, "robin", "pw", false);
    assert!(stage.shell.app.authenticating());
    stage.run(0.1);
    let app = &stage.shell.app;
    assert!(app.signed_in() && !app.busy() && app.message().is_empty());
    assert_eq!((app.username(), app.settings.get("accessToken")), ("Robin", ""));
    assert_eq!(app.settings.get("server"), SERVER);

    stage.shell.app.logout();
    assert!(!stage.shell.app.signed_in() && stage.shell.app.libraries().is_empty());
    stage.shell.app.login(SERVER, "robin", "pw", true);
    stage.run(0.1);
    assert_eq!(stage.shell.app.settings.get("accessToken"), "token");
}

#[test]
fn restored_sessions_wait_for_the_server_and_expire() {
    let accept = Rc::new(Cell::new(true));
    let accepted = accept.clone();
    let mut stage = Stage::with_settings(
        move |request| match (request.path().ends_with("/Users/Me"), accepted.get()) {
            (true, true) => late(respond(request), 0.1),
            (true, false) => Fixture { response: FakeNetwork::status(401), delay: 0.1 },
            _ => FakeNetwork::json(respond(request)).into(),
        },
        |settings| {
            settings.put("accessToken", "token");
            settings.put("userId", "user");
        },
    );
    stage.shell.app.start();
    assert!(stage.shell.app.authenticating());
    stage.run(0.3);
    assert!(stage.shell.app.signed_in() && !stage.shell.app.authenticating());

    accept.set(false);
    stage.shell.app.start();
    stage.run(0.3);
    assert!(!stage.shell.app.signed_in() && !stage.shell.app.authenticating());
    assert_eq!(stage.shell.app.message(), "Your session expired. Sign in again.");
    assert_eq!(stage.shell.app.settings.get("accessToken"), "");
}

#[test]
fn home_lists_supported_libraries_with_the_right_kinds() {
    let stage = Stage::home();
    let app = &stage.shell.app;
    assert_eq!(app.libraries().iter().map(|l| l.title.as_str()).collect::<Vec<_>>(), ["Movies", "Shows"]);
    let titles: Vec<&str> = app.shelves().iter().map(|shelf| shelf.title.as_str()).collect();
    assert_eq!(titles, ["Continue watching", "Up next", "Recently added · Movies", "Recently added · Shows"]);
    let recent: Vec<(String, String)> = stage
        .network
        .requests()
        .iter()
        .filter(|request| request.param("SortBy") == "DateCreated")
        .map(|request| (request.param("ParentId"), request.param("IncludeItemTypes")))
        .collect();
    assert_eq!(recent, [("movies".into(), "Movie".into()), ("shows".into(), "Series".into())]);
    assert!(stage.network.requests()[0].authorization.contains("token"));
}

#[test]
fn pages_load_in_parts_and_keep_their_place_in_history() {
    let mut stage = Stage::home();
    let library = stage.shell.app.libraries()[0].clone();
    stage.shell.app.open_library(&library);
    stage.run(0.1);
    for (loaded, more) in [(60, true), (120, true), (150, false)] {
        assert_eq!((stage.shell.grid().len(), stage.shell.app.has_more()), (loaded, more));
        assert_eq!(stage.shell.app.total(), 150);
        stage.shell.app.load_more();
        stage.shell.app.load_more();
        stage.run(0.1);
    }
    assert_eq!(sent(&stage, "/Users/user/Items").iter().filter(|r| r.param("SortBy") == "SortName").count(), 3);

    let last = |stage: &Stage, key: &str| stage.network.last("/Users/user/Items").unwrap().param(key);
    stage.shell.app.set_filter(FILTERS[1]);
    assert_eq!(last(&stage, "Filters"), "IsFavorite");
    stage.shell.app.set_filter(FILTERS[2]);
    assert_eq!(last(&stage, "IsPlayed"), "false");
    stage.shell.app.set_letter(Some('#'));
    assert_eq!(last(&stage, "NameLessThan"), "A");
    stage.shell.app.set_letter(Some('Q'));
    assert_eq!((last(&stage, "NameStartsWith"), last(&stage, "IsPlayed")), ("Q".into(), "false".into()));
    stage.shell.app.set_sort(SORTS[2]);
    assert_eq!((last(&stage, "SortBy"), last(&stage, "NameStartsWith")), ("CommunityRating".into(), String::new()));
    stage.shell.app.back();
    stage.run(0.1);
    assert_eq!(stage.shell.app.title(), "Home");
    assert!(!stage.shell.app.can_go_back());
}

#[test]
fn a_page_that_ends_early_stops_loading() {
    let mut stage = Stage::home_with(|request| {
        FakeNetwork::json(match request.param("StartIndex").as_str() {
            "" => respond(request),
            "0" => json!({ "TotalRecordCount": 500, "Items": [movie(0)] }),
            _ => items(Vec::new()),
        })
    });
    stage.shell.app.search("sea");
    stage.run(0.1);
    assert!(stage.shell.app.has_more());
    stage.shell.app.load_more();
    stage.run(0.1);
    assert!(!stage.shell.app.has_more());
}

#[test]
fn only_the_latest_title_is_shown() {
    let mut stage =
        Stage::home_with(|request| late(respond(request), if request.path().ends_with("/movie1") { 0.2 } else { 0.0 }));
    stage.shell.app.show_details(&stub("movie1", "Movie"));
    stage.shell.app.show_details(&stub("movie2", "Movie"));
    stage.run(0.4);
    let detail = stage.shell.app.detail().unwrap();
    assert_eq!((detail.item.id.as_str(), detail.loading), ("movie2", false));
    stage.shell.app.show_details(&stub("movie1", "Movie"));
    stage.shell.app.close_details();
    stage.run(0.4);
    assert!(stage.shell.app.detail().is_none());
}

#[test]
fn each_season_reports_its_own_problems() {
    let mode = Rc::new(Cell::new(0));
    let selected = mode.clone();
    let mut stage = Stage::home_with(move |request| {
        let season = request.param("SeasonId");
        match (request.path(), selected.get()) {
            (path, 0) if path.ends_with("/Seasons") => FakeNetwork::json(items(Vec::new())).into(),
            (path, 1) if path.ends_with("/Seasons") => FakeNetwork::status(503).into(),
            (path, _) if path.ends_with("/Seasons") => FakeNetwork::json(items(
                ["failed", "empty", "full"].iter().map(|id| json!({ "Id": id, "Name": id })).collect(),
            ))
            .into(),
            _ if season == "failed" => FakeNetwork::status(500).into(),
            _ if season == "empty" => late(items(Vec::new()), 0.05),
            _ if season == "full" => late(items((1..=61).map(|n| episode(1, n)).collect()), 0.05),
            _ => Fixture::from(FakeNetwork::json(respond(request))),
        }
    });
    let series = stub("series1", "Series");
    stage.shell.app.show_details(&series);
    stage.run(0.1);
    let detail = stage.shell.app.detail().unwrap();
    assert!(detail.seasons.is_empty() && !detail.seasons_loading && detail.seasons_error.is_empty());

    mode.set(1);
    stage.shell.app.show_details(&series);
    stage.run(0.1);
    assert!(stage.shell.app.detail().unwrap().seasons_error.contains("503"));

    mode.set(2);
    stage.shell.app.show_details(&series);
    stage.run(0.2);
    let detail = stage.shell.app.detail().unwrap();
    assert!(!detail.seasons_loading);
    assert!(detail.seasons[0].error.contains("500"));
    assert_eq!(detail.seasons.iter().map(|season| season.items.len()).collect::<Vec<_>>(), [0, 0, 61]);
    assert_eq!(sent(&stage, "/Episodes").last().unwrap().param("Limit"), "", "seasons are never cut short");

    // Seasons still loading must not appear on the next title.
    stage.shell.app.show_details(&series);
    stage.run(0.05);
    stage.shell.app.show_details(&stub("movie1", "Movie"));
    stage.run(0.2);
    assert!(stage.shell.app.detail().unwrap().seasons.is_empty());
}

#[test]
fn favorite_and_watched_change_every_copy() {
    let fail = Rc::new(Cell::new(false));
    let failing = fail.clone();
    let watched = Rc::new(Cell::new(false));
    let is_watched = watched.clone();
    let mut stage = Stage::home_with(move |request| {
        let change = request.path().contains("/FavoriteItems/") || request.path().contains("/PlayedItems/");
        match (change, failing.get()) {
            (true, true) => FakeNetwork::status(500),
            // Compatible servers may answer without a body.
            (true, false) => {
                if request.path().contains("/PlayedItems/s1e3") {
                    is_watched.set(!request.method.is_delete());
                }
                FakeNetwork::status(204)
            }
            _ => {
                let mut value = respond(request);
                if request.path().ends_with("/Items/Resume")
                    && is_watched.get()
                    && let Some(items) = value["Items"].as_array_mut()
                {
                    items.retain(|item| item["Id"] != "s1e3");
                }
                FakeNetwork::json(value)
            }
        }
    });
    stage.shell.app.show_details(&stub("s1e3", "Episode"));
    stage.run(0.1);
    let resume = |stage: &Stage| stage.shell.app.shelves()[0].items.clone();
    let shown = |stage: &Stage| stage.shell.app.detail().unwrap().item.clone();
    assert!(resume(&stage)[0].progress > 0.0);

    stage.shell.app.set_favorite("s1e3", true);
    assert!(stage.shell.app.updating_user_data());
    stage.shell.app.set_favorite("s1e3", false);
    stage.run(0.1);
    assert_eq!(sent(&stage, "/FavoriteItems/s1e3").len(), 1, "one change at a time");
    assert!(shown(&stage).favorite && resume(&stage)[0].favorite);

    // Marking an episode watched immediately removes it from Continue watching and refreshes Home progress.
    stage.shell.app.set_played("s1e3", true);
    stage.run(0.1);
    assert!(shown(&stage).played);
    assert_eq!((shown(&stage).progress, shown(&stage).position_ticks), (0.0, 0.0));
    assert!(
        !resume(&stage).iter().any(|item| item.id == "s1e3"),
        "watched episode must be removed from Continue watching immediately"
    );
    assert!(sent(&stage, "/Items/Resume").len() >= 2, "Home resume shelf should refresh after PlayedItems");
    assert!(sent(&stage, "Shows/NextUp").len() >= 2, "Home Up next shelf should refresh after PlayedItems");

    stage.shell.app.set_played("s1e3", false);
    stage.run(0.1);
    assert!(sent(&stage, "/PlayedItems/s1e3")[1].method.is_delete());
    assert!(!shown(&stage).played);

    fail.set(true);
    stage.shell.app.set_favorite("s1e3", false);
    stage.run(0.1);
    assert!(shown(&stage).favorite && stage.shell.app.message().contains("500"));
}

#[test]
fn a_series_without_episodes_is_not_watched() {
    // What Jellyfin sends for a series whose episodes are all missing.
    let mut stage = Stage::home_with(|request| {
        let data = json!({ "Played": true, "UnplayedItemCount": 0, "IsFavorite": true });
        if request.path().contains("/FavoriteItems/") || request.path().contains("/PlayedItems/") {
            return FakeNetwork::json(data);
        }
        let mut value = respond(request);
        if request.path().ends_with("/Items") && request.param("ParentId") == "shows" {
            value["Items"][0]["UserData"] = data;
            value["Items"][0]["RecursiveItemCount"] = json!(0);
        }
        FakeNetwork::json(value)
    });
    let series = |stage: &Stage| {
        let shelves = stage.shell.app.shelves();
        shelves.iter().flat_map(|shelf| &shelf.items).find(|item| item.id == "series1").unwrap().clone()
    };
    assert!(sent(&stage, "/Items").iter().any(|request| request.param("Fields").contains("RecursiveItemCount")));
    assert!(!series(&stage).played);
    stage.shell.app.set_favorite("series1", true);
    stage.run(0.1);
    assert!(series(&stage).favorite && !series(&stage).played);

    // The answer is the same for either change.
    for watched in [true, false] {
        stage.shell.app.set_played("series1", watched);
        stage.run(0.1);
        assert_eq!(series(&stage).played, watched);
    }

    let images = crate::model::ImageUrls { server: Some(&SERVER.parse().unwrap()), token: "token" };
    let mut value = fixture::series();
    value["UserData"]["Played"] = json!(true);
    value["RecursiveItemCount"] = json!(12);
    assert!(Item::from_json(&value, &images).played, "a series that was watched keeps its mark");
}

#[test]
fn theme_songs_follow_the_series_and_never_interrupt() {
    let missing = Rc::new(Cell::new(false));
    let gone = missing.clone();
    let mut stage = Stage::home_with(move |request| {
        if gone.get() && request.path().ends_with("/ThemeSongs") {
            return FakeNetwork::status(404);
        }
        FakeNetwork::json(respond(request))
    });
    assert!(stage.theme.has("set volume 70"));
    let loads = |stage: &Stage| stage.theme.commands().iter().filter(|c| c.starts_with("loadfile")).count();
    let playing = |stage: &Stage| stage.shell.app.theme_player().active();
    stage.shell.app.show_details(&stub("s1e3", "Episode"));
    stage.run(0.1);
    assert!(playing(&stage));
    let url = stage.theme.loaded().unwrap();
    assert!(url.starts_with("http://media.test/jellyfin/Audio/song/stream?") && url.contains("api_key=token"), "{url}");
    assert_eq!(sent(&stage, "/ThemeSongs")[0].param("InheritFromParent"), "true");
    // The same song continues across the series and its episodes.
    for (id, kind) in [("series1", "Series"), ("s1e4", "Episode")] {
        stage.shell.app.show_details(&stub(id, kind));
        stage.run(0.1);
        assert!(playing(&stage));
        assert_eq!(loads(&stage), 1);
    }
    stage.shell.app.settings.set_theme_song_volume(90);
    stage.shell.app.settings_changed();
    assert!(stage.theme.has("set volume 90") && loads(&stage) == 1);
    stage.shell.app.settings.set_theme_songs(false);
    stage.shell.app.settings_changed();
    assert!(!playing(&stage));
    stage.shell.app.settings.set_theme_songs(true);
    stage.shell.app.settings_changed();
    stage.run(0.1);
    assert!(playing(&stage));

    stage.shell.app.play(&stub("s1e4", "Episode"), false, PlayOptions::default());
    stage.run(0.1);
    assert!(!playing(&stage) && stage.shell.app.player.active());
    stage.shell.app.stop_playback();
    stage.shell.app.close_details();
    missing.set(true);
    stage.shell.app.show_details(&stub("movie1", "Movie"));
    stage.run(0.1);
    assert!(!playing(&stage) && stage.shell.app.message().is_empty());
}

#[test]
fn playback_method_follows_the_settings() {
    let mut stage = Stage::home();
    let item = stub("movie1", "Movie");
    stage.shell.app.play(&item, false, PlayOptions::default());
    assert!(stage.shell.app.playback_pending());
    stage.run(0.1);
    assert_eq!(stage.shell.app.play_method(), Some(Method::DirectPlay));
    assert!(stage.shell.app.player.active());
    stage.shell.app.stop_playback();
    assert!(sent(&stage, "ActiveEncodings").is_empty());

    stage.shell.app.settings.set_playback_mode("transcode");
    stage.shell.app.play(&item, false, PlayOptions::default());
    stage.run(0.1);
    assert_eq!(stage.shell.app.play_method(), Some(Method::Transcode));
    stage.shell.app.stop_playback();
    assert!(!stage.shell.app.player.active());
    let stopped = &sent(&stage, "ActiveEncodings")[0];
    assert!(stopped.method.is_delete());
    assert_eq!(stopped.param("PlaySessionId"), "session-movie1");
}

#[test]
fn choices_made_while_playing_keep_the_position_and_pause() {
    let mut stage = Stage::home();
    let request = |stage: &Stage| stage.network.last("/PlaybackInfo").unwrap().json();
    let options = PlayOptions { audio: 2, subtitle: OFF, source_id: "source-movie1".into(), ..transcode() };
    let mut item = stub("movie1", "Movie");
    item.set_position(90.0 * 1e7);
    stage.shell.app.play(&item, true, options);
    stage.run(0.1);
    stage.loaded();
    let body = request(&stage);
    assert_eq!(body["MaxStreamingBitrate"], 8_000_000);
    assert_eq!((&body["AudioStreamIndex"], &body["SubtitleStreamIndex"]), (&json!(2), &json!(-1)));
    assert_eq!((&body["MediaSourceId"], &body["EnableDirectPlay"]), (&json!("source-movie1"), &json!(false)));

    // Skipping the intro of a transcode restarts it at the end of the segment.
    assert_eq!(stage.shell.app.segments()[0].kind, SegmentKind::Intro);
    stage.shell.app.skip_segment();
    stage.run(0.1);
    assert_eq!(request(&stage)["StartTimeTicks"], 1_200_000_000i64);
    assert_eq!(stage.shell.app.player.position(), 120.0);

    stage.shell.app.player.toggle_pause();
    stage.run(0.05);
    stage.shell.app.set_quality(-1);
    stage.run(0.1);
    stage.loaded();
    assert_eq!(stage.shell.app.play_method(), Some(Method::DirectPlay));
    assert_eq!(request(&stage)["StartTimeTicks"], 1_200_000_000i64);
    assert!(stage.shell.app.player.paused());
    stage.shell.app.set_audio(1);
    stage.run(0.1);
    assert_eq!(request(&stage)["AudioStreamIndex"], 1);
    let count = sent(&stage, "/PlaybackInfo").len();
    stage.shell.app.set_audio(9);
    stage.shell.app.set_quality(123);
    assert_eq!(sent(&stage, "/PlaybackInfo").len(), count, "unknown choices are ignored");
}

#[test]
fn stopping_before_the_server_answers_stays_stopped() {
    let mut stage = Stage::home_with(|request| {
        late(respond(request), if request.path().ends_with("PlaybackInfo") { 0.2 } else { 0.0 })
    });
    stage.shell.app.play(&stub("movie1", "Movie"), false, transcode());
    stage.shell.app.stop_playback();
    stage.run(0.4);
    assert!(!stage.shell.app.player.active() && !stage.shell.app.playback_pending());
    assert!(stage.shell.app.segments().is_empty());
    assert!(sent(&stage, "Sessions/Playing").is_empty());
}

#[test]
fn markers_belong_to_the_title_that_is_playing() {
    let mut stage = Stage::home_with(|request| {
        let slow = request.path().ends_with("/Items/movie1") || request.path().ends_with("/MediaSegments/movie1");
        if request.path().ends_with("/MediaSegments/movie2") {
            return FakeNetwork::status(404).into();
        }
        late(respond(request), if slow { 0.2 } else { 0.0 })
    });
    stage.shell.app.play(&stub("movie1", "Movie"), false, transcode());
    stage.shell.app.stop_playback();
    stage.shell.app.play(&stub("movie2", "Movie"), false, transcode());
    stage.run(0.4);
    // A server without segments is not an error.
    assert!(stage.shell.app.segments().is_empty() && stage.shell.app.message().is_empty());
    assert_eq!(stage.shell.app.current_item().chapters.len(), 6);
    stage.shell.app.stop_playback();
    assert!(stage.shell.app.segments().is_empty());
}

#[test]
fn named_chapters_stand_in_for_missing_segments() {
    for native in [false, true] {
        let mut stage = Stage::home_with(move |request| {
            if request.path().contains("/MediaSegments/") && !native {
                return FakeNetwork::json(items(Vec::new()));
            }
            let mut value = respond(request);
            if request.path().ends_with("/Items/movie1") {
                value["Chapters"] = json!([
                    { "Name": "Prologue", "StartPositionTicks": 0 },
                    { "Name": "Opening", "StartPositionTicks": 570_390_000 },
                    { "Name": "Part A", "StartPositionTicks": 1_469_990_000 },
                    { "Name": "Outro", "StartPositionTicks": 12_757_090_000i64 },
                ]);
            }
            FakeNetwork::json(value)
        });
        stage.shell.app.play(&stub("movie1", "Movie"), false, transcode());
        stage.run(0.1);
        let ends: Vec<f64> = stage.shell.app.segments().iter().map(|segment| segment.end).collect();
        assert_eq!(ends, if native { vec![120.0] } else { vec![146.999, 2400.0] });
    }
}

#[test]
fn progress_is_reported_and_remembered() {
    let mut stage = Stage::home();
    let item = stage.shell.app.shelves()[0].items[0].clone();
    stage.shell.app.play(&item, true, PlayOptions::default());
    stage.run(0.1);
    assert!(sent(&stage, "Sessions/Playing").is_empty(), "nothing is reported before the file opens");
    stage.loaded();
    stage.at(610.0, 2400.0);
    stage.run(20.5);
    let started = &sent(&stage, "Sessions/Playing")[0].json();
    assert_eq!((&started["ItemId"], &started["PlayMethod"]), (&json!("s1e3"), &json!("DirectPlay")));
    let progress = sent(&stage, "Sessions/Playing/Progress");
    assert_eq!(progress.len(), 2);
    assert_eq!(progress[0].json()["PositionTicks"], 6_100_000_000i64);
    assert!(progress[0].ordered);
    stage.at(1200.0, 2400.0);
    stage.shell.app.stop_playback();
    stage.shell.app.stop_playback();
    assert_eq!(sent(&stage, "Sessions/Playing/Stopped").len(), 1);
    assert_eq!(stage.shell.app.shelves()[0].items[0].progress, 0.5);
}

#[test]
fn pause_seek_eof_and_stop_report_accurate_progress() {
    let mut stage = Stage::home();
    let item = stage.shell.app.shelves()[0].items[0].clone();
    stage.shell.app.play(&item, false, PlayOptions::default());
    stage.run(0.1);
    stage.loaded();
    stage.at(120.0, 2400.0);

    // Pausing immediately reports progress with EventName=Pause.
    stage.mpv.push(Event::Pause(true));
    stage.run(0.05);
    let last_progress = stage.network.last("Playing/Progress").unwrap().json();
    assert_eq!((&last_progress["EventName"], &last_progress["IsPaused"]), (&json!("Pause"), &json!(true)));
    assert_eq!(last_progress["PositionTicks"], 1_200_000_000i64);

    // Seeking immediately updates position and reports progress.
    stage.shell.app.seek_relative(300.0);
    let after_seek = stage.network.last("Playing/Progress").unwrap().json();
    assert_eq!(
        (&after_seek["EventName"], &after_seek["PositionTicks"]),
        (&json!("TimeUpdate"), &json!(4_200_000_000i64))
    );

    // Negative mpv time-pos is clamped to 0.
    stage.mpv.push(Event::Position(-0.5));
    stage.run(0.05);
    assert_eq!(stage.shell.app.player.position(), 0.0);

    // Natural EOF reports full runtime on Playing/Stopped with Failed=false.
    stage.shell.app.cancel_next();
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.05);
    let stopped = stage.network.last("Playing/Stopped").unwrap().json();
    assert_eq!((&stopped["PositionTicks"], &stopped["Failed"]), (&json!(24_000_000_000i64), &json!(false)));
}

#[test]
fn next_episode_starts_automatically_or_on_request() {
    for automatic in [true, false] {
        let mut stage = Stage::home();
        stage.shell.app.settings.set_smart_tracks(false);
        let options = PlayOptions { audio: 2, subtitle: OFF, ..transcode() };
        stage.shell.app.play(&stub("s1e3", "Episode"), false, options);
        stage.run(0.1);
        stage.loaded();
        assert_eq!(stage.shell.app.next_episode().unwrap().id, "s1e4");
        if automatic {
            stage.mpv.push(Event::EndOfFile { failed: false });
        } else {
            stage.shell.app.play_next();
        }
        stage.run(0.1);
        let app = &stage.shell.app;
        assert_eq!((app.current_item().id.as_str(), app.player.position()), ("s1e4", 0.0));
        assert!(app.player.active() && !app.playback_pending());
        // With smart tracks off, quality carries over while stream numbers reset.
        let options = app.options();
        assert_eq!((options.quality, options.audio, options.subtitle), (8_000_000, AUTOMATIC, AUTOMATIC));
        assert_eq!(options.source_id, "source-s1e4");
        assert_eq!(app.next_episode().unwrap().id, "s1e5");
        let stopped = stage.network.last("Playing/Stopped").unwrap().json();
        assert_eq!((&stopped["ItemId"], &stopped["AudioStreamIndex"]), (&json!("s1e3"), &json!(2)));
        let request = stage.network.last("/s1e4/PlaybackInfo").unwrap().json();
        assert_eq!(request["StartTimeTicks"], 0);
        assert!(request.get("AudioStreamIndex").is_none() && request.get("MediaSourceId").is_none());
    }
}

#[test]
fn smart_track_switching_matches_non_default_tracks_in_next_episode() {
    let mut stage = Stage::home_with(|request| {
        if request.path().ends_with("/s1e3/PlaybackInfo") {
            return FakeNetwork::json(json!({
                "PlaySessionId": "session-s1e3",
                "MediaSources": [{
                    "Id": "source-s1e3", "Name": "1080p", "SupportsDirectPlay": true,
                    "Container": "mkv", "DefaultAudioStreamIndex": 1, "DefaultSubtitleStreamIndex": 3,
                    "MediaStreams": [
                        { "Type": "Video", "Index": 0, "Codec": "hevc", "Width": 1920, "Height": 1080 },
                        { "Type": "Audio", "Index": 1, "DisplayTitle": "English 5.1", "Language": "eng" },
                        { "Type": "Audio", "Index": 2, "DisplayTitle": "Japanese Stereo", "Language": "jpn" },
                        { "Type": "Subtitle", "Index": 3, "DisplayTitle": "English", "Language": "eng", "Title": "English" },
                        { "Type": "Subtitle", "Index": 4, "DisplayTitle": "Thai ASS", "Language": "tha", "Title": "Thai Full", "Codec": "ass" },
                    ],
                }],
            }));
        }
        if request.path().ends_with("/s1e4/PlaybackInfo") {
            // Different stream indices in the next episode.
            return FakeNetwork::json(json!({
                "PlaySessionId": "session-s1e4",
                "MediaSources": [{
                    "Id": "source-s1e4", "Name": "1080p", "SupportsDirectPlay": true,
                    "Container": "mkv", "DefaultAudioStreamIndex": 1, "DefaultSubtitleStreamIndex": 5,
                    "MediaStreams": [
                        { "Type": "Video", "Index": 0, "Codec": "hevc", "Width": 1920, "Height": 1080 },
                        { "Type": "Audio", "Index": 1, "DisplayTitle": "English 5.1", "Language": "eng" },
                        { "Type": "Audio", "Index": 6, "DisplayTitle": "Japanese Stereo", "Language": "jpn" },
                        { "Type": "Subtitle", "Index": 5, "DisplayTitle": "English", "Language": "eng", "Title": "English" },
                        { "Type": "Subtitle", "Index": 8, "DisplayTitle": "Thai ASS", "Language": "th", "Title": "Thai Full", "Codec": "ass" },
                    ],
                }],
            }));
        }
        FakeNetwork::json(respond(request))
    });

    // Play ep 3 with non-default Japanese audio (index 2) and Thai subtitle (index 4).
    let options = PlayOptions { audio: 2, subtitle: 4, ..PlayOptions::default() };
    stage.shell.app.play(&stub("s1e3", "Episode"), false, options);
    stage.run(0.1);
    stage.loaded();

    // Advance to ep 4: smart switching matches Japanese audio -> 6 and Thai subtitle -> 8.
    stage.shell.app.play_next();
    stage.run(0.1);
    stage.loaded();
    let opts = stage.shell.app.options();
    assert_eq!(stage.shell.app.current_item().id, "s1e4");
    assert_eq!((opts.audio, opts.subtitle), (6, 8));

    // Turning subtitles off (when ep 4's default is English index 5) carries OFF to manual play of ep 4 too.
    stage.shell.app.set_subtitle(OFF);
    stage.run(0.1);
    stage.loaded();
    stage.shell.app.stop_playback();
    stage.shell.app.play(&stub("s1e4", "Episode"), false, PlayOptions::default());
    stage.run(0.1);
    let opts = stage.shell.app.options();
    assert_eq!((opts.audio, opts.subtitle), (6, OFF));
}

#[test]
fn declining_the_next_episode_lasts_until_the_end() {
    let mut stage = Stage::home();
    stage.shell.app.play(&stub("s1e3", "Episode"), false, transcode());
    stage.run(0.1);
    stage.loaded();
    stage.shell.app.cancel_next();
    stage.shell.app.set_quality(4_000_000);
    stage.run(0.1);
    stage.loaded();
    assert!(!stage.shell.app.autoplay_next());
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.1);
    assert!(!stage.shell.app.player.active() && stage.shell.app.next_episode().is_none());
    stage.shell.app.play(&stub("s1e3", "Episode"), false, transcode());
    stage.run(0.1);
    assert!(stage.shell.app.autoplay_next());
}

#[test]
fn a_missing_or_late_next_episode_is_never_played() {
    for action in ["lookup error", "last episode", "stop", "end", "other title", "playback error"] {
        let mut stage = Stage::home_with(move |request| {
            if request.param("StartItemId").is_empty() || !request.path().ends_with("/Episodes") {
                return Fixture::from(FakeNetwork::json(respond(request)));
            }
            let failed = action == "lookup error";
            let response = if failed { FakeNetwork::status(404) } else { FakeNetwork::json(respond(request)) };
            Fixture { response, delay: 0.1 }
        });
        let id = if action == "last episode" { "s2e6" } else { "s1e3" };
        stage.shell.app.play(&stub(id, "Episode"), false, transcode());
        stage.run(0.05);
        match action {
            "stop" => stage.shell.app.stop_playback(),
            "end" => stage.mpv.push(Event::EndOfFile { failed: false }),
            "other title" => stage.shell.app.play(&stub("movie1", "Movie"), false, transcode()),
            "playback error" => {
                stage.run(0.2);
                assert!(stage.shell.app.autoplay_next());
                stage.mpv.push(Event::EndOfFile { failed: true });
            }
            _ => {}
        }
        stage.run(0.3);
        assert!(stage.shell.app.next_episode().is_none(), "{action}");
        assert!(sent(&stage, "/s1e4/PlaybackInfo").is_empty(), "{action}");
        assert_eq!(stage.shell.app.message().is_empty(), action != "playback error", "{action}");
    }
}

#[test]
fn next_episode_is_prepared_once_this_one_is_downloaded() {
    let mut stage = Stage::home();
    stage.shell.app.play(&stub("s1e3", "Episode"), false, transcode());
    stage.run(0.1);
    stage.loaded();
    assert!(sent(&stage, "/s1e4/PlaybackInfo").is_empty());
    stage.mpv.push(Event::CacheComplete(true));
    stage.run(0.1);
    let appended = |stage: &Stage| stage.mpv.commands().iter().filter(|c| c.starts_with("append")).count();
    assert_eq!((sent(&stage, "/s1e4/PlaybackInfo").len(), appended(&stage)), (1, 1));

    // The prepared stream continues without asking the server again.
    stage.mpv.clear();
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.1);
    assert_eq!(stage.shell.app.current_item().id, "s1e4");
    assert!(stage.mpv.has("playlist-next force") && stage.mpv.loaded().is_none());
    assert_eq!(sent(&stage, "/s1e4/PlaybackInfo").len(), 1);
    let ended: Vec<String> = sent(&stage, "ActiveEncodings").iter().map(|r| r.param("PlaySessionId")).collect();
    assert_eq!(ended, ["session-s1e3"]);

    // A prepared stream that is no longer wanted is released on the server.
    stage.loaded();
    stage.mpv.push(Event::CacheComplete(true));
    stage.run(0.1);
    stage.shell.app.cancel_next();
    assert_eq!(sent(&stage, "ActiveEncodings").last().unwrap().param("PlaySessionId"), "session-s1e5");
}

#[test]
fn preview_thumbnails_use_the_smallest_sheet() {
    let mut stage = Stage::home();
    let mut item = stub("movie1", "Movie");
    let size = |width: i64| {
        json!({
            "Width": width, "Height": width * 9 / 16, "TileWidth": 10, "TileHeight": 10, "ThumbnailCount": 720, "Interval": 10_000,
        })
    };
    item.trickplay = json!({ "source-movie1": { "640": size(640), "320": size(320) } });
    stage.shell.app.play(&item, false, PlayOptions::default());
    stage.run(0.1);
    let frame = stage.shell.app.trickplay_frame(1015.0).unwrap();
    assert_eq!((frame.width, frame.row, frame.column), (320, 0, 1));
    assert!(frame.url.contains("/Videos/movie1/Trickplay/320/1.jpg?"), "{}", frame.url);
    // Positions past the end show the last thumbnail.
    let last = stage.shell.app.trickplay_frame(1e9).unwrap();
    assert_eq!((last.row, last.column), (1, 9));
    stage.shell.app.play(&stub("movie2", "Movie"), false, PlayOptions::default());
    stage.run(0.1);
    assert!(stage.shell.app.trickplay_frame(0.0).is_none());
    // Absurd sizes from a server are ignored.
    item.trickplay = json!({ "source-movie1": { "320": size(320) } });
    for side in ["TileWidth", "TileHeight"] {
        item.trickplay["source-movie1"]["320"][side] = json!(1_i64 << 32);
    }
    stage.shell.app.play(&item, false, PlayOptions::default());
    stage.run(0.1);
    assert!(stage.shell.app.trickplay_frame(0.0).is_none());
}

#[test]
fn negative_resume_points_start_at_the_beginning() {
    let mut stage = Stage::home();
    let mut item = stub("movie1", "Movie");
    item.position_ticks = -500_000.0;
    stage.shell.app.play(&item, true, PlayOptions::default());
    stage.run(0.1);
    assert_eq!(sent(&stage, "PlaybackInfo")[0].json()["StartTimeTicks"], 0);
    assert!(stage.mpv.has("set options/start 0.000"));
}

#[test]
fn external_files_do_not_shift_the_tracks_that_play() {
    // Jellyfin numbers an external subtitle before the streams inside the file.
    let mut stage = Stage::home_with(|request| {
        let mut value = respond(request);
        if request.path().ends_with("PlaybackInfo") {
            let source = &mut value["MediaSources"][0];
            source["DefaultAudioStreamIndex"] = json!(2);
            source["DefaultSubtitleStreamIndex"] = json!(5);
            source["MediaStreams"] = json!([
                { "Type": "Subtitle", "Index": 0, "Language": "tha", "DisplayTitle": "Thai - External", "IsExternal": true, "DeliveryUrl": "/jellyfin/subs/0.ass" },
                { "Type": "Video", "Index": 1 },
                { "Type": "Audio", "Index": 2, "Language": "jpn", "IsDefault": true },
                { "Type": "Audio", "Index": 3, "Language": "eng" },
                { "Type": "Subtitle", "Index": 4, "Language": "eng", "Title": "Signs" },
                { "Type": "Subtitle", "Index": 5, "Language": "eng", "Title": "Dialogue" },
            ]);
        }
        FakeNetwork::json(value)
    });
    let track = |kind: &str, stream: i64, id: i64| MpvTrack {
        kind: kind.into(),
        id: Some(id),
        stream_index: Some(stream),
        ..MpvTrack::default()
    };
    let mut chosen = |options: PlayOptions| {
        stage.shell.app.play(&stub("movie1", "Movie"), false, options);
        stage.run(0.1);
        stage.loaded();
        let before = stage.mpv.commands().len();
        let tracks = vec![track("audio", 1, 1), track("audio", 2, 2), track("sub", 3, 1), track("sub", 4, 2)];
        stage.mpv.push(Event::Tracks { generation: None, tracks });
        stage.run(0.1);
        let commands = stage.mpv.commands();
        let added = commands
            .iter()
            .any(|command| command.contains("subs/0.ass") && command.ends_with("select Thai - External tha"));
        (commands[before..].to_vec(), added)
    };
    // Japanese audio and the dialogue, as the server chose.
    assert_eq!(chosen(PlayOptions::default()), (vec!["set aid 1".to_string(), "set sid 2".to_string()], false));
    // English audio, and the external subtitle, which mpv is given separately.
    let options = PlayOptions { audio: 3, subtitle: 0, ..PlayOptions::default() };
    assert_eq!(chosen(options), (vec!["set aid 2".to_string()], true));
    assert!(stage.mpv.has("set sid no"), "no other subtitle while the file loads");
}

#[test]
fn external_subtitles_are_added_only_from_this_server() {
    let added = Rc::new(RefCell::new(Vec::new()));
    let mut stage = Stage::home_with(|request| {
        let mut value = respond(request);
        if request.path().ends_with("PlaybackInfo") {
            let streams = value["MediaSources"][0]["MediaStreams"].as_array_mut().unwrap();
            for (index, url) in [(4, "/jellyfin/subs/4.srt"), (5, "https://elsewhere.test/5.srt")] {
                streams.push(json!({ "Type": "Subtitle", "Index": index, "IsExternal": true, "DeliveryUrl": url }));
            }
        }
        FakeNetwork::json(value)
    });
    let options = PlayOptions { subtitle: 4, ..PlayOptions::default() };
    stage.shell.app.play(&stub("movie1", "Movie"), false, options);
    stage.run(0.1);
    stage.loaded();
    added.borrow_mut().extend(stage.mpv.commands().into_iter().filter(|command| command.starts_with("sub-add")));
    let added = added.borrow();
    assert_eq!(added.len(), 1);
    assert!(added[0].contains("subs/4.srt") && added[0].contains("api_key=token") && added[0].contains(" select "));
}

#[test]
fn artwork_falls_back_to_the_series() {
    let images = crate::model::ImageUrls { server: Some(&SERVER.parse().unwrap()), token: "token" };
    let mut value = fixture::episode(1, 1);
    value["SeriesPrimaryImageTag"] = json!("series");
    let item = Item::from_json(&value, &images);
    assert!(item.poster.url.contains("/Items/s1e1/Images/Primary?") && item.image_aspect > 1.7);
    assert!(item.backdrop.url.contains("/Items/series1/Images/Backdrop/0?"));
    assert!(item.logo.url.contains("/Items/series1/Images/Logo?"));
    // A season's name is not that of its series.
    let mut season = value.clone();
    season["Type"] = json!("Season");
    assert!(Item::from_json(&season, &images).logo.url.is_empty());
    value["ImageTags"] = json!({});
    let item = Item::from_json(&value, &images);
    assert!(item.poster.url.contains("/Items/series1/Images/Primary?") && item.image_aspect < 1.0);
}
