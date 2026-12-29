# Changelog

Notable user-visible changes are recorded here. No public release has been
published from this repository yet. The first preview targets version **0.1.0**.

## Unreleased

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
