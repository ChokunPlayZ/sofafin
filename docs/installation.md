# Installation

## Requirements

Use a Linux desktop with OpenGL, a reachable Jellyfin server, and an account
permitted to play the desired libraries. Server transcoding permission is needed when
direct play is unavailable. Steam is optional on desktop and required for the
integrated Steam keyboard.

| Component | When | Minimum / purpose |
| --- | --- | --- |
| Rust | Build | 1.96, with Cargo |
| C compiler, pkg-config, fontconfig headers | Build | TLS library and system fonts |
| libmpv | Run | mpv 0.35 or newer (`libmpv.so.2`, or `libmpv.so.1`) |
| SDL2 | Run | 2.0.14; controller support. Without it, keyboard and pointer still work |

libmpv and SDL2 are found when the app starts, so their development packages are not
needed. The full test suite also uses the `ffmpeg` command and `dbus-run-session`.

## Dependencies

### Arch Linux / CachyOS

```sh
sudo pacman -S --needed base-devel rust pkgconf fontconfig sdl2 mpv ffmpeg dbus
```

### Debian 13 (trixie)

```sh
sudo apt update
sudo apt install build-essential pkg-config libfontconfig-dev \
  libmpv2 libsdl2-2.0-0 ffmpeg dbus-daemon
```

Debian's own Rust is older than required; install a current toolchain with
[rustup](https://rustup.rs). CI builds on Debian 13. Other distributions work the
same way if they provide mpv 0.35 or newer.

## Build and run

Run these commands at the root of a checkout or extracted source archive:

```sh
cargo build --release --locked
./target/release/sofafin --windowed
```

The first build downloads and compiles the dependencies, which takes several minutes.
Add `-j 2` if memory is limited. The executable contains its interface, font, and
icons; the source tree is not needed at run time.

To run the tests, which need no Jellyfin account:

```sh
cargo test --workspace --locked
```

See [testing](testing.md) for the cases that are skipped when a tool is missing.

## Install

```sh
cargo xtask install --prefix "$HOME/.local"
```

This builds the release executable if necessary and installs:

| Path relative to prefix | Contents |
| --- | --- |
| `bin/sofafin` | Application |
| `share/applications/moe.ckl.sofafin.desktop` | Fullscreen desktop launcher |
| `share/icons/hicolor/scalable/apps/moe.ckl.sofafin.svg` | Application icon |
| `share/doc/Sofafin/` | README, policies, release notes, licenses, and guides |

Ensure `$HOME/.local/bin` is on your `PATH` so the desktop launcher's `Exec=sofafin`
resolves. A desktop session may need to refresh its application menu. The install
does not bundle libmpv, SDL2, or graphics drivers.

Packagers can stage an installation with
`DESTDIR=/path/to/package-root cargo xtask install --prefix /usr`.
See [packaging notes](releasing.md#downstream-packaging).

## Steam Deck and Gaming Mode

Build on a normal Linux development system. Bundled SteamOS distribution remains
pending; do not disable SteamOS's read-only system just to install development
packages. A binary built on another distro may require a newer glibc or libmpv than
SteamOS provides.

On a system where Sofafin and its runtime dependencies are available:

1. Sign in to your Jellyfin server once. When Steam is detected and Sofafin is not
   already listed in `shortcuts.vdf`, Sofafin prompts to add itself to Steam (with a
   **Don't show again** option). Accepting adds the non-Steam shortcut with
   `--fullscreen`, generates custom grid and hero backgrounds from your Jellyfin
   media posters with a dimmed Sofafin logo overlay, and installs the application
   icon. You can also run **Add to Steam** / **Update Steam shortcut** from Settings.
2. Restart Steam if it was running, choose a normal **Gamepad** Steam Input template,
   and launch Sofafin in Gaming Mode. Select a text field and press A to request
   Steam's keyboard.
3. If the window does not appear, try X11 with `env -u WAYLAND_DISPLAY %command% --fullscreen`
   in Steam launch options.

The Rust version has not been validated in Gaming Mode yet. Use the
[hardware checks](testing.md#hardware-release-checks) to validate the overlay, gamepad,
GPU, audio, and suspend behavior.

For nested gamescope on a desktop with gamescope installed:

```sh
gamescope -w 1280 -h 800 -W 1280 -H 800 -f -- ./target/release/sofafin --fullscreen
```

## Upgrade and migration

When **Automatic updates** is enabled in Settings (the default), Sofafin checks
GitHub Releases on startup and prompts when a newer build for your platform is
published. Choosing **Install update** downloads the release archive, verifies its
SHA-256 checksum, replaces the executable atomically, and prompts to restart. You
can also trigger a check manually from Settings (**Check for updates**). If Sofafin
is installed in a read-only system directory such as `/usr/bin`, update it through
your package manager or reinstall into a user-writable prefix.

For manual upgrades, read the [changelog](../CHANGELOG.md), rebuild from the new source, run the tests,
and install into the same prefix. Settings are separate from the binary and
survive reinstalls. Back up the [settings file](configuration.md#settings-file)
privately if needed; it can contain a reusable access token.

The Rust version reads and writes the same settings file as the Qt version, including
a remembered session. Its accent color is ignored. The Qt version's build folders
(`build/`, `build-release/`) are no longer used and can be deleted.

On the first launch without existing Sofafin settings, the old
`JF-Gamescope/client.ini` is moved to `Sofafin/client.ini`, retaining the device ID,
preferences, and remembered session. Existing Sofafin settings take precedence.
The earlier `io.github.sofafin.desktop` and matching icon are not removed by a new
install; remove those two obsolete files from your chosen prefix if upgrading
from that desktop ID.

## Uninstall

Close Sofafin. Remove only the files installed under your selected prefix:
`bin/sofafin`, `share/applications/moe.ckl.sofafin.desktop`,
`share/icons/hicolor/scalable/apps/moe.ckl.sofafin.svg`, and `share/doc/Sofafin/`.
Package-managed installations should be removed through the package manager.

Uninstalling does not erase user settings. Sign out first to request server-session
logout, then remove `Sofafin/client.ini` if you want to erase local preferences
and remembered credentials. Revoking the session on Jellyfin also invalidates a
token in an old settings backup.
