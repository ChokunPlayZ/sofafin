//! Navigation, title pages, menus, and playback controls, driven by key presses.

use super::fixture::{self, SERVER, Stage, episode, items, respond};
use crate::app::pad;
use crate::controller::{FILTERS, SORTS};
use crate::input::{Mapper, PadEvent};
use crate::model::PlayOptions;
use crate::mpv::player::Event;
use crate::playback::{AUTOMATIC, OFF, SegmentKind};
use crate::player_ui::{Control, Prompt};
use crate::settings::PLAYBACK_MODES;
use crate::shell::{Action, Dialog, Effect, Field, Focus, Key, LETTERS, Screen, Setting, TitleRow};
use crate::testing::{FakeNetwork, Fixture};
use crate::ui::Zone;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

fn at(zone: Zone, row: usize, index: usize) -> Focus {
    Focus::new(zone, row, index)
}

fn action(stage: &Stage, action: Action) -> Focus {
    let index = stage.shell.title_actions().iter().position(|&shown| shown == action);
    at(Zone::Lead, 0, index.unwrap_or_else(|| panic!("{action:?} is not shown")))
}

fn requests(stage: &Stage, suffix: &str) -> usize {
    stage.network.requests().iter().filter(|request| request.path().ends_with(suffix)).count()
}

/// Playing the third episode, whose stream is `length` seconds long.
fn playing(segments: Value, position: f64, length: f64) -> Stage {
    let mut stage = Stage::home_with(move |request| {
        FakeNetwork::json(match request.path().contains("/MediaSegments/") {
            true => json!({ "Items": segments }),
            false => respond(request),
        })
    });
    let item = stage.shell.app.shelves()[0].items[0].clone();
    stage.shell.app.play(&item, false, PlayOptions { quality: 8_000_000, ..PlayOptions::default() });
    stage.run(0.1);
    stage.loaded();
    stage.at(position, length);
    stage
}

fn segment(kind: &str, start: f64, end: f64) -> Value {
    json!({ "Type": kind, "StartTicks": (start * 1e7) as i64, "EndTicks": (end * 1e7) as i64 })
}

/// Lets the controls hide themselves.
fn idle(stage: &mut Stage) {
    stage.run(4.5);
    assert!(!stage.shell.player.controls);
}

#[test]
fn signing_in_and_out() {
    let mut stage = Stage::new(|request| FakeNetwork::json(respond(request)));
    stage.step();
    assert_eq!((stage.shell.screen(), stage.shell.field()), (Screen::SignIn, Some(Field::Server)));
    stage.shell.edited(Field::Username, "robin");
    stage.shell.edited(Field::Password, "secret");
    stage.keys(&[Key::Accept, Key::Accept, Key::Accept, Key::Accept]);
    assert!(stage.shell.remember);
    stage.keys(&[Key::Down, Key::Accept]);
    assert!(stage.shell.fields[2].is_empty(), "the password is not kept");
    stage.run(0.1);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Home, at(Zone::Row, 0, 0)));

    stage.press(Key::Settings);
    let sign_out = stage.shell.settings().iter().position(|&s| s == Setting::SignOut).unwrap();
    stage.shell.focus = at(Zone::Settings, 0, sign_out);
    stage.press(Key::Accept);
    assert_eq!((stage.shell.dialog(), stage.shell.popups[0].index), (Some(Dialog::SignOut), 0));
    stage.keys(&[Key::Down, Key::Accept]);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::SignIn, at(Zone::Form, 0, 0)));
    assert_eq!(stage.shell.fields[0], SERVER);
}

#[test]
fn restoring_a_session_shows_that_it_is_connecting() {
    let mut stage = Stage::with_settings(
        |request| Fixture { response: FakeNetwork::json(respond(request)), delay: 0.5 },
        |settings| {
            settings.put("accessToken", "token");
            settings.put("userId", "user");
        },
    );
    stage.shell.app.start();
    stage.step();
    assert_eq!(stage.shell.screen(), Screen::Connecting);
    stage.keys(&[Key::Down, Key::Accept, Key::Settings, Key::Search]);
    assert_eq!(stage.shell.screen(), Screen::Connecting);
    stage.run(3.0);
    assert_eq!((stage.shell.screen(), stage.shell.focus.zone), (Screen::Home, Zone::Row));
}

#[test]
fn a_gamepad_opens_the_steam_keyboard_for_text() {
    let mut stage = Stage::new(|request| FakeNetwork::json(respond(request)));
    stage.step();
    stage.shell.gamepad = true;
    stage.shell.key(Key::Accept, false);
    assert_eq!(stage.shell.effects(), [Effect::OpenKeyboard]);
    assert_eq!(stage.shell.field(), Some(Field::Server));
    // Enter on the on-screen keyboard moves on.
    stage.shell.submit(Field::Server);
    assert_eq!(stage.shell.field(), Some(Field::Username));
    stage.shell.focus = at(Zone::Form, 0, 3);
    stage.shell.key(Key::Keyboard, false);
    assert!(stage.shell.effects().is_empty());
}

#[test]
fn home_remembers_a_place_on_every_shelf() {
    let mut stage = Stage::home();
    stage.keys(&[Key::Right, Key::Right, Key::Right]);
    assert_eq!(stage.shell.focus, at(Zone::Row, 0, 2));
    stage.keys(&[Key::Down, Key::Down, Key::Right]);
    assert_eq!(stage.shell.focus, at(Zone::Row, 2, 1));
    let chosen = stage.shell.focused_item().unwrap();
    assert_eq!(stage.shell.featured().unwrap().id, chosen.id);

    stage.press(Key::Accept);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Title, action(&stage, Action::Play)));
    stage.shell.focus = action(&stage, Action::Favorite);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.focus, action(&stage, Action::Favorite));
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Home, at(Zone::Row, 2, 1)));
    assert!(stage.shell.app.detail().is_none());
    stage.keys(&[Key::Up, Key::Up]);
    assert_eq!(stage.shell.focus, at(Zone::Row, 0, 2));
}

#[test]
fn leaving_asks_first() {
    let mut stage = Stage::home();
    let before = stage.shell.focus;
    stage.press(Key::Back);
    assert_eq!((stage.shell.dialog(), stage.shell.popups[0].index), (Some(Dialog::Exit), 0));
    stage.press(Key::Accept);
    assert!(stage.shell.popups.is_empty() && stage.shell.effects().is_empty());
    stage.keys(&[Key::Back, Key::Back]);
    assert_eq!((stage.shell.dialog(), stage.shell.focus), (None, before));
    stage.keys(&[Key::Back, Key::Down, Key::Accept]);
    assert_eq!(stage.shell.effects(), [Effect::Quit]);
}

#[test]
fn tabs_switch_between_home_and_libraries() {
    let mut stage = Stage::home();
    assert_eq!(stage.shell.tabs(), ["Home", "Movies", "Shows"]);
    stage.press(Key::NextTab);
    assert_eq!((stage.shell.active_tab(), stage.shell.focus), (Some(1), at(Zone::Grid, 0, 0)));
    stage.keys(&[Key::PreviousTab, Key::PreviousTab]);
    assert_eq!((stage.shell.active_tab(), stage.shell.app.title()), (Some(2), "Shows"));
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.active_tab()), (Screen::Home, Some(0)));

    // The top bar is reached by moving up, at the current tab.
    while stage.shell.focus.zone != Zone::Top {
        stage.press(Key::Up);
    }
    assert_eq!(stage.shell.focus.index, 0);
    stage.keys(&[Key::Right, Key::Accept]);
    assert_eq!(stage.shell.app.title(), "Movies");

    // LB / RB also switch tabs from title (episode/series) and settings pages.
    stage.press(Key::Accept);
    assert_eq!(stage.shell.screen(), Screen::Title);
    stage.press(Key::NextTab);
    assert_eq!(
        (stage.shell.screen(), stage.shell.active_tab(), stage.shell.app.title()),
        (Screen::Library, Some(2), "Shows")
    );
    stage.press(Key::Settings);
    assert_eq!(stage.shell.screen(), Screen::Settings);
    stage.press(Key::PreviousTab);
    assert_eq!(
        (stage.shell.screen(), stage.shell.active_tab(), stage.shell.app.title()),
        (Screen::Library, Some(1), "Movies")
    );
}

#[test]
fn library_grid_moves_by_columns_and_loads_more() {
    let mut stage = Stage::home();
    stage.press(Key::NextTab);
    let columns = stage.shell.columns();
    stage.keys(&[Key::Down, Key::Down, Key::Right]);
    assert_eq!(stage.shell.focus, at(Zone::Grid, 0, 2 * columns + 1));
    stage.press(Key::Accept);
    assert_eq!(stage.shell.screen(), Screen::Title);
    stage.press(Key::Back);
    assert_eq!(stage.shell.focus, at(Zone::Grid, 0, 2 * columns + 1));
    // Narrower windows have fewer columns; the title stays focused.
    let title = stage.shell.focused_item().unwrap().id.clone();
    stage.shell.size = (800.0, 600.0);
    stage.run(0.05);
    assert!(stage.shell.columns() < columns);
    assert_eq!(stage.shell.focused_item().unwrap().id, title);
    stage.shell.size = (1280.0, 800.0);

    for _ in 0..40 {
        stage.press(Key::Down);
    }
    assert_eq!((stage.shell.grid().len(), stage.shell.focus.index), (150, 148));
    assert_eq!(requests(&stage, "/Users/user/Items"), 2 + 3);
    stage.press(Key::Down);
    assert_eq!(stage.shell.focus.index, 148);
}

#[test]
fn library_filters_sorting_and_letters() {
    let mut stage = Stage::home();
    stage.keys(&[Key::NextTab, Key::Up]);
    assert_eq!(stage.shell.focus, at(Zone::Tools, 0, 0));
    stage.keys(&[Key::Right, Key::Accept]);
    assert_eq!((stage.shell.app.filter(), stage.shell.focus), (FILTERS[1], at(Zone::Tools, 0, 1)));
    stage.shell.focus = at(Zone::Tools, 0, FILTERS.len());
    stage.press(Key::Accept);
    assert_eq!((stage.shell.dialog(), stage.shell.popups[0].index), (Some(Dialog::Sort), 0));
    stage.keys(&[Key::Down, Key::Accept]);
    assert_eq!((stage.shell.app.sort(), stage.shell.dialog()), (SORTS[1], None));
    assert!(!stage.shell.has_letters(), "letters only make sense in name order");
    stage.keys(&[Key::Accept, Key::Up, Key::Accept]);
    assert_eq!(stage.shell.app.sort(), SORTS[0]);

    // The alphabet is past the right edge, and starts at the focused title's letter.
    stage.press(Key::Down);
    for _ in 0..stage.shell.columns() {
        stage.press(Key::Right);
    }
    assert_eq!(stage.shell.focus.zone, Zone::Letters);
    let letter = LETTERS.find('Q').unwrap();
    stage.shell.focus = at(Zone::Letters, 0, letter);
    stage.press(Key::Accept);
    assert_eq!((stage.shell.app.letter(), stage.shell.grid().len()), (Some('Q'), 4));
    stage.press(Key::Accept);
    assert_eq!((stage.shell.app.letter(), stage.shell.focus), (None, at(Zone::Letters, 0, letter)));
    stage.press(Key::Left);
    assert_eq!(stage.shell.focus, at(Zone::Grid, 0, 0));
}

#[test]
fn search_waits_for_a_pause_in_typing() {
    let mut stage = Stage::home();
    stage.press(Key::NextTab);
    stage.press(Key::Search);
    assert_eq!((stage.shell.field(), stage.shell.has_results()), (Some(Field::Search), false));
    let before = requests(&stage, "/Users/user/Items");
    for text in ["s", "sa", "sal", "salt"] {
        stage.shell.edited(Field::Search, text);
        stage.run(0.1);
    }
    assert_eq!(requests(&stage, "/Users/user/Items"), before);
    stage.run(0.5);
    assert_eq!(requests(&stage, "/Users/user/Items"), before + 1);
    assert_eq!(stage.network.last("/Users/user/Items").unwrap().param("SearchTerm"), "salt");
    assert_eq!((stage.shell.field(), stage.shell.grid().len()), (Some(Field::Search), 5));

    // Enter goes to the results, and details come back to them.
    stage.press(Key::Down);
    stage.keys(&[Key::Right, Key::Accept]);
    assert_eq!(stage.shell.screen(), Screen::Title);
    stage.press(Key::Back);
    assert_eq!((stage.shell.search.as_deref(), stage.shell.focus), (Some("salt"), at(Zone::Grid, 0, 1)));
    stage.shell.edited(Field::Search, "nothing");
    stage.run(0.6);
    assert!(stage.shell.grid().is_empty());
    assert_eq!(stage.shell.field(), Some(Field::Search));
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.search.as_ref()), (Screen::Home, None));

    // Closing an unused search returns to the page behind it.
    stage.keys(&[Key::NextTab, Key::Search, Key::Back]);
    assert_eq!((stage.shell.app.title(), stage.shell.focus.zone), ("Movies", Zone::Grid));
}

#[test]
fn holding_select_opens_a_menu_for_the_title() {
    let mut stage = Stage::home();
    // A short press opens the title when it is let go.
    stage.shell.press(Key::Accept, false);
    stage.run(0.2);
    assert_eq!((stage.shell.screen(), stage.shell.dialog()), (Screen::Home, None));
    stage.shell.release();
    assert_eq!(stage.shell.screen(), Screen::Title);
    stage.press(Key::Back);

    // Holding opens the menu once, and neither repeats nor letting go choose from it.
    stage.shell.press(Key::Accept, false);
    stage.run(0.6);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Item));
    stage.shell.press(Key::Accept, true);
    stage.shell.release();
    stage.run(1.0);
    assert_eq!((stage.shell.screen(), stage.shell.popups.len()), (Screen::Home, 1));
    let labels: Vec<_> = stage.shell.menu_items().iter().map(|item| item.label.to_string()).collect();
    assert_eq!(labels, ["Resume", "Restart", "More info", "Add to favorites", "Mark watched", "Go to series"]);
    stage.keys(&[Key::Down, Key::Down, Key::Down]);
    stage.shell.press(Key::Accept, false);
    stage.shell.release();
    stage.run(0.1);
    assert_eq!((stage.shell.dialog(), requests(&stage, "/FavoriteItems/s1e3")), (None, 1));

    // Moving on, or losing the window, forgets the button.
    stage.shell.press(Key::Accept, false);
    stage.shell.press(Key::Right, false);
    stage.run(1.0);
    stage.shell.release();
    stage.shell.press(Key::Accept, false);
    stage.shell.cancel_hold();
    stage.run(1.0);
    stage.shell.release();
    assert_eq!((stage.shell.screen(), stage.shell.dialog()), (Screen::Home, None));

    // Playing from the menu.
    stage.press(Key::Left);
    stage.shell.hold(Zone::Row, 0, 0);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.screen(), Screen::Player);
}

#[test]
fn title_pages_stack_and_restore_focus() {
    let mut stage = Stage::home();
    stage.press(Key::Accept);
    assert_eq!(stage.shell.title_actions()[..2], [Action::Play, Action::Restart]);
    stage.shell.focus = action(&stage, Action::Series);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.titles[1].item.title, "Salt Meridian");
    assert_eq!((stage.shell.titles[1].season, stage.shell.episode_position()), (0, 2));

    // Season tabs show their episodes as soon as they are focused.
    stage.keys(&[Key::Down, Key::Right]);
    assert_eq!((stage.shell.title_rows()[0], stage.shell.titles[1].season), (TitleRow::Seasons, 1));
    stage.keys(&[Key::Down, Key::Right, Key::Right]);
    assert_eq!(stage.shell.focused_item().unwrap().id, "s2e3");
    stage.press(Key::Extra);
    assert_eq!((stage.shell.titles.len(), stage.shell.titles[2].item.id.as_str()), (3, "s2e3"));

    stage.press(Key::Back);
    assert_eq!((stage.shell.titles[1].season, stage.shell.focus), (1, at(Zone::Row, 1, 2)));
    assert_eq!(stage.shell.focused_item().unwrap().id, "s2e3");
    stage.press(Key::Back);
    assert_eq!((stage.shell.titles.len(), stage.shell.focus), (1, action(&stage, Action::Series)));
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Home, at(Zone::Row, 0, 0)));
}

#[test]
fn a_season_opens_its_series() {
    let mut stage = Stage::home_with(|request| {
        let resume = request.path().ends_with("/Items/Resume");
        let season = json!({ "Id": "season2", "Name": "Season 2", "Type": "Season", "SeriesId": "series1", "SeriesName": "Salt Meridian" });
        FakeNetwork::json(if resume { items(vec![season]) } else { respond(request) })
    });
    stage.press(Key::Accept);
    let page = &stage.shell.titles[0];
    assert_eq!((page.item.id.as_str(), page.season), ("series1", 1));
}

#[test]
fn a_series_plays_its_next_episode() {
    let mut stage = Stage::home();
    stage.shell.focus = at(Zone::Row, 3, 0);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.play_target().unwrap().id, "s1e3");
    stage.press(Key::Accept);
    assert_eq!((stage.shell.screen(), stage.shell.app.current_item().id.as_str()), (Screen::Player, "s1e3"));
    assert_eq!(stage.shell.app.player.position(), 600.0);
    stage.shell.app.stop_playback();
    stage.step();
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Title, action(&stage, Action::Play)));
    stage.shell.focus = action(&stage, Action::Restart);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.app.player.position(), 0.0);
}

#[test]
fn chapters_and_following_episodes_are_reachable() {
    let mut stage = Stage::home();
    stage.press(Key::Accept);
    let row = |stage: &Stage, row| stage.shell.title_rows().iter().position(|&shown| shown == row).unwrap();
    let chapters = row(&stage, TitleRow::Chapters);
    stage.shell.focus = at(Zone::Row, chapters, 2);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.app.player.position(), 720.0);
    stage.shell.app.stop_playback();
    stage.step();
    assert_eq!(stage.shell.focus, at(Zone::Row, chapters, 2));
    let following = row(&stage, TitleRow::Following);
    stage.shell.focus = at(Zone::Row, following, 0);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.titles.last().unwrap().item.id, "s1e4");
}

#[test]
fn playback_options_apply_to_their_own_title() {
    let mut stage = Stage::home_with(|request| {
        let mut value = respond(request);
        if request.path().ends_with("/Items/movie1") {
            let mut other = value["MediaSources"][0].clone();
            other["Id"] = json!("other");
            other["Name"] = json!("4K");
            value["MediaSources"].as_array_mut().unwrap().push(other);
        }
        FakeNetwork::json(value)
    });
    stage.keys(&[Key::Right, Key::Accept]);
    stage.shell.focus = action(&stage, Action::Options);
    stage.press(Key::Accept);
    let labels: Vec<String> = stage.shell.menu_items().iter().map(|item| item.label.to_string()).collect();
    assert_eq!(labels, ["Version", "Quality", "Audio", "Subtitles", "Media info", "Done"]);
    // Commentary, then another version, whose tracks start over.
    stage.keys(&[Key::Down, Key::Down, Key::Accept, Key::Accept]);
    assert_eq!(stage.shell.titles[0].options.audio, 2);
    stage.keys(&[Key::Up, Key::Up, Key::Right]);
    let options = stage.shell.titles[0].options.clone();
    assert_eq!((options.source_id.as_str(), options.audio), ("other", AUTOMATIC));
    stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Right]);
    assert_eq!(stage.shell.titles[0].options.subtitle, OFF);
    stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert!(stage.shell.popups.is_empty());

    stage.shell.focus = action(&stage, Action::Play);
    stage.press(Key::Accept);
    let sent = stage.network.last("/movie1/PlaybackInfo").unwrap().json();
    assert_eq!((&sent["MediaSourceId"], &sent["SubtitleStreamIndex"]), (&json!("other"), &json!(-1)));
}

#[test]
fn settings_change_with_arrows_and_accept() {
    let mut stage = Stage::home();
    let before = stage.shell.focus;
    stage.press(Key::Settings);
    let row = |stage: &Stage, setting| {
        at(Zone::Settings, 0, stage.shell.settings().iter().position(|&shown| shown == setting).unwrap())
    };
    stage.keys(&[Key::Right, Key::Right]);
    assert!((stage.shell.app.settings.ui_scale() - 1.1).abs() < 1e-9);
    stage.shell.focus = row(&stage, Setting::Mode);
    for mode in [1, 2, 0] {
        stage.press(Key::Accept);
        assert_eq!(stage.shell.app.settings.playback_mode(), PLAYBACK_MODES[mode]);
    }
    stage.press(Key::Left);
    assert_eq!(stage.shell.app.settings.playback_mode(), PLAYBACK_MODES[0]);
    stage.shell.focus = row(&stage, Setting::Volume);
    stage.press(Key::Right);
    assert!(stage.theme.has("set volume 75"));
    stage.shell.focus = row(&stage, Setting::Fullscreen);
    let fullscreen = stage.shell.app.settings.fullscreen();
    stage.press(Key::Accept);
    assert_eq!(stage.shell.effects(), [Effect::SetFullscreen(!fullscreen)]);
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Home, before));
}

#[test]
fn errors_are_shown_until_dismissed() {
    let mut stage = Stage::home_with(|request| match request.path().contains("/FavoriteItems/") {
        true => FakeNetwork::status(500),
        false => FakeNetwork::json(respond(request)),
    });
    stage.press(Key::Accept);
    stage.shell.focus = action(&stage, Action::Favorite);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Message));
    assert!(stage.shell.dialog_text().1.contains("500"));
    stage.press(Key::Accept);
    assert!(stage.shell.popups.is_empty() && stage.shell.app.message().is_empty());
    assert_eq!(stage.shell.focus, action(&stage, Action::Favorite));
}

#[test]
fn seeking_previews_until_confirmed() {
    let mut stage = playing(json!([]), 1000.0, 2400.0);
    idle(&mut stage);
    let sent = stage.network.requests().len();
    stage.mpv.clear();
    stage.press(Key::Right);
    assert_eq!((stage.shell.focus.zone, stage.shell.player.preview), (Zone::Seek, Some(1005.0)));
    stage.press(Key::Left);
    assert_eq!(stage.shell.player.preview, Some(1000.0));
    stage.press(Key::Back);
    assert_eq!((stage.shell.player.preview, stage.shell.player.controls), (None, true));
    assert!(stage.mpv.commands().is_empty() && stage.network.requests().len() == sent);

    // Holding the key speeds up, and the end of the file is never passed.
    stage.run(1.0);
    for _ in 0..14 {
        stage.shell.key(Key::Right, true);
        stage.step();
    }
    let preview = stage.shell.player.preview.unwrap();
    assert!(preview > 1000.0 + 14.0 * 5.0, "{preview}");
    stage.press(Key::Accept);
    assert_eq!((stage.shell.player.preview, stage.shell.app.player.position()), (None, preview));
    assert!(!stage.shell.app.player.paused());
    stage.press(Key::Accept);
    assert!(stage.shell.app.player.paused(), "with nothing to confirm, Accept pauses");
    stage.shell.drag_seek(1.0, false);
    assert_eq!(stage.shell.player.preview, Some(2399.0));
}

#[test]
fn the_stick_scrubs_faster_the_further_it_goes() {
    let distance = |axis: f64| {
        let mut stage = playing(json!([]), 1000.0, 2400.0);
        idle(&mut stage);
        stage.shell.stick(axis);
        stage.run(1.0);
        assert_eq!(stage.shell.focus.zone, Zone::Seek);
        let preview = stage.shell.player.preview.unwrap();
        stage.shell.stick(0.0);
        stage.run(0.5);
        assert_eq!(stage.shell.player.preview, Some(preview));
        preview - 1000.0
    };
    let (slow, fast, back) = (distance(0.4), distance(1.0), distance(-1.0));
    assert!(slow > 4.0 && slow < 20.0, "{slow}");
    assert!(fast > 100.0 && (fast + back).abs() < 1e-6, "{fast} {back}");
}

#[test]
fn back_hides_the_overlay_before_asking_to_stop() {
    for was_paused in [false, true] {
        let mut stage = playing(json!([]), 1000.0, 2400.0);
        if was_paused {
            stage.press(Key::Extra);
        }
        assert!(stage.shell.player.controls);
        stage.press(Key::Back);
        assert!(!stage.shell.player.controls && stage.shell.popups.is_empty());
        stage.press(Key::Back);
        assert_eq!(stage.shell.dialog(), Some(Dialog::Stop { resume: !was_paused, mark_watched: false }));
        assert!(stage.shell.app.player.paused());
        stage.press(Key::Back);
        assert_eq!(stage.shell.app.player.paused(), was_paused);
        assert!(!stage.shell.player.controls, "the overlay stays hidden");
        stage.keys(&[Key::Back, Key::Down, Key::Accept]);
        assert_eq!(stage.shell.screen(), Screen::Home);
    }
}

#[test]
fn a_stream_that_loads_behind_the_question_waits() {
    let mut stage = Stage::home_with(|request| {
        let delay = if request.path().ends_with("PlaybackInfo") { 0.5 } else { 0.0 };
        Fixture { response: FakeNetwork::json(respond(request)), delay }
    });
    let item = stage.shell.app.shelves()[0].items[0].clone();
    for stop in [false, true] {
        stage.shell.app.play(&item, false, PlayOptions::default());
        stage.step();
        stage.keys(&[Key::Accept, Key::Right]);
        assert_eq!(stage.shell.player.preview, None);
        stage.keys(&[Key::Back, Key::Back]);
        assert!(matches!(stage.shell.dialog(), Some(Dialog::Stop { .. })));
        if stop {
            stage.keys(&[Key::Down, Key::Accept]);
            stage.run(1.0);
            assert!(!stage.shell.playing());
            assert_eq!(stage.shell.screen(), Screen::Home);
        } else {
            stage.run(1.0);
            stage.loaded();
            assert!(stage.shell.app.player.paused());
            stage.press(Key::Accept);
            assert!(!stage.shell.app.player.paused());
            stage.shell.app.stop_playback();
            stage.step();
        }
    }
}

#[test]
fn a_paused_video_describes_itself_after_a_while() {
    let mut stage = playing(json!([]), 1000.0, 2400.0);
    stage.press(Key::Extra);
    stage.run(9.0);
    assert!(stage.shell.player.controls && !stage.shell.player.pause_screen);
    stage.run(1.5);
    assert!(stage.shell.player.pause_screen && !stage.shell.player.controls);
    stage.press(Key::Down);
    assert!(!stage.shell.player.pause_screen && stage.shell.player.controls);
    stage.press(Key::Extra);
    stage.run(20.0);
    assert!(!stage.shell.player.pause_screen && !stage.shell.player.controls);
}

#[test]
fn track_and_quality_menus_change_the_stream() {
    let mut stage = playing(json!([]), 1000.0, 2400.0);
    let open = |stage: &mut Stage, control| {
        let index = stage.shell.controls().iter().position(|&shown| shown == control).unwrap();
        stage.shell.focus = at(Zone::Controls, 0, index);
        stage.press(Key::Accept);
    };
    open(&mut stage, Control::Audio);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Audio));
    stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert_eq!((stage.shell.app.options().audio, stage.shell.dialog()), (2, None));
    stage.loaded();
    open(&mut stage, Control::Subtitles);
    stage.keys(&[Key::Down, Key::Accept]);
    assert_eq!(stage.shell.app.options().subtitle, OFF);
    stage.loaded();
    open(&mut stage, Control::Quality);
    // Opens on the current choice, so confirming changes nothing.
    let before = requests(&stage, "/PlaybackInfo");
    stage.press(Key::Accept);
    assert_eq!(requests(&stage, "/PlaybackInfo"), before);
    open(&mut stage, Control::Quality);
    for _ in 0..20 {
        stage.press(Key::Down);
    }
    stage.press(Key::Accept);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Info));
    assert!(stage.shell.dialog_text().1.starts_with("Transcoding"));
}

#[test]
fn segments_offer_a_skip_button() {
    use SegmentKind::*;
    for (name, kind) in
        [("Intro", Intro), ("Outro", Outro), ("Recap", Recap), ("Preview", Preview), ("Commercial", Commercial)]
    {
        let mut stage = playing(json!([segment(name, 60.0, 120.0)]), 70.0, 2400.0);
        idle(&mut stage);
        assert_eq!(stage.shell.prompt(), Some(Prompt::Skip(kind)));
        assert_eq!(stage.shell.focus.zone, Zone::Prompt);
        stage.press(Key::Accept);
        assert_eq!((stage.shell.app.player.position(), stage.shell.prompt()), (120.0, None));
    }
}

#[test]
fn a_dismissed_skip_button_can_be_brought_back() {
    let mut stage = playing(json!([segment("Intro", 60.0, 120.0), segment("Recap", 130.0, 160.0)]), 70.0, 2400.0);
    idle(&mut stage);
    stage.press(Key::Back);
    assert_eq!((stage.shell.prompt(), stage.shell.dialog()), (None, None));
    stage.press(Key::Down);
    assert_eq!(stage.shell.focus.zone, Zone::Seek);
    stage.press(Key::Right);
    stage.press(Key::Up);
    assert_eq!((stage.shell.focus.zone, stage.shell.player.preview), (Zone::Prompt, None));
    stage.press(Key::Down);
    assert_eq!(stage.shell.focus.zone, Zone::Seek);

    // Dismissing lasts through a restart of the stream, but not into another segment.
    stage.keys(&[Key::Up, Key::Back]);
    stage.shell.app.set_quality(4_000_000);
    stage.run(0.1);
    stage.loaded();
    // The new stream starts at the old position, and counts from there.
    stage.at(5.0, 2400.0);
    assert_eq!((stage.shell.app.player.position(), stage.shell.prompt()), (75.0, None));
    stage.at(65.0, 2400.0);
    assert_eq!(stage.shell.prompt(), Some(Prompt::Skip(SegmentKind::Recap)));
}

#[test]
fn arrows_seek_past_a_focused_skip_button() {
    let mut stage = playing(json!([segment("Intro", 60.0, 120.0)]), 70.0, 2400.0);
    idle(&mut stage);
    assert_eq!(stage.shell.focus.zone, Zone::Prompt);
    stage.press(Key::Right);
    assert_eq!((stage.shell.focus.zone, stage.shell.player.preview), (Zone::Seek, Some(75.0)));
}

#[test]
fn next_episode_is_offered_from_the_right_moment() {
    let none = json!([]);
    let credits = |start: f64, end: f64| json!([segment("Outro", start, end)]);
    for (segments, length, start) in [
        (none, 120.0, 90.0),
        (credits(60.0, 120.0), 120.0, 60.0),
        (credits(60.0, 120.4), 120.0, 60.0),
        (credits(100.0, 120.0), 120.0, 100.0),
        // Something follows these credits.
        (credits(50.0, 80.0), 120.0, 90.0),
    ] {
        let mut stage = playing(segments, start - 1.0, length);
        idle(&mut stage);
        assert_ne!(stage.shell.prompt(), Some(Prompt::Next), "{start} of {length}");
        stage.at(start, length);
        assert_eq!(stage.shell.prompt(), Some(Prompt::Next), "{start} of {length}");
        stage.at(start - 5.0, length);
        assert_ne!(stage.shell.prompt(), Some(Prompt::Next), "{start} of {length}");
    }
}

#[test]
fn next_episode_prompt_answers() {
    let credits = || json!([segment("Outro", 60.0, 120.0)]);
    let mut stage = playing(credits(), 100.0, 120.0);
    idle(&mut stage);
    assert_eq!(stage.shell.focus, at(Zone::Prompt, 0, 0));
    stage.press(Key::Accept);
    assert_eq!(stage.shell.app.current_item().id, "s1e4");

    // Hiding the prompt does not cancel the next episode.
    let mut stage = playing(credits(), 100.0, 120.0);
    idle(&mut stage);
    stage.press(Key::Back);
    assert_eq!((stage.shell.prompt(), stage.shell.app.autoplay_next()), (None, true));
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.1);
    assert_eq!(stage.shell.app.current_item().id, "s1e4");

    // Stopping needs no confirmation this late.
    let mut stage = playing(credits(), 100.0, 120.0);
    idle(&mut stage);
    stage.keys(&[Key::Right, Key::Right, Key::Right]);
    assert_eq!(stage.shell.focus, at(Zone::Prompt, 0, 2));
    stage.press(Key::Accept);
    assert_eq!((stage.shell.screen(), stage.shell.dialog()), (Screen::Home, None));

    // Watching the credits does, and offers no other way to skip them.
    let mut stage = playing(credits(), 100.0, 120.0);
    idle(&mut stage);
    stage.keys(&[Key::Right, Key::Accept]);
    assert_eq!((stage.shell.prompt(), stage.shell.app.autoplay_next()), (None, false));
    assert!(!stage.shell.controls().contains(&Control::Next));
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.1);
    assert_eq!(stage.shell.screen(), Screen::Home);
}

#[test]
fn the_question_closes_when_the_next_episode_starts() {
    let mut stage = playing(json!([]), 100.0, 120.0);
    // The controls, then the credits screen, and then the video.
    stage.keys(&[Key::Back, Key::Back, Key::Back]);
    assert!(matches!(stage.shell.dialog(), Some(Dialog::Stop { .. })));
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.2);
    assert_eq!((stage.shell.app.current_item().id.as_str(), stage.shell.dialog()), ("s1e4", None));
    assert!(!stage.shell.app.player.paused());
}

#[test]
fn the_seek_bar_names_chapters_and_segments() {
    let segments = json!([segment("Intro", 0.0, 60.0), segment("Outro", 2300.0, 2400.0)]);
    let mut stage = playing(segments, 10.0, 2400.0);
    assert_eq!(stage.shell.seek_context(10.0), "Chapter 1 · Intro");
    assert_eq!(stage.shell.seek_context(400.0), "Chapter 2");
    assert_eq!(stage.shell.seek_context(2350.0), "Chapter 6 · Credits");
    assert_eq!(stage.shell.chapter_marks().len(), 5);
    stage.shell.app.cancel_next();
    // Final credits with nothing after them end the episode.
    stage.at(2350.0, 2400.0);
    stage.shell.app.skip_segment();
    stage.run(0.1);
    assert_eq!(stage.shell.screen(), Screen::Home);
}

#[test]
fn a_shrinking_list_keeps_a_valid_focus() {
    let few = Rc::new(Cell::new(false));
    let shrunk = few.clone();
    let mut stage = Stage::home_with(move |request| {
        let library = request.path().ends_with("/Users/user/Items") && request.param("SortBy") == "SortName";
        FakeNetwork::json(match library && shrunk.get() {
            true => items(vec![fixture::movie(0), episode(1, 1)]),
            false => respond(request),
        })
    });
    stage.keys(&[Key::NextTab, Key::Down, Key::Down]);
    few.set(true);
    stage.shell.app.set_filter(FILTERS[1]);
    stage.run(0.2);
    assert_eq!(stage.shell.focus.zone, Zone::Grid);
    assert!(stage.shell.focused_item().is_some());
}

#[test]
fn focus_survives_layouts_and_sessions_that_lose_its_place() {
    // A large interface scale leaves no room for the buttons above the shelves.
    let mut stage = Stage::home();
    stage.press(Key::Up);
    assert_eq!(stage.shell.focus.zone, Zone::Lead);
    stage.press(Key::Settings);
    stage.shell.size = (853.0, 533.0);
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.focus), (Screen::Home, at(Zone::Row, 0, 0)));

    // The session expires while Settings, opened from the top bar, is on screen.
    let mut stage = Stage::home();
    stage.keys(&[Key::Up, Key::Up, Key::Settings]);
    assert_eq!(stage.shell.screen(), Screen::Settings);
    stage.shell.app.logout();
    stage.press(Key::Back);
    assert_eq!((stage.shell.screen(), stage.shell.field()), (Screen::SignIn, Some(Field::Server)));
}

#[test]
fn a_letter_without_titles_still_leads_back_to_the_alphabet() {
    let mut stage = Stage::home_with(|request| {
        FakeNetwork::json(match request.param("NameStartsWith").is_empty() {
            true => respond(request),
            false => items(Vec::new()),
        })
    });
    stage.press(Key::NextTab);
    let q = LETTERS.find('Q').unwrap();
    for way_back in [&[Key::Down][..], &[Key::Right; FILTERS.len() + 1]] {
        stage.shell.focus = at(Zone::Letters, 0, q);
        stage.press(Key::Accept);
        assert_eq!((stage.shell.app.letter(), stage.shell.grid().len()), (Some('Q'), 0));
        stage.press(Key::Left);
        assert_eq!(stage.shell.focus, at(Zone::Tools, 0, 0));
        stage.keys(way_back);
        assert_eq!(stage.shell.focus, at(Zone::Letters, 0, q));
        stage.press(Key::Accept);
        assert_eq!((stage.shell.app.letter(), stage.shell.grid().is_empty()), (None, false));
    }
}

#[test]
fn a_flick_of_the_stick_starts_scrubbing_without_a_jump() {
    let mut stage = playing(json!([]), 1000.0, 2400.0);
    idle(&mut stage);
    let mut mapper = Mapper::default();
    pad(&mut mapper, &mut stage.shell, PadEvent::StickX(32767), stage.now, true);
    assert_eq!((stage.shell.focus.zone, stage.shell.player.preview), (Zone::Seek, Some(1000.0)));
    // Elsewhere the stick is an arrow key.
    let mut stage = Stage::home();
    pad(&mut mapper, &mut stage.shell, PadEvent::StickX(0), stage.now, true);
    pad(&mut mapper, &mut stage.shell, PadEvent::StickX(32767), stage.now, true);
    assert_eq!(stage.shell.focus, at(Zone::Row, 0, 1));
}

#[test]
fn a_click_on_an_outdated_menu_is_ignored() {
    let mut stage = playing(json!([]), 1000.0, 2400.0);
    stage.shell.open_dialog(Dialog::Audio);
    stage.shell.click(Zone::Menu, 0, 40);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Audio));
}

#[test]
fn the_credits_screen_waits_for_the_controls_to_hide() {
    let mut stage = playing(json!([]), 2380.0, 2400.0);
    assert!(stage.shell.player.controls && !stage.shell.credits_screen());
    idle(&mut stage);
    assert!(stage.shell.credits_screen());
    assert_eq!(stage.shell.focus, at(Zone::Prompt, 0, 0));
    // Down leads back to the timeline and the whole picture, and Up returns.
    stage.press(Key::Down);
    assert_eq!((stage.shell.focus.zone, stage.shell.credits_screen()), (Zone::Seek, false));
    stage.press(Key::Up);
    assert_eq!((stage.shell.focus, stage.shell.credits_screen()), (at(Zone::Prompt, 0, 0), true));
    // Dismissing it lasts until Up asks for it again.
    stage.press(Key::Back);
    idle(&mut stage);
    assert_eq!((stage.shell.prompt(), stage.shell.app.autoplay_next()), (None, true));
    stage.keys(&[Key::Down, Key::Up]);
    assert!(stage.shell.credits_screen());
}

#[test]
fn the_credits_screen_stays_while_paused_or_pointed_at() {
    let mut stage = playing(json!([]), 2380.0, 2400.0);
    idle(&mut stage);
    stage.press(Key::Right);
    stage.press(Key::Extra);
    stage.run(15.0);
    assert!(stage.shell.app.player.paused());
    stage.shell.pointer_moved();
    stage.shell.click_away();
    stage.run(0.1);
    assert!(stage.shell.app.player.paused() && stage.shell.credits_screen());
    assert!(!stage.shell.player.controls && !stage.shell.player.pause_screen);
    assert_eq!(stage.shell.focus, at(Zone::Prompt, 0, 1));
    stage.press(Key::Extra);
    stage.run(0.1);
    assert!(!stage.shell.app.player.paused() && stage.shell.credits_screen());
    // Media info opens and closes on top of it.
    stage.press(Key::Info);
    assert_eq!(stage.shell.popups.len(), 1);
    stage.press(Key::Back);
    assert!(stage.shell.popups.is_empty() && stage.shell.credits_screen());
    // A click on the picture means the same as the button.
    stage.shell.click(Zone::Prompt, 0, 1);
    assert_eq!((stage.shell.prompt(), stage.shell.app.autoplay_next()), (None, false));
}

#[test]
fn home_takes_the_focus_back_when_playback_ends() {
    let mut stage = Stage::home_with(|request| {
        let delay = if request.path().ends_with("/Resume") { 0.2 } else { 0.1 };
        Fixture { response: FakeNetwork::json(respond(request)), delay }
    });
    stage.run(1.0);
    let film = stage.shell.app.shelves()[0].items[1].clone();
    stage.shell.app.play(&film, false, PlayOptions::default());
    stage.run(0.3);
    stage.loaded();
    stage.mpv.push(Event::EndOfFile { failed: false });
    stage.run(0.05);
    assert_eq!((stage.shell.screen(), stage.shell.focus.zone), (Screen::Home, Zone::Top));
    stage.run(1.0);
    assert_eq!(stage.shell.focus.zone, Zone::Row);
}

#[test]
fn focus_stays_on_its_shelf_when_one_above_turns_out_empty() {
    let mut stage = Stage::home_with(|request| {
        let resume = request.path().ends_with("/Resume");
        let value = if resume { items(Vec::new()) } else { respond(request) };
        Fixture { response: FakeNetwork::json(value), delay: if resume { 1.0 } else { 0.0 } }
    });
    stage.run(0.2);
    stage.press(Key::Down);
    let title = |stage: &Stage| stage.shell.home_rows()[stage.shell.focus.row].1.title.clone();
    let (rows, before) = (stage.shell.home_rows().len(), title(&stage));
    assert!(stage.shell.focus.row > 0);
    stage.run(1.5);
    assert_eq!((stage.shell.home_rows().len(), title(&stage)), (rows - 1, before));
}

#[test]
fn an_interrupted_drag_changes_nothing() {
    let mut stage = playing(json!([]), 1000.0, 2400.0);
    stage.shell.drag_seek(0.25, false);
    assert_eq!(stage.shell.player.preview, Some(600.0));
    stage.shell.cancel_drag();
    assert_eq!((stage.shell.player.preview, stage.shell.app.player.position()), (None, 1000.0));
}

#[test]
fn media_info_is_available_before_playing() {
    let mut stage = Stage::home();
    stage.press(Key::Accept);
    stage.shell.focus = action(&stage, Action::Options);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.dialog_text().1, "MKV", "only a summary");
    let info = stage.shell.menu_items().iter().position(|item| item.label == "Media info").unwrap();
    stage.keys(&vec![Key::Down; info]);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Info));
    assert!(stage.shell.dialog_text().1.contains("Audio: Commentary"));
    stage.press(Key::Back);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Options));
}

#[test]
fn updates_prompt_skip_install_and_restart() {
    use crate::shell::{UpdateOffer, UpdateProgress};

    let mut stage = Stage::home();
    // Automatic check finds a release and opens the update dialog.
    let offer = UpdateOffer { version: "0.2.0".into(), notes: "New features.".into() };
    stage.shell.update_checked(false, Some(offer.clone()), None);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Update));
    assert!(stage.shell.dialog_text().0.contains("0.2.0"));
    assert!(stage.shell.dialog_text().1.contains("New features."));

    // Choosing "Skip this version" saves it and suppresses future automatic prompts for that version.
    stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert_eq!(stage.shell.dialog(), None);
    assert_eq!(stage.shell.app.settings.skipped_update(), "0.2.0");
    stage.shell.update_checked(false, Some(offer.clone()), None);
    assert_eq!(stage.shell.dialog(), None);

    // Manual check still surfaces the skipped release.
    stage.shell.update_checked(true, Some(offer), None);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Update));
    // Choosing "Install update" emits InstallUpdate and marks progress.
    stage.press(Key::Accept);
    assert_eq!(stage.shell.effects(), [Effect::InstallUpdate]);
    assert_eq!(stage.shell.update_progress, UpdateProgress::Downloading("0.2.0".into()));

    // Once installed, prompts to restart.
    stage.shell.update_installed("0.2.0".into(), None);
    assert_eq!(stage.shell.dialog(), Some(Dialog::UpdateReady));
    stage.press(Key::Accept);
    assert_eq!(stage.shell.effects(), [Effect::Restart]);
}

#[test]
fn steam_prompt_respects_dont_show_again_and_triggers_install() {
    let mut stage = Stage::with_settings(
        |request| FakeNetwork::json(respond(request)),
        |settings| {
            settings.put("accessToken", "token");
            settings.put("userId", "user");
        },
    );
    stage.shell.configure_steam(true, false);
    stage.shell.app.start();
    stage.run(0.2);

    // Home loaded with Steam detected -> prompts to add to Steam.
    assert_eq!(stage.shell.screen(), Screen::Home);
    assert_eq!(stage.shell.dialog(), Some(Dialog::SteamPrompt));
    assert!(!stage.shell.media_artwork_urls().is_empty());

    // Choosing "Don't show again" persists preference and closes the dialog.
    stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert_eq!(stage.shell.dialog(), None);
    assert!(stage.shell.app.settings.steam_prompt_dismissed());

    // Even if user dismissed the prompt, Settings still offers Add to Steam.
    stage.press(Key::Settings);
    let steam_row = stage.shell.settings().iter().position(|&s| s == Setting::Steam).unwrap();
    stage.shell.focus = at(Zone::Settings, 0, steam_row);
    stage.press(Key::Accept);
    assert_eq!(stage.shell.effects(), [Effect::InstallSteam]);
    assert!(stage.shell.steam_installing);

    stage.shell.steam_finished(Ok("Added to Steam.".into()));
    assert!(!stage.shell.steam_installing);
    assert!(stage.shell.steam_installed);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Message));
}

#[test]
fn onboarding_walks_fresh_users_through_language_prefs_and_controls() {
    let mut stage = Stage::with_settings(
        |request| FakeNetwork::json(respond(request)),
        |settings| {
            // Fresh install: no saved server or session yet.
            settings.put("server", "");
        },
    );
    stage.step();
    assert_eq!((stage.shell.screen(), stage.shell.onboarding_step), (Screen::Onboarding, 0));
    assert_eq!(stage.shell.focus, at(Zone::Onboarding, 0, 0));

    // Change language right on step 0: auto -> en -> th.
    stage.keys(&[Key::Right, Key::Right]);
    assert_eq!(stage.shell.app.settings.language(), "th");
    assert_eq!(stage.shell.onboarding_items()[1].label, "ดำเนินการต่อ");

    // Continue to step 1 (Display & playback).
    stage.keys(&[Key::Down, Key::Accept]);
    assert_eq!((stage.shell.screen(), stage.shell.onboarding_step), (Screen::Onboarding, 1));
    // Toggle Smart track switching (index 2).
    stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert!(!stage.shell.app.settings.smart_tracks());
    stage.press(Key::Accept);
    assert!(stage.shell.app.settings.smart_tracks());

    // Continue to step 2 (Controls), then Back returns to step 1, then forward again to finish.
    stage.keys(&[Key::Down, Key::Accept]);
    assert_eq!((stage.shell.screen(), stage.shell.onboarding_step), (Screen::Onboarding, 2));
    stage.press(Key::Back);
    assert_eq!(stage.shell.onboarding_step, 1);
    stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Accept]);
    assert_eq!(stage.shell.onboarding_step, 2);

    // Get started completes onboarding and transitions to SignIn.
    stage.press(Key::Accept);
    assert!(stage.shell.app.settings.onboarding_completed());
    assert_eq!(stage.shell.screen(), Screen::SignIn);

    // Skipping on step 0 also goes straight to SignIn.
    let mut skip_stage = Stage::with_settings(
        |request| FakeNetwork::json(respond(request)),
        |settings| {
            settings.put("server", "");
        },
    );
    skip_stage.step();
    assert_eq!(skip_stage.shell.screen(), Screen::Onboarding);
    skip_stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert!(skip_stage.shell.app.settings.onboarding_completed());
    assert_eq!(skip_stage.shell.screen(), Screen::SignIn);
}

#[test]
fn language_setting_switches_interface_text() {
    let mut stage = Stage::home();
    assert_eq!(stage.shell.tabs()[0], "Home");
    stage.press(Key::Settings);
    let lang_row = stage.shell.settings().iter().position(|&s| s == Setting::Language).unwrap();
    stage.shell.focus = at(Zone::Settings, 0, lang_row);
    // auto -> en -> th
    stage.keys(&[Key::Right, Key::Right]);
    assert_eq!(stage.shell.app.settings.language(), "th");
    assert_eq!(stage.shell.tabs()[0], "หน้าแรก");
    assert_eq!(stage.shell.setting_item(Setting::Language).label, "ภาษา");
    assert_eq!(stage.shell.setting_item(Setting::Language).value, "ไทย");
    // th -> ja
    stage.press(Key::Right);
    assert_eq!(stage.shell.app.settings.language(), "ja");
    assert_eq!(stage.shell.tabs()[0], "ホーム");
    assert_eq!(stage.shell.setting_item(Setting::Language).label, "言語");
}

#[test]
fn stats_for_nerds_toggles_via_key_and_quality_menu() {
    let mut stage = playing(json!([]), 120.0, 2400.0);
    assert!(!stage.shell.player.stats);
    stage.press(Key::Stats);
    assert!(stage.shell.player.stats);
    stage.press(Key::Stats);
    assert!(!stage.shell.player.stats);

    // Also reachable from the controller-friendly Quality menu.
    stage.shell.open_dialog(Dialog::Quality);
    let idx = stage.shell.menu_items().iter().position(|item| item.label == "Stats for nerds").unwrap();
    stage.shell.popups.last_mut().unwrap().index = idx;
    stage.press(Key::Accept);
    assert!(stage.shell.player.stats);
    assert_eq!(stage.shell.dialog(), Some(Dialog::Quality));

    // Live mpv telemetry populates player stats.
    for event in [
        Event::VideoCodec("hevc".into()),
        Event::VideoWidth(1920),
        Event::VideoHeight(1080),
        Event::HwdecCurrent("vaapi".into()),
        Event::ContainerFps(23.976),
        Event::EstimatedFps(23.98),
        Event::VideoBitrate(8_500_000.0),
        Event::DroppedVo(2),
        Event::DroppedDecoder(1),
        Event::AvSync(0.0012),
        Event::CacheState { complete: false, fw_bytes: 16 * 1024 * 1024 },
    ] {
        stage.mpv.push(event);
    }
    stage.run(0.05);
    let stats = stage.shell.app.player.stats();
    assert_eq!((stats.video_codec.as_str(), stats.video_width, stats.video_height), ("hevc", 1920, 1080));
    assert_eq!((stats.hwdec_current.as_str(), stats.dropped_vo, stats.dropped_decoder), ("vaapi", 2, 1));
    assert_eq!(stats.cache_bytes, 16 * 1024 * 1024);
}

#[test]
fn steam_prompt_is_skipped_when_dismissed_or_already_installed() {
    for (dismissed, installed) in [(true, false), (false, true)] {
        let mut stage = Stage::with_settings(
            |request| FakeNetwork::json(respond(request)),
            |settings| {
                settings.put("accessToken", "token");
                settings.put("userId", "user");
                settings.set_steam_prompt_dismissed(dismissed);
            },
        );
        stage.shell.configure_steam(true, installed);
        stage.shell.app.start();
        stage.run(0.2);
        assert_eq!(stage.shell.screen(), Screen::Home);
        assert_eq!(stage.shell.dialog(), None);
    }
}

#[test]
fn stop_dialog_offers_mark_watched_only_in_outro_and_preview() {
    // Normal playback and Intro offer only Keep playing / Stop.
    for (segments, pos) in [(json!([]), 1000.0), (json!([segment("Intro", 60.0, 120.0)]), 90.0)] {
        let mut stage = playing(segments, pos, 2400.0);
        while !matches!(stage.shell.dialog(), Some(Dialog::Stop { .. })) {
            stage.press(Key::Back);
        }
        assert!(matches!(stage.shell.dialog(), Some(Dialog::Stop { mark_watched: false, .. })));
        let labels: Vec<String> = stage.shell.menu_items().into_iter().map(|m| m.label.to_string()).collect();
        assert_eq!(labels, ["Keep playing", "Stop"]);
    }

    // Outro and Preview segments offer "Stop and mark watched".
    for kind in ["Outro", "Preview"] {
        let mut stage = playing(json!([segment(kind, 1800.0, 2000.0)]), 1900.0, 2400.0);
        // Dismiss controls, then dismiss Skip prompt (if visible), then open Stop dialog.
        while !matches!(stage.shell.dialog(), Some(Dialog::Stop { .. })) {
            stage.press(Key::Back);
        }
        assert!(matches!(stage.shell.dialog(), Some(Dialog::Stop { mark_watched: true, .. })), "{kind}");
        let labels: Vec<String> = stage.shell.menu_items().into_iter().map(|m| m.label.to_string()).collect();
        assert_eq!(labels, ["Keep playing", "Stop and mark watched", "Stop"]);

        // Choosing "Stop and mark watched" stops playback, removes the episode from Continue watching
        // immediately, and marks it watched on Jellyfin strictly after Playing/Stopped.
        stage.press(Key::Down);
        stage.shell.key(Key::Accept, false);
        assert!(!stage.shell.playing());
        assert!(
            !stage.shell.app.shelves()[0].items.iter().any(|item| item.id == "s1e3"),
            "episode should leave Continue watching immediately for {kind}"
        );
        stage.step();
        let requests = stage.network.requests();
        let stopped_idx = requests.iter().position(|r| r.path().ends_with("Sessions/Playing/Stopped")).unwrap();
        let played_idx = requests.iter().position(|r| r.path().ends_with("/PlayedItems/s1e3")).unwrap();
        assert!(played_idx > stopped_idx, "PlayedItems must be ordered after Playing/Stopped");
        assert!(requests[played_idx].ordered, "PlayedItems must use the ordered lane");
    }

    // Choosing plain "Stop" (index 2) during Outro/Preview does NOT send PlayedItems.
    let mut stage = playing(json!([segment("Outro", 1800.0, 2000.0)]), 1900.0, 2400.0);
    while !matches!(stage.shell.dialog(), Some(Dialog::Stop { .. })) {
        stage.press(Key::Back);
    }
    stage.keys(&[Key::Down, Key::Down, Key::Accept]);
    assert!(!stage.shell.playing());
    assert!(
        !stage.network.requests().iter().any(|r| r.path().contains("/PlayedItems/")),
        "plain Stop should not mark watched"
    );
}
