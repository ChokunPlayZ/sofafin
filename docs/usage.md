# User guide

## Sign in and out

Enter a full base URL, such as `http://192.168.1.10:8096` or
`https://media.example.com/jellyfin`, followed by your Jellyfin username and
password. Use the server's root or configured base path, not `/web/` or a browser
page URL. URLs with embedded credentials, queries, or fragments are rejected.
HTTPS certificates must be trusted; HTTP sends credentials without encryption.

With a field selected, press A on a controller or F2 to request Steam's on-screen
keyboard. Steam must be running and registered to handle `steam://` URLs. Text is
sent to the focused field, including masked password fields. A physical keyboard
works without Steam. Enter advances through the form.

**Stay signed in** stores a reusable access token, not the password. On the
next launch a loading screen remains until session restoration completes. An
expired session asks you to sign in again. Open Settings and choose **Sign out**
to clear the token and request logout on the server. See [privacy](privacy.md).

## Browse your libraries

Home shows continue watching, next episodes, and recent titles, with the focused title
described above them. Its logo stands in for the name when the server has one. The tabs at the top follow the server's video libraries and their
order; LB/RB or Page Up/Page Down changes tabs.

A library is a grid of posters that loads further titles as you scroll. Above it are
filters for favorites and watched status, and sorting by name, date added, or rating.
Sorted by name, a larger library has an A–Z index at its right edge: move right past the
last poster, then choose a letter. Choosing it again shows everything.

Y / F or the magnifying glass opens search, which updates as you type. With a controller
connected, Steam's keyboard opens along with it.

Select a title to open its page, with artwork, ratings, genres, and overview. From there
you can play, resume, or restart it, mark it as a favorite or watched, and choose
playback options. Chapters and cast are below; choose a chapter to start from that point.

A series shows one season at a time. Move along the season names to change the episodes
below them. **Play** continues the episode in progress, or the next unwatched one. Select
an episode to play it, or press X / Space for its own page. B returns to the same season
and episode, and an episode's page links back to its series.

Themes supplied by Jellyfin play on title pages, including a series theme inherited by
its episodes. The same theme continues between a series and its episodes. Leaving the
page or starting video stops it. Theme volume and the on/off switch are in Settings;
missing themes are ignored.

## Controls

| Controller | Keyboard | Action |
| --- | --- | --- |
| D-pad / left stick | Arrow keys | Move focus; preview a seek while the video/timeline has focus |
| A | Enter | Activate selection; pause/resume when video has focus |
| Hold A | Hold Enter | Menu of the focused title while browsing (also a long press or right click) |
| A in a field | F2 | Request Steam keyboard |
| B | Escape | Back, dismiss dialog/controls, cancel seek, or stop confirmation |
| X | Space | Pause / resume video; open the focused title's page while browsing |
| Y | F | Search while browsing |
| LB / RB | Page Up / Page Down | Cycle library tabs |
| Menu / Start | F1 | Global Settings |
| View / Back | I | Media information in the player |
| — | F11 | Toggle fullscreen |

SDL selects the first recognized available controller and supports disconnecting
and reconnecting it. Button labels follow Xbox/Steam conventions. Use a **Gamepad**
Steam Input template so Steam delivers controller events consistently. Mouse/touch
selection and scrolling are also supported. The pointer hides after 3 seconds without
movement while Sofafin is fullscreen or playing, and when another device is used.

## Seek and player focus

Move the left stick horizontally to open a draft seek, including when controls
are hidden. Small deflections move slowly, full deflections move faster, and
holding the stick accelerates. D-pad Left/Right and keyboard arrows also open a
preview. Jellyfin trickplay thumbnails appear when available.

- A / Enter commits the preview, or pauses when there is none. B / Escape cancels it.
- Pointer dragging seeks when released.
- Down from the video selects an available skip button, otherwise the timeline.
- Down from there reaches the timeline; Down again reaches the buttons.
- Up from the timeline returns to the skip button or next episode, also after dismissing it.
  With neither, Up hides the controls.

The timeline shows where chapters start and names media segments. The
preview shows the chapter and segment at the draft position. Download speed,
buffer progress, estimated end time, and episode details appear when available.

## Playback choices and stopping

Choose **Options** on a title's page to set quality, tracks, and a media version before
starting. The player has separate Audio, Subtitles, and Quality buttons; media
information is at the end of Quality, or on View / I, and is also in Options before
starting. Up and Down scroll it when it is long. Automatic names the track it
resolves to. In-player quality and track
changes keep the current position and pause state. See [playback](playback.md).

B / Escape hides controls and prompts first. Press it again, or choose Stop, to open a
confirmation. Playback pauses while the dialog is open. **Keep playing** is
focused initially; B / Escape cancels and restores the previous pause state.
After ten seconds paused without input, the video dims and shows the title.
B on Home opens an exit prompt.

## Skip segments and next episodes

An active intro, outro/credits, recap, preview, or commercial segment can display
a skip button. These ranges come from Jellyfin, or from explicitly named chapters
when the server provides no media segments. See [segment behavior](playback.md#chapters-segments-and-trickplay).

Episodes continue in server order, including across seasons. During the final
30 seconds, the video moves to a small box in the top right corner and keeps playing,
while the rest of the window shows the next episode and a countdown to its start. If a
final skip segment reaches the end, this starts at that segment instead. While the
playback controls are showing, it waits for them to hide.

- **Play now** switches immediately to the next episode.
- **Watch credits** returns the video to the whole window, cancels autoplay for this
  episode, and exits the player when it ends. Clicking the small video does the same.
- **Stop** exits the player without asking.
- B / Escape returns to the whole window while keeping autoplay enabled. Up from the
  timeline brings the next episode back.
- Left/Right moves between the buttons, and Down leads to the timeline. Pausing also
  pauses the countdown.

The next episode starts from its beginning, retaining the current quality choice
and using its own default tracks. Missing next-episode data, the final episode,
and playback errors do not advance. Prebuffering is described in
[playback](playback.md#buffering-and-next-episode-prefetch).
