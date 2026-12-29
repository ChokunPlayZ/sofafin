//! Archives a committed source tree or a built release bundle.

use crate::{Result, root};
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const RELEASE_FILES: [(&str, &str); 7] = [
    ("packaging/moe.ckl.sofafin.desktop", "moe.ckl.sofafin.desktop"),
    ("assets/logo.svg", "moe.ckl.sofafin.svg"),
    ("LICENSE", "LICENSE"),
    ("README.md", "README.md"),
    ("CHANGELOG.md", "CHANGELOG.md"),
    ("THIRD_PARTY.md", "THIRD_PARTY.md"),
    ("ui/fonts/OFL.txt", "OFL.txt"),
];

pub fn source(reference: &str, output: &Path) -> Result<()> {
    let commit = git(&["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")])?;
    let manifest = git(&["show", &format!("{commit}:Cargo.toml")])?;
    let version = version(&manifest).ok_or("The selected commit has no recognized Sofafin version.")?;
    if is_release_tag(reference) && reference[1..] != *version {
        return Err(format!("The release tag {reference} does not match version {version} in Cargo.toml."));
    }
    if !git(&["show", &format!("{commit}:LICENSE")])?.contains("GNU GENERAL PUBLIC LICENSE") {
        return Err("The selected commit must include the project's GPL license.".into());
    }

    // Git runs in the repository, wherever this was started.
    let output = &std::path::absolute(output).map_err(|error| error.to_string())?;
    let name = format!("sofafin-{version}");
    let archive = output.join(format!("{name}.tar.gz"));
    let checksum = output.join(format!("{name}.tar.gz.sha256"));
    if archive.exists() || checksum.exists() {
        return Err("The output already exists; choose another --output-dir.".into());
    }
    let failed = |error: std::io::Error| format!("Source packaging failed: {error}");
    fs::create_dir_all(output).map_err(failed)?;
    // Finished files appear under their final names only.
    let staged = output.join(format!(".{name}-{}.partial", std::process::id()));
    let result = archive_commit(&commit, &name, &staged).and_then(|digest| {
        fs::rename(&staged, &archive).map_err(failed)?;
        fs::write(&checksum, format!("{digest}  {name}.tar.gz\n")).map_err(failed)
    });
    let _ = fs::remove_file(&staged);
    result?;
    println!("Source commit: {commit}");
    println!("Only the selected committed tree is archived; local changes are excluded.");
    println!("{}\n{}", archive.display(), checksum.display());
    Ok(())
}

pub fn release(output: &Path, target: Option<&str>, skip_build: bool) -> Result<()> {
    let manifest = fs::read_to_string(root().join("Cargo.toml")).map_err(|error| error.to_string())?;
    let version = version(&manifest).ok_or("Cargo.toml has no recognized Sofafin version.")?;
    if !skip_build {
        let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
        let mut build = Command::new(cargo);
        build.current_dir(root()).args(["build", "--release", "--locked", "--package", "sofafin"]);
        if !build.status().is_ok_and(|status| status.success()) {
            return Err("The release build failed.".into());
        }
    }
    let target_dir = target_dir();
    let executable_name = format!("sofafin{}", std::env::consts::EXE_SUFFIX);
    let executable = target_dir.join("release").join(&executable_name);
    if !executable.is_file() {
        return Err(format!("Built executable not found at {}.", executable.display()));
    }
    let platform = target.map(String::from).unwrap_or_else(current_platform);
    let name = format!("sofafin-{version}-{platform}");
    let (archive, checksum) = write_release_archive(root(), &executable, &executable_name, &name, output)?;
    println!("{}\n{}", archive.display(), checksum.display());
    Ok(())
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or(root().join("target"), |folder| root().join(folder))
}

fn current_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

fn write_release_archive(
    repo: &Path,
    executable: &Path,
    executable_name: &str,
    name: &str,
    output: &Path,
) -> Result<(PathBuf, PathBuf)> {
    let output = std::path::absolute(output).map_err(|error| error.to_string())?;
    let archive_name = format!("{name}.tar.gz");
    let archive = output.join(&archive_name);
    let checksum = output.join(format!("{archive_name}.sha256"));
    if archive.exists() || checksum.exists() {
        return Err("The output already exists; choose another --output-dir.".into());
    }
    let failed = |error: std::io::Error| format!("Release packaging failed: {error}");
    fs::create_dir_all(&output).map_err(failed)?;
    let staged = output.join(format!(".{name}-{}.partial", std::process::id()));
    let result = build_tarball(repo, executable, executable_name, name, &staged).and_then(|digest| {
        fs::rename(&staged, &archive).map_err(failed)?;
        fs::write(&checksum, format!("{digest}  {archive_name}\n")).map_err(failed)
    });
    let _ = fs::remove_file(&staged);
    result?;
    Ok((archive, checksum))
}

fn build_tarball(repo: &Path, executable: &Path, executable_name: &str, prefix: &str, path: &Path) -> Result<String> {
    let failed = |error: std::io::Error| format!("Could not write release archive: {error}");
    let file = File::create(path).map_err(failed)?;
    let encoder = GzEncoder::new(file, Compression::default());
    let mut tar = tar::Builder::new(encoder);
    append_file(&mut tar, executable, &format!("{prefix}/{executable_name}"), 0o755)?;
    for (source, dest) in RELEASE_FILES {
        let full = repo.join(source);
        if full.is_file() {
            append_file(&mut tar, &full, &format!("{prefix}/{dest}"), 0o644)?;
        }
    }
    let mut encoder = tar.into_inner().map_err(failed)?;
    encoder.flush().map_err(failed)?;
    let file = encoder.finish().map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    let bytes = fs::read(path).map_err(failed)?;
    Ok(hex_sha256(&bytes))
}

fn append_file(tar: &mut tar::Builder<GzEncoder<File>>, source: &Path, archive_path: &str, mode: u32) -> Result<()> {
    let bytes = fs::read(source).map_err(|error| format!("Could not read {}: {error}", source.display()))?;
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(mode);
    header.set_cksum();
    tar.append_data(&mut header, archive_path, bytes.as_slice())
        .map_err(|error| format!("Could not archive {archive_path}: {error}"))
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes the archive and returns its SHA-256 digest.
fn archive_commit(commit: &str, name: &str, path: &Path) -> Result<String> {
    git(&[
        "archive",
        "--format=tar.gz",
        &format!("--prefix={name}/"),
        &format!("--output={}", path.display()),
        commit,
    ])?;
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    Ok(hex_sha256(&bytes))
}

fn git(arguments: &[&str]) -> Result<String> {
    let output = Command::new("git").arg("-C").arg(root()).args(arguments).output();
    let output = output.map_err(|error| format!("Could not run git: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The version in the manifest's `[package]` table.
fn version(manifest: &str) -> Option<&str> {
    let (_, package) = manifest.split_once("[package]")?;
    let line =
        package.lines().skip(1).take_while(|line| !line.starts_with('[')).find(|line| line.starts_with("version"))?;
    line.split('"').nth(1).filter(|version| is_version(version))
}

fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3 && parts.iter().all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

fn is_release_tag(reference: &str) -> bool {
    reference.strip_prefix('v').is_some_and(is_version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;

    #[test]
    fn reads_the_package_version() {
        let manifest = "[workspace]\n\n[package]\nname = \"sofafin\"\nversion = \"1.2.3\"\n\n[dependencies]\nversion = \"9.9.9\"\n";
        assert_eq!(version(manifest), Some("1.2.3"));
        assert_eq!(version("[package]\nname = \"x\"\n[dependencies]\nversion = \"9.9.9\"\n"), None);
        assert_eq!(version("[package]\nversion = \"1.2\"\n"), None);
        assert!(is_release_tag("v1.2.3") && !is_release_tag("1.2.3") && !is_release_tag("v1.2.3-rc1"));
    }

    #[test]
    fn release_archive_contains_executable_and_valid_checksum() {
        let dir = std::env::temp_dir().join(format!("sofafin-xtask-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let out = dir.join("out");
        fs::create_dir_all(&dir).unwrap();
        let fake_exe = dir.join("sofafin");
        fs::write(&fake_exe, b"fake-binary-bytes").unwrap();

        let (archive, checksum) =
            write_release_archive(root(), &fake_exe, "sofafin", "sofafin-0.1.0-linux-x86_64", &out).unwrap();
        let digest = hex_sha256(&fs::read(&archive).unwrap());
        assert_eq!(fs::read_to_string(&checksum).unwrap(), format!("{digest}  sofafin-0.1.0-linux-x86_64.tar.gz\n"));

        let mut entries = Vec::new();
        let mut decoder = tar::Archive::new(GzDecoder::new(File::open(&archive).unwrap()));
        for entry in decoder.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().replace('\\', "/");
            if path.ends_with("/sofafin") {
                assert_eq!(entry.header().mode().unwrap(), 0o755);
                let mut content = Vec::new();
                entry.read_to_end(&mut content).unwrap();
                assert_eq!(content, b"fake-binary-bytes");
            }
            entries.push(path);
        }
        assert!(entries.contains(&"sofafin-0.1.0-linux-x86_64/sofafin".to_string()));
        assert!(entries.contains(&"sofafin-0.1.0-linux-x86_64/LICENSE".to_string()));
        assert!(entries.contains(&"sofafin-0.1.0-linux-x86_64/moe.ckl.sofafin.svg".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }
}
