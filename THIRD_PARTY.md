# Third-party acknowledgments

Sofafin's original code, documentation, and bundled artwork use
[GPL-3.0-or-later](LICENSE). External dependencies retain their own copyrights
and licenses. This file is an inventory, not a replacement for their license texts.

| Dependency / service | Use | Upstream licensing / documentation |
| --- | --- | --- |
| Slint | User interface | [Slint licensing](https://github.com/slint-ui/slint/blob/master/LICENSE.md); used under GPL-3.0-only |
| Rust crates | Networking, TLS, image decoding, D-Bus, OpenGL and window bindings | Versions in `Cargo.lock`; mostly MIT, Apache-2.0, BSD, ISC, Zlib, or Unicode-3.0 |
| Hanken Grotesk | Interface font, bundled in `ui/fonts/` | [SIL Open Font License 1.1](ui/fonts/OFL.txt) |
| mpv / libmpv | Video, themes, render API, cache, track control | [mpv copyright and build-dependent terms](https://github.com/mpv-player/mpv/blob/master/Copyright) |
| SDL2 | Controller input | [SDL license](https://www.libsdl.org/license.php), zlib for SDL2 |
| FFmpeg | libmpv dependency; test fixture generation | [FFmpeg licensing](https://ffmpeg.org/legal.html); terms depend on build options |
| Jellyfin | External user-supplied server and API | [Jellyfin project](https://github.com/jellyfin/jellyfin) |
| D-Bus / desktop screensaver service | Session idle inhibition | [D-Bus](https://www.freedesktop.org/wiki/Software/dbus/) |
| Steam / gamescope | Optional launch environment and Steam keyboard handler | [Steam](https://store.steampowered.com/), [gamescope](https://github.com/ValveSoftware/gamescope) |

Because Slint's open-source license is version 3 of the GPL only, an executable
built from this tree is distributed under GPL-3.0, although Sofafin's own code may
also be used under later versions.

The font is the only third-party work in the source tree. Rust crates are downloaded
by Cargo and compiled into the executable; libmpv and SDL2 are loaded from the system
at run time. Artwork, themes, subtitles, and media served by Jellyfin belong to their
respective owners and are not included in a source release. Sofafin's own SVGs live in
`assets/` and `ui/icons/`.

If distributing binaries or bundling libraries, inventory the exact versions and
build options, retain their notices, and satisfy the applicable source and
redistribution obligations. `cargo metadata` lists the license of every crate in the
executable. See [downstream packaging](docs/releasing.md#downstream-packaging).

Sofafin is independent of Jellyfin, Valve, Slint, mpv, and SDL; their names describe
interoperability and do not imply endorsement.
