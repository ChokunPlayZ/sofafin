//! Playback policy: device profile, source selection, URL validation, tracks, and segments.

use crate::model::{Chapter, Track};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use url::Url;

pub const TICKS: f64 = 10_000_000.0;
/// "Let the server or player decide" for a track choice.
pub const AUTOMATIC: i64 = -2;
/// Subtitles disabled.
pub const OFF: i64 = -1;

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// Escapes an identifier for use as one path segment.
pub fn encode(segment: &str) -> String {
    utf8_percent_encode(segment, SEGMENT).to_string()
}

/// Joins an API path to the server, preserving a reverse proxy's base path.
pub fn endpoint(server: &Url, path: &str) -> Url {
    let mut result = server.clone();
    result.set_path(&format!("{}/{}", server.path().trim_end_matches('/'), path.trim_start_matches('/')));
    result.set_query(None);
    result.set_fragment(None);
    result
}

pub fn same_origin(url: &Url, server: &Url) -> bool {
    url.scheme() == server.scheme()
        && url.host() == server.host()
        && url.port_or_known_default() == server.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none()
}

/// Resolves a URL returned by the server, which may or may not include its base path.
pub fn resource_url(server: &Url, resource: &str) -> Option<Url> {
    match Url::parse(resource) {
        Ok(absolute) => return Some(absolute),
        Err(url::ParseError::RelativeUrlWithoutBase) => {}
        Err(_) => return None,
    }
    // A network-path reference names its own host; the origin check must see it.
    if resource.starts_with("//") {
        return server.join(resource).ok();
    }
    let (path, query) = match resource.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (resource, None),
    };
    let base = server.path().trim_end_matches('/');
    let based =
        !base.is_empty() && path.strip_prefix(base).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    let mut result = endpoint(server, if based { &path[base.len()..] } else { path });
    result.set_query(query);
    Some(result)
}

/// Replaces any token in the URL's query with the current one.
pub fn authorize(url: &mut Url, token: &str) {
    let kept: Vec<(String, String)> = url.query_pairs().into_owned().filter(|(key, _)| key != "api_key").collect();
    url.query_pairs_mut().clear().extend_pairs(kept).append_pair("api_key", token);
}

pub fn device_profile(bitrate: i64) -> Value {
    let external = ["srt", "ass", "ssa", "subrip", "vtt"].map(|format| json!({"Format": format, "Method": "External"}));
    let embedded = ["pgssub", "dvdsub"].map(|format| json!({"Format": format, "Method": "Embed"}));
    json!({
        "Name": "Sofafin / libmpv",
        "MaxStreamingBitrate": bitrate,
        "MaxStaticBitrate": 1_000_000_000,
        "DirectPlayProfiles": [{
            "Type": "Video",
            "Container": "mkv,mp4,m4v,mov,avi,ts,mpegts,m2ts,webm,mpg,mpeg,ogv",
            "VideoCodec": "h264,hevc,av1,vp8,vp9,mpeg2video,mpeg4,vc1,theora",
            "AudioCodec": "aac,ac3,eac3,dts,truehd,flac,mp3,opus,vorbis,pcm_s16le,pcm_s24le",
        }],
        "TranscodingProfiles": [{
            "Type": "Video", "Context": "Streaming", "Protocol": "hls", "Container": "ts",
            "VideoCodec": "h264", "AudioCodec": "aac", "MaxAudioChannels": "2",
            "MinSegments": 2, "BreakOnNonKeyFrames": true,
        }],
        "SubtitleProfiles": external.into_iter().chain(embedded).collect::<Vec<_>>(),
    })
}

pub fn request(user_id: &str, mode: &str, bitrate: i64, start_ticks: i64) -> Value {
    json!({
        "UserId": user_id,
        "DeviceProfile": device_profile(bitrate),
        "MaxStreamingBitrate": bitrate,
        "StartTimeTicks": start_ticks,
        "IsPlayback": true,
        "AutoOpenLiveStream": false,
        "EnableDirectPlay": mode != "transcode",
        "EnableDirectStream": false,
        "EnableTranscoding": mode != "direct",
        "AllowVideoStreamCopy": mode != "transcode",
        "AllowAudioStreamCopy": mode != "transcode",
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    DirectPlay,
    Transcode,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::DirectPlay => "DirectPlay",
            Method::Transcode => "Transcode",
        }
    }
}

/// A negotiated stream. The session may exist even when no URL was accepted.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub url: Option<Url>,
    pub media_source_id: String,
    pub session_id: String,
    pub method: Option<Method>,
    pub error: String,
    pub source: Value,
    pub offset: f64,
}

impl Plan {
    pub fn valid(&self) -> bool {
        self.error.is_empty() && self.url.is_some()
    }

    fn fail(mut self, error: impl Into<String>) -> Plan {
        self.error = error.into();
        self.url = None;
        self
    }
}

pub struct Session<'a> {
    pub server: &'a Url,
    pub device_id: &'a str,
    pub token: &'a str,
}

pub fn negotiate(
    response: &Value,
    session: &Session,
    item_id: &str,
    mode: &str,
    start_ticks: i64,
    source_id: &str,
) -> Plan {
    let mut plan = Plan { session_id: text(response, "PlaySessionId").to_string(), ..Plan::default() };
    let error = text(response, "ErrorCode");
    if !error.is_empty() {
        return plan.fail(format!("The server could not prepare this title: {error}"));
    }
    let sources =
        || list(response, "MediaSources").iter().filter(|s| source_id.is_empty() || text(s, "Id") == source_id);
    // Prefer any directly playable version before considering server transcoding.
    let direct = sources().find(|s| mode != "transcode" && flag(s, "SupportsDirectPlay"));
    let transcoded = || sources().find(|s| mode != "direct" && !text(s, "TranscodingUrl").is_empty());
    let Some(source) = direct.or_else(transcoded) else {
        return plan.fail(if mode == "direct" {
            "Direct play is unavailable. Choose Automatic in Settings to allow transcoding."
        } else {
            "No playable media source was returned by the server."
        });
    };
    if flag(source, "RequiresOpening") {
        return plan.fail("Live streams are not supported yet.");
    }
    plan.source = source.clone();
    plan.media_source_id = text(source, "Id").to_string();
    let url = if direct.is_some() {
        plan.method = Some(Method::DirectPlay);
        let mut url = endpoint(session.server, &format!("Videos/{}/stream", encode(item_id)));
        url.query_pairs_mut()
            .append_pair("Static", "true")
            .append_pair("MediaSourceId", &plan.media_source_id)
            .append_pair("DeviceId", session.device_id)
            .append_pair("PlaySessionId", &plan.session_id);
        Some(url)
    } else {
        plan.method = Some(Method::Transcode);
        plan.offset = start_ticks as f64 / TICKS;
        resource_url(session.server, text(source, "TranscodingUrl"))
    };
    match url.filter(|url| same_origin(url, session.server)) {
        Some(mut url) => {
            authorize(&mut url, session.token);
            plan.url = Some(url);
            plan
        }
        None => plan.fail("The server returned a playback URL on a different origin."),
    }
}

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
pub fn flag(value: &Value, key: &str) -> bool {
    value[key].as_bool().unwrap_or(false)
}
pub fn number(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or(0.0)
}
/// An integer that the server may also encode as a float.
pub fn integer(value: &Value, key: &str) -> Option<i64> {
    value[key].as_i64().or_else(|| value[key].as_f64().map(|n| n as i64))
}
pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

pub fn tracks(source: &Value, kind: &str) -> Vec<Track> {
    list(source, "MediaStreams")
        .iter()
        .filter(|stream| text(stream, "Type") == kind)
        .filter_map(|stream| {
            let index = integer(stream, "Index")?;
            let mut label = text(stream, "DisplayTitle").to_string();
            if label.is_empty() {
                let parts = ["Language", "Codec", "Title"].map(|key| text(stream, key));
                label = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ");
            }
            if label.is_empty() {
                label = format!("{kind} {index}");
            }
            Some(Track {
                index,
                label,
                language: text(stream, "Language").to_string(),
                title: text(stream, "Title").to_string(),
                codec: text(stream, "Codec").to_string(),
                default: flag(stream, "IsDefault"),
                forced: flag(stream, "IsForced"),
                hearing_impaired: flag(stream, "IsHearingImpaired"),
                external: flag(stream, "IsExternal"),
            })
        })
        .collect()
}

/// Where a stream is inside the media file, given its Jellyfin index. Jellyfin also numbers
/// external files, usually before the streams of the media file, which mpv does not count.
/// An external stream is not in the file, so it gives [`AUTOMATIC`].
pub fn file_stream(source: &Value, index: i64) -> i64 {
    if index < 0 {
        return index;
    }
    let external: Vec<i64> = list(source, "MediaStreams")
        .iter()
        .filter(|stream| flag(stream, "IsExternal"))
        .filter_map(|stream| integer(stream, "Index"))
        .collect();
    if external.contains(&index) {
        return AUTOMATIC;
    }
    index - external.iter().filter(|&&other| other < index).count() as i64
}

/// Identifying traits of a chosen audio or subtitle track, used to match across episodes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackSignature {
    pub language: String,
    pub title: String,
    pub label: String,
    pub codec: String,
    pub forced: bool,
    pub hearing_impaired: bool,
    pub external: bool,
    pub ordinal: usize,
}

/// A remembered non-default track choice for a series.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackPreference {
    Off,
    Match(TrackSignature),
}

impl TrackSignature {
    pub fn from_tracks(tracks: &[Track], index: i64) -> Option<TrackSignature> {
        let pos = tracks.iter().position(|track| track.index == index)?;
        let track = &tracks[pos];
        let language = normalize_language(&track.language);
        let ordinal = tracks[..pos].iter().filter(|other| normalize_language(&other.language) == language).count();
        Some(TrackSignature {
            language,
            title: normalize_text(&track.title),
            label: normalize_text(&track.label),
            codec: track.codec.trim().to_ascii_lowercase(),
            forced: track.forced,
            hearing_impaired: track.hearing_impaired,
            external: track.external,
            ordinal,
        })
    }
}

impl TrackPreference {
    pub fn to_json(&self) -> Value {
        match self {
            TrackPreference::Off => json!({ "off": true }),
            TrackPreference::Match(sig) => json!({
                "language": sig.language,
                "title": sig.title,
                "label": sig.label,
                "codec": sig.codec,
                "forced": sig.forced,
                "hearingImpaired": sig.hearing_impaired,
                "external": sig.external,
                "ordinal": sig.ordinal,
            }),
        }
    }

    pub fn from_json(value: &Value) -> Option<TrackPreference> {
        let obj = value.as_object()?;
        if obj.get("off").and_then(Value::as_bool).unwrap_or(false) {
            return Some(TrackPreference::Off);
        }
        let sig = TrackSignature {
            language: normalize_language(text(value, "language")),
            title: normalize_text(text(value, "title")),
            label: normalize_text(text(value, "label")),
            codec: text(value, "codec").trim().to_ascii_lowercase(),
            forced: flag(value, "forced"),
            hearing_impaired: flag(value, "hearingImpaired"),
            external: flag(value, "external"),
            ordinal: integer(value, "ordinal").and_then(|n| usize::try_from(n).ok()).unwrap_or(0),
        };
        if sig.language.is_empty() && sig.title.is_empty() && sig.label.is_empty() {
            return None;
        }
        Some(TrackPreference::Match(sig))
    }
}

/// Normalizes ISO 639-1 / 639-2 language codes to a common 3-letter code.
pub fn normalize_language(raw: &str) -> String {
    let base = raw.trim().to_ascii_lowercase();
    let code = base.split(['-', '_']).next().unwrap_or("");
    match code {
        "" | "und" | "unknown" => String::new(),
        "en" | "eng" => "eng".into(),
        "th" | "tha" => "tha".into(),
        "ja" | "jp" | "jpn" => "jpn".into(),
        "zh" | "chi" | "zho" | "cmn" => "zho".into(),
        "ko" | "kor" => "kor".into(),
        "es" | "spa" => "spa".into(),
        "fr" | "fre" | "fra" => "fra".into(),
        "de" | "ger" | "deu" => "deu".into(),
        "pt" | "por" => "por".into(),
        "it" | "ita" => "ita".into(),
        "ru" | "rus" => "rus".into(),
        "nl" | "dut" | "nld" => "nld".into(),
        "pl" | "pol" => "pol".into(),
        "cs" | "cze" | "ces" => "ces".into(),
        "sv" | "swe" => "swe".into(),
        "no" | "nor" | "nob" | "nno" => "nor".into(),
        "da" | "dan" => "dan".into(),
        "fi" | "fin" => "fin".into(),
        "vi" | "vie" => "vie".into(),
        "id" | "ind" => "ind".into(),
        "ms" | "may" | "msa" => "msa".into(),
        "ar" | "ara" => "ara".into(),
        "tr" | "tur" => "tur".into(),
        "uk" | "ukr" => "ukr".into(),
        "he" | "heb" => "heb".into(),
        "hi" | "hin" => "hin".into(),
        other => other.into(),
    }
}

fn normalize_text(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_alphanumeric() { c.to_lowercase().next().unwrap_or(c) } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn token_overlap(a: &str, b: &str) -> i32 {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let a_tokens: Vec<&str> = a.split_whitespace().collect();
    let b_tokens: Vec<&str> = b.split_whitespace().collect();
    if a_tokens.is_empty() || b_tokens.is_empty() {
        return 0;
    }
    let shared = a_tokens.iter().filter(|token| b_tokens.contains(token)).count();
    let total = a_tokens.len().max(b_tokens.len());
    (shared as i32 * 300) / total as i32
}

/// Finds the best matching stream index in `tracks` for a remembered preference.
pub fn match_track(tracks: &[Track], preference: &TrackPreference, subtitles: bool) -> Option<i64> {
    match preference {
        TrackPreference::Off => subtitles.then_some(OFF),
        TrackPreference::Match(sig) => {
            let mut best: Option<(i32, i64)> = None;
            let mut seen_by_lang: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
            for track in tracks {
                let cand_lang = normalize_language(&track.language);
                let ordinal = *seen_by_lang.entry(cand_lang.clone()).or_insert(0);
                *seen_by_lang.get_mut(&cand_lang).unwrap() += 1;

                if !sig.language.is_empty() && !cand_lang.is_empty() && sig.language != cand_lang {
                    continue;
                }
                let mut score = 0i32;
                let lang_matched = !sig.language.is_empty() && sig.language == cand_lang;
                if lang_matched {
                    score += 1000;
                }
                let cand_title = normalize_text(&track.title);
                let cand_label = normalize_text(&track.label);
                let mut text_score = 0i32;
                if !sig.title.is_empty() && !cand_title.is_empty() {
                    if sig.title == cand_title {
                        text_score = text_score.max(500);
                    } else {
                        text_score = text_score.max(token_overlap(&sig.title, &cand_title));
                    }
                }
                if !sig.label.is_empty() && !cand_label.is_empty() {
                    if sig.label == cand_label {
                        text_score = text_score.max(400);
                    } else {
                        text_score = text_score.max(token_overlap(&sig.label, &cand_label));
                    }
                }
                score += text_score;

                // Require language match when signature specifies a language, or a strong text match.
                let qualified = if !sig.language.is_empty() {
                    lang_matched || (cand_lang.is_empty() && text_score >= 400)
                } else {
                    text_score >= 300
                };
                if !qualified {
                    continue;
                }
                if track.forced == sig.forced {
                    score += 150;
                }
                if track.hearing_impaired == sig.hearing_impaired {
                    score += 80;
                }
                if track.external == sig.external {
                    score += 40;
                }
                if !sig.codec.is_empty() && track.codec.eq_ignore_ascii_case(&sig.codec) {
                    score += 30;
                }
                if ordinal == sig.ordinal {
                    score += 20;
                }
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, track.index));
                }
            }
            best.map(|(_, index)| index)
        }
    }
}

pub fn media_info(source: &Value) -> String {
    let mut format = vec![text(source, "Container").to_uppercase()];
    if number(source, "Bitrate") > 0.0 {
        format.push(format!("{:.1} Mbps", number(source, "Bitrate") / 1e6));
    }
    if number(source, "Size") > 0.0 {
        format.push(format!("{:.2} GiB", number(source, "Size") / 1_073_741_824.0));
    }
    let join = |parts: Vec<String>| parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ");
    let mut lines = vec![join(format)];
    for stream in list(source, "MediaStreams") {
        let kind = text(stream, "Type");
        if !["Video", "Audio", "Subtitle"].contains(&kind) {
            continue;
        }
        let mut label = text(stream, "DisplayTitle").to_string();
        if label.is_empty() {
            let mut parts = vec![text(stream, "Codec").to_uppercase()];
            let size = (integer(stream, "Width").unwrap_or(0), integer(stream, "Height").unwrap_or(0));
            if size.0 > 0 && size.1 > 0 {
                parts.push(format!("{}×{}", size.0, size.1));
            }
            if let Some(channels) = integer(stream, "Channels").filter(|&n| n > 0) {
                parts.push(format!("{channels} ch"));
            }
            parts.push(text(stream, "Language").to_string());
            label = join(parts);
        }
        if !label.is_empty() {
            lines.push(format!("{kind}: {label}"));
        }
    }
    lines.retain(|line| !line.is_empty());
    lines.join("\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SegmentKind {
    Intro,
    Outro,
    Recap,
    Preview,
    Commercial,
}

impl SegmentKind {
    fn parse(name: &str) -> Option<SegmentKind> {
        Some(match name {
            "Intro" => SegmentKind::Intro,
            "Outro" => SegmentKind::Outro,
            "Recap" => SegmentKind::Recap,
            "Preview" => SegmentKind::Preview,
            "Commercial" => SegmentKind::Commercial,
            _ => return None,
        })
    }

    fn from_chapter(name: &str) -> Option<SegmentKind> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        // Openings and endings may be numbered, as in "OP 2".
        let unnumbered = name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        match unnumbered {
            "intro" | "opening" | "opening credits" | "op" => return Some(SegmentKind::Intro),
            "outro" | "ending" | "closing credits" | "end credits" | "ending credits" | "credits" | "ed" => {
                return Some(SegmentKind::Outro);
            }
            _ => {}
        }
        Some(match name.as_str() {
            "recap" | "recapitulation" | "previously" | "previously on" => SegmentKind::Recap,
            "preview" | "episode preview" | "next episode" | "next time" => SegmentKind::Preview,
            "commercial" | "commercials" | "advertisement" | "advertisements" | "ads" => SegmentKind::Commercial,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            SegmentKind::Intro => "Intro",
            SegmentKind::Outro => "Credits",
            SegmentKind::Recap => "Recap",
            SegmentKind::Preview => "Preview",
            SegmentKind::Commercial => "Commercial",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub kind: SegmentKind,
}

pub fn segments(response: &Value) -> Vec<Segment> {
    let mut result: Vec<Segment> = list(response, "Items")
        .iter()
        .filter_map(|item| {
            let start = item["StartTicks"].as_f64()? / TICKS;
            let end = item["EndTicks"].as_f64()? / TICKS;
            let kind = SegmentKind::parse(text(item, "Type"))?;
            (start >= 0.0 && end > start).then_some(Segment { start, end, kind })
        })
        .collect();
    result.sort_by(|a, b| a.start.total_cmp(&b.start));
    result
}

/// Chapters inside the runtime, in playback order.
pub fn ordered_chapters(chapters: &[Chapter], duration: f64) -> Vec<Chapter> {
    let mut ordered: Vec<Chapter> =
        chapters.iter().filter(|c| c.ticks >= 0.0 && c.ticks / TICKS < duration).cloned().collect();
    ordered.sort_by(|a, b| a.ticks.total_cmp(&b.ticks));
    ordered
}

/// Explicitly named chapters act as segments when the server provides none.
pub fn chapter_segments(chapters: &[Chapter], duration: f64) -> Vec<Segment> {
    if !duration.is_finite() || duration <= 0.0 {
        return Vec::new();
    }
    let ordered = ordered_chapters(chapters, duration);
    ordered
        .iter()
        .enumerate()
        .filter_map(|(i, chapter)| {
            let kind = SegmentKind::from_chapter(&chapter.name)?;
            let start = chapter.ticks / TICKS;
            let end = ordered[i + 1..].iter().map(|c| c.ticks / TICKS).find(|&next| next > start).unwrap_or(duration);
            Some(Segment { start, end, kind })
        })
        .collect()
}

pub fn active_segment(segments: &[Segment], position: f64) -> Option<Segment> {
    segments.iter().copied().find(|s| position >= s.start && position < s.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }
    fn plan(response: Value, server: &str, mode: &str, ticks: i64, source: &str) -> Plan {
        let server = url(server);
        negotiate(
            &response,
            &Session { server: &server, device_id: "device", token: "token" },
            "item",
            mode,
            ticks,
            source,
        )
    }
    fn query(plan: &Plan, key: &str) -> Vec<String> {
        plan.url.as_ref().unwrap().query_pairs().filter(|(k, _)| k == key).map(|(_, v)| v.into_owned()).collect()
    }
    fn chapter(name: &str, ticks: f64) -> Chapter {
        Chapter { name: name.into(), ticks, ..Chapter::default() }
    }

    #[test]
    fn base_paths() {
        assert_eq!(
            endpoint(&url("https://example.com/jellyfin/"), "Users/Me").as_str(),
            "https://example.com/jellyfin/Users/Me"
        );
        assert!(same_origin(&url("https://example.com/a"), &url("https://example.com:443/b")));
        assert!(!same_origin(&url("https://evil.example/a"), &url("https://example.com/b")));
        assert!(!same_origin(&url("http://example.com/a"), &url("https://example.com/b")));
        assert!(!same_origin(&url("https://user@example.com/a"), &url("https://example.com/b")));
        let server = url("https://example.com/jellyfin/");
        for path in
            ["Videos/item/master.m3u8?x=1", "/Videos/item/master.m3u8?x=1", "/jellyfin/Videos/item/master.m3u8?x=1"]
        {
            let resolved = resource_url(&server, path).unwrap();
            assert_eq!(resolved.as_str(), "https://example.com/jellyfin/Videos/item/master.m3u8?x=1");
        }
        assert_eq!(resource_url(&server, "/jellyfinish/a").unwrap().path(), "/jellyfin/jellyfinish/a");
        assert_eq!(resource_url(&server, "//evil.example/a").unwrap().host_str(), Some("evil.example"));
    }

    #[test]
    fn playback_policy() {
        let direct = request("user", "direct", 8_000_000, 1_200_000_000);
        assert!(flag(&direct, "EnableDirectPlay") && !flag(&direct, "EnableTranscoding"));
        assert_eq!(direct["StartTimeTicks"], 1_200_000_000i64);
        let transcode = request("user", "transcode", 4_000_000, 0);
        assert!(!flag(&transcode, "EnableDirectPlay") && !flag(&transcode, "AllowVideoStreamCopy"));
        assert!(flag(&transcode, "EnableTranscoding"));
        assert_eq!(transcode["DeviceProfile"]["MaxStreamingBitrate"], 4_000_000);
    }

    #[test]
    fn prefers_direct_version() {
        let response = json!({"PlaySessionId": "session", "MediaSources": [
            {"Id": "a", "TranscodingUrl": "/Videos/item/master.m3u8"}, {"Id": "b", "SupportsDirectPlay": true}]});
        let p = plan(response, "https://example.com/jellyfin", "auto", 0, "");
        assert!(p.valid());
        assert_eq!((p.media_source_id.as_str(), p.method), ("b", Some(Method::DirectPlay)));
        assert_eq!(p.url.as_ref().unwrap().path(), "/jellyfin/Videos/item/stream");
        assert_eq!(query(&p, "Static"), ["true"]);
        assert_eq!(query(&p, "api_key"), ["token"]);
    }

    #[test]
    fn transcode_resume_and_token() {
        let response = json!({"PlaySessionId": "session", "MediaSources": [{"Id": "source", "SupportsDirectPlay": true,
            "TranscodingUrl": "/jellyfin/Videos/item/master.m3u8?api_key=old&StartTimeTicks=900000000"}]});
        let p = plan(response, "https://example.com/jellyfin", "transcode", 900_000_000, "");
        assert!(p.valid());
        assert_eq!((p.method, p.offset), (Some(Method::Transcode), 90.0));
        assert_eq!(p.url.as_ref().unwrap().path(), "/jellyfin/Videos/item/master.m3u8");
        assert_eq!(query(&p, "api_key"), ["token"]);
        assert_eq!(query(&p, "StartTimeTicks"), ["900000000"]);
    }

    #[test]
    fn rejects_foreign_playback_urls() {
        for foreign in ["https://other.example/stream", "//other.example/stream", "file:///etc/passwd"] {
            let response = json!({"MediaSources": [{"Id": "a", "TranscodingUrl": foreign}]});
            let p = plan(response, "https://example.com", "transcode", 0, "");
            assert!(!p.valid() && p.url.is_none() && !p.error.contains("token"), "{foreign}");
        }
    }

    #[test]
    fn selected_version_is_respected() {
        let response = json!({"MediaSources": [
            {"Id": "original", "SupportsDirectPlay": true}, {"Id": "alternate", "SupportsDirectPlay": true}]});
        assert_eq!(plan(response.clone(), "https://example.com", "auto", 0, "alternate").media_source_id, "alternate");
        assert!(!plan(response, "https://example.com", "auto", 0, "missing").valid());
    }

    #[test]
    fn unavailable_and_live() {
        let p = plan(json!({}), "https://example.com", "direct", 0, "");
        assert!(!p.valid() && p.error.contains("Direct play"));
        let live = json!({"MediaSources": [{"SupportsDirectPlay": true, "RequiresOpening": true}]});
        assert!(!plan(live, "https://example.com", "auto", 0, "").valid());
    }

    #[test]
    fn segment_validation_and_boundaries() {
        let segments = segments(&json!({"Items": [
            {"Type": "Outro", "StartTicks": 2_000_000_000i64, "EndTicks": 2_200_000_000i64},
            {"Type": "Intro", "StartTicks": 100_000_000, "EndTicks": 300_000_000},
            {"Type": "Intro", "StartTicks": -1, "EndTicks": 300_000_000},
            {"Type": "Recap", "StartTicks": 100, "EndTicks": 50},
            {"Type": "Unknown", "StartTicks": 100, "EndTicks": 500},
            {"Type": "Intro", "EndTicks": 500}]}));
        assert_eq!(segments.len(), 2);
        assert!(active_segment(&segments, 9.9).is_none());
        assert_eq!(active_segment(&segments, 10.0).unwrap().kind, SegmentKind::Intro);
        assert_eq!(active_segment(&segments, 29.9).unwrap().end, 30.0);
        assert!(active_segment(&segments, 30.0).is_none());
        assert_eq!(active_segment(&segments, 200.0).unwrap().kind, SegmentKind::Outro);
        assert!(super::segments(&json!({})).is_empty());
    }

    #[test]
    fn named_chapters_provide_segment_fallback() {
        let chapters = [
            chapter("Outro", 12_757_090_000.0),
            chapter("Prologue", 0.0),
            chapter("Opening", 570_390_000.0),
            chapter("Part A", 1_469_990_000.0),
            chapter("Part B", 9_369_990_000.0),
            chapter("Intro", -1.0),
        ];
        let segments = chapter_segments(&chapters, 1440.0);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0], Segment { start: 57.039, end: 146.999, kind: SegmentKind::Intro });
        assert_eq!((segments[1].kind, segments[1].end), (SegmentKind::Outro, 1440.0));
        assert!(chapter_segments(&chapters, 0.0).is_empty());
    }

    #[test]
    fn chapter_segment_types() {
        use SegmentKind::*;
        let cases = [
            ("Intro", Some(Intro)),
            ("Opening Credits", Some(Intro)),
            (" OP 2 ", Some(Intro)),
            ("Outro", Some(Outro)),
            ("Ending", Some(Outro)),
            ("ED1", Some(Outro)),
            ("End Credits", Some(Outro)),
            ("Recap", Some(Recap)),
            ("Previously on", Some(Recap)),
            ("Preview", Some(Preview)),
            ("Next time", Some(Preview)),
            ("Commercial", Some(Commercial)),
            ("Advertisement", Some(Commercial)),
            ("Chapter 1", None),
            ("Opening the door", None),
            ("Part A", None),
            ("Recap 2", None),
        ];
        for (name, kind) in cases {
            let segments = chapter_segments(&[chapter(name, 0.0), chapter("Story", 300_000_000.0)], 120.0);
            assert_eq!(segments.first().map(|s| s.kind), kind, "{name}");
            assert!(segments.iter().all(|s| s.end == 30.0));
        }
    }

    #[test]
    fn source_tracks_and_info() {
        let source = json!({"Container": "mkv", "Bitrate": 8_000_000, "MediaStreams": [
            {"Type": "Video", "Index": 0, "Codec": "hevc", "Width": 1920, "Height": 1080},
            {"Type": "Audio", "Index": 2, "DisplayTitle": "English · AAC stereo"},
            {"Type": "Subtitle", "Index": 5, "Language": "tha", "Codec": "srt"}]});
        assert_eq!(
            tracks(&source, "Audio"),
            [Track { index: 2, label: "English · AAC stereo".into(), ..Track::default() }]
        );
        assert_eq!(
            tracks(&source, "Subtitle"),
            [Track {
                index: 5,
                label: "tha · srt".into(),
                language: "tha".into(),
                codec: "srt".into(),
                ..Track::default()
            }]
        );
        let info = "MKV · 8.0 Mbps\nVideo: HEVC · 1920×1080\nAudio: English · AAC stereo\nSubtitle: SRT · tha";
        assert_eq!(media_info(&source), info);
    }

    #[test]
    fn smart_track_matching_picks_the_closest_stream() {
        let ep1 = vec![
            Track {
                index: 3,
                label: "English - Signs & Songs".into(),
                language: "eng".into(),
                title: "Signs & Songs".into(),
                codec: "ass".into(),
                forced: true,
                ..Track::default()
            },
            Track {
                index: 4,
                label: "English - Full".into(),
                language: "eng".into(),
                title: "Full Subtitles".into(),
                codec: "ass".into(),
                ..Track::default()
            },
            Track {
                index: 5,
                label: "Thai".into(),
                language: "tha".into(),
                title: "Thai".into(),
                codec: "srt".into(),
                external: true,
                ..Track::default()
            },
        ];
        // Episode 2 has different indices and reordered tracks.
        let ep2 = vec![
            Track {
                index: 10,
                label: "Japanese".into(),
                language: "jpn".into(),
                codec: "srt".into(),
                ..Track::default()
            },
            Track {
                index: 11,
                label: "Thai (External)".into(),
                language: "th".into(),
                title: "Thai".into(),
                codec: "srt".into(),
                external: true,
                ..Track::default()
            },
            Track {
                index: 12,
                label: "English (Full)".into(),
                language: "en".into(),
                title: "Full Subtitles".into(),
                codec: "ass".into(),
                ..Track::default()
            },
            Track {
                index: 13,
                label: "English (Signs)".into(),
                language: "en".into(),
                title: "Signs & Songs".into(),
                codec: "ass".into(),
                forced: true,
                ..Track::default()
            },
        ];

        let thai_pref = TrackPreference::Match(TrackSignature::from_tracks(&ep1, 5).unwrap());
        assert_eq!(match_track(&ep2, &thai_pref, true), Some(11));

        let full_en_pref = TrackPreference::Match(TrackSignature::from_tracks(&ep1, 4).unwrap());
        assert_eq!(match_track(&ep2, &full_en_pref, true), Some(12));

        let signs_pref = TrackPreference::Match(TrackSignature::from_tracks(&ep1, 3).unwrap());
        assert_eq!(match_track(&ep2, &signs_pref, true), Some(13));

        // Disabling subtitles matches OFF for subtitles, never for audio.
        assert_eq!(match_track(&ep2, &TrackPreference::Off, true), Some(OFF));
        assert_eq!(match_track(&ep2, &TrackPreference::Off, false), None);

        // Unmatched language returns None instead of guessing a different language.
        let french = TrackPreference::Match(TrackSignature { language: "fra".into(), ..TrackSignature::default() });
        assert_eq!(match_track(&ep2, &french, true), None);
    }
}
