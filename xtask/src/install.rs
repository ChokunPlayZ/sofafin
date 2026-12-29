//! Installs the application under a prefix, following the usual Linux folder layout.

use crate::{Result, root};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const APP_ID: &str = "moe.ckl.sofafin";
const DOCUMENTS: [&str; 9] = [
    "README.md",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "THIRD_PARTY.md",
    "BACKLOG.md",
    "LICENSE",
    "assets/logo.svg",
    "ui/fonts/OFL.txt",
];

pub fn install(prefix: &Path) -> Result<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
    let mut build = Command::new(cargo);
    build.current_dir(root()).args(["build", "--release", "--locked", "--package", "sofafin"]);
    if !build.status().is_ok_and(|status| status.success()) {
        return Err("The release build failed.".into());
    }
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or(root().join("target"), |folder| root().join(folder));
    let executable = format!("sofafin{}", std::env::consts::EXE_SUFFIX);

    let base = staged(std::env::var_os("DESTDIR").map(PathBuf::from), prefix);
    copy(&target.join("release").join(&executable), &base.join("bin").join(&executable))?;
    let share = base.join("share");
    let desktop = format!("{APP_ID}.desktop");
    copy(&root().join("packaging").join(&desktop), &share.join("applications").join(&desktop))?;
    let icons = share.join("icons/hicolor/scalable/apps");
    copy(&root().join("assets/logo.svg"), &icons.join(format!("{APP_ID}.svg")))?;
    let documents = share.join("doc/Sofafin");
    for name in DOCUMENTS {
        copy(&root().join(name), &documents.join(name))?;
    }
    for entry in fs::read_dir(root().join("docs")).map_err(|error| error.to_string())?.flatten() {
        if entry.path().extension().is_some_and(|extension| extension == "md") {
            copy(&entry.path(), &documents.join("docs").join(entry.file_name()))?;
        }
    }
    for entry in fs::read_dir(root().join("assets/screenshots")).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|extension| extension == "png") {
            copy(&entry.path(), &documents.join("assets/screenshots").join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// The prefix inside a packaging folder.
fn staged(destination: Option<PathBuf>, prefix: &Path) -> PathBuf {
    match destination.filter(|folder| !folder.as_os_str().is_empty()) {
        Some(folder) => {
            folder.join(prefix.components().filter(|part| matches!(part, Component::Normal(_))).collect::<PathBuf>())
        }
        None => prefix.to_path_buf(),
    }
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    let folder = to.parent().expect("installed files are inside a folder");
    // Removing first allows replacing an executable that is running.
    let _ = fs::remove_file(to);
    fs::create_dir_all(folder)
        .and_then(|()| fs::copy(from, to))
        .map_err(|error| format!("Could not install {}: {error}", to.display()))?;
    println!("{}", to.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destdir_contains_the_prefix() {
        assert_eq!(staged(Some("/pkg".into()), Path::new("/usr")), Path::new("/pkg/usr"));
        assert_eq!(staged(Some("".into()), Path::new("/usr")), Path::new("/usr"));
        assert_eq!(staged(None, Path::new("/home/me/.local")), Path::new("/home/me/.local"));
    }
}
