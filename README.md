# Deckium

Linux controller for the eight-key Stream Deck Neo. Exit OpenDeck and any other
controller instance before running `cargo run`. The two touch points cycle
backward and forward with wraparound. The Panels key advances one page.
While an MPRIS player is playing, the InfoBar shows cover art, title and
artists. Long titles scroll left, pausing at each end before repeating.
Pausing keeps the current media visible with an amber pause indicator.
Stopping restores the active page name, page number and
local time. Missing artwork falls back to a music note. Deckium reads local
file URLs directly and uses curl for HTTP(S) covers supplied by the player.
Building requires pkg-config and the D-Bus development libraries.

Home opens Konsole, VS Code, Helium and Dolphin. Development includes editor
and website shortcuts. System includes KDE utilities. Missing programs and failed
actions are logged to stderr.

## Plugin manager

Press **Plugins** beside **Panels** on Home. Either touch point returns to
the original panel. Custom layouts can use `{"type":"open_plugins"}` as a
button action.

The Neo lists six plugins per page, including registry and local packages.
Select a plugin to review its version, description and requested access.
You can **Install** without opening the app, **Ignore** future offers or
**Unignore** them. Installed plugins have an **Uninstall** key followed by
a separate **Confirm** key. Removing a plugin keeps its data. For Cities,
Deckium also removes the unchanged companion files it created.

Use **Apps** to run installed plugins when their applications have focus.

### Registry and updates

Deckium fetches the signed catalog from
[pennyopen/deckium-plugins](https://github.com/pennyopen/deckium-plugins)
over HTTPS using curl. No account or local registry checkout is required.
Opening Apps or Plugins refreshes the index if the cache is over an hour old.
Run `cargo run -- --plugins sync` to refresh immediately. Application matching
happens locally. GitHub receives requests for the index and selected packages.

For offline development, initialize the pinned test fixtures with
`git submodule update --init registry` before running `cargo test` or the
package checks below. Set `DECKIUM_REGISTRY` to a signed registry directory
to use it instead of GitHub, for example `DECKIUM_REGISTRY=./registry cargo run`.

Discovery caches metadata in
`${XDG_DATA_HOME:-$HOME/.local/share}/deckium/registry/index-v2`. A missing or
invalid index leaves the last verified catalog available. The selected script
is read from the registry on install or update. Installed plugins remain
usable even if the registry and cache are both gone.

An amber **Update** label marks a newer release. Select the plugin, press
**Update** to review its version and access, then confirm with the bottom
right key. Cancel keeps the installed version. A failed verification or
initial render also leaves it intact. Changes to the native companion type
require uninstalling and reinstalling with separate approval.

## Apps panel

From Home, tap the left touch point twice (Media → Apps). Stay on this page
and switch windows in Plasma. Only this panel follows focus. The other pages
remain manual, with their normal music or Jellyfin display. An unrecognized
app shows its window class on the InfoBar and leaves the keys empty.

For a custom layout, add `{"name":"Apps","follow_focus":true,"buttons":[]}`.
The KWin watcher runs while this page is open. It reports the active window’s
class, resource name and desktop file ID over the session bus. No window titles
are collected. Run `cargo test live_focus -- --ignored` to check Plasma support.

### Konsole

Select **Home → Plugins → Konsole → Update** (or **Install**) and approve
**Tabs/splits**. With Konsole focused on Apps, the top row opens a new tab,
moves to the previous or next tab, or cycles panes. The bottom row splits
left/right or top/bottom, toggles pane maximization, or opens the chmod
calculator. Its bottom right key returns to controls.

This requires the API 2 controller and Konsole's KDE D-Bus window actions.
Only the active Konsole window receives actions. No terminal input or output
is exposed to the plugin.

### Cities: Skylines II

The [Cities package](https://github.com/pennyopen/deckium-plugins/tree/main/cities) runs through the same plugin
system as Dolphin. Its C# companion runs inside the game.

1. Select **Home → Plugins → Cities II → Install**, or focus Cities on Apps and press **Install**.
2. Review **Mod DLL** and **Data link**. **Reuse** means Deckium found a
   matching component. **Install** or **Create** means it will add one.
   Press **Approve** (bottom right) to proceed or **Cancel** (bottom left)
   to leave everything unchanged.
3. Restart Cities if the InfoBar says **Restart game to activate**. With
   mods enabled, load a city and return to Apps. The panel should show:

| Pause / resume | 1× | 2× | 4× |
| --- | --- | --- | --- |
| City | Economy | Traffic | Utilities |

The highlighted speed is the simulation target. Select any bottom key for
details on the InfoBar. City shows population with a happiness gauge.
Economy shows balance and income relative to expenses. Traffic shows average
flow. Utilities shows the higher of power and water consumption relative to
local capacity. A dash means no capacity was reported. Imports can make local
power load exceed 100% even when the network is supplying all buildings.

The installer works offline and detects Steam libraries and the Proton
prefix. The registry DLL targets Steam build 26983845 (Cities 1.7.0f1).
Deckium stops if the build differs, an existing DLL differs from the approved
copy, or another data link is in the way. Set `STEAM_LIBRARY` to prioritize
a custom library or `DECKIUM_CITIES_DATA` to specify the Cities user directory.
Run `cargo run -- --plugins check registry/cities` for a read-only
check of the detected installation.

Deckium links its `data/cities` to the game's `ModsData/Deckium`. Leave Apps
and close Cities before running `cargo run -- --plugins remove cities`.
Removal also deletes the DLL and link if Deckium created them and they are
unchanged. Pre-existing components, telemetry, saves and other mods remain.
For manual setup, `plugins/cities/build.sh --link` links an existing companion.

If the InfoBar says “Waiting for city data…”, check for a recent
`ModsData/Deckium/city.json` in the game user directory and check the game's
Player.log for Deckium warnings. The mod samples only while the panel sends
a heartbeat. Commands expire after two seconds, require the current city
session and are accepted only while the game is focused.

### Discover and install plugins

Open Apps and focus **Dolphin** to try the quick folders plugin.
The InfoBar identifies the offer. The top row shows its source and requested
access. The bottom row gives four choices.

| Install | Later | Ignore | Details |
| --- | --- | --- | --- |
| Review any companion, then install | Ask again on the next visit | Suppress future offers | Show description and version |

Dolphin opens common folders including Home, Projects and Downloads. Cities
requests Game I/O access for telemetry and controls. Discovery uses the signed registry and your own local catalog. New registry installs and updates require network access unless you configured a local mirror.

- `cargo run -- --plugins` lists available, installed and ignored packages and updates.
- `cargo run -- --plugins sync` verifies and caches the current registry index.
- `cargo run -- --plugins reset dolphin` restores an ignored offer.
- `cargo run -- --plugins remove dolphin` removes the installed copy.
- `cargo run -- --plugins check registry/dolphin` checks a package.

These commands do not connect to the Neo. Leave and re-enter Apps after
changing files. See the [plugin guide](plugins/README.md) to add a local
Rhai plugin, connect live telemetry or try the sample racing dashboard.

## Local Jellyfin

Stop the running Deckium instance, then use `cargo run -- --pair-jellyfin`.
On a signed-in Jellyfin client, open **Settings → Quick Connect** and enter
the six digits on the Neo InfoBar within three minutes. The controller starts
after authorization. Use plain `cargo run` on later launches. Repeat pairing
to change accounts or replace a revoked login.

Deckium connects only to `http://127.0.0.1:8096` for Jellyfin. It stores the
access token and user ID using `secret-tool` and the desktop Secret Service.
Without a saved login, Jellyfin polling stays off. To disconnect, revoke the
Deckium device in Jellyfin, stop Deckium, and run
`secret-tool clear application deckium server http://127.0.0.1:8096`.

The most recently updated playing video for the paired account takes priority,
including sessions on other devices. Playing music takes priority over paused
video. The InfoBar shows artwork, movie or episode details, progress and time
remaining. The top row becomes Back 10 seconds, Play/Pause, Forward 30 seconds
and Subtitles. Subtitles cycles through reported tracks and Off. Unsupported
controls are blank. The bottom row retains local desktop volume controls and
shows the series poster below Subtitles with a transparent series logo when
available. The InfoBar keeps the episode thumbnail, which also fills the key
if the series poster is missing. Movies use their own poster with a logo on the key and an unmodified poster on the InfoBar. The previous
lyrics setting returns with music.

## Media panel

From Home, tap the left touch point to open Media. Tap the right touch point
to return Home. The first three keys change with playback.

| Playback | First key | Second key | Third key |
| --- | --- | --- | --- |
| Idle | Open or raise Sidra | Shuffle Katru dienu | Blank |
| Playing | Previous | Play/Pause | Next |
| Paused with a track | Previous | Play | Next |

Pressing an idle shortcut darkens its icon and shows a rotating spinner.
The Apple Music spinner clears when Sidra is ready. Katru dienu waits for
playback to start. A failed request or timeout restores the icon, and
repeated presses on a loading shortcut are ignored.

The Apple Music logo opens Sidra without requesting playback. The playlist
key also starts Sidra if needed. Deckium uses `kstart --application sidra`
on KDE, with `gtk-launch sidra` as a fallback. Both shortcuts wait up to
45 seconds for Sidra’s media interface after launch. Deckium enables
Sidra’s Shuffle setting, sends the Apple Music playlist URL via MPRIS
`OpenUri`, and checks Shuffle again when playback starts. Shuffle remains
enabled in Sidra. MusicKit chooses the starting track. Edit the
`sidra_playlist` URL in the Media panel’s idle action to change the playlist.

The bottom row has Quieter (−5%), Mute and Louder (+5%).

### Background playback on Plasma

Enable **Close to tray** in Sidra’s settings to keep Sidra running when
you close its window. Use Quit from the tray to exit completely. The
playlist shortcut sends playback commands without raising a running Sidra.
The Apple Music logo still brings it to the foreground.

On a playlist cold start, Deckium loads a temporary KWin script to minimize
Sidra’s new splash and main windows. The script ignores existing windows and
disconnects after the main window appears. No permanent KWin rule is needed.
A window may briefly appear before KWin minimizes it. If KWin scripting is
unavailable, Sidra opens normally.

### Next Up

During the last six seconds of a Jellyfin episode, **Next Up** shows the next
episode’s thumbnail, title, season and episode number, and series name.
Deckium uses the client queue when available. With no queue, it looks up the
next available episode in series order, which may differ from autoplay.
Pausing or seeking back cancels the preview. Movies and repeat-one skip it.

During the last six seconds of a Sidra track, **Next Up** replaces either
Now Playing or lyrics with the queued song’s cover, title and artist.
Deckium checks Sidra’s MPRIS queue in the last 20 seconds and preloads
the thumbnail from the Apple Music page if Sidra omits the cover.
A music note stands in for missing artwork. An empty queue or repeat-one
keeps the normal display. The preview bridges brief gaps between tracks
and stays visible for at least two seconds if the next song starts early.
Pausing or seeking back restores the selected mode.

### Lyrics and artwork

The top-right **Lyrics** key toggles synced lyrics and stays lit while enabled.
In Now Playing mode, the key directly below Lyrics shows the primary
artist’s Apple Music portrait when available. A spinner appears on the key
while Deckium looks up the portrait. If Apple supplies a transparent
artist wordmark, Deckium overlays it near the bottom of the portrait with
a contrast fade. Otherwise the portrait appears alone. Deckium uses the public
artist page linked from the song or album and caches up to 32 portraits
in memory. Lyrics mode switches that key to animated album art, with a
static cover as fallback. The key stays blank when no image is
available. A configured button in that position takes priority.

Press the artwork key once to show **↗ Read more**. The cover freezes
under the prompt while lyrics continue. Press again within three seconds
to open English Wikipedia in your default browser via `xdg-open`. On Plasma,
a temporary KWin script restores and focuses the browser window receiving
the link. Now Playing opens the artist article. Lyrics mode opens the album article,
including when the cover is static.

For Jellyfin movies and episodes, press the artwork below Subtitles twice
within three seconds to open the film or series on Wikipedia. Deckium uses
the IMDb ID from Jellyfin and falls back to a title search, including the
release year for movies when available.

Only the second press sends the relevant Apple Music or IMDb ID to Wikidata.
If no match is available, Deckium searches Wikipedia by artist name or by
album title and artist. The prompt clears on timeout, a panel or track
change, a pause, or a switch between Lyrics and Now Playing.

Short lines appear in white with a grey preview of the next line. Longer
lines use both rows in white, with a minimum font size of 19 pixels. When
a line needs more than two rows, Deckium estimates the timing of each chunk
from its length and the time until the next lyric or the end of the track.
Seeking jumps to the corresponding chunk. If timed lyrics or playback
position are unavailable, the InfoBar shows **No lyrics available**. It shows
**Loading lyrics…** during lookup and **…** during gaps between timed lines.
Pausing freezes the lyrics, title scroll and cover animation. The artwork
key stays available for Read more. Lyrics mode lasts across tracks until you toggle
it off or restart Deckium.

Only while enabled, Deckium sends the title, artists, album and duration to
[LRCLIB](https://lrclib.net/docs) for matching. It caches up to 32 results
in memory. Timing depends on the player's MPRIS position updates.
Custom panels can use `{"type":"toggle_lyrics"}` as a button action.

Playback keys use `busctl` on the user session bus and prefer a playing MPRIS
player, falling back to the first listed player. Volume keys use WirePlumber
(`wpctl`).

## Animated Apple Music covers

When a player such as Sidra supplies an Apple Music song or album URL,
Deckium requests the public catalog page and square motion artwork from Apple.
It uses `curl`, `ffmpeg` and GNU `timeout` on PATH. The static cover stays
visible during loading and when a tool, connection or compatible video is
unavailable. The lookup depends on Apple's public page and playlist layout.

Deckium decodes silent 96×96 frames at 10 FPS and scales them to 58×58 for the InfoBar. Deckium caches
up to three albums in memory and limits each clip to 8 MiB and 30 seconds.
To check the network and decoding path without opening the Neo, run
`cargo test live_square_cover -- --ignored --nocapture`.

## Customize the keys

Copy [the bundled panels](assets/panels.json) to a local JSON file. Run
`cargo run -- --check my-panels.json` to validate and render keys without
opening the device or running actions. Start with `cargo run -- my-panels.json`.
Without a path the executable uses the panels embedded at build time.

The JSON array sets page order. Each panel has a name and a buttons array.
Positions run from 0 to 7, left to right across the top row first. Omitted
keys are blank. Each button needs a position, label, #RRGGBB background and
action. Optional icons are short strings drawn with the bundled DejaVu Sans font.

- `{"type":"launch_application","command":"code","args":["--new-window"]}`
- `{"type":"media","control":"play_pause"}` also accepts `previous` or `next` as the control.
- `{"type":"next_panel"}` and `{"type":"previous_panel"}` navigate.

Only load trusted configurations. Launch actions run programs as your user.
Arguments are literal strings with no shell expansion. Restart to reload changes.
