//! Checks GitHub Releases for newer builds, verifies SHA-256 checksums, and replaces the
//! running executable atomically.

use crate::http;
use crate::playback::same_origin;
use flate2::read::GzDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fmt;
use std::fs::{self, File};
use std::io::{Cursor, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use ureq::{Agent, http as ureq_http};
use url::Url;

pub const DEFAULT_RELEASE_URL: &str = "https://api.github.com/repos/ChokunPlayZ/sofafin/releases/latest";

const MAX_REDIRECTS: usize = 10;
const MAX_JSON_BYTES: u64 = 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;

/// Cached executable path captured before any self-update unlinks the running binary.
static INITIAL_EXE: OnceLock<PathBuf> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let trimmed = text.trim();
        let without_v = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_string())),
            Some(_) => return None,
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version { major, minor, patch, pre })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => compare_prerelease(left, right),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(left: &str, right: &str) -> Ordering {
    for (a, b) in left.split('.').zip(right.split('.')) {
        let ord = match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => a.cmp(b),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    left.split('.').count().cmp(&right.split('.').count())
}

pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("CARGO_PKG_VERSION is valid SemVer")
}

pub fn current_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    pub notes: String,
    pub asset_name: String,
    pub asset_url: String,
    pub sha256: Option<String>,
    pub checksum_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateEvent {
    Checked { manual: bool, result: Result<Option<Release>, String> },
    Installed { version: String, result: Result<PathBuf, String> },
}

pub struct Updater {
    url: String,
    current: Version,
    platform: String,
    target_exe: Option<PathBuf>,
    busy: bool,
    sender: Sender<UpdateEvent>,
    receiver: Receiver<UpdateEvent>,
}

impl Updater {
    pub fn new() -> Updater {
        remember_current_exe();
        let url = std::env::var("SOFAFIN_UPDATE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_RELEASE_URL.into());
        Updater::with_config(url, current_version(), current_platform(), None)
    }

    pub fn with_config(url: String, current: Version, platform: String, target_exe: Option<PathBuf>) -> Updater {
        let (sender, receiver) = mpsc::channel();
        Updater { url, current, platform, target_exe, busy: false, sender, receiver }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn check(&mut self, manual: bool) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (url, current, platform, sender) =
            (self.url.clone(), self.current.clone(), self.platform.clone(), self.sender.clone());
        thread::spawn(move || {
            let result = check_release(&url, &current, &platform);
            let _ = sender.send(UpdateEvent::Checked { manual, result });
        });
    }

    pub fn install(&mut self, release: Release) {
        if self.busy {
            return;
        }
        self.busy = true;
        let version = release.version.to_string();
        let target_exe = self.target_exe.clone();
        let sender = self.sender.clone();
        thread::spawn(move || {
            let result = install_release(&release, target_exe.as_deref());
            let _ = sender.send(UpdateEvent::Installed { version, result });
        });
    }

    pub fn poll(&mut self) -> Option<UpdateEvent> {
        let event = self.receiver.try_recv().ok()?;
        self.busy = false;
        Some(event)
    }
}

impl Default for Updater {
    fn default() -> Updater {
        Updater::new()
    }
}

/// Records the current executable path at startup before any self-update replaces it on disk.
pub fn remember_current_exe() {
    if INITIAL_EXE.get().is_some() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let normalized = normalize_exe_path(exe);
        let resolved = fs::canonicalize(&normalized).unwrap_or(normalized);
        let _ = INITIAL_EXE.set(resolved);
    }
}

/// Returns the running executable's path, handling Linux's `" (deleted)"` suffix on
/// `/proc/self/exe` after an atomic self-update replaces the binary on disk.
pub fn current_exe() -> std::io::Result<PathBuf> {
    match std::env::current_exe() {
        Ok(exe) => {
            let normalized = normalize_exe_path(exe);
            if normalized.is_file() {
                return Ok(normalized);
            }
            if let Some(initial) = INITIAL_EXE.get().filter(|path| path.is_file()) {
                return Ok(initial.clone());
            }
            Ok(normalized)
        }
        Err(error) => INITIAL_EXE.get().cloned().ok_or(error),
    }
}

/// Resolves the executable path to launch when restarting after an update.
pub fn resolve_restart_exe(preferred: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = preferred.filter(|path| path.is_file()) {
        return Ok(path.to_path_buf());
    }
    if let Ok(exe) = current_exe()
        && exe.is_file()
    {
        return Ok(exe);
    }
    if let Some(initial) = INITIAL_EXE.get().filter(|path| path.is_file()) {
        return Ok(initial.clone());
    }
    if let Some(arg0) = std::env::args_os().next().map(PathBuf::from)
        && arg0.components().count() > 1
        && arg0.is_file()
    {
        return Ok(arg0);
    }
    Err("Could not locate Sofafin executable to restart.".into())
}

fn normalize_exe_path(exe: PathBuf) -> PathBuf {
    if exe.is_file() {
        return exe;
    }
    if let Some(stripped) = strip_deleted_suffix(&exe)
        && stripped.is_file()
    {
        return stripped;
    }
    exe
}

fn strip_deleted_suffix(path: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().strip_suffix(b" (deleted)").map(|bytes| PathBuf::from(OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        path.to_str().and_then(|text| text.strip_suffix(" (deleted)")).map(PathBuf::from)
    }
}

/// Removes a leftover previous executable renamed during a Windows self-update.
pub fn cleanup_old_binary() {
    remember_current_exe();
    #[cfg(windows)]
    if let Ok(exe) = current_exe() {
        let old = old_windows_path(&exe);
        let _ = fs::remove_file(old);
    }
}

/// Launches the updated executable with the same command-line arguments.
pub fn restart_current_process() -> Result<(), String> {
    let exe = resolve_restart_exe(None)?;
    restart_with(&exe)
}

/// Launches `exe` with the current command-line arguments.
/// On Unix, replaces this process in place (`exec`) so supervisors like gamescope and Steam
/// keep the same PID and session alive instead of tearing down when the old process exits.
pub fn restart_with(exe: &Path) -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = Command::new(exe).args(&args).exec();
        Err(format!("Could not restart Sofafin ({}): {error}", exe.display()))
    }
    #[cfg(not(unix))]
    {
        Command::new(exe)
            .args(&args)
            .spawn()
            .map_err(|error| format!("Could not restart Sofafin ({}): {error}", exe.display()))?;
        Ok(())
    }
}

pub fn check_release(url: &str, current: &Version, platform: &str) -> Result<Option<Release>, String> {
    let url = Url::parse(url).map_err(|_| "Invalid update URL.".to_string())?;
    let agent = http::agent();
    let bytes = fetch_github(&agent, &url, MAX_JSON_BYTES, true)?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Could not read release information from GitHub.".to_string())?;
    parse_release(&value, current, platform)
}

pub fn parse_release(value: &Value, current: &Version, platform: &str) -> Result<Option<Release>, String> {
    if value["draft"].as_bool().unwrap_or(false) {
        return Ok(None);
    }
    let tag = value["tag_name"].as_str().unwrap_or("").trim();
    let version = Version::parse(tag).ok_or_else(|| "GitHub release has an unrecognized version tag.".to_string())?;
    if version <= *current {
        return Ok(None);
    }
    let assets = value["assets"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let suffix = format!("-{platform}.tar.gz");
    let asset = assets.iter().find(|asset| {
        asset["name"].as_str().is_some_and(|name| name.starts_with("sofafin-") && name.ends_with(&suffix))
    });
    let Some(asset) = asset else {
        return Err(format!("Sofafin {version} is available on GitHub, but no build was published for {platform}."));
    };
    let asset_name = asset["name"].as_str().unwrap_or("").to_string();
    let asset_url = asset["browser_download_url"]
        .as_str()
        .filter(|url| !url.is_empty())
        .ok_or_else(|| "Release asset is missing a download URL.".to_string())?
        .to_string();
    let sha256 = asset["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|hex| is_sha256_hex(hex))
        .map(str::to_ascii_lowercase);
    let sidecar_name = format!("{asset_name}.sha256");
    let checksum_url = assets
        .iter()
        .find(|candidate| candidate["name"].as_str() == Some(sidecar_name.as_str()))
        .or_else(|| assets.iter().find(|candidate| candidate["name"].as_str() == Some("SHA256SUMS.txt")))
        .and_then(|candidate| candidate["browser_download_url"].as_str())
        .filter(|url| !url.is_empty())
        .map(String::from);
    let notes = value["body"].as_str().unwrap_or("").trim().to_string();
    Ok(Some(Release { version, tag: tag.to_string(), notes, asset_name, asset_url, sha256, checksum_url }))
}

pub fn install_release(release: &Release, target_exe: Option<&Path>) -> Result<PathBuf, String> {
    let exe = match target_exe {
        Some(path) => path.to_path_buf(),
        None => current_exe().map_err(|error| format!("Could not locate Sofafin executable: {error}"))?,
    };
    let exe = fs::canonicalize(&exe).unwrap_or(exe);
    ensure_writable(&exe)?;

    let agent = http::agent();
    let expected_sha256 = resolve_sha256(&agent, release)?;
    let asset_url = Url::parse(&release.asset_url).map_err(|_| "Release download URL is invalid.".to_string())?;
    let archive_bytes = fetch_github(&agent, &asset_url, MAX_ARCHIVE_BYTES, false)?;
    if !verify_sha256(&archive_bytes, &expected_sha256) {
        return Err("Downloaded update failed checksum verification and was discarded.".into());
    }
    let exe_name = format!("sofafin{}", std::env::consts::EXE_SUFFIX);
    let extracted = extract_release(&archive_bytes, &exe_name)?;
    replace_executable(&exe, &extracted.binary)?;
    update_companion_files(&exe, extracted.desktop.as_deref(), extracted.icon.as_deref());
    Ok(exe)
}

fn resolve_sha256(agent: &Agent, release: &Release) -> Result<String, String> {
    if let Some(hex) = &release.sha256
        && is_sha256_hex(hex)
    {
        return Ok(hex.to_ascii_lowercase());
    }
    let Some(checksum_url) = &release.checksum_url else {
        return Err("This release has no SHA-256 checksum and will not be installed automatically.".into());
    };
    let url = Url::parse(checksum_url).map_err(|_| "Checksum download URL is invalid.".to_string())?;
    let bytes = fetch_github(agent, &url, MAX_JSON_BYTES, false)?;
    let text = String::from_utf8_lossy(&bytes);
    parse_sha256_file(&text, &release.asset_name)
        .ok_or_else(|| format!("Checksum file did not contain a SHA-256 digest for {}.", release.asset_name))
}

struct ExtractedFiles {
    binary: Vec<u8>,
    desktop: Option<Vec<u8>>,
    icon: Option<Vec<u8>>,
}

fn extract_release(archive_bytes: &[u8], exe_name: &str) -> Result<ExtractedFiles, String> {
    let mut archive = tar::Archive::new(GzDecoder::new(Cursor::new(archive_bytes)));
    let entries = archive.entries().map_err(|error| format!("Could not open update archive: {error}"))?;
    let (mut binary, mut desktop, mut icon) = (None, None, None);
    for entry in entries {
        let entry = entry.map_err(|error| format!("Update archive is damaged: {error}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let size = entry.size();
        if size > MAX_BINARY_BYTES {
            return Err("Update archive contains an unexpectedly large file.".into());
        }
        let name = entry
            .path()
            .ok()
            .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let target = if name == exe_name {
            &mut binary
        } else if name == "moe.ckl.sofafin.desktop" {
            &mut desktop
        } else if name == "moe.ckl.sofafin.svg" {
            &mut icon
        } else {
            continue;
        };
        let mut bytes = Vec::with_capacity(size as usize);
        entry
            .take(MAX_BINARY_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Could not extract {name}: {error}"))?;
        *target = Some(bytes);
    }
    let Some(binary) = binary.filter(|bytes| !bytes.is_empty()) else {
        return Err(format!("Update archive did not contain {exe_name}."));
    };
    Ok(ExtractedFiles { binary, desktop, icon })
}

fn ensure_writable(target: &Path) -> Result<(), String> {
    let Some(parent) = target.parent() else {
        return Err("Could not determine the installation folder.".into());
    };
    let probe = parent.join(format!(".sofafin-write-check-{}", std::process::id()));
    match fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied || error.kind() == ErrorKind::ReadOnlyFilesystem => {
            Err("Sofafin cannot update itself in this folder (permission denied). Update it manually or through your package manager.".into())
        }
        Err(error) => Err(format!("Cannot write to installation folder: {error}")),
    }
}

pub fn replace_executable(target: &Path, binary: &[u8]) -> Result<(), String> {
    let parent = target.parent().ok_or("Could not determine the installation folder.")?;
    let staged = parent.join(format!(".sofafin-update-{}{}", std::process::id(), std::env::consts::EXE_SUFFIX));
    let _ = fs::remove_file(&staged);
    let write_result = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
        let mut file = options.open(&staged)?;
        file.write_all(binary)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&staged);
        return Err(map_io_error("Could not stage the new version", error));
    }

    #[cfg(windows)]
    {
        let backup = old_windows_path(target);
        let _ = fs::remove_file(&backup);
        let had_existing = target.exists();
        if had_existing && let Err(error) = fs::rename(target, &backup) {
            let _ = fs::remove_file(&staged);
            return Err(map_io_error("Could not replace the current executable", error));
        }
        if let Err(error) = fs::rename(&staged, target) {
            if had_existing {
                let _ = fs::rename(&backup, target);
            }
            let _ = fs::remove_file(&staged);
            return Err(map_io_error("Could not install the new executable", error));
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        if let Err(error) = fs::rename(&staged, target) {
            let _ = fs::remove_file(&staged);
            return Err(map_io_error("Could not replace the current executable", error));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn old_windows_path(exe: &Path) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    exe.with_file_name(name)
}

/// If Sofafin is installed in a `<prefix>/bin` layout, refreshes existing desktop/icon files.
fn update_companion_files(exe: &Path, desktop: Option<&[u8]>, icon: Option<&[u8]>) {
    let Some(bin) = exe.parent() else { return };
    if bin.file_name().and_then(|name| name.to_str()) != Some("bin") {
        return;
    }
    let Some(prefix) = bin.parent() else { return };
    let share = prefix.join("share");
    if let Some(bytes) = desktop {
        let path = share.join("applications/moe.ckl.sofafin.desktop");
        if path.is_file() {
            let _ = write_atomic(&path, bytes);
        }
    }
    if let Some(bytes) = icon {
        let path = share.join("icons/hicolor/scalable/apps/moe.ckl.sofafin.svg");
        if path.is_file() {
            let _ = write_atomic(&path, bytes);
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let staged = path.with_extension("update.tmp");
    let mut file = File::create(&staged)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&staged, path).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

fn map_io_error(context: &str, error: std::io::Error) -> String {
    if error.kind() == ErrorKind::PermissionDenied || error.kind() == ErrorKind::ReadOnlyFilesystem {
        "Sofafin cannot update itself in this folder (permission denied). Update it manually or through your package manager.".into()
    } else {
        format!("{context}: {error}")
    }
}

fn fetch_github(agent: &Agent, initial: &Url, limit: u64, json: bool) -> Result<Vec<u8>, String> {
    let mut url = initial.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut request = ureq_http::Request::builder().method("GET").uri(url.as_str());
        if json {
            request = request.header("Accept", "application/vnd.github+json");
        }
        let mut response = agent
            .run(request.body(()).map_err(|_| "Could not build update request.".to_string())?)
            .map_err(|_| "Could not reach GitHub to check for updates.".to_string())?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(ureq_http::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or("Update server returned an empty redirect.")?;
            let next = url.join(location).map_err(|_| "Update server returned an invalid redirect.".to_string())?;
            if !allowed_redirect(initial, &next) {
                return Err("Update redirect pointed to an untrusted host.".into());
            }
            url = next;
            continue;
        }
        if status == 404 {
            return Err("No published release was found on GitHub yet.".into());
        }
        if !(200..300).contains(&status) {
            return Err(format!("GitHub returned HTTP {status} while fetching update data."));
        }
        return response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|_| "Download from GitHub was interrupted or too large.".into());
    }
    Err("Too many redirects while downloading update from GitHub.".into())
}

fn allowed_redirect(initial: &Url, next: &Url) -> bool {
    if same_origin(initial, next) {
        return true;
    }
    if initial.scheme() == "https" && next.scheme() == "https" {
        return next.host_str().is_some_and(is_github_host);
    }
    false
}

fn is_github_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == "github.com"
        || host == "api.github.com"
        || host.ends_with(".github.com")
        || host.ends_with(".githubusercontent.com")
}

pub fn parse_sha256_file(text: &str, filename: &str) -> Option<String> {
    let mut single_hash = None;
    let mut line_count = 0;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        line_count += 1;
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next().filter(|hex| is_sha256_hex(hex)) else { continue };
        match parts.next() {
            Some(name) => {
                let clean = name.trim_start_matches('*');
                let base = Path::new(clean).file_name().and_then(|n| n.to_str()).unwrap_or(clean);
                if clean == filename || base == filename {
                    return Some(hash.to_ascii_lowercase());
                }
            }
            None => single_hash = Some(hash.to_ascii_lowercase()),
        }
    }
    if line_count == 1 { single_hash } else { None }
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    let actual: String = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
    actual == expected_hex.to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{HttpServer, TempDir};
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::json;

    fn make_release_tarball(exe_name: &str, binary: &[u8]) -> (Vec<u8>, String) {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut tar = tar::Builder::new(&mut encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(binary.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, format!("sofafin-0.2.0/{exe_name}"), binary).unwrap();
            tar.finish().unwrap();
        }
        let archive = encoder.finish().unwrap();
        let sha: String = Sha256::digest(&archive).iter().map(|b| format!("{b:02x}")).collect();
        (archive, sha)
    }

    #[test]
    fn parses_and_orders_semantic_versions() {
        let v = |text: &str| Version::parse(text).unwrap();
        assert_eq!(v("v0.2.0"), v("0.2.0"));
        assert!(v("0.2.0") > v("0.1.9"));
        assert!(v("1.0.0") > v("0.9.9"));
        assert!(v("0.2.0") > v("0.2.0-rc1"));
        assert!(v("0.2.0-rc.10") > v("0.2.0-rc.2"));
        assert_eq!(v("v1.2.3+meta").to_string(), "1.2.3");
        assert!(Version::parse("not-a-version").is_none());
        assert!(Version::parse("1.2").is_none());
    }

    #[test]
    fn parses_github_release_and_checksums() {
        let current = Version::parse("0.1.0").unwrap();
        let release = json!({
            "tag_name": "v0.2.0",
            "draft": false,
            "body": "Fixes and improvements.",
            "assets": [
                {
                    "name": "sofafin-0.2.0-linux-x86_64.tar.gz",
                    "browser_download_url": "https://github.com/ChokunPlayZ/sofafin/releases/download/v0.2.0/sofafin-0.2.0-linux-x86_64.tar.gz"
                },
                {
                    "name": "sofafin-0.2.0-linux-x86_64.tar.gz.sha256",
                    "browser_download_url": "https://github.com/ChokunPlayZ/sofafin/releases/download/v0.2.0/sofafin-0.2.0-linux-x86_64.tar.gz.sha256"
                }
            ]
        });
        let parsed = parse_release(&release, &current, "linux-x86_64").unwrap().unwrap();
        assert_eq!(parsed.version.to_string(), "0.2.0");
        assert_eq!(parsed.notes, "Fixes and improvements.");
        assert!(parsed.checksum_url.is_some());

        // Same or older version yields None.
        assert_eq!(parse_release(&release, &Version::parse("0.2.0").unwrap(), "linux-x86_64").unwrap(), None);
        assert_eq!(parse_release(&release, &Version::parse("0.3.0").unwrap(), "linux-x86_64").unwrap(), None);

        // Missing platform yields an informative error.
        assert!(parse_release(&release, &current, "windows-x86_64").is_err());

        let sha = "a".repeat(64);
        assert_eq!(
            parse_sha256_file(
                &format!("{sha}  sofafin-0.2.0-linux-x86_64.tar.gz\n"),
                "sofafin-0.2.0-linux-x86_64.tar.gz"
            ),
            Some(sha.clone())
        );
        assert_eq!(
            parse_sha256_file(
                &format!("{sha} *dist/sofafin-0.2.0-linux-x86_64.tar.gz\n"),
                "sofafin-0.2.0-linux-x86_64.tar.gz"
            ),
            Some(sha)
        );
    }

    #[test]
    fn downloads_verifies_and_replaces_binary_atomically() {
        let platform = current_platform();
        let exe_name = format!("sofafin{}", std::env::consts::EXE_SUFFIX);
        let (archive, sha) = make_release_tarball(&exe_name, b"new-sofafin-binary");
        let asset_name = format!("sofafin-0.2.0-{platform}.tar.gz");
        let sidecar_name = format!("{asset_name}.sha256");
        let sidecar_body = format!("{sha}  {asset_name}\n");

        let archive_clone = archive.clone();
        let asset_name_clone = asset_name.clone();
        let sidecar_name_clone = sidecar_name.clone();
        let server = HttpServer::start(move |request| {
            match request.path.as_str() {
            "/latest" => HttpServer::reply(
                200,
                json!({
                    "tag_name": "v0.2.0",
                    "body": "Auto update test release.",
                    "assets": [
                        {
                            "name": asset_name_clone,
                            "browser_download_url": format!("http://{}/download", request.headers.get("host").cloned().unwrap_or_default())
                        },
                        {
                            "name": sidecar_name_clone,
                            "browser_download_url": format!("http://{}/sha256", request.headers.get("host").cloned().unwrap_or_default())
                        }
                    ]
                })
                .to_string(),
            ),
            "/download" => HttpServer::redirect(302, "/archive.tar.gz"),
            "/archive.tar.gz" => HttpServer::reply(200, &archive_clone),
            "/sha256" => HttpServer::reply(200, &sidecar_body),
            _ => HttpServer::reply(404, "missing"),
        }
        });

        let dir = TempDir::new();
        let exe = dir.path().join(&exe_name);
        fs::write(&exe, b"old-binary").unwrap();

        let release = check_release(&format!("{}/latest", server.url()), &Version::parse("0.1.0").unwrap(), &platform)
            .unwrap()
            .unwrap();
        let installed = install_release(&release, Some(&exe)).unwrap();
        assert_eq!(fs::canonicalize(&exe).unwrap(), installed);
        assert_eq!(fs::read(&exe).unwrap(), b"new-sofafin-binary");
        assert_eq!(resolve_restart_exe(Some(&installed)).unwrap(), installed);
    }

    #[test]
    fn normalizes_linux_deleted_proc_exe_suffix() {
        let dir = TempDir::new();
        let exe = dir.path().join("sofafin");
        fs::write(&exe, b"updated-binary").unwrap();
        let deleted = dir.path().join("sofafin (deleted)");
        assert_eq!(normalize_exe_path(deleted), exe);
        assert_eq!(resolve_restart_exe(Some(&exe)).unwrap(), exe);
    }

    #[test]
    fn rejects_mismatched_checksum_without_touching_binary() {
        let platform = current_platform();
        let exe_name = format!("sofafin{}", std::env::consts::EXE_SUFFIX);
        let (archive, _) = make_release_tarball(&exe_name, b"tampered-binary");
        let asset_name = format!("sofafin-0.2.0-{platform}.tar.gz");
        let bad_sha = "0".repeat(64);

        let server = HttpServer::start(move |request| match request.path.as_str() {
            "/archive.tar.gz" => HttpServer::reply(200, &archive),
            _ => HttpServer::reply(404, "missing"),
        });

        let dir = TempDir::new();
        let exe = dir.path().join(&exe_name);
        fs::write(&exe, b"original-binary").unwrap();

        let release = Release {
            version: Version::parse("0.2.0").unwrap(),
            tag: "v0.2.0".into(),
            notes: String::new(),
            asset_name,
            asset_url: format!("{}/archive.tar.gz", server.url()),
            sha256: Some(bad_sha),
            checksum_url: None,
        };
        assert!(install_release(&release, Some(&exe)).is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"original-binary");
    }

    #[test]
    fn redirect_policy_allows_github_https_only() {
        let github = Url::parse("https://github.com/ChokunPlayZ/sofafin/releases/download/v0.2.0/a.tar.gz").unwrap();
        let objects = Url::parse("https://objects.githubusercontent.com/github-production-release-asset/a").unwrap();
        let evil = Url::parse("https://evil.example.com/a.tar.gz").unwrap();
        let downgrade = Url::parse("http://objects.githubusercontent.com/a").unwrap();
        assert!(allowed_redirect(&github, &objects));
        assert!(!allowed_redirect(&github, &evil));
        assert!(!allowed_redirect(&github, &downgrade));
    }
}
