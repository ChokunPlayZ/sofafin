//! Text shown to people: durations, facts about a title, and stream choices.

use crate::i18n::{self, Language};
use crate::model::{Item, Source, Track};
use crate::playback::{AUTOMATIC, OFF};

/// "2 h 5 min", "45 min", or nothing when unknown.
pub fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as i64;
    match (minutes / 60, minutes % 60) {
        (0, 0) => String::new(),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// "38 min left" for a partly watched title.
pub fn remaining(item: &Item) -> String {
    remaining_localized(item, Language::En)
}

pub fn remaining_localized(item: &Item, lang: Language) -> String {
    if item.progress <= 0.0 || item.progress >= 1.0 {
        return String::new();
    }
    let left = duration((item.runtime * (1.0 - item.progress)).max(60.0));
    if left.is_empty() { left } else { format!("{left} {}", i18n::strings(lang).left_word) }
}

/// "24:10" or "1:02:03".
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as i64;
    let (hours, minutes, seconds) = (s / 3600, s / 60 % 60, s % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

pub fn transfer_rate(bytes: i64) -> String {
    match bytes {
        1_000_000.. => format!("{:.1} MB/s", bytes as f64 / 1e6),
        1_000.. => format!("{} kB/s", bytes / 1000),
        _ => format!("{} B/s", bytes.max(0)),
    }
}

pub fn join<const N: usize>(parts: [String; N]) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// The line under a title: year, length, rating, and genres.
pub fn facts(item: &Item) -> String {
    let stars = if item.community_rating > 0.0 { format!("★ {:.1}", item.community_rating) } else { String::new() };
    join([
        if item.is_episode() { item.episode_code() } else { item.year.map(|y| y.to_string()).unwrap_or_default() },
        duration(item.runtime),
        item.rating.clone(),
        stars,
        item.genres.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
    ])
}

/// Heading and detail for the player and the next-episode prompt.
pub fn playing(item: &Item) -> (String, String) {
    if item.is_episode() && !item.series_name.is_empty() {
        (item.series_name.clone(), join([item.episode_code(), item.title.clone()]))
    } else {
        (item.title.clone(), item.year.map(|year| year.to_string()).unwrap_or_default())
    }
}

/// "4. Low Water"
pub fn numbered(item: &Item) -> String {
    match item.episode_number {
        Some(number) => format!("{number}. {}", item.title),
        None => item.title.clone(),
    }
}

pub fn quality(value: i64) -> String {
    quality_localized(value, Language::En)
}

pub fn quality_localized(value: i64, lang: Language) -> String {
    let tr = i18n::strings(lang);
    match value {
        0 => tr.automatic.into(),
        ..0 => tr.original.into(),
        bitrate => format!("{} Mbps", bitrate / 1_000_000),
    }
}

/// The choices for an audio or subtitle menu, as (stream index, label).
/// `playing` is the track mpv reports, when something is playing.
pub fn track_choices(source: &Source, subtitles: bool, playing: &str) -> Vec<(i64, String)> {
    track_choices_localized(source, subtitles, playing, Language::En)
}

pub fn track_choices_localized(source: &Source, subtitles: bool, playing: &str, lang: Language) -> Vec<(i64, String)> {
    let tr = i18n::strings(lang);
    let (tracks, default) =
        if subtitles { (&source.subtitles, source.default_subtitle) } else { (&source.audio, source.default_audio) };
    let label = |track: &Track| track.label.clone();
    let automatic = match tracks.iter().find(|track| track.index == default) {
        Some(track) => label(track),
        None if default == OFF || (subtitles && tracks.is_empty()) => tr.off.into(),
        None if !playing.is_empty() && playing != "Auto" => playing.into(),
        None => tracks.first().filter(|_| !subtitles).map_or(tr.server_preference.into(), label),
    };
    let mut choices = vec![(AUTOMATIC, format!("{} · {automatic}", tr.automatic))];
    if subtitles {
        choices.push((OFF, tr.off.into()));
    }
    choices.extend(tracks.iter().map(|track| (track.index, track.label.clone())));
    choices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_times() {
        assert_eq!([0.0, 59.0, 2700.0, 7200.0, 7500.0].map(duration), ["", "1 min", "45 min", "2 h", "2 h 5 min"]);
        assert_eq!([0.0, 1450.9, 3723.0, -4.0].map(clock), ["0:00", "24:10", "1:02:03", "0:00"]);
        assert_eq!([12, 45_000, 2_340_000].map(transfer_rate), ["12 B/s", "45 kB/s", "2.3 MB/s"]);
        let mut item = Item { runtime: 7200.0, ..Item::default() };
        assert_eq!(remaining(&item), "");
        item.progress = 0.5;
        assert_eq!(remaining(&item), "1 h left");
        item.progress = 0.9999;
        assert_eq!(remaining(&item), "1 min left");
    }

    #[test]
    fn missing_facts_leave_no_gaps() {
        assert_eq!(facts(&Item::default()), "");
        let item = Item { year: Some(2025), runtime: 5400.0, community_rating: 8.25, ..Item::default() };
        assert_eq!(facts(&item), "2025  ·  1 h 30 min  ·  ★ 8.2");
        let episode = Item {
            kind: "Episode".into(),
            title: "Low Water".into(),
            series_name: "Salt Meridian".into(),
            season_number: Some(2),
            episode_number: Some(4),
            ..Item::default()
        };
        assert_eq!(playing(&episode), ("Salt Meridian".into(), "S2 E4  ·  Low Water".into()));
        let unnumbered = Item { season_number: None, ..episode };
        assert_eq!(playing(&unnumbered).1, "Low Water");
    }

    #[test]
    fn automatic_choice_names_what_it_means() {
        let track = |index, label: &str| Track { index, label: label.into(), ..Track::default() };
        let source = Source {
            audio: vec![track(1, "English"), track(2, "Thai")],
            subtitles: vec![track(3, "English")],
            default_audio: 2,
            ..Source::default()
        };
        let audio = track_choices(&source, false, "");
        assert_eq!(audio[0], (AUTOMATIC, "Automatic · Thai".into()));
        assert_eq!(audio.len(), 3);
        let subtitles = track_choices(&source, true, "");
        assert_eq!(subtitles[0].1, "Automatic · Off");
        assert_eq!(subtitles[1], (OFF, "Off".into()));
        assert_eq!(track_choices(&Source::default(), false, "").len(), 1);
        assert_eq!(track_choices(&Source::default(), false, "JPN")[0].1, "Automatic · JPN");
    }
}
