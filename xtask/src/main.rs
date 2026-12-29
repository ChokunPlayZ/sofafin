//! Repository chores: `cargo xtask <command>`.

mod docs;
mod install;
mod package;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "\
Usage: cargo xtask <command> [options]

Commands:
  check-docs [--root DIR]
      Check local Markdown links and heading anchors, without network access.
  package-source [--ref REF] [--output-dir DIR]
      Archive one committed source tree with a SHA-256 sidecar. Defaults: HEAD, dist/.
  package-release [--output-dir DIR] [--target NAME] [--skip-build]
      Build the release executable and bundle it into a .tar.gz archive with a
      SHA-256 sidecar. Defaults: dist/, current OS and architecture.
  install [--prefix DIR]
      Build the release executable and install it with its desktop entry, icon, and
      documentation. Default prefix: /usr/local. DESTDIR is honoured.
";

type Result<T> = std::result::Result<T, String>;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask is inside the repository")
}

/// Values of `--name value` options, in the order of `names`.
fn options<const N: usize>(arguments: &[String], names: [&str; N]) -> Result<[Option<String>; N]> {
    let mut values = [const { None }; N];
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let index = names.iter().position(|name| name == argument).ok_or(format!("Unknown option: {argument}"))?;
        values[index] = Some(arguments.next().ok_or(format!("{argument} needs a value."))?.clone());
    }
    Ok(values)
}

fn run(arguments: &[String]) -> Result<()> {
    let (command, rest) = arguments.split_first().ok_or(HELP)?;
    match command.as_str() {
        "check-docs" => {
            let [folder] = options(rest, ["--root"])?;
            docs::check(&folder.map_or(root().to_path_buf(), PathBuf::from))
        }
        "package-source" => {
            let [reference, output] = options(rest, ["--ref", "--output-dir"])?;
            package::source(reference.as_deref().unwrap_or("HEAD"), &output.map_or(root().join("dist"), PathBuf::from))
        }
        "package-release" => {
            let mut skip_build = false;
            let mut filtered = Vec::new();
            for argument in rest {
                if argument == "--skip-build" {
                    skip_build = true;
                } else {
                    filtered.push(argument.clone());
                }
            }
            let [output, target] = options(&filtered, ["--output-dir", "--target"])?;
            package::release(&output.map_or(root().join("dist"), PathBuf::from), target.as_deref(), skip_build)
        }
        "install" => {
            let [prefix] = options(rest, ["--prefix"])?;
            install::install(Path::new(prefix.as_deref().unwrap_or("/usr/local")))
        }
        "help" | "-h" | "--help" => {
            print!("{HELP}");
            Ok(())
        }
        _ => Err(format!("Unknown command: {command}\n\n{HELP}")),
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match run(&arguments) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
