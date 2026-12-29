//! Archives a committed source tree. Local changes and untracked files are never included.

use crate::{Result, root};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::Command;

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
    Ok(Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect())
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

    #[test]
    fn reads_the_package_version() {
        let manifest = "[workspace]\n\n[package]\nname = \"sofafin\"\nversion = \"1.2.3\"\n\n[dependencies]\nversion = \"9.9.9\"\n";
        assert_eq!(version(manifest), Some("1.2.3"));
        assert_eq!(version("[package]\nname = \"x\"\n[dependencies]\nversion = \"9.9.9\"\n"), None);
        assert_eq!(version("[package]\nversion = \"1.2\"\n"), None);
        assert!(is_release_tag("v1.2.3") && !is_release_tag("1.2.3") && !is_release_tag("v1.2.3-rc1"));
    }
}
