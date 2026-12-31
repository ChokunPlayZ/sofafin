# Architecture

Sofafin is a single-process Rust application with a [Slint](https://slint.dev)
interface. Fonts, icons, and the compiled interface are part of the executable; there
is no webview or separate backend. libmpv and SDL2 are loaded when the app starts, so
building needs neither. The version comes from `Cargo.toml` and is used by the CLI
and the Jellyfin authorization header.

## Layers

Each layer knows only the ones below it, and everything except the last is tested
without a window.

| Layer | Files | Responsibility |
| --- | --- | --- |
| Policy | `src/playback.rs`, `src/model.rs`, `src/format.rs`, `src/blurhash.rs` | Pure functions: device profile, source selection, URL checks, tracks, segments, JSON to `Item`, display text |
| Services | `src/settings.rs`, `src/http.rs`, `src/jellyfin.rs`, `src/images.rs`, `src/inhibit.rs`, `src/sdl.rs`, `src/osk.rs`, `src/pointer.rs`, `src/mpv/`, `src/update.rs`, `src/steam.rs` | INI file, HTTP workers, authorization, artwork cache, screen saver, gamepad, Steam keyboard, pointer hiding, libmpv, GitHub auto-updater, Steam shortcut & grid artwork |
| Controller | `src/controller.rs` | Session, libraries, history, details, stream negotiation and reporting, themes, next episodes |
| Shell | `src/shell.rs`, `src/player_ui.rs` | Which screen is open, what is focused, and what every key does |
| View | `src/view.rs`, `ui/*.slint` | Copies the shell's state into the window; layout, drawing, animation |
| Application | `src/app.rs`, `src/main.rs` | Connects window, gamepad, video output, and the 16 ms tick |

Other folders: `src/tests/` and `src/testing.rs` (tests and fakes), `examples/`
(live-server check), `xtask/` (documentation check, source archive, installation),
and `packaging/` (desktop entry).

## One tick

A timer calls `App::tick` every 16 ms:

1. Gamepad events become keys. A held direction repeats; on the timeline, the stick
   scrubs instead.
2. `Shell::tick` advances `Controller::tick`, which handles finished requests, mpv
   events, and timers, and queues signals for what changed.
3. Requested effects are carried out: quitting, fullscreen, Steam's keyboard.
4. If anything changed, `View::sync` writes the state to Slint. Lists are compared
   first, so only cards that differ are drawn again, and only cards near the screen
   exist at all.

Nothing on this thread waits. Requests, pictures, and D-Bus calls run on worker
threads and are collected by polling; mpv commands are asynchronous.

## Data and request lifecycle

1. A saved session is validated through `Users/Me`; otherwise sign-in posts to
   `Users/AuthenticateByName`.
2. Every request carries a tag naming its purpose and a generation. Navigating or
   signing out advances the generation, and late replies are dropped.
3. Playback posts a device profile and options to `Items/{id}/PlaybackInfo`.
   `playback::negotiate` chooses a valid source and an authenticated media URL.
4. The player loads it. Observed properties update position, buffering, tracks, and
   the end of the file. The controller reports start, progress, and stop, and cleans
   up transcodes.
5. Once the active episode is fully cached, the next one can be appended to mpv's
   playlist. Continuing adopts it; cancelling discards it and its server transcode.

Themes use their own player and generation, so moving within a series does not
restart the song. They send no playback reports.

## Jellyfin API surface

Paths below are relative to the configured server base path. The client does not
provide a public API of its own.

| Purpose | Requests |
| --- | --- |
| Authentication | `POST Users/AuthenticateByName`, `GET Users/Me`, `POST Sessions/Logout` |
| Libraries and catalog | `GET Users/{user}/Views`, `GET Users/{user}/Items`, `GET Users/{user}/Items/Resume`, `GET Shows/NextUp` |
| Details and episode order | `GET Users/{user}/Items/{id}`, `GET Items/{id}`, `GET Shows/{series}/Seasons`, `GET Shows/{series}/Episodes` |
| User state | POST/DELETE `Users/{user}/FavoriteItems/{id}` and `Users/{user}/PlayedItems/{id}` |
| Negotiation | `POST Items/{id}/PlaybackInfo` |
| Streaming | Direct `Videos/{id}/stream`, or the returned HLS URL; returned subtitle delivery URLs |
| Playback reporting | `POST Sessions/Playing`, `Sessions/Playing/Progress`, `Sessions/Playing/Stopped` |
| Transcode cleanup | `DELETE Videos/ActiveEncodings` with device/play-session identifiers |
| Optional media | `GET MediaSegments/{id}`, `GET Items/{id}/ThemeSongs`, item/user images and trickplay tiles |

See upstream [PlaybackInfo](https://github.com/jellyfin/jellyfin/blob/master/Jellyfin.Api/Controllers/MediaInfoController.cs),
[TV shows](https://github.com/jellyfin/jellyfin/blob/master/Jellyfin.Api/Controllers/TvShowsController.cs),
and [media segment](https://github.com/jellyfin/jellyfin/blob/master/Jellyfin.Api/Controllers/MediaSegmentsController.cs)
controllers for protocol definitions. Feature availability depends on the server.

## Video

Slint draws with OpenGL. Before each frame, a rendering notifier lets libmpv's
[render API](https://github.com/mpv-player/mpv/blob/master/include/mpv/render.h) draw
into the same framebuffer, and the interface is drawn on top. mpv's update callback
only requests a redraw. Both renderers expect default OpenGL state, so it is reset
before and after mpv draws.

Video fills the window at its physical size; the interface scale does not affect it.
On the credits screen it does not fill the window. mpv then draws into a texture that
Slint places like any other picture, so it can move, scale, and have round corners.
`MainWindow.aside` decides between the two ways, and `shrink` says how far the video has moved.

Do not substitute Vulkan auto-probing for the Linux decoder allowlist: creating a
Vulkan device can abort inside gamescope's injected layer.

## Animation

Slint animates properties in `ui/*.slint`; Rust only sets the values they move towards.
To fade in something whose content is replaced in place, such as a page or Home's title,
Rust flips a boolean in `State` (`page-turn`, `lead-turn`). Backdrops alternate between
two pictures, so that the old one stays until the new one covers it. New elements fade in
with `Appear`. Durations are in `ui/theme.slint`.

Drawing a page for the first time can take longer than a frame. Fades of pages and titles,
and the move to the credits screen, therefore start once the renderer reports that the
new content has been drawn (`page-drawn`, `lead-drawn`, `credits-drawn`).

On Windows, Slint skips every animation when the system's animation effects are off, and
each change happens at once. Its Linux backend does not check for such a setting.

## Boundaries to preserve

- Use the server base path consistently; do not discard reverse-proxy paths.
- Keep authenticated API redirects same-origin, reject foreign playback/subtitle
  URLs, and avoid putting token-bearing URLs in user-visible errors/logs.
- Never make a synchronous mpv call. Rendering shares the interface thread, and mpv
  may be waiting for the renderer.
- Preserve position and pause state across stream changes, including transcoded offsets.
- Finish old reporting/transcode lifecycles before abandoning or replacing a session.
- Keep draft seeking separate from committed playback changes.
- Keep everything reachable with a controller, including menus and long lists.
- Do not apply main-video watch reporting or idle inhibition to theme audio.

See [testing](testing.md) and [CONTRIBUTING.md](../CONTRIBUTING.md) before changing
these boundaries.
