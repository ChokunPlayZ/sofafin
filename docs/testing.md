# Testing

## Validation status

Automated tests cover behaviour, rendering of every screen in software, and playback
through a real libmpv without video output. The window, OpenGL video under the
interface, keyboard, and scaling were checked by hand on Windows with a software
OpenGL driver during the rewrite.

**The Rust version has not been run on Linux hardware, in gamescope, or with a physical
controller yet.** Earlier CachyOS Deckify results apply to the Qt version. Complete the
[hardware release checks](#hardware-release-checks) before making claims.

## Local automated checks

Install the [dependencies](installation.md#dependencies), then:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
SOFAFIN_TEST_BUS=1 dbus-run-session -- cargo test --workspace --locked
cargo xtask check-docs
desktop-file-validate packaging/moe.ckl.sofafin.desktop
```

No normal test connects to a real server or requires an account.

| Tests | Coverage |
| --- | --- |
| Beside the code in `src/*.rs` | Playback policy, URLs and base paths, segments, settings and migration, HTTP and redirects over loopback, artwork cache, key repeat, formatting |
| `src/tests/controller.rs` | Sessions, libraries and paging, details, favorites, themes, negotiation, reporting, next episodes |
| `src/tests/shell.rs` | Navigation and focus on every screen, menus, seeking, prompts, stop confirmation |
| `src/tests/ui.rs` | Every screen drawn in memory, driven by key, pointer, and wheel events |
| `src/tests/mpv.rs` | Real libmpv: decoding, tracks, seeks, buffering, prefetching the next episode, cleanup |
| `src/tests/inhibit.rs` (Linux) | Screen saver locks on a private D-Bus session |
| `xtask` | Link checking and version detection |

The tests in `mpv.rs` are skipped when libmpv or `ffmpeg` is missing, and
`inhibit.rs` unless `SOFAFIN_TEST_BUS=1` is set; run it only under `dbus-run-session`.
Set `SOFAFIN_REQUIRE_MEDIA=1` to fail instead of skipping, as CI does. Add
`-- --nocapture` to see what was skipped.

To run one group, name it: `cargo test --lib tests::shell`.

## CI

The GitHub Actions workflow runs these checks in a Debian 13 container with nothing
skipped. A second job stages an installation, runs its smoke test, creates a
source archive, verifies its checksum, and rebuilds it without Git metadata. Interface
screenshots and the source archive are kept as artifacts. The workflow has read-only
repository permissions and does not publish releases.

A passing job does not establish physical GPU, Steam overlay, gamepad, audio, or HDR
support.

## Live-server check

This tool is opt-in and never runs in CI. Use a disposable Jellyfin account with at
least one movie or episode that can be played directly and transcoded. It updates that
account's watch progress.

In Bash, enter credentials without writing the password into shell history:

```bash
export SOFAFIN_SERVER='https://your-server.example'
read -r -p 'Username: ' SOFAFIN_USERNAME
read -r -s -p 'Password: ' SOFAFIN_PASSWORD
export SOFAFIN_USERNAME SOFAFIN_PASSWORD
cargo run --example live_check
unset SOFAFIN_SERVER SOFAFIN_USERNAME SOFAFIN_PASSWORD
```

It signs in with temporary settings, opens every library and a title, plays it
directly and transcoded with a seek while paused, and signs out. Credentials and media
URLs are not printed.

Playing moves the title's resume point and adds to its play count, so the check prefers
a title on Home that is unwatched. Set `SOFAFIN_TEST_ITEM` to a film or episode ID to
choose one, and mark it unwatched afterwards.

Set `SOFAFIN_TEST_HEIGHT` to 1080 (default), 1440, or 2160 for the display size, and
`SOFAFIN_SCREENSHOTS` to a folder to save each screen. Video is decoded but not drawn,
so it is black in these pictures.

## Screenshots

For a server-free sign-in screenshot, on a machine with or without a display:

```sh
./target/release/sofafin --smoke-test --screenshot /tmp/sofafin.png
```

To save every screen the interface tests draw, using invented titles:

```sh
mkdir -p /tmp/screens
SOFAFIN_SCREENSHOTS=/tmp/screens cargo test --lib tests::ui
```

Screenshots of a real server can reveal account and library information; inspect them
before uploading.

## Hardware release checks

Record OS, Steam client, server, libmpv version, GPU/driver, controller, display
resolution, and build commit for each run. Mark untested cells explicitly.

| Environment / scenario | Evidence required |
| --- | --- |
| Linux desktop, X11 and Wayland | Visible video, correct aspect/size, smooth UI, resize/fullscreen, sound |
| Physical Steam Deck Gaming Mode | Launch, Steam keyboard (including password), focus, controls, overlay, stop/exit |
| Desktop nested gamescope | Launch, correct video presentation, no startup crash |
| VA-API / NVDEC where available | Actual hardware decode and software fallback; test unavailable GPU paths separately |
| Controller hotplug | Disconnect/reconnect during browsing and playback without losing usable focus |
| Direct / forced transcode | Start, pause, seek, resume, track/quality changes, clean transcode shutdown |
| Episode transitions | End-of-file, Video shrinking and growing back without a jump, Play now, Watch credits, Stop, dismissed credits screen, across-season ordering, failed prefetch |
| Idle behavior | Playing prevents system dimming; pause/stop releases it; theme music does not hold it |
| Suspend/resume and network loss | Recover or show a usable error; stop remains available |
| Display/UI scale | 1280×800 Deck, 1080p, 1440p, 4K; 75%, 100%, 150%; scroll/focus and text remain accessible |

HDR and surround passthrough need separate evidence before any support claim.
The [17 October report](usability-2026-10-17.md) is historical evidence about the Qt
version, not a substitute for this checklist.
