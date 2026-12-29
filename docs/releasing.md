# Releasing Sofafin

This is the maintainer runbook. Version **0.1.0** is the first planned preview;
the changelog does not claim it has shipped. Preparing these files does not
publish a repository, push a tag, or create a hosted release.

## Release gates

- [ ] Review the final source and Git history for credentials, private settings,
  token-bearing URLs, personal test data, and accidental generated files.
- [ ] Confirm `LICENSE` contains GNU GPL v3 and the project grant is
  `GPL-3.0-or-later`; retain third-party notices for the actual distribution.
- [ ] Choose/configure the canonical public repository and issue tracker. Enable
  private vulnerability reporting or add a monitored contact to `SECURITY.md`.
  No remote URL is assumed by the repository files.
- [ ] Run the full test suite with nothing skipped, and build the release executable.
- [ ] Run the optional live-server check against a disposable
  server account; record Jellyfin version and results.
- [ ] Complete the [hardware matrix](testing.md#hardware-release-checks), especially
  physical Steam Deck, Steam keyboard, native OpenGL, audio, controller hotplug,
  Gamescope, and idle/suspend behavior. Do not make unsupported hardware claims.
- [ ] Verify the source archive, checksum, installation, and build without `.git`.
- [ ] Update README status, supported/tested environments, docs, and release notes.
- [ ] Select the intended audience/distribution. The current deliverable is a
  source preview; it is not a self-contained SteamOS install.

If hardware checks remain incomplete, keep the development preview status and
explicit limitations. Do not describe it as a validated Steam Deck stable release.
CI alone cannot close these hardware gates.

## Versioning and changelog

Use `MAJOR.MINOR.PATCH` as `version` in `Cargo.toml`, and run `cargo check` so that
`Cargo.lock` follows. `--version` and the Jellyfin client header use it;
do not hard-code another runtime version. Update documentation examples when the
release version changes.

Before tagging, move Unreleased notes into a `VERSION - YYYY-MM-DD` section using
the actual release date, add a new Unreleased section, and describe remaining
limits. Do not invent release dates or server/hardware compatibility claims.
During the 0.x preview period, behavior/settings may change; document migration
or compatibility impact in every release.

Commit the reviewed release files before making the tag. `cargo xtask package-source`
archives a selected **committed** tree and intentionally excludes local changes.

## Validate the release candidate

```sh
SOFAFIN_REQUIRE_MEDIA=1 SOFAFIN_TEST_BUS=1 dbus-run-session -- cargo test --workspace --locked
cargo xtask check-docs
desktop-file-validate packaging/moe.ckl.sofafin.desktop
DESTDIR="$PWD/target/stage" cargo xtask install --prefix /usr
cargo xtask check-docs --root target/stage/usr/share/doc/Sofafin
target/stage/usr/bin/sofafin --smoke-test
```

Review the CI results as well. Run the staged executable on a native desktop for actual video,
then carry out the live and hardware checks in [testing](testing.md). Include the
build commit and sanitized test evidence in the release record.

## Create a source archive

After the release files are committed and the working tree is clean:

```sh
git status --short
git tag -a v0.1.0 -m 'Sofafin 0.1.0 preview'
cargo xtask package-source --ref v0.1.0
```

Use a signed tag instead if you maintain a signing key. These commands are a
maintainer example, not actions run automatically by CI. The command needs Git and creates:

- `dist/sofafin-0.1.0.tar.gz`, rooted at `sofafin-0.1.0/`.
- `dist/sofafin-0.1.0.tar.gz.sha256`, containing the archive's SHA-256 digest.

It reads the version and GPL license from the selected commit, rejects a numeric
release tag that disagrees with the version in `Cargo.toml`, and refuses to overwrite an
existing output. Use `--output-dir /another/directory` for a separate candidate.
Because `git archive` is used, untracked settings, build output, local `.env`
files, and Git metadata are excluded. Accidentally committed secrets are still
included, so a source/history review remains necessary.

Verify and rebuild the actual artifact:

```sh
cd dist
sha256sum --check sofafin-0.1.0.tar.gz.sha256
tar -tzf sofafin-0.1.0.tar.gz
tar -xzf sofafin-0.1.0.tar.gz
cd sofafin-0.1.0
cargo xtask check-docs
cargo test --workspace --locked
cargo build --release --locked
./target/release/sofafin --version
```

Inspect the archive list for source, interface files, assets, packaging,
documentation, policies, `Cargo.lock`, and `LICENSE`, with no build or test-account
artifacts. The archive does not contain the Rust dependencies, which Cargo downloads;
use `cargo vendor` for an offline build. A checksum detects file changes; it is not an author signature.

## Automated release pipeline

`.github/workflows/release.yml` runs automatically on pushed `v*` tags (and can be
triggered manually via `workflow_dispatch`):

1. **Verify and package source**: validates docs, desktop entry, formatting, clippy,
   and the full test suite, then builds the source archive with
   `cargo xtask package-source`.
2. **Build platform bundles**: runs `cargo xtask package-release` for
   `linux-x86_64` (Debian 12 `rust:1-bookworm` for broad glibc compatibility),
   `linux-aarch64`, and `windows-x86_64`, verifying each `.tar.gz` against its
   `.sha256` sidecar.
3. **Publish GitHub Release**: combines all checksums into `SHA256SUMS.txt`,
   verifies every archive, extracts matching notes from `CHANGELOG.md`, and creates
   the GitHub Release with `gh release create`.

To build a release bundle locally:

```sh
cargo xtask package-release --output-dir dist
```

## Publish

After review and authorization to publish:

1. Make the reviewed repository available at the canonical public URL and verify
   contribution, issue, and private security-reporting routes.
2. Push the reviewed commit and intended `vMAJOR.MINOR.PATCH` tag to that repository.
   Never retag a release users may already have downloaded.
3. Let the **Release** workflow verify, build, checksum, and publish the GitHub
   Release (or run it via `workflow_dispatch` with `publish: true`).
4. Review the published release notes, tested platforms and server versions, and
   remaining limits; mark previews as prereleases when appropriate.
5. Download the public artifacts, verify `SHA256SUMS.txt`, and check the release
   page's links as a reader without repository write access.

The CI workflow (`ci.yml`) only uploads development artifacts; publishing is handled
exclusively by `release.yml`.

## Downstream packaging

- Build with `cargo xtask install --prefix /usr` and `DESTDIR`. The executable's
  dependencies are locked by `Cargo.lock`; vendor them if the build has no network.
- Ship the `sofafin` executable, `moe.ckl.sofafin.desktop`, matching hicolor icon,
  project license, notices, and documentation. The desktop file starts
  `sofafin --fullscreen`.
- Declare runtime dependencies on libmpv, SDL2, fontconfig, and the platform's OpenGL
  driver. libmpv and SDL2 are loaded at run time, so automatic dependency detection
  does not find them. The `mpv` and `ffmpeg` commands are not needed.
- Keep the corresponding GPL source available for the binaries you distribute,
  including local patches/build material as applicable. Include the actual bundled
  dependency notices/source obligations; see [THIRD_PARTY.md](../THIRD_PARTY.md).
- Test the package in a clean target environment. A working binary on the build
  machine does not establish glibc/libmpv compatibility on SteamOS.
- Do not label a bare staged install tarball as a portable bundle. Flatpak/AppImage
  need separate manifests, dependency/license inventory, sandbox permissions, and
  physical device validation before they are supported release formats.

## After release

Open the next Unreleased development period, triage incoming regressions, retain
test evidence, and document critical fixes in the changelog. Publish a new patch
version for changed release artifacts. Keep limitations accurate as physical
validation and server compatibility evidence expand.
