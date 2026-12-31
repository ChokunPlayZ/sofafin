# Troubleshooting

## Gather useful diagnostics

Record the Sofafin version/commit, distro, desktop session, mpv version,
controller, Jellyfin server version, playback mode, and reproduction steps.

```sh
./target/release/sofafin --version
./target/release/sofafin --smoke-test --screenshot /tmp/sofafin.png
mpv --version
cargo test --workspace --locked
```

The smoke test loads libmpv and the interface without a display or network access.
If it works but a normal start does not, the problem is the window system or graphics
driver. Capture terminal output if useful, then redact passwords, tokens, Authorization headers, full media
URLs, private hostnames, and account information before sharing. Do not attach
`client.ini` or publish a server test account. See [security](../SECURITY.md).

## Build or startup fails

| Symptom | Check / action |
| --- | --- |
| Cargo asks for a newer Rust version | Install a current toolchain with [rustup](https://rustup.rs) |
| fontconfig is not found | Install pkg-config and the fontconfig development package from the [dependency list](installation.md#dependencies) |
| `Could not load libmpv` at startup | Install the `mpv` or `libmpv2` package; version 0.35 or newer is needed |
| No window appears | Check that a graphical session is running; try `env -u WAYLAND_DISPLAY sofafin` to use X11 |
| Desktop launcher is missing or fails | Ensure the install prefix's `bin` is on PATH; confirm the desktop file and icon were installed; remove an obsolete earlier desktop ID after upgrading |

## Cannot sign in or browse

Use the full server base URL, including a reverse proxy's base path if present.
Do not use a `/web/` browser URL, embedded userinfo, a query string, or a fragment.
Check connectivity and account/library permissions on the same network.

Sofafin does not bypass certificate verification. Fix expired/untrusted certificates
and proxy HTTPS configuration. A response containing HTML instead of JSON usually
means the wrong URL or an authentication/proxy page. Browser SSO and Quick Connect
are not implemented. A revoked/expired token requires another sign-in.

An API redirect to a different host/scheme/port is refused. Configure the actual
public Jellyfin origin and consistent proxy base paths. Media and subtitle URLs
also need that origin. See [network behavior](privacy.md#network-behavior).

## Controller or Steam keyboard does not work

Use Steam's normal Gamepad template, confirm SDL recognizes the controller, and
reconnect it. Sofafin uses the first recognized controller. Keyboard arrows,
Enter, and Escape can help distinguish controller mapping from focus problems.
Custom devices can need `SDL_GAMECONTROLLERCONFIG` mappings. Without SDL2 installed,
controllers are not detected at all.

The integrated keyboard requires Steam and a working `steam://` URL handler.
Launch Sofafin through its Steam entry in Gaming Mode, focus the field, and press
A or F2. If the keyboard does not appear, wait two seconds and press A again: Sofafin then
closes and reopens it. Physical keyboard input works independently. If the window
does not appear in Gaming Mode, try the [X11 launch option](installation.md#steam-deck-and-gaming-mode).

## Video is black, crashes, or plays poorly

Playback needs a working OpenGL driver. Check the graphics driver, then turn
Hardware decoding off in Settings. Linux deliberately excludes Vulkan decoder probing,
which can crash inside gamescope.

If Direct play rejects a title, switch to Automatic and confirm that the Jellyfin
account may transcode. A fixed bitrate requests transcoding; Original requests
direct play. Inspect media info and try a different media version/track. Server
transcode logs can explain unsupported codecs, subtitles, or conversion failures.
Reduce quality for slow links. High-bitrate media and next-episode prefetch can
use substantial RAM; see [cache limits](playback.md#buffering-and-next-episode-prefetch).

No audio: check the system output device/volume and another application first.
Sofafin requests stereo. Theme volume controls themes only. Missing skip buttons,
themes, or trickplay can simply mean the server has not supplied that data.

## Idle dimming, settings, or test problems

If nothing fades or glides on Windows, turn on animation effects in the system settings.
Sofafin follows that choice.

Video inhibition requires a session D-Bus screensaver service. It is intentionally
released when paused, and themes never hold it. Gaming Mode also requires Steam
client support for media-app inhibition. Test on a real device before assuming
the private D-Bus regression test proves system behavior.

If preferences cannot be saved, check ownership/writability of the configuration
directory. To try clean settings without losing the original, set an isolated
`XDG_CONFIG_HOME` as shown in [configuration](configuration.md#settings-file).

For test timeouts or skips, confirm that `ffmpeg`, libmpv, and loopback
sockets are available, and rerun one group with `cargo test --lib tests::mpv -- --nocapture`.
Report the failure with sanitized output and whether it reproduces outside a
restricted sandbox. See [testing](testing.md).
