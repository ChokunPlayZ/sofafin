//! Checks that links between the Markdown documents lead somewhere.

use crate::Result;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub fn check(root: &Path) -> Result<()> {
    let mut files = markdown(root, false);
    files.extend(markdown(&root.join("docs"), true));
    files.extend(markdown(&root.join(".github"), true));
    if files.is_empty() {
        return Err(format!("No Markdown documents found under {}.", root.display()));
    }
    let (mut errors, mut checked) = (Vec::new(), 0);
    for source in &files {
        let name = source.strip_prefix(root).unwrap_or(source).display();
        for link in links(&prose(&read(source)?)) {
            let target = link.trim().trim_start_matches('<').trim_end_matches('>');
            if target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            checked += 1;
            let (path, anchor) = target.split_once('#').unwrap_or((target, ""));
            let path = path.replace("%20", " ");
            let destination = if path.is_empty() { source.clone() } else { source.parent().unwrap_or(root).join(path) };
            if !destination.exists() {
                errors.push(format!("{name}: missing target {link}"));
            } else if !anchor.is_empty()
                && destination.extension().is_some_and(|extension| extension == "md")
                && !anchors(&prose(&read(&destination)?)).iter().any(|known| known == anchor)
            {
                errors.push(format!("{name}: missing heading {link}"));
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    println!("Checked {checked} local links in {} Markdown files.", files.len());
    Ok(())
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn markdown(folder: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for path in fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
        if path.is_dir() && recursive {
            files.extend(markdown(&path, true));
        } else if path.extension().is_some_and(|extension| extension == "md") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// The text without fenced code blocks.
fn prose(text: &str) -> String {
    let mut fence: Option<&str> = None;
    let mut kept = String::new();
    for line in text.lines() {
        let marks = line.len() - line.trim_start_matches(['`', '~']).len();
        match fence {
            Some(open) if line.starts_with(open) => fence = None,
            Some(_) => {}
            None if marks >= 3 => fence = Some(&line[..marks]),
            None => {
                kept.push_str(line);
                kept.push('\n');
            }
        }
    }
    kept
}

/// Targets of inline links and images.
fn links(text: &str) -> Vec<&str> {
    let mut links = Vec::new();
    for line in text.lines() {
        for (at, _) in line.match_indices("](") {
            let label = line[..at].rfind(['[', ']']).is_some_and(|open| line[open..].starts_with('['));
            if let (true, Some(end)) = (label, line[at + 2..].find(')')) {
                links.push(&line[at + 2..at + 2 + end]);
            }
        }
    }
    links
}

/// Heading anchors as GitHub generates them.
fn anchors(text: &str) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut anchors = Vec::new();
    for line in text.lines() {
        let title = line.trim_start_matches('#');
        if !(1..=6).contains(&(line.len() - title.len())) || !title.starts_with(' ') {
            continue;
        }
        let anchor: String = title
            .trim()
            .trim_end_matches('#')
            .trim_end()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
            .map(|c| if c == ' ' { '-' } else { c })
            .collect();
        let count = seen.entry(anchor.clone()).or_default();
        anchors.push(if *count == 0 { anchor } else { format!("{anchor}-{count}") });
        *count += 1;
    }
    anchors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_links_outside_code() {
        let text = "See [a](one.md) and ![b](two.png#x).\n```sh\n[no](code.md)\n```\n~~~\n[no](code.md)\n~~~\nnot] (this) ](or.md)\n";
        assert_eq!(links(&prose(text)), ["one.md", "two.png#x"]);
    }

    #[test]
    fn anchors_match_github() {
        let text = "# Build & run\n## `cargo xtask`, briefly\n## Same\n## Same\n#no\nplain\n";
        assert_eq!(anchors(text), ["build--run", "cargo-xtask-briefly", "same", "same-1"]);
    }
}
