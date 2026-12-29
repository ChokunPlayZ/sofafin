//! Preferences and the remembered session.
//!
//! The file keeps the location and value encoding used by earlier Qt builds
//! (`QSettings` INI format), so existing installations keep their session.

use crate::i18n::LANGUAGE_CODES;
use crate::playback::TrackPreference;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MIN_BITRATE: i64 = 1_000_000;
const MAX_BITRATE: i64 = 1_000_000_000;
pub const PLAYBACK_MODES: [&str; 3] = ["auto", "direct", "transcode"];

pub struct Settings {
    path: PathBuf,
    general: BTreeMap<String, String>,
    /// Sections other than `[General]`, preserved verbatim.
    other: String,
}

impl Settings {
    pub fn open() -> Settings {
        Settings::open_in(&config_root())
    }

    pub fn open_in(root: &Path) -> Settings {
        let path = root.join("Sofafin").join("client.ini");
        if !path.exists() {
            migrate(&root.join("JF-Gamescope").join("client.ini"), &path);
        }
        let mut settings = Settings { path, general: BTreeMap::new(), other: String::new() };
        if let Ok(bytes) = fs::read(&settings.path) {
            settings.parse(&String::from_utf8_lossy(&bytes));
        }
        if settings.get("deviceId").is_empty() {
            settings.put("deviceId", &uuid());
        }
        settings
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn parse(&mut self, text: &str) {
        let mut in_general = true;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_general = trimmed.eq_ignore_ascii_case("[general]");
            }
            if !in_general {
                self.other.push_str(line);
                self.other.push('\n');
            } else if !trimmed.starts_with([';', '['])
                && let Some((key, value)) = trimmed.split_once('=')
            {
                self.general.insert(key.trim().to_string(), decode(value.trim()));
            }
        }
    }

    /// The stored value, or an empty string.
    pub fn get(&self, key: &str) -> &str {
        self.general.get(key).map_or("", String::as_str)
    }

    /// Stores a value. Returns whether it changed.
    pub fn put(&mut self, key: &str, value: &str) -> bool {
        if self.general.get(key).is_some_and(|old| old == value) {
            return false;
        }
        self.general.insert(key.to_string(), value.to_string());
        self.save();
        true
    }

    pub fn clear_session(&mut self) {
        let token = self.general.remove("accessToken").is_some();
        let user = self.general.remove("userId").is_some();
        if token || user {
            self.save();
        }
    }

    fn save(&self) {
        let mut text = String::from("[General]\n");
        for (key, value) in &self.general {
            text.push_str(&format!("{key}={}\n", encode(value)));
        }
        if !self.other.is_empty() {
            text.push('\n');
            text.push_str(&self.other);
        }
        if let Err(error) = write_private(&self.path, text.as_bytes()) {
            eprintln!("Sofafin: Could not save settings: {error}");
        }
    }

    fn flag(&self, key: &str) -> bool {
        // Every boolean preference defaults to on.
        !matches!(self.get(key), "false" | "0")
    }

    pub fn fullscreen(&self) -> bool {
        self.flag("fullscreen")
    }
    pub fn hardware_decoding(&self) -> bool {
        self.flag("hardwareDecoding")
    }
    pub fn smart_tracks(&self) -> bool {
        self.flag("smartTracks")
    }
    pub fn theme_songs(&self) -> bool {
        self.flag("themeSongs")
    }
    pub fn theme_song_volume(&self) -> i64 {
        self.get("themeSongVolume").parse().unwrap_or(70).clamp(0, 100)
    }
    pub fn ui_scale(&self) -> f64 {
        let scale: f64 = self.get("uiScale").parse().unwrap_or(1.0);
        if scale.is_finite() { scale.clamp(0.75, 1.5) } else { 1.0 }
    }
    pub fn language(&self) -> &str {
        let code = self.get("language");
        if LANGUAGE_CODES.contains(&code) { code } else { "auto" }
    }
    pub fn bitrate(&self) -> i64 {
        self.get("bitrate").parse().unwrap_or(120_000_000).clamp(MIN_BITRATE, MAX_BITRATE)
    }
    pub fn playback_mode(&self) -> &str {
        let mode = self.get("playbackMode");
        if PLAYBACK_MODES.contains(&mode) { mode } else { "auto" }
    }
    pub fn auto_update(&self) -> bool {
        self.flag("autoUpdate")
    }
    pub fn skipped_update(&self) -> &str {
        self.get("skippedUpdateVersion")
    }
    pub fn steam_prompt_dismissed(&self) -> bool {
        matches!(self.get("steamPromptDismissed"), "true" | "1")
    }
    pub fn onboarding_completed(&self) -> bool {
        matches!(self.get("onboardingCompleted"), "true" | "1")
            || !self.get("server").is_empty()
            || !self.get("accessToken").is_empty()
    }

    pub fn set_fullscreen(&mut self, on: bool) {
        self.put("fullscreen", &on.to_string());
    }
    pub fn set_hardware_decoding(&mut self, on: bool) {
        self.put("hardwareDecoding", &on.to_string());
    }
    pub fn set_smart_tracks(&mut self, on: bool) {
        self.put("smartTracks", &on.to_string());
    }
    pub fn set_theme_songs(&mut self, on: bool) {
        self.put("themeSongs", &on.to_string());
    }
    pub fn set_theme_song_volume(&mut self, volume: i64) {
        self.put("themeSongVolume", &volume.clamp(0, 100).to_string());
    }
    pub fn set_ui_scale(&mut self, scale: f64) {
        if scale.is_finite() {
            self.put("uiScale", &scale.clamp(0.75, 1.5).to_string());
        }
    }
    pub fn set_language(&mut self, code: &str) {
        if LANGUAGE_CODES.contains(&code) {
            self.put("language", code);
        }
    }
    pub fn set_bitrate(&mut self, bitrate: i64) {
        self.put("bitrate", &bitrate.clamp(MIN_BITRATE, MAX_BITRATE).to_string());
    }
    pub fn set_playback_mode(&mut self, mode: &str) {
        if PLAYBACK_MODES.contains(&mode) {
            self.put("playbackMode", mode);
        }
    }
    pub fn set_auto_update(&mut self, on: bool) {
        self.put("autoUpdate", &on.to_string());
    }
    pub fn set_skipped_update(&mut self, version: &str) {
        self.put("skippedUpdateVersion", version);
    }
    pub fn set_steam_prompt_dismissed(&mut self, dismissed: bool) {
        self.put("steamPromptDismissed", &dismissed.to_string());
    }
    pub fn set_onboarding_completed(&mut self, completed: bool) {
        self.put("onboardingCompleted", &completed.to_string());
    }

    /// Remembered non-default audio and subtitle track preferences for a series.
    pub fn series_tracks(&self, series_id: &str) -> (Option<TrackPreference>, Option<TrackPreference>) {
        if series_id.is_empty() {
            return (None, None);
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(self.get("seriesTracks")) else {
            return (None, None);
        };
        let Some(entry) = map.get(series_id) else {
            return (None, None);
        };
        (TrackPreference::from_json(&entry["audio"]), TrackPreference::from_json(&entry["subtitle"]))
    }

    /// Saves or clears remembered non-default track preferences for a series.
    pub fn set_series_tracks(
        &mut self,
        series_id: &str,
        audio: Option<TrackPreference>,
        subtitle: Option<TrackPreference>,
    ) {
        const MAX_SERIES: usize = 50;
        if series_id.is_empty() {
            return;
        }
        let mut map = match serde_json::from_str::<Value>(self.get("seriesTracks")) {
            Ok(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        if audio.is_none() && subtitle.is_none() {
            if map.remove(series_id).is_none() {
                return;
            }
        } else {
            let mut entry = serde_json::Map::new();
            if let Some(audio) = audio {
                entry.insert("audio".into(), audio.to_json());
            }
            if let Some(subtitle) = subtitle {
                entry.insert("subtitle".into(), subtitle.to_json());
            }
            map.remove(series_id);
            map.insert(series_id.to_string(), Value::Object(entry));
            while map.len() > MAX_SERIES {
                if let Some(oldest) = map.keys().next().cloned() {
                    map.remove(&oldest);
                }
            }
        }
        let encoded = if map.is_empty() { String::new() } else { json!(map).to_string() };
        self.put("seriesTracks", &encoded);
    }
}

fn config_root() -> PathBuf {
    let absolute = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if let Some(root) = absolute("XDG_CONFIG_HOME") {
        return root;
    }
    if cfg!(windows)
        && let Some(root) = absolute("APPDATA")
    {
        return root;
    }
    std::env::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config")
}

/// Moves the previous application's settings once, including its device ID and session.
fn migrate(legacy: &Path, current: &Path) {
    if !legacy.exists() {
        return;
    }
    let moved = current.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::rename(legacy, current));
    match moved {
        Ok(()) => restrict(current),
        Err(_) => eprintln!("Sofafin: Could not migrate existing settings."),
    }
}

/// Replaces the file atomically; it is never readable by other users.
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Follow a symlinked settings file instead of replacing the link.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let staged = target.with_extension("ini.new");
    // A leftover file could carry wider permissions than the ones requested below.
    let _ = fs::remove_file(&staged);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&staged)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&staged, &target).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

fn restrict(path: &Path) {
    #[cfg(unix)]
    let _ = fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    #[cfg(not(unix))]
    let _ = path;
}

fn uuid() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system random source is available");
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// Encodes a string the way `QSettings` writes INI values.
fn encode(value: &str) -> String {
    let mut out = String::new();
    let mut quote = value.starts_with(' ') || value.ends_with(' ');
    let mut after_hex = false;
    if value.starts_with('@') {
        out.push('@');
    }
    for c in value.chars() {
        let hex_digit = after_hex && c.is_ascii_hexdigit();
        after_hex = false;
        match c {
            ';' | ',' | '=' => {
                quote = true;
                out.push(c);
            }
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || hex_digit => {
                out.push_str(&format!("\\x{:x}", c as u32));
                after_hex = true;
            }
            c => out.push(c),
        }
    }
    if quote { format!("\"{out}\"") } else { out }
}

fn decode(value: &str) -> String {
    // UTF-16 units, because older files escape astral characters as surrogate pairs.
    let mut units: Vec<u16> = Vec::new();
    let mut chars = value.chars().peekable();
    let mut buffer = [0u16; 2];
    while let Some(c) = chars.next() {
        match c {
            '"' => {}
            '\\' => match chars.next() {
                Some('x') => {
                    let mut code = 0u32;
                    while let Some(digit) = chars.peek().and_then(|c| c.to_digit(16)) {
                        code = (code << 4 | digit) & 0xffff;
                        chars.next();
                    }
                    units.push(code as u16);
                }
                Some('n') => units.push(10),
                Some('r') => units.push(13),
                Some('t') => units.push(9),
                Some(c) => units.extend_from_slice(c.encode_utf16(&mut buffer)),
                None => {}
            },
            c => units.extend_from_slice(c.encode_utf16(&mut buffer)),
        }
    }
    let text = String::from_utf16_lossy(&units);
    match text.strip_prefix("@@") {
        Some(rest) => format!("@{rest}"),
        None if text == "@Invalid()" => String::new(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn migrates_previous_install_once() {
        for (legacy_exists, current_exists) in [(false, false), (true, false), (true, true)] {
            let root = TempDir::new();
            let legacy = root.path().join("JF-Gamescope/client.ini");
            if legacy_exists {
                fs::create_dir_all(legacy.parent().unwrap()).unwrap();
                let text = "[General]\naccessToken=legacy-token\ndeviceId=legacy-device\n\
                            server=https://example.com/jellyfin\nuiScale=1.25\nuserId=legacy-user\n";
                fs::write(&legacy, text).unwrap();
            }
            if current_exists {
                fs::create_dir_all(root.path().join("Sofafin")).unwrap();
                fs::write(root.path().join("Sofafin/client.ini"), "[General]\ndeviceId=sofafin-device\nuiScale=0.9\n")
                    .unwrap();
            }
            let mut settings = Settings::open_in(root.path());
            if current_exists {
                assert_eq!(settings.get("deviceId"), "sofafin-device");
                assert_eq!(settings.ui_scale(), 0.9);
                assert_eq!(settings.get("accessToken"), "");
                assert!(legacy.exists());
            } else if legacy_exists {
                assert_eq!(settings.get("deviceId"), "legacy-device");
                assert_eq!(settings.get("accessToken"), "legacy-token");
                assert_eq!(settings.get("userId"), "legacy-user");
                assert_eq!(settings.get("server"), "https://example.com/jellyfin");
                assert_eq!(settings.ui_scale(), 1.25);
                assert!(!legacy.exists());
            } else {
                assert_eq!(settings.get("deviceId").len(), 36);
                assert_eq!(settings.ui_scale(), 1.0);
                assert_eq!(settings.get("accessToken"), "");
            }
            #[cfg(unix)]
            if !current_exists {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(fs::metadata(settings.path()).unwrap().permissions().mode() & 0o777, 0o600);
            }
            settings.clear_session();
            let restarted = Settings::open_in(root.path());
            assert_eq!(restarted.get("accessToken"), "");
            assert_eq!(restarted.get("userId"), "");
            assert_eq!(restarted.get("deviceId"), settings.get("deviceId"));
        }
    }

    #[test]
    fn values_round_trip_in_the_qt_encoding() {
        let samples = [
            "",
            "plain",
            "https://example.com/a?b=c",
            " padded ",
            "a;b,c",
            "quote\" back\\slash",
            "tab\tnew\nline",
            "@name",
            "ไทย 😀",
            "\u{1}f",
        ];
        for value in samples {
            assert_eq!(decode(&encode(value)), value, "{value:?}");
        }
        assert_eq!(encode("https://x/?a=b"), "\"https://x/?a=b\"");
        assert_eq!(encode("@x"), "@@x");
        // Qt 5 wrote non-Latin text as UTF-16 escapes.
        assert_eq!(decode("Zo\\xeb \\xd83d\\xde00"), "Zoë 😀");
        assert_eq!(decode("@Invalid()"), "");
    }

    #[test]
    fn preferences_are_validated_and_unknown_content_survives() {
        let root = TempDir::new();
        fs::create_dir_all(root.path().join("Sofafin")).unwrap();
        let text = "[General]\nfuture=1\nplaybackMode=bogus\nthemeSongs=false\n\n[Extra]\na=b\n";
        fs::write(root.path().join("Sofafin/client.ini"), text).unwrap();
        let mut settings = Settings::open_in(root.path());
        assert_eq!(settings.playback_mode(), "auto");
        assert!(!settings.theme_songs() && settings.fullscreen());
        settings.set_theme_song_volume(150);
        settings.set_ui_scale(f64::NAN);
        settings.set_bitrate(5);
        let mut reopened = Settings::open_in(root.path());
        assert_eq!(reopened.theme_song_volume(), 100);
        assert_eq!(reopened.ui_scale(), 1.0);
        assert_eq!(reopened.bitrate(), 1_000_000);
        reopened.put("bitrate", "-1");
        assert_eq!(reopened.bitrate(), 1_000_000);
        assert_eq!(reopened.get("future"), "1");
        assert!(fs::read_to_string(reopened.path()).unwrap().contains("[Extra]\na=b"));
    }
}
