# Changelog

Notable user-visible changes are recorded here.

## Unreleased

### Fixed

- The mouse pointer now hides after 3 seconds without movement when Sofafin is fullscreen or
  playing, and at once when you use a gamepad or keyboard. Before, it stayed on screen until
  the mouse moved again.

## 0.2.3 - 2026-12-31

### Fixed

- Fixed Steam's keyboard opening late or not at all in search and on the sign-in page. Steam's
  overlay no longer slows the request down, and it goes straight to Steam. Requests no
  longer overlap, leaving a field closes the keyboard, and pressing A again closes and
  reopens it. A message now appears when the request could not be handed to Steam.
- The sign-in form moves up while Steam's keyboard is in use, so the field you are typing in
  stays visible.

## 0.2.2 - 2026-12-31

### Added

- Home and title pages show a title's logo instead of its name when Jellyfin has one.
- Hold A / Enter on a title, or press it for long or right-click it, for a menu to play,
  restart, favorite, or mark it watched without opening its page.

### Fixed

- Fixed the search field ignoring the controller: B goes back and A opens Steam's keyboard
  again. Opening search with a controller connected now also shows the keyboard right away.
- Series and seasons without any episodes no longer show a watched check mark, and marking a
  title as a favorite no longer adds one.
- Fixed the wrong audio or subtitle track playing when a title also has external subtitle
  files, such as English audio when Japanese was selected.
- External subtitles are listed by their own name during playback instead of a file name.

### Known limits

- The controller changes pass automated tests but have not been tried with a physical
  controller or Steam's keyboard yet.

## 0.2.1 - 2026-12-30

### Added

- **Markdown release notes** in the update popup: headings, bold/italic text, inline code,
  clickable links, nested and ordered lists, blockquotes, fenced code blocks, and dividers now
  render cleanly instead of raw Markdown, with `LB` / `RB` (`PageUp` / `PageDown`) scrolling.
- **Stop and mark watched** option in the playback stop prompt when exiting during an `Outro`
  or `Preview` segment, localized in all 8 languages.

### Fixed

- Fixed self-update restart failing on Linux and gamescope (`No such file or directory`) by
  resolving the replaced binary path without `/proc/self/exe`'s `(deleted)` suffix and using
  in-place `exec` after closing the window so the gamescope/Steam session PID stays alive.
- Removed episodes immediately from **Continue watching** when marked watched (and refreshed
  Home's **Continue watching** and **Up next** shelves in order after `PlayedItems`).
- Aligned the onboarding controls grid and seekbar segment labels.

## 0.2.0 - 2026-12-29

### Added

- Live **Stats for Nerds** playback overlay (toggle with `N` or via the player's Quality
  menu) showing play method, codecs, resolution, pixel format, hardware decoder, live/container
  FPS, bitrates, dropped frames, A/V sync, audio/subtitle tracks, and buffer/cache stats.
- **Smart subtitle and audio track switching** across episodes: remembers non-default audio
  and subtitle picks per series (including explicitly turning subtitles off) and matches them
  on the next episode by language, title, flags, and codec, with a Settings toggle.
- **Multi-language interface support** with English, Thai, Japanese, Chinese, Spanish,
  French, German, and Korean, plus automatic system locale detection and live switching in
  Settings.
- **First-run onboarding flow** guiding new users through language selection, display &
  playback defaults, and controller/keyboard bindings before sign-in.

### Fixed

- Prevented overlapping timeline segment labels (such as `Credits` and `Preview`) above the
  seek bar.
- Enabled `LB` / `RB` tab switching from title (episode/series/movie) and settings pages so
  the top-bar bumper legend works everywhere it appears.
- Converted HTML `<br>`, `<p>`, and common entities in Jellyfin overviews into proper line
  breaks.
- Kept seek previews updating during fast scrubbing by dropping stale queued trickplay
  sheets, retrying preview errors quickly, and holding the last valid frame while loading.
- Saved playback progress reliably to Jellyfin on pause, unpause, seek, stop, final-credits
  skip, natural EOF, and `SIGTERM`/`SIGINT` exits (including Gamescope / Steam "Exit Game"),
  and ordered Home refreshes strictly after `Sessions/Playing/Stopped`.

### Validated

- Tested on CachyOS Linux in gamescope with all features working. Physical Steam Deck
  (SteamOS) validation remains pending.

## 0.1.0 - 2026-12-29

### Added

- Native movie/TV client with SDL gamepad, keyboard, and pointer input.
- Jellyfin sign-in, remembered sessions, server libraries, live search, filters,
  sorting, an A–Z index, favorites, watched actions, and resume progress.
- Full-screen details, season/episode navigation, artwork/BlurHash placeholders,
  cast, chapters, profile images, and configurable theme songs.
- libmpv direct play and Jellyfin HLS transcoding, media versions, quality/audio/
  subtitle choices, seek previews, trickplay, skip segments, and playback reporting.
- Next-episode countdown/autoplay and speculative prebuffering after full current cache.
- Linux hardware decode fallback avoiding Vulkan probing; playback idle inhibition.
- UI scale and fullscreen preferences, Steam keyboard requests, and stop confirmation.
- Automatic GitHub Releases updater with SHA-256 checksum verification, atomic binary
  replacement, startup checks, and manual update controls in Settings.
- GitHub Actions release pipeline (`.github/workflows/release.yml`) and
  `cargo xtask package-release` bundler for Linux (`x86_64`, `aarch64`) and Windows.
- Automatic Steam detection prompt (with **Don't show again** and a Settings action)
  that adds Sofafin to `shortcuts.vdf` along with its icon and custom Steam grid/hero
  backgrounds composed from the user's Jellyfin media grid with a dimmed logo overlay.
- GNU GPL v3-or-later license, user/developer documentation, contribution/security
  policies, issue/PR templates, CI, and source-release/checksum tooling.

### Changed

- Rewritten in Rust with a Slint interface, replacing C++, Qt, and QML. Existing
  settings and remembered sessions carry over. Cargo replaces CMake, and
  `cargo xtask` replaces the Python scripts.
- New interface: a plain top bar with Home and every library, a large backdrop for the
  focused title, and white as the only highlight. The accent color setting is gone.
- The interface adapts to the display, so 100% is readable on a handheld and a 4K TV.
- Play on a series starts the episode in progress, or the next unwatched one.
- Libraries load further titles by themselves, and search updates while typing.
- X / Space opens the focused title's details while browsing.
- A / Enter on the timeline pauses when there is no seek to confirm.
- During the credits the video moves to a small box in the corner, and the next episode
  is shown with **Play now**, **Watch credits**, and **Stop**.
- Pages, backdrops, pictures, menus, and highlights fade or glide instead of jumping.
- Application name is Sofafin; legacy JF-Gamescope settings migrate on first launch.
- Desktop application ID is `moe.ckl.sofafin`.
- Application and Jellyfin protocol versions come from `Cargo.toml`.
- Installation includes user/developer guides, release notes, and license notices.

### Known limitations

- The Rust version has not been validated in gamescope or on a Steam Deck; the earlier
  CachyOS Deckify tests covered the Qt version. HDR/passthrough are not certified.
- Bundled SteamOS distribution, Quick Connect, persistent queues, Live TV, music
  screens, and playlists are unavailable. Offline downloads are outside current scope.
- No fixed Jellyfin minimum version has been established; optional server metadata
  determines trickplay, themes, and media segments.

See [release gates](docs/releasing.md#release-gates),
[support boundaries](docs/README.md#support-and-limitations), and [BACKLOG.md](BACKLOG.md).
