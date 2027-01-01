# Deckium

Linux controller for the eight-key Stream Deck Neo. Exit OpenDeck and any other
controller instance before starting Deckium. The two touch points cycle
backward and forward with wraparound. The Panels key advances one page.
While an MPRIS player is playing, the InfoBar shows cover art, title and
artists. Long titles scroll left, pausing at each end before repeating.
Pausing keeps the current media visible with an amber pause indicator.
Stopping restores the active page name, page number and
local time. Missing artwork falls back to a music note. Deckium reads local
file URLs directly and uses curl for HTTP(S) covers supplied by the player.

Home opens Konsole, VS Code, Helium and Dolphin. Development includes editor
and website shortcuts. System includes KDE utilities. Missing programs and failed
actions are logged to stderr.

## Installation

Download [the latest Linux release](https://github.com/pennyopen/deckium/releases/latest).
For Intel and AMD PCs choose **amd64** (.deb) or **x86_64** (.tar.gz).
For 64-bit ARM choose **arm64** (.deb) or **aarch64** (.tar.gz).
Run Deckium as your normal desktop user. The controller runs in the foreground
until you press Ctrl+C.

### Ubuntu 22.04 or newer and Debian 12 or newer

From the directory containing the downloaded package, install the matching
file. This example uses the Intel/AMD build.

```sh
sudo apt install ./deckium_*_amd64.deb
deckium --check
deckium
```

The package installs a udev rule for the Neo. Unplug and reconnect the device
after installation to apply the rule.

### Other Linux distributions

Use the matching archive on a glibc-based distribution with glibc 2.35 or
newer, libgcc, libudev, D-Bus, curl and CA certificates. For example, with
one x86_64 archive in your downloads directory, run

```sh
tar -xzf deckium-*-linux-x86_64.tar.gz
cd deckium-*-linux-x86_64
./deckium --check
./deckium
```

If your desktop user cannot open the Neo, install the included rule, reload
udev and reconnect the device.

```sh
sudo install -Dm644 70-deckium.rules /etc/udev/rules.d/70-deckium.rules
sudo udevadm control --reload-rules
```

Both packages include an example `panels.json`. To verify a download,
put `SHA256SUMS` beside the package and run `sha256sum --ignore-missing -c SHA256SUMS`.
The release builds embed the default layout. Replace `cargo run --` with
`deckium` (or `./deckium`) in the examples below.

### Upgrading from v0.1.0

Stop the old controller and download [v0.2.0](https://github.com/pennyopen/deckium/releases/tag/v0.2.0).
Install the newer Debian package over the old one with
`sudo apt install ./deckium_0.2.0_amd64.deb` (use arm64 on ARM), or extract
the new archive and replace the old executable. Keep any custom panels file.
Run `deckium --version` to verify the upgrade. Existing plugin data stays in
the same user directory. For an archive use `./deckium` in the commands below.

### Start at desktop login

On a systemd desktop, put the executable in a permanent location and run
`deckium --autostart enable` as your desktop user. This starts Deckium now and
at each graphical login without a terminal, with retries if the Neo is
disconnected. Append a layout path if you use custom panels. Stop any
foreground instance first. The command preserves custom deckium.service
units. For an existing custom unit, update its ExecStart path if needed,
then run `systemctl --user daemon-reload` and `systemctl --user restart deckium`.

Use `journalctl --user -u deckium` for logs. Run `deckium --autostart disable`
to stop and remove a Deckium-managed service.

### Updates on the Neo

Starting in v0.2.0 Deckium checks GitHub Releases daily while running.
An orange badge on **System** indicates a newer stable build. Open
**Home → System → Updates** to compare versions, check now or read notes.
Choose **Install → Confirm** to install for your user and restart. Either
touch point leaves the screen. A confirmed download continues in the background.
Custom layouts can add a button with `{"type":"open_updates"}`.

The updater uses curl and tar, checks the native Linux archive against the
SHA-256 digest published by GitHub, validates the layout and tests the first
frame on the Neo. If the startup probe fails, Deckium resumes the previous
version. A later crash after a successful probe does not trigger rollback.
The original executable remains the launcher. Newer per-user binaries live
in `${XDG_DATA_HOME:-$HOME/.local/share}/deckium/updates`. The Debian
package version and system files stay unchanged. For manual recovery, stop
Deckium, rename the `current` file in that directory and start Deckium
again to use the original executable.

### Building and publishing

Use stable Rust, a C compiler, pkg-config, and the D-Bus and udev development
headers. On Ubuntu install `build-essential pkg-config libdbus-1-dev libudev-dev`.
Run `cargo build --locked --release` and start `target/release/deck-controller`.

GitHub Actions tests and packages each pull request and push to `master`.
To publish a new stable release, bump the package version in `Cargo.toml`
and update `Cargo.lock`. After both architectures pass, the latest commit
on `master` gets a release tagged `vMAJOR.MINOR.PATCH` if that version has
not been published. Existing releases stay unchanged.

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
`${XDG_DATA_HOME:-$HOME/.local/share}/deckium/registry/index-v3`. A missing or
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

### VS Code and Code - OSS

Open **Home → Plugins → VS Code → Install**, then approve the bundled
extension. The equivalent CLI command is `deckium --plugins install vscode`.
Installation uses Python 3 and the `code` CLI on PATH. It works offline and
targets the default profile of the editor that CLI launches. Use VS Code
1.90 or later with a trusted workspace. If necessary, run **Developer: Reload
Window** after installing. Select **Apps** on the Neo and focus the editor.

| Previous tab | Next tab | Quick Open | Terminal |
| --- | --- | --- | --- |
| Git | Problems | Run / Debug | More |

The InfoBar shows the workspace, branch, active file and language. A dot
marks unsaved changes. Git counts distinct changed files. Problems shows
errors in red on the left and warnings in amber on the right. The terminal
highlight tracks Deckium toggles and tasks. Changes made directly in the
editor can leave it out of sync.

- **Git** opens Source Control, stages a file or all changes, commits staged
  changes, pulls, pushes or opens the branch picker. Review Git changes in
  the editor confirmation dialog. Arrows show incoming and outgoing commits
  reported by the built-in Git extension since its last fetch.
- **Run / Debug** offers Cargo build, run, test and Clippy for a workspace
  folder with `Cargo.toml`, or npm build, dev, test and lint scripts for
  `package.json`. Confirm the task in the editor. In a mixed folder, Rust
  files and Cargo.toml select Cargo. Other files select npm. The Debug key
  uses the editor’s debug configuration. During debugging the Neo switches
  to Continue, Step Over, Step Into, Step Out, Breakpoint, Restart and Stop.
  Back returns home, where Stop replaces Run / Debug. **More → Debug**
  reopens the controls.
- **More** includes Explorer, Search, Split, Format, Extensions, recent
  projects and Microsoft Live Preview (`ms-vscode.live-server`). The preview
  indicator checks the extension’s configured loopback port. A different
  port or non-loopback address can prevent detection.

Only a focused, trusted window answers the Apps heartbeat. The last snapshot
of editor metadata stays in `data/vscode/editor.json` under Deckium’s data
directory. No document text is included. Each command is tied to a window
session and expires after one second. Uninstall from Plugins or run
`deckium --plugins remove vscode`. Deckium keeps existing or modified
extensions and removes the unchanged copy it installed.

### T3 Code

Select **Home → Plugins → T3 Code → Install** (or focus T3 Code on Apps)
and approve **T3 keys**. This requires the API 3 controller and lets this
plugin request a fixed set of desktop shortcuts and show a project menu.

| Top left | Top middle left | Top middle right | Top right |
| --- | --- | --- | --- |
| Previous thread | Next thread | New chat | Projects |
| Model picker | Cycle effort | Usage | Numbered jumps |

The main InfoBar shows the current thread title under **T3 Code**.
Deckium reads it from T3’s local thread metadata and updates it when you
switch or rename chats. Long titles end with an ellipsis.

**Effort** shows the current level below the cycle arrow. Press it to send
Ctrl+Period. Deckium reads the level from T3’s composer through AT-SPI, so
changes made in T3 appear on the key too. A dash means the composer has no
readable effort level.

Tap **Usage** to
cycle through the active provider’s limits in T3’s order. The first limit
appears when the provider changes. The percentage and bar follow T3’s
used or remaining preference in `client-settings.json`. The bar turns amber
at 75% used and red at 90% used. When T3 reports a future reset time,
the bar shows a countdown that updates locally between usage checks.
A dash means no reading is available.
The helper checks the active T3 desktop chat via AT-SPI and reads its provider
instance from T3’s local SQLite database in read-only mode. It calls
`t3 usage limits` every 30 seconds for cached limits. The CLI must be on
Deckium’s PATH. Browsing models leaves the reading on the chat’s provider.

**Model** shows the active chat’s provider icon and the compact model name
from T3’s composer. Press it to open the picker. Before a message is sent,
T3 can still report the previous provider for the thread. Deckium uses the
picker row matching the new model for both the icon and usage. If it missed
the selection, it uses the saved model or infers the provider from the model
family. That fallback can be ambiguous for models shared by multiple providers.

**Provider →** sends Ctrl+Shift+Down, cycles
through the configured providers and Favorites, and refreshes the InfoBar and
six model keys. **Back** toggles the picker closed. **Jump** opens numbered
thread shortcuts. T3 interprets Ctrl+1 through Ctrl+6 according to whether
the picker is open. Focus the composer if the terminal captures shortcuts.

While the Neo model panel is open, Deckium checks T3’s pressed provider
button via Linux AT-SPI and updates the six labels after mouse or keyboard
switches. This requires Python 3, PyGObject, the Atspi 2.0 bindings and an
enabled accessibility bus. Fully quit T3 and launch it with
`--force-renderer-accessibility` if Electron does not expose its buttons.
The helper sends the recognized provider ID and up to six model names
from the picker’s Ctrl+1 through Ctrl+6 rows. Live rows take priority over
local labels, even when the selected provider stays the same. Deckium keeps
each provider’s last nonempty live list in memory until exit. Switching back
shows those labels immediately while T3 refreshes them. Antigravity
skips the shared catalog because it can differ from the account’s models.

Without accessibility data, Deckium starts with Codex and tracks selections
made on the Neo while T3 stays focused. The default order is Favorites, Codex, Claude,
GitHub Copilot and Antigravity, skipping disabled providers. A missing model
list leaves the numbered shortcuts available. Optional files under
`data/t3code` in Deckium's data directory override these defaults.

- `providers.json` lists picker tabs in order, e.g.
  `["favorites","codex","githubCopilot","antigravity"]`.
- `models.json` maps provider IDs to model labels in shortcut order, e.g.
  `{"githubCopilot":["First model","Second model"]}`.

Requires KWin, Linux write access to `/dev/uinput` and the default Linux T3
shortcuts. Project keys run `t3 app` with a local directory. Put an array
of absolute project paths in
`${XDG_DATA_HOME:-$HOME/.local/share}/deckium/data/t3code/projects.json`.
Deckium rereads this list each time Projects opens. Only existing folders
appear, six per page. The plugin script never receives project paths.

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

Dolphin opens common folders such as Home, Projects and Downloads in the
focused Dolphin window. It switches to a matching tab or opens a new tab in
that window. If focus moves away, Deckium skips the request. Cities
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

## License

Deckium’s controller and supporting tools are licensed under the
[Mozilla Public License 2.0](LICENSE) (`MPL-2.0`). Source for each published
build is available from the corresponding tag on the
[releases page](https://github.com/pennyopen/deckium/releases).

The [first-party plugins](https://github.com/pennyopen/deckium-plugins),
[Cities companion source](plugins/cities) and [example plugins](plugins/examples)
use the [MIT License](plugins/LICENSE). Independent plugin authors may choose
their own licenses.

The Deckium name and logos are reserved separately. These software licenses
grant no trademark rights. Third-party assets retain their original terms,
including the [font](assets/font-LICENSE) and [Copilot icon](assets/icons/copilot-LICENSE).
Release packages include a list of Rust dependencies with versioned source
links and license notices in `THIRD-PARTY-NOTICES.txt`.
