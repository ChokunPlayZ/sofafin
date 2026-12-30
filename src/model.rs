//! Typed views of the Jellyfin metadata used by the interface.

use crate::playback::{self, AUTOMATIC, OFF, TICKS, flag, integer, list, number, text};
use serde_json::Value;
use url::Url;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub index: i64,
    pub label: String,
    pub language: String,
    pub title: String,
    pub codec: String,
    pub default: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    pub external: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chapter {
    pub name: String,
    pub ticks: f64,
    pub art: Artwork,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub name: String,
    pub role: String,
    pub portrait: Artwork,
}

/// One playable version of a title.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
    pub default_audio: i64,
    pub default_subtitle: i64,
    pub media_info: String,
}

impl Source {
    pub fn new(source: &Value) -> Source {
        Source {
            id: text(source, "Id").to_string(),
            name: source["Name"].as_str().unwrap_or("Original").to_string(),
            audio: playback::tracks(source, "Audio"),
            subtitles: playback::tracks(source, "Subtitle"),
            default_audio: integer(source, "DefaultAudioStreamIndex").unwrap_or(AUTOMATIC),
            default_subtitle: integer(source, "DefaultSubtitleStreamIndex").unwrap_or(OFF),
            media_info: playback::media_info(source),
        }
    }
}

impl Default for Source {
    fn default() -> Source {
        Source::new(&Value::Null)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Artwork {
    pub url: String,
    pub blur_hash: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub year: Option<i64>,
    pub kind: String,
    pub overview: String,
    /// Seconds.
    pub runtime: f64,
    pub position_ticks: f64,
    pub progress: f64,
    pub poster: Artwork,
    pub image_aspect: f64,
    pub backdrop: Artwork,
    /// The title drawn as a graphic. An episode has that of its series.
    pub logo: Artwork,
    pub series_id: String,
    pub series_name: String,
    pub season_id: String,
    pub season_name: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub collection_type: String,
    pub sources: Vec<Source>,
    pub trickplay: Value,
    pub played: bool,
    pub favorite: bool,
    pub rating: String,
    pub community_rating: f64,
    pub genres: Vec<String>,
    pub people: Vec<Person>,
    pub chapters: Vec<Chapter>,
    pub tagline: String,
    pub playable: bool,
    pub folder: bool,
}

impl Item {
    /// A placeholder that opens a series before its metadata has loaded.
    pub fn series(id: &str, title: &str) -> Item {
        Item { id: id.into(), title: title.into(), kind: "Series".into(), folder: true, ..Item::default() }
    }

    pub fn is_series(&self) -> bool {
        self.kind == "Series"
    }
    pub fn is_episode(&self) -> bool {
        self.kind == "Episode"
    }

    /// "S1 E2", when both numbers are known.
    pub fn episode_code(&self) -> String {
        match (self.season_number, self.episode_number) {
            (Some(season), Some(episode)) => format!("S{season} E{episode}"),
            _ => String::new(),
        }
    }

    pub fn set_position(&mut self, ticks: f64) {
        self.position_ticks = ticks;
        self.progress = progress(ticks, self.runtime * TICKS);
    }

    pub fn from_json(o: &Value, images: &ImageUrls) -> Item {
        let data = &o["UserData"];
        let ticks = number(o, "RunTimeTicks");
        let position = number(data, "PlaybackPositionTicks");
        let kind = text(o, "Type").to_string();
        let id = text(o, "Id").to_string();
        let series_name = text(o, "SeriesName").to_string();
        let (season_number, episode_number) = (integer(o, "ParentIndexNumber"), integer(o, "IndexNumber"));

        // Jellyfin calls a series or season played when nothing in it is unplayed, even if it
        // has no episodes at all.
        let empty = integer(o, "RecursiveItemCount") == Some(0);

        let tag = |name: &str| text(&o["ImageTags"], name);
        let hash = |kind: &str, tag: &str| o["ImageBlurHashes"][kind][tag].as_str().unwrap_or("").to_string();
        let fallback_aspect = if kind == "Episode" { 16.0 / 9.0 } else { 2.0 / 3.0 };
        let mut aspect = o["PrimaryImageAspectRatio"].as_f64().unwrap_or(fallback_aspect);
        let mut poster = (id.as_str(), "Primary", tag("Primary"));
        if poster.2.is_empty() && !tag("Thumb").is_empty() {
            poster = (&id, "Thumb", tag("Thumb"));
            aspect = 16.0 / 9.0;
        }
        if poster.2.is_empty() {
            poster = (text(o, "SeriesId"), "Primary", text(o, "SeriesPrimaryImageTag"));
            aspect = 2.0 / 3.0;
        }
        if poster.2.is_empty() {
            poster = (text(o, "ParentPrimaryImageItemId"), "Primary", text(o, "ParentPrimaryImageTag"));
        }
        let first = |key: &str| list(o, key).first().and_then(Value::as_str).unwrap_or("");
        let mut backdrop = (id.as_str(), "Backdrop", first("BackdropImageTags"));
        if backdrop.2.is_empty() {
            backdrop = (text(o, "ParentBackdropItemId"), "Backdrop", first("ParentBackdropImageTags"));
        }
        if backdrop.2.is_empty() {
            backdrop = (&id, "Thumb", tag("Thumb"));
            if backdrop.2.is_empty() && kind == "Episode" && aspect > 1.0 && poster.0 == id {
                backdrop = poster;
            }
        }
        if backdrop.2.is_empty() {
            backdrop = (text(o, "ParentThumbItemId"), "Thumb", text(o, "ParentThumbImageTag"));
        }
        let mut logo = (id.as_str(), tag("Logo"));
        if logo.1.is_empty() && kind == "Episode" {
            logo = (text(o, "ParentLogoItemId"), text(o, "ParentLogoImageTag"));
        }
        let artwork = |(id, kind, tag): (&str, &str, &str), width: u32| Artwork {
            url: images.item(id, if kind == "Backdrop" { "Backdrop/0" } else { kind }, tag, width),
            blur_hash: hash(kind, tag),
        };

        let mut sources: Vec<Source> = list(o, "MediaSources").iter().map(Source::new).collect();
        if sources.is_empty() && !list(o, "MediaStreams").is_empty() {
            sources.push(Source::new(o));
        }
        let person = |p: &Value| Person {
            name: text(p, "Name").to_string(),
            role: p["Role"].as_str().filter(|role| !role.is_empty()).unwrap_or(text(p, "Type")).to_string(),
            portrait: Artwork {
                url: images.item(text(p, "Id"), "Primary", text(p, "PrimaryImageTag"), 264),
                blur_hash: p["ImageBlurHashes"]["Primary"][text(p, "PrimaryImageTag")]
                    .as_str()
                    .unwrap_or("")
                    .to_string(),
            },
        };
        Item {
            title: text(o, "Name").to_string(),
            year: integer(o, "ProductionYear").filter(|&year| year > 0),
            overview: clean_overview(text(o, "Overview")),
            runtime: ticks / TICKS,
            position_ticks: position,
            progress: progress(position, ticks),
            poster: artwork(poster, if aspect > 1.0 { 1280 } else { 640 }),
            image_aspect: aspect,
            backdrop: artwork(backdrop, 1920),
            // Without a placeholder: the name is shown until the logo has loaded.
            logo: Artwork { url: images.item(logo.0, "Logo", logo.1, 640), blur_hash: String::new() },
            series_id: text(o, "SeriesId").to_string(),
            series_name,
            season_id: text(o, "SeasonId").to_string(),
            season_name: text(o, "SeasonName").to_string(),
            season_number,
            episode_number,
            collection_type: text(o, "CollectionType").to_string(),
            sources,
            trickplay: o["Trickplay"].clone(),
            played: flag(data, "Played") && !empty,
            favorite: flag(data, "IsFavorite"),
            rating: text(o, "OfficialRating").to_string(),
            community_rating: number(o, "CommunityRating"),
            genres: list(o, "Genres").iter().filter_map(Value::as_str).map(String::from).collect(),
            people: list(o, "People").iter().map(person).collect(),
            chapters: chapters(o, images),
            tagline: first("Taglines").to_string(),
            playable: ["Movie", "Episode", "Video", "MusicVideo"].contains(&kind.as_str()),
            folder: flag(o, "IsFolder") || ["Series", "Season", "CollectionFolder", "BoxSet"].contains(&kind.as_str()),
            id: id.clone(),
            kind: kind.clone(),
        }
    }
}

pub fn chapters(item: &Value, images: &ImageUrls) -> Vec<Chapter> {
    let chapter = |(index, c): (usize, &Value)| {
        let ticks = c["StartPositionTicks"].as_f64().filter(|&ticks| ticks >= 0.0)?;
        let url = images.item(text(item, "Id"), &format!("Chapter/{index}"), text(c, "ImageTag"), 640);
        Some(Chapter { name: text(c, "Name").to_string(), ticks, art: Artwork { url, blur_hash: String::new() } })
    };
    list(item, "Chapters").iter().enumerate().filter_map(chapter).collect()
}

fn progress(position: f64, total: f64) -> f64 {
    if total > 0.0 { (position / total).clamp(0.0, 1.0) } else { 0.0 }
}

/// Builds authenticated image URLs.
pub struct ImageUrls<'a> {
    pub server: Option<&'a Url>,
    pub token: &'a str,
}

impl ImageUrls<'_> {
    pub fn item(&self, id: &str, kind: &str, tag: &str, width: u32) -> String {
        self.build(id, tag, &format!("Items/{}/Images/{kind}", playback::encode(id)), width, true)
    }
    pub fn user(&self, id: &str, tag: &str) -> String {
        self.build(id, tag, &format!("Users/{}/Images/Primary", playback::encode(id)), 96, false)
    }
    fn build(&self, id: &str, tag: &str, path: &str, width: u32, quality: bool) -> String {
        let Some(server) = self.server.filter(|_| !id.is_empty() && !tag.is_empty()) else { return String::new() };
        let mut url = playback::endpoint(server, path);
        url.query_pairs_mut().append_pair("tag", tag).append_pair("maxWidth", &width.to_string());
        if quality {
            url.query_pairs_mut().append_pair("quality", "85");
        }
        url.query_pairs_mut().append_pair("api_key", self.token);
        url.into()
    }
}

/// Choices made for one title.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayOptions {
    /// 0 follows the global mode, -1 requires the original, otherwise bits per second.
    pub quality: i64,
    pub audio: i64,
    pub subtitle: i64,
    pub source_id: String,
}

impl Default for PlayOptions {
    fn default() -> PlayOptions {
        PlayOptions { quality: 0, audio: AUTOMATIC, subtitle: AUTOMATIC, source_id: String::new() }
    }
}

/// Turns HTML line breaks and common entities in Jellyfin overviews into plain text.
pub fn clean_overview(raw: &str) -> String {
    if raw.is_empty() {
        return String::new();
    }
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut rest = normalized.as_str();
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            out.push_str(&rest[lt..]);
            rest = "";
            break;
        };
        let raw_tag = &after_lt[..gt];
        let trimmed_tag = raw_tag.trim();
        let lower = trimmed_tag.to_ascii_lowercase();
        let compact = lower.trim_start_matches('/').trim_end_matches('/').trim();
        let is_html_tag = !raw_tag.starts_with(char::is_whitespace);
        match compact {
            "br" if is_html_tag => out.push('\n'),
            "p" if is_html_tag => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push('\n');
                }
            }
            tag if is_html_tag && tag.starts_with("p ") && tag.contains('=') => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push('\n');
                }
            }
            "i" | "b" | "em" | "strong" if is_html_tag => {}
            _ => {
                out.push('<');
                out.push_str(&after_lt[..=gt]);
            }
        }
        rest = &after_lt[gt + 1..];
    }
    out.push_str(rest);
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let mut clean = String::with_capacity(decoded.len());
    let mut blank = false;
    for line in decoded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !clean.is_empty() {
                blank = true;
            }
        } else {
            if !clean.is_empty() {
                clean.push_str(if blank { "\n\n" } else { "\n" });
            }
            clean.push_str(trimmed);
            blank = false;
        }
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_converts_br_tags_and_entities() {
        assert_eq!(
            clean_overview("First line<br>Second line<br/>Third<BR />Fourth"),
            "First line\nSecond line\nThird\nFourth"
        );
        assert_eq!(clean_overview("<p>Para one</p><p>Para two</p>"), "Para one\n\nPara two");
        assert_eq!(clean_overview("Rock &amp; Roll &lt;3 &quot;Yes&quot; &#39;ok&#39;"), "Rock & Roll <3 \"Yes\" 'ok'");
        assert_eq!(clean_overview("Plain text\r\nnext line"), "Plain text\nnext line");
        assert_eq!(clean_overview("a < b and c > d"), "a < b and c > d");
    }
}
