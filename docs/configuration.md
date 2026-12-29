# Configuration reference

Open Settings with Menu / Start, F1, or the gear or profile picture at the top right.
Left/Right changes a value, and A steps through the choices.

## Preferences

| Setting | Default | Values and effect |
| --- | --- | --- |
| Interface scale | 100% | 75–150% in 5% steps, on top of the automatic size for the display; does not affect video |
| Fullscreen | On | Changes the window immediately; saved for the next launch |
| Playback mode | Automatic | Automatic prefers direct play and permits transcoding; Direct play rejects unplayable sources; Transcode forces server conversion |
| Streaming limit | 120 Mbps | 4, 8, 20, 40, 80, or 120 Mbps; sent in playback negotiation |
| Hardware decoding | On | Linux tries VA-API/NVDEC, then software; Off uses software |
| Theme songs | On | Play server-provided themes on title pages |
| Theme volume | 70% | 0–100% in 5% steps; applies immediately |
| Automatic updates | On | Check GitHub Releases on startup and prompt when a newer build is available |
| Check for updates | Action | Check GitHub Releases immediately, or install/restart a pending update |
| Add to Steam | Action | Shown when Steam is detected; adds or updates the non-Steam shortcut, media grid background, and icon |

At 100%, the interface is laid out for 1280×720 and grows with the window, so it looks
the same on a handheld and a 4K television.

Global streaming and decoding changes apply to the next stream. The player's
quality/audio/subtitle selections apply immediately, preserving position and pause
state. **Options** on a title's page apply when starting that title. See
[playback](playback.md) for quality precedence and caching limits.

## Settings file

Settings are stored at `$XDG_CONFIG_HOME/Sofafin/client.ini`, normally
`~/.config/Sofafin/client.ini` on Linux. Set `XDG_CONFIG_HOME` to an absolute
directory to isolate an installation or test:

```sh
XDG_CONFIG_HOME=/tmp/sofafin-preview ./target/release/sofafin --windowed
```

This starts a separate configuration, including a separate generated device ID.
The application attempts owner-only read/write permissions on settings writes.
Remembered tokens are not encrypted. Never attach this file to a public issue.

Prefer the UI when editing settings. Close the application before editing the
file manually; changes can otherwise be overwritten.

| Key | Meaning / stored value |
| --- | --- |
| `fullscreen` | Boolean, default `true` |
| `hardwareDecoding` | Boolean, default `true` |
| `themeSongs` | Boolean, default `true` |
| `themeSongVolume` | Integer, 0–100, default 70 |
| `uiScale` | Factor, 0.75–1.5, default 1.0 |
| `bitrate` | Bits/second, default 120000000; setter accepts 1000000–1000000000 |
| `playbackMode` | `auto`, `direct`, or `transcode`; default `auto` |
| `autoUpdate` | Boolean, default `true` |
| `skippedUpdateVersion` | Version string skipped by the user in the update prompt |
| `steamPromptDismissed` | Boolean, default `false`; set when choosing **Don't show again** on the Steam prompt |
| `deviceId` | Generated UUID used to identify this client to Jellyfin |
| `server`, `username` | Most recently successful server URL and account name |
| `accessToken`, `userId` | Present for a remembered session; removed on sign-out |

Passwords are never written to settings. Sign-out clears the saved token and user
ID, while retaining the server, username, preferences, and device ID. Only one
server/account session is stored. See [migration](installation.md#upgrade-and-migration)
and [privacy](privacy.md).

## Command-line options

```sh
./target/release/sofafin --help
./target/release/sofafin --version
```

| Flag | Behavior |
| --- | --- |
| `-h`, `--help` | Display command-line help |
| `-v`, `--version` | Display the version |
| `--windowed` | Start windowed, overriding the saved fullscreen preference |
| `--fullscreen` | Start fullscreen; the last of the two flags wins |
| `--smoke-test` | Load libmpv and the interface without a display or network access, then exit |
| `--screenshot PATH` | Save a picture of the interface; use with `--smoke-test` |

The two launch-mode flags do not change the saved preference. Screenshot failure
returns exit code 2; a wrong option or an initialization failure returns 1.

## Environment variables

| Variable | Used by | Purpose |
| --- | --- | --- |
| `XDG_CONFIG_HOME` | Application | Override the local configuration root |
| `SOFAFIN_UPDATE_URL` | Application | Override the GitHub Releases API endpoint used by the auto-updater |
| `SOFAFIN_STEAM_DIR` | Application | Override the Steam installation directory detected for shortcut setup |
| `WAYLAND_DISPLAY`, `DISPLAY` | Window system | Wayland is preferred; unset `WAYLAND_DISPLAY` to use X11 |
| `SDL_GAMECONTROLLERCONFIG` | SDL2 | Additional SDL controller mappings, if needed |
| `SOFAFIN_SERVER` | Live-server check | Full Jellyfin base URL |
| `SOFAFIN_USERNAME`, `SOFAFIN_PASSWORD` | Live-server check | Disposable test account credentials |
| `SOFAFIN_TEST_HEIGHT` | Live-server check | 1080 (default), 1440, or 2160 |
| `SOFAFIN_SCREENSHOTS` | Interface tests, live-server check | Output directory for screenshots |
| `SOFAFIN_REQUIRE_MEDIA`, `SOFAFIN_TEST_BUS` | Tests | See [testing](testing.md#local-automated-checks) |

`SOFAFIN_*` credentials do not sign the normal application in. The app uses its
sign-in form or saved session. Sofafin disables libmpv's user configuration,
default input bindings, and on-screen controller; `mpv.conf` does not configure it.
