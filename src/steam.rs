//! Detects Steam installations, adds Sofafin as a non-Steam shortcut in `shortcuts.vdf`,
//! and generates custom Steam artwork (media grid background with a dimmed Sofafin logo
//! overlay, plus the application icon).

use crate::http::{self, Method, Request};
use image::imageops::{self, FilterType};
use image::{ImageFormat, ImageReader, Limits, Rgba, RgbaImage};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use url::Url;

const LOGO_SVG: &[u8] = include_bytes!("../assets/logo.svg");
const APP_NAME: &str = "Sofafin";
const LAUNCH_OPTIONS: &str = "--fullscreen";
const MAX_TILES: usize = 24;
const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;

const HERO_SIZE: (u32, u32) = (1920, 620);
const WIDE_SIZE: (u32, u32) = (920, 430);
const PORTRAIT_SIZE: (u32, u32) = (600, 900);
const ICON_SIZE: u32 = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SteamUser {
    pub id: String,
    pub config_dir: PathBuf,
    pub shortcuts_path: PathBuf,
    pub grid_dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SteamInfo {
    pub root: PathBuf,
    pub users: Vec<SteamUser>,
    pub installed: bool,
    pub running_under_steam: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VdfValue {
    Map(Vec<(String, VdfValue)>),
    Str(String),
    Int(u32),
    Float(u32),
    U64(u64),
}

pub struct SteamInstaller {
    busy: bool,
    sender: Sender<Result<String, String>>,
    receiver: Receiver<Result<String, String>>,
}

impl SteamInstaller {
    pub fn new() -> SteamInstaller {
        let (sender, receiver) = mpsc::channel();
        SteamInstaller { busy: false, sender, receiver }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn install(&mut self, info: SteamInfo, media_urls: Vec<String>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = install_into_steam(&info, None, &media_urls);
            let _ = sender.send(result);
        });
    }

    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let result = self.receiver.try_recv().ok()?;
        self.busy = false;
        Some(result)
    }
}

impl Default for SteamInstaller {
    fn default() -> SteamInstaller {
        SteamInstaller::new()
    }
}

/// Detects a local Steam installation and whether Sofafin is already added to it.
pub fn detect() -> Option<SteamInfo> {
    let exe = crate::update::current_exe().ok();
    detect_with_roots(&candidate_roots(), exe.as_deref(), running_under_steam())
}

pub fn detect_with_roots(roots: &[PathBuf], exe: Option<&Path>, running_in_steam: bool) -> Option<SteamInfo> {
    let mut seen = HashSet::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let users = find_users(&canonical);
        if users.is_empty() {
            continue;
        }
        let installed = users.iter().any(|user| shortcut_exists(&user.shortcuts_path, exe));
        return Some(SteamInfo { root: canonical, users, installed, running_under_steam: running_in_steam });
    }
    None
}

fn running_under_steam() -> bool {
    ["SteamAppId", "SteamGameId"]
        .into_iter()
        .any(|name| std::env::var(name).ok().is_some_and(|val| !val.is_empty() && val != "0"))
}

fn candidate_roots() -> Vec<PathBuf> {
    if let Some(explicit) = std::env::var_os("SOFAFIN_STEAM_DIR").filter(|value| !value.is_empty()) {
        return vec![PathBuf::from(explicit)];
    }
    let mut roots = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(dir) = std::env::var_os(var) {
                roots.push(PathBuf::from(dir).join("Steam"));
            }
        }
    } else if cfg!(target_os = "macos") {
        if let Some(home) = std::env::home_dir() {
            roots.push(home.join("Library/Application Support/Steam"));
        }
    } else if let Some(home) = std::env::home_dir() {
        roots.push(home.join(".local/share/Steam"));
        roots.push(home.join(".steam/steam"));
        roots.push(home.join(".steam/debian-installation"));
        roots.push(home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"));
    }
    roots
}

fn find_users(root: &Path) -> Vec<SteamUser> {
    let userdata = root.join("userdata");
    let Ok(entries) = fs::read_dir(&userdata) else { return Vec::new() };
    let recent = most_recent_account(&root.join("config/loginusers.vdf"));
    let mut users: Vec<SteamUser> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let id = entry.file_name().to_str()?.to_string();
            if id.is_empty() || id == "0" || !id.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let config_dir = path.join("config");
            Some(SteamUser {
                id,
                shortcuts_path: config_dir.join("shortcuts.vdf"),
                grid_dir: config_dir.join("grid"),
                config_dir,
            })
        })
        .collect();
    users.sort_by(|a, b| {
        let a_recent = recent.as_deref() == Some(a.id.as_str());
        let b_recent = recent.as_deref() == Some(b.id.as_str());
        b_recent.cmp(&a_recent).then_with(|| a.id.cmp(&b.id))
    });
    users
}

/// Extracts the most recently logged-in Steam account ID from text `loginusers.vdf`, if present.
fn most_recent_account(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let mut current_id: Option<u64> = None;
    for line in text.lines() {
        let tokens: Vec<&str> = line.split('"').enumerate().filter(|(i, _)| i % 2 == 1).map(|(_, s)| s).collect();
        match tokens.as_slice() {
            [id] if id.len() >= 17 && id.bytes().all(|b| b.is_ascii_digit()) => {
                current_id = id.parse::<u64>().ok();
            }
            [key, value] if key.eq_ignore_ascii_case("MostRecent") && *value == "1" => {
                if let Some(account) = current_id.and_then(|id64| id64.checked_sub(STEAM_ID64_BASE)) {
                    return Some(account.to_string());
                }
            }
            _ => {}
        }
    }
    None
}

fn shortcut_exists(path: &Path, exe: Option<&Path>) -> bool {
    let Ok(bytes) = fs::read(path) else { return false };
    let Ok(root) = parse_vdf(&bytes) else { return false };
    let Some(VdfValue::Map(shortcuts)) = get_field(&root, "shortcuts") else { return false };
    let canonical_exe = exe.and_then(|path| fs::canonicalize(path).ok().or_else(|| Some(path.to_path_buf())));
    shortcuts.iter().any(|(_, entry)| {
        let VdfValue::Map(fields) = entry else { return false };
        matches_sofafin(fields, canonical_exe.as_deref())
    })
}

fn matches_sofafin(fields: &[(String, VdfValue)], canonical_exe: Option<&Path>) -> bool {
    if let Some(VdfValue::Str(name)) = get_field(fields, "AppName")
        && name.eq_ignore_ascii_case(APP_NAME)
    {
        return true;
    }
    if let (Some(VdfValue::Str(exe_str)), Some(target)) = (get_field(fields, "Exe"), canonical_exe) {
        let unquoted = Path::new(exe_str.trim().trim_matches('"'));
        let candidate = fs::canonicalize(unquoted).unwrap_or_else(|_| unquoted.to_path_buf());
        if candidate == target {
            return true;
        }
    }
    false
}

/// Adds or updates Sofafin in the active Steam user's `shortcuts.vdf` along with custom
/// background artwork (user's media grid with slight dim + Sofafin logo overlay) and icon.
pub fn install_into_steam(
    info: &SteamInfo,
    exe_override: Option<&Path>,
    media_urls: &[String],
) -> Result<String, String> {
    let Some(user) = info.users.first() else {
        return Err("No Steam user profile was found.".into());
    };
    let exe = match exe_override {
        Some(path) => path.to_path_buf(),
        None => {
            crate::update::current_exe().map_err(|error| format!("Could not locate Sofafin executable: {error}"))?
        }
    };
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    let tiles = download_media_tiles(media_urls);
    install_for_user(user, &exe, &tiles)?;
    Ok("Added Sofafin to Steam with a custom media grid background and icon. Restart Steam if it is running to see the shortcut.".into())
}

pub fn install_for_user(user: &SteamUser, exe: &Path, tiles: &[RgbaImage]) -> Result<u32, String> {
    fs::create_dir_all(&user.config_dir).map_err(|error| format!("Could not create Steam config folder: {error}"))?;
    fs::create_dir_all(&user.grid_dir).map_err(|error| format!("Could not create Steam grid folder: {error}"))?;

    let mut root = match fs::read(&user.shortcuts_path) {
        Ok(bytes) if !bytes.is_empty() => {
            parse_vdf(&bytes).map_err(|error| format!("Could not read Steam shortcuts.vdf: {error}"))?
        }
        _ => Vec::new(),
    };

    let exe_quoted = format!("\"{}\"", exe.display());
    let app_id = shortcut_app_id(&exe_quoted, APP_NAME);
    let icon_path = user.grid_dir.join(format!("{app_id}_icon.png"));

    write_artwork(&user.grid_dir, app_id, tiles)?;
    upsert_shortcut(&mut root, exe, &icon_path, app_id);

    let encoded = write_vdf(&root);
    write_atomic(&user.shortcuts_path, &encoded)
        .map_err(|error| format!("Could not save Steam shortcuts.vdf: {error}"))?;
    Ok(app_id)
}

/// Valve's CRC32 shortcut AppID (`crc32(Exe + AppName) | 0x80000000`).
pub fn shortcut_app_id(exe: &str, app_name: &str) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(exe.as_bytes());
    hasher.update(app_name.as_bytes());
    hasher.finalize() | 0x8000_0000
}

fn upsert_shortcut(root: &mut Vec<(String, VdfValue)>, exe: &Path, icon_path: &Path, app_id: u32) {
    let exe_quoted = format!("\"{}\"", exe.display());
    let start_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let start_dir_quoted = format!("\"{}\"", start_dir.display());
    let icon_str = icon_path.to_string_lossy().into_owned();

    if !root.iter().any(|(key, _)| key.eq_ignore_ascii_case("shortcuts")) {
        root.push(("shortcuts".into(), VdfValue::Map(Vec::new())));
    }
    let Some((_, VdfValue::Map(shortcuts))) = root.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case("shortcuts"))
    else {
        return;
    };

    let canonical_exe = fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    if let Some((_, VdfValue::Map(existing))) = shortcuts
        .iter_mut()
        .find(|(_, value)| matches!(value, VdfValue::Map(fields) if matches_sofafin(fields, Some(&canonical_exe))))
    {
        set_field(existing, "appid", VdfValue::Int(app_id));
        set_field(existing, "AppName", VdfValue::Str(APP_NAME.into()));
        set_field(existing, "Exe", VdfValue::Str(exe_quoted));
        set_field(existing, "StartDir", VdfValue::Str(start_dir_quoted));
        set_field(existing, "icon", VdfValue::Str(icon_str));
        set_field(existing, "LaunchOptions", VdfValue::Str(LAUNCH_OPTIONS.into()));
        return;
    }

    let next_index = shortcuts.iter().filter_map(|(key, _)| key.parse::<usize>().ok()).max().map_or(0, |max| max + 1);

    let entry = vec![
        ("appid".into(), VdfValue::Int(app_id)),
        ("AppName".into(), VdfValue::Str(APP_NAME.into())),
        ("Exe".into(), VdfValue::Str(exe_quoted)),
        ("StartDir".into(), VdfValue::Str(start_dir_quoted)),
        ("icon".into(), VdfValue::Str(icon_str)),
        ("ShortcutPath".into(), VdfValue::Str(String::new())),
        ("LaunchOptions".into(), VdfValue::Str(LAUNCH_OPTIONS.into())),
        ("IsHidden".into(), VdfValue::Int(0)),
        ("AllowDesktopConfig".into(), VdfValue::Int(1)),
        ("AllowOverlay".into(), VdfValue::Int(1)),
        ("OpenVR".into(), VdfValue::Int(0)),
        ("Devkit".into(), VdfValue::Int(0)),
        ("DevkitGameID".into(), VdfValue::Str(String::new())),
        ("DevkitOverrideAppID".into(), VdfValue::Int(0)),
        ("LastPlayTime".into(), VdfValue::Int(0)),
        ("FlatpakAppID".into(), VdfValue::Str(String::new())),
        ("tags".into(), VdfValue::Map(Vec::new())),
    ];
    shortcuts.push((next_index.to_string(), VdfValue::Map(entry)));
}

fn get_field<'a>(fields: &'a [(String, VdfValue)], name: &str) -> Option<&'a VdfValue> {
    fields.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value)
}

fn set_field(fields: &mut Vec<(String, VdfValue)>, name: &str, value: VdfValue) {
    if let Some((_, existing)) = fields.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        *existing = value;
    } else {
        fields.push((name.into(), value));
    }
}

// Binary VDF parser & writer

pub fn parse_vdf(bytes: &[u8]) -> Result<Vec<(String, VdfValue)>, String> {
    let mut cursor = 0;
    parse_map(bytes, &mut cursor, true)
}

fn parse_map(bytes: &[u8], cursor: &mut usize, top_level: bool) -> Result<Vec<(String, VdfValue)>, String> {
    let mut entries = Vec::new();
    while *cursor < bytes.len() {
        let tag = bytes[*cursor];
        *cursor += 1;
        if tag == 0x08 {
            return Ok(entries);
        }
        let key = read_cstr(bytes, cursor)?;
        let value = match tag {
            0x00 => VdfValue::Map(parse_map(bytes, cursor, false)?),
            0x01 => VdfValue::Str(read_cstr(bytes, cursor)?),
            0x02 => VdfValue::Int(read_u32(bytes, cursor)?),
            0x03 => VdfValue::Float(read_u32(bytes, cursor)?),
            0x07 => VdfValue::U64(read_u64(bytes, cursor)?),
            other => return Err(format!("Unsupported binary VDF field type 0x{other:02x}")),
        };
        entries.push((key, value));
    }
    if top_level { Ok(entries) } else { Err("Unexpected end of binary VDF map".into()) }
}

fn read_cstr(bytes: &[u8], cursor: &mut usize) -> Result<String, String> {
    let rest = &bytes[*cursor..];
    let Some(nul) = rest.iter().position(|&b| b == 0) else {
        return Err("Unterminated string in binary VDF".into());
    };
    let text = String::from_utf8_lossy(&rest[..nul]).into_owned();
    *cursor += nul + 1;
    Ok(text)
}

fn read_u32(bytes: &[u8], cursor: &mut usize) -> Result<u32, String> {
    let slice = bytes.get(*cursor..*cursor + 4).ok_or("Truncated integer in binary VDF")?;
    *cursor += 4;
    Ok(u32::from_le_bytes(slice.try_into().expect("4 bytes")))
}

fn read_u64(bytes: &[u8], cursor: &mut usize) -> Result<u64, String> {
    let slice = bytes.get(*cursor..*cursor + 8).ok_or("Truncated 64-bit integer in binary VDF")?;
    *cursor += 8;
    Ok(u64::from_le_bytes(slice.try_into().expect("8 bytes")))
}

pub fn write_vdf(entries: &[(String, VdfValue)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_map(entries, &mut out);
    out.push(0x08);
    out
}

fn write_map(entries: &[(String, VdfValue)], out: &mut Vec<u8>) {
    for (key, value) in entries {
        match value {
            VdfValue::Map(children) => {
                out.push(0x00);
                write_cstr(key, out);
                write_map(children, out);
                out.push(0x08);
            }
            VdfValue::Str(text) => {
                out.push(0x01);
                write_cstr(key, out);
                write_cstr(text, out);
            }
            VdfValue::Int(num) => {
                out.push(0x02);
                write_cstr(key, out);
                out.extend_from_slice(&num.to_le_bytes());
            }
            VdfValue::Float(bits) => {
                out.push(0x03);
                write_cstr(key, out);
                out.extend_from_slice(&bits.to_le_bytes());
            }
            VdfValue::U64(num) => {
                out.push(0x07);
                write_cstr(key, out);
                out.extend_from_slice(&num.to_le_bytes());
            }
        }
    }
}

fn write_cstr(text: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(text.as_bytes());
    out.push(0);
}

// Artwork downloading & composition

fn download_media_tiles(urls: &[String]) -> Vec<RgbaImage> {
    let agent = http::agent();
    let mut tiles = Vec::new();
    let mut seen = HashSet::new();
    for raw in urls {
        if tiles.len() >= MAX_TILES {
            break;
        }
        if raw.is_empty() || !seen.insert(raw.as_str()) {
            continue;
        }
        let Ok(url) = Url::parse(raw) else { continue };
        let request =
            Request { method: Method::Get, url, body: Vec::new(), authorization: String::new(), ordered: false };
        let response = http::fetch(&agent, &request);
        if response.failed || response.status != 200 {
            continue;
        }
        if let Some(image) = decode_image(&response.body) {
            tiles.push(image);
        }
    }
    tiles
}

fn decode_image(bytes: &[u8]) -> Option<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

pub fn render_logo(size: u32) -> Result<RgbaImage, String> {
    let tree = resvg::usvg::Tree::from_data(LOGO_SVG, &resvg::usvg::Options::default())
        .map_err(|error| format!("Could not parse Sofafin logo SVG: {error}"))?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or("Invalid logo size.")?;
    let svg_size = tree.size();
    let sx = size as f32 / svg_size.width();
    let sy = size as f32 / svg_size.height();
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut());

    let mut rgba = RgbaImage::new(size, size);
    for (dst, pixel) in rgba.pixels_mut().zip(pixmap.pixels()) {
        let straight = pixel.demultiply();
        *dst = Rgba([straight.red(), straight.green(), straight.blue(), straight.alpha()]);
    }
    Ok(rgba)
}

fn write_artwork(grid_dir: &Path, app_id: u32, tiles: &[RgbaImage]) -> Result<(), String> {
    let icon = render_logo(ICON_SIZE)?;
    let logo_hi = render_logo(512)?;

    save_png(&grid_dir.join(format!("{app_id}_icon.png")), &icon)?;
    for (suffix, (width, height)) in [("_hero.png", HERO_SIZE), (".png", WIDE_SIZE), ("p.png", PORTRAIT_SIZE)] {
        let image = compose_grid_background(tiles, &logo_hi, width, height);
        save_png(&grid_dir.join(format!("{app_id}{suffix}")), &image)?;
    }
    Ok(())
}

fn save_png(path: &Path, image: &RgbaImage) -> Result<(), String> {
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(|error| format!("Could not encode {}: {error}", path.display()))?;
    write_atomic(path, &bytes.into_inner()).map_err(|error| format!("Could not write {}: {error}", path.display()))
}

/// Builds a Steam artwork image from the user's media posters laid out in a clean grid,
/// applies a slight dim for legibility, and overlays the Sofafin logo on top.
pub fn compose_grid_background(tiles: &[RgbaImage], logo: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba([19, 20, 21, 255]));

    let (cols, rows, gap) = if width * 2 >= height * 5 {
        (9u32, 2u32, 12i32)
    } else if width > height {
        (6u32, 2u32, 10i32)
    } else {
        (3u32, 3u32, 10i32)
    };

    // Slightly oversize the grid so outer posters bleed past the edges cleanly.
    let bleed = gap * 2;
    let total_w = width as i32 + bleed * 2;
    let total_h = height as i32 + bleed * 2;
    let cell_w = ((total_w - gap * (cols as i32 - 1)) / cols as i32).max(16) as u32;
    let cell_h = ((total_h - gap * (rows as i32 - 1)) / rows as i32).max(16) as u32;
    let grid_w = cell_w as i32 * cols as i32 + gap * (cols as i32 - 1);
    let grid_h = cell_h as i32 * rows as i32 + gap * (rows as i32 - 1);
    let origin_x = (width as i32 - grid_w) / 2;
    let origin_y = (height as i32 - grid_h) / 2;

    let mut prepared: Vec<RgbaImage> = tiles.iter().map(|tile| cover_resize(tile, cell_w, cell_h, 8)).collect();
    if prepared.is_empty() {
        prepared = fallback_tiles(cell_w, cell_h);
    }

    for row in 0..rows {
        for col in 0..cols {
            let idx = (row as usize * (cols as usize + 1) + col as usize) % prepared.len();
            let x = origin_x + col as i32 * (cell_w as i32 + gap);
            let y = origin_y + row as i32 * (cell_h as i32 + gap);
            blit_alpha(&mut canvas, &prepared[idx], x, y);
        }
    }

    // Apply a slight dim over the media grid with a gentle center radial cushion behind the logo.
    apply_dim(&mut canvas, 0.36, 0.20);

    // Overlay the Sofafin logo centered on top with a soft drop shadow.
    let logo_size = ((width.min(height) as f32) * 0.42).round().max(48.0) as u32;
    let scaled_logo = imageops::resize(logo, logo_size, logo_size, FilterType::Lanczos3);
    let logo_x = (width as i32 - logo_size as i32) / 2;
    let logo_y = (height as i32 - logo_size as i32) / 2;
    draw_logo_shadow(&mut canvas, logo_x, logo_y, logo_size);
    blit_alpha(&mut canvas, &scaled_logo, logo_x, logo_y);

    canvas
}

fn cover_resize(source: &RgbaImage, width: u32, height: u32, radius: u32) -> RgbaImage {
    let (sw, sh) = source.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::from_pixel(width, height, Rgba([24, 34, 44, 255]));
    }
    let scale = (f64::from(sw) / f64::from(width)).min(f64::from(sh) / f64::from(height));
    let crop = |wanted: u32, available: u32| ((f64::from(wanted) * scale).round() as u32).clamp(1, available);
    let (cw, ch) = (crop(width, sw), crop(height, sh));
    let view = imageops::crop_imm(source, (sw - cw) / 2, (sh - ch) / 2, cw, ch);
    let mut resized = imageops::resize(&*view, width, height, FilterType::Triangle);
    round_corners(&mut resized, radius);
    resized
}

fn fallback_tiles(width: u32, height: u32) -> Vec<RgbaImage> {
    const PALETTE: [[u8; 3]; 4] = [[24, 42, 58], [20, 34, 48], [29, 49, 66], [22, 37, 52]];
    PALETTE
        .into_iter()
        .map(|[r, g, b]| {
            let mut tile = RgbaImage::from_fn(width, height, |_, y| {
                let t = y as f32 / height.max(1) as f32;
                let shade = 1.0 - 0.18 * t;
                Rgba([(r as f32 * shade) as u8, (g as f32 * shade) as u8, (b as f32 * shade) as u8, 255])
            });
            round_corners(&mut tile, 8);
            tile
        })
        .collect()
}

fn round_corners(picture: &mut RgbaImage, radius: u32) {
    let (width, height) = picture.dimensions();
    let radius = radius.min(width / 2).min(height / 2);
    let r = f64::from(radius);
    for y in 0..radius {
        for x in 0..radius {
            let distance = (r - f64::from(x) - 0.5).hypot(r - f64::from(y) - 0.5);
            let coverage = (r - distance + 0.5).clamp(0.0, 1.0);
            if coverage < 1.0 {
                for (x, y) in [(x, y), (width - 1 - x, y), (x, height - 1 - y), (width - 1 - x, height - 1 - y)] {
                    let Rgba([.., alpha]) = picture.get_pixel_mut(x, y);
                    *alpha = (f64::from(*alpha) * coverage).round() as u8;
                }
            }
        }
    }
}

fn apply_dim(canvas: &mut RgbaImage, base_dim: f32, center_boost: f32) {
    let (width, height) = canvas.dimensions();
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    let radius = width.min(height) as f32 * 0.55;
    for (x, y, pixel) in canvas.enumerate_pixels_mut() {
        let dx = x as f32 - cx;
        let dy = y as f32 - cy;
        let dist = (dx * dx + dy * dy).sqrt();
        let center = (1.0 - (dist / radius).min(1.0)).powi(2);
        let dim = (base_dim + center_boost * center).clamp(0.0, 0.85);
        let keep = 1.0 - dim;
        // Blend slightly toward Sofafin's dark background (#131415) for a clean dim.
        pixel.0[0] = (pixel.0[0] as f32 * keep + 19.0 * dim * 0.35).round().min(255.0) as u8;
        pixel.0[1] = (pixel.0[1] as f32 * keep + 20.0 * dim * 0.35).round().min(255.0) as u8;
        pixel.0[2] = (pixel.0[2] as f32 * keep + 21.0 * dim * 0.35).round().min(255.0) as u8;
    }
}

fn draw_logo_shadow(canvas: &mut RgbaImage, logo_x: i32, logo_y: i32, logo_size: u32) {
    let (cw, ch) = (canvas.width() as i32, canvas.height() as i32);
    let pad = (logo_size as f32 * 0.22).round() as i32;
    let cx = logo_x as f32 + logo_size as f32 * 0.5;
    let cy = logo_y as f32 + logo_size as f32 * 0.5 + logo_size as f32 * 0.04;
    let half = logo_size as f32 * 0.5;
    let corner = logo_size as f32 * (15.0 / 64.0);
    let spread = (pad as f32).max(1.0);

    let x0 = (logo_x - pad).max(0);
    let y0 = (logo_y - pad).max(0);
    let x1 = (logo_x + logo_size as i32 + pad).min(cw);
    let y1 = (logo_y + logo_size as i32 + pad).min(ch);

    for y in y0..y1 {
        for x in x0..x1 {
            // Signed distance to the rounded-square logo box.
            let qx = (x as f32 + 0.5 - cx).abs() - (half - corner);
            let qy = (y as f32 + 0.5 - cy).abs() - (half - corner);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - corner;
            let falloff = if dist <= 0.0 { 1.0 } else { (1.0 - (dist / spread).min(1.0)).powi(2) };
            let alpha = 0.45 * falloff;
            if alpha > 0.001 {
                let pixel = canvas.get_pixel_mut(x as u32, y as u32);
                let keep = 1.0 - alpha;
                pixel.0[0] = (pixel.0[0] as f32 * keep).round() as u8;
                pixel.0[1] = (pixel.0[1] as f32 * keep).round() as u8;
                pixel.0[2] = (pixel.0[2] as f32 * keep).round() as u8;
            }
        }
    }
}

fn blit_alpha(dst: &mut RgbaImage, src: &RgbaImage, dx: i32, dy: i32) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let x_start = (-dx).max(0);
    let y_start = (-dy).max(0);
    let x_end = sw.min(dw - dx);
    let y_end = sh.min(dh - dy);
    for sy in y_start..y_end {
        for sx in x_start..x_end {
            let s = src.get_pixel(sx as u32, sy as u32).0;
            let a = s[3] as f32 / 255.0;
            if a <= 0.0 {
                continue;
            }
            let d = dst.get_pixel_mut((dx + sx) as u32, (dy + sy) as u32);
            if s[3] == 255 {
                *d = Rgba(s);
            } else {
                let inv = 1.0 - a;
                d.0[0] = (s[0] as f32 * a + d.0[0] as f32 * inv).round().min(255.0) as u8;
                d.0[1] = (s[1] as f32 * a + d.0[1] as f32 * inv).round().min(255.0) as u8;
                d.0[2] = (s[2] as f32 * a + d.0[2] as f32 * inv).round().min(255.0) as u8;
                d.0[3] = 255;
            }
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let staged = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut file = File::create(&staged)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&staged, path).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    #[test]
    fn binary_vdf_round_trips_and_preserves_existing_shortcuts() {
        let dir = TempDir::new();
        let root = dir.path().join("Steam");
        let user_config = root.join("userdata/123456/config");
        fs::create_dir_all(&user_config).unwrap();

        // Write an existing non-Steam game shortcut first.
        let existing = vec![(
            "shortcuts".into(),
            VdfValue::Map(vec![(
                "0".into(),
                VdfValue::Map(vec![
                    ("appid".into(), VdfValue::Int(0x8000_1234)),
                    ("AppName".into(), VdfValue::Str("Other Game".into())),
                    ("Exe".into(), VdfValue::Str("\"/usr/bin/other\"".into())),
                    ("StartDir".into(), VdfValue::Str("\"/usr/bin\"".into())),
                    ("tags".into(), VdfValue::Map(vec![("0".into(), VdfValue::Str("Favorites".into()))])),
                ]),
            )]),
        )];
        let encoded = write_vdf(&existing);
        assert_eq!(parse_vdf(&encoded).unwrap(), existing);
        fs::write(user_config.join("shortcuts.vdf"), &encoded).unwrap();

        let fake_exe = dir.path().join("sofafin");
        fs::write(&fake_exe, b"bin").unwrap();

        // Detect Steam before adding Sofafin.
        let info = detect_with_roots(std::slice::from_ref(&root), Some(&fake_exe), false).unwrap();
        assert!(!info.installed);
        assert_eq!(info.users.len(), 1);
        assert_eq!(info.users[0].id, "123456");

        // Install Sofafin with sample media tiles.
        let tiles = vec![
            RgbaImage::from_pixel(120, 180, Rgba([220, 60, 60, 255])),
            RgbaImage::from_pixel(120, 180, Rgba([60, 200, 80, 255])),
        ];
        let app_id = install_for_user(&info.users[0], &fake_exe, &tiles).unwrap();
        assert_ne!(app_id & 0x8000_0000, 0);

        // Existing shortcut is preserved and Sofafin was added cleanly.
        let updated = parse_vdf(&fs::read(user_config.join("shortcuts.vdf")).unwrap()).unwrap();
        let Some(VdfValue::Map(shortcuts)) = get_field(&updated, "shortcuts") else { panic!("missing shortcuts") };
        assert_eq!(shortcuts.len(), 2);
        let VdfValue::Map(first) = &shortcuts[0].1 else { panic!() };
        assert_eq!(get_field(first, "AppName"), Some(&VdfValue::Str("Other Game".into())));
        let VdfValue::Map(second) = &shortcuts[1].1 else { panic!() };
        assert_eq!(get_field(second, "AppName"), Some(&VdfValue::Str("Sofafin".into())));
        assert_eq!(get_field(second, "LaunchOptions"), Some(&VdfValue::Str("--fullscreen".into())));
        assert_eq!(get_field(second, "appid"), Some(&VdfValue::Int(app_id)));

        // Grid artwork & icon files were written and are valid PNGs of expected sizes.
        let grid = &info.users[0].grid_dir;
        for (file, expected_size) in [
            (format!("{app_id}_icon.png"), (ICON_SIZE, ICON_SIZE)),
            (format!("{app_id}_hero.png"), HERO_SIZE),
            (format!("{app_id}.png"), WIDE_SIZE),
            (format!("{app_id}p.png"), PORTRAIT_SIZE),
        ] {
            let decoded = ImageReader::open(grid.join(&file)).unwrap().decode().unwrap();
            assert_eq!((decoded.width(), decoded.height()), expected_size, "{file}");
        }

        // Re-detecting now sees Sofafin as installed, and re-installing updates in place without duplicating.
        let after = detect_with_roots(&[root], Some(&fake_exe), false).unwrap();
        assert!(after.installed);
        install_for_user(&after.users[0], &fake_exe, &tiles).unwrap();
        let reupdated = parse_vdf(&fs::read(user_config.join("shortcuts.vdf")).unwrap()).unwrap();
        let Some(VdfValue::Map(shortcuts)) = get_field(&reupdated, "shortcuts") else { panic!() };
        assert_eq!(shortcuts.len(), 2);
    }

    #[test]
    fn media_grid_background_dims_posters_and_overlays_logo() {
        let logo = render_logo(256).unwrap();
        assert_eq!(logo.dimensions(), (256, 256));
        // Center of the rendered logo should contain Sofafin's bright sky-blue stroke or navy fill.
        assert!(logo.get_pixel(128, 128).0[3] > 200);

        // Bright white media tile so we can verify the slight dim is applied around the edges
        // and the logo sits on top in the center.
        let bright = RgbaImage::from_pixel(100, 150, Rgba([240, 240, 240, 255]));
        let composed = compose_grid_background(&[bright], &logo, 920, 430);

        // A point inside a tile away from the logo should be dimmed relative to 240, yet still bright enough to see.
        let edge_pixel = composed.get_pixel(80, 80).0;
        assert!(edge_pixel[0] > 90 && edge_pixel[0] < 190, "expected slight dim, got {edge_pixel:?}");

        // Center pixel should show the Sofafin logo (predominantly blue-ish navy/cyan, NOT neutral grey).
        let center_pixel = composed.get_pixel(460, 215).0;
        assert!(
            center_pixel[2] > center_pixel[0] + 15,
            "expected Sofafin logo overlaid at center, got {center_pixel:?}"
        );
    }

    #[test]
    fn shortcut_app_id_sets_high_bit_deterministically() {
        let id = shortcut_app_id("\"/home/deck/.local/bin/sofafin\"", "Sofafin");
        assert_ne!(id & 0x8000_0000, 0);
        assert_eq!(id, shortcut_app_id("\"/home/deck/.local/bin/sofafin\"", "Sofafin"));
        assert_ne!(id, shortcut_app_id("\"/usr/bin/sofafin\"", "Sofafin"));
    }

    #[test]
    fn prefers_most_recent_steam_user_from_loginusers() {
        let dir = TempDir::new();
        let root = dir.path().join("Steam");
        fs::create_dir_all(root.join("userdata/100")).unwrap();
        fs::create_dir_all(root.join("userdata/200")).unwrap();
        fs::create_dir_all(root.join("config")).unwrap();
        let steam64 = STEAM_ID64_BASE + 200;
        fs::write(
            root.join("config/loginusers.vdf"),
            format!("\"users\"\n{{\n\t\"{steam64}\"\n\t{{\n\t\t\"MostRecent\"\t\t\"1\"\n\t}}\n}}\n"),
        )
        .unwrap();
        let info = detect_with_roots(&[root], None, false).unwrap();
        assert_eq!(info.users[0].id, "200");
    }
}
