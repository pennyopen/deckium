# Deckium plugin APIs 1–3

A plugin consists of a UTF-8 `manifest.json` and a UTF-8 `main.rhai` in a
directory named after its ID. Start with [Dolphin](../registry/dolphin) for
folder shortcuts or [Race Demo](examples/race-demo) for live telemetry.
Neither requires rebuilding Deckium.

## Local development

1. Run `cargo run -- --plugins check plugins/examples/race-demo` from the
   project root. This validates the manifest and evaluates the initial frame.
2. Copy the package directory under
   `${XDG_DATA_HOME:-$HOME/.local/share}/deckium/catalog/`. For a test,
   change the copied manifest's `apps` to an unassigned application ID shown
   by the Apps panel, such as your editor's window class.
3. Open **Home → Plugins**, select the package and press **Install**.
   Deckium saves the approved package in `installed/<id>.json`. Edits to
   the catalog copy do not affect that installation.
4. To replace a development build, choose **Uninstall → Confirm** in Plugins,
   update the catalog, then reopen Plugins and install again. Removing a package keeps its data.

## Maintaining the public registry

[pennyopen/deckium-plugins](https://github.com/pennyopen/deckium-plugins)
serves signed metadata and package files from its main branch. Normal builds
and installs need no submodule. For offline tests, run
`git submodule update --init registry` once. The test suite uses that pinned
checkout. Run `cargo test live_github_registry -- --ignored` for the live check.

For development packages, use the local catalog above. For a reviewed
registry release, start from the latest registry main branch in the submodule,
put the package manifest and script in
`registry/<id>/` for API 1, `registry/v2/<id>/` for API 2 or `registry/v3/<id>/` for API 3, increment its semantic version, then run

```sh
python3 plugins/sign-registry.py
DECKIUM_REGISTRY=./registry cargo run -- --plugins sync
cargo test --locked
```

Publish the package changes, index and signature in one commit in the
registry repository. Verify the public release with `cargo run -- --plugins sync`
and update the submodule pin in Deckium when updating its test fixtures.
A registry release does not require a controller rebuild for script changes.

The signing helper uses Python 3 and OpenSSL. It requires the private key
at `~/.config/deckium/registry-signing.pem` corresponding to the raw Ed25519
public key in `src/plugins/registry.pub`. Keep the private key outside the
repository and back it up securely. Running Deckium and testing the published
index require only the public key. An independent registry operator must pin
their own public key in their controller build.

The helper signs three catalogs. API 1 clients use the root catalog, API 2
clients use `v2/registry.json`, and API 3 clients use `v3/registry.json`. Each
newer catalog includes earlier packages except where a release with the same ID
supersedes one. Keep the old scripts in place for older clients. Each
controller checks the matching signature.

The signature in `registry.sig` covers the exact bytes of `registry.json`.
Schema 1 lists each manifest and the SHA-256 digest of its UTF-8 `main.rhai`.
The host derives package paths from validated IDs. The index is limited to
4 MiB. Publish the index, signature and package directories together.
The controller verifies the signature on refresh and cache reads, checks
the script digest before compiling, and tests the initial frame before
atomically replacing an installed snapshot. Version comparison follows
SemVer precedence and ignores build metadata. Existing companion receipts
survive script updates.

## Manifest

See [the example manifest](examples/race-demo/manifest.json). All fields shown there are
required. IDs are 1–48 lowercase ASCII letters, digits or hyphens. Use a unique ID and
version for each release. An optional `short_name` fits longer names on the catalog key. The serialized package must fit in 64 KiB.

`apps` lists up to 32 exact, case-insensitive matches for KWin resource
class, resource name or desktop file ID. Installed packages take priority,
followed by signed registry offers and then local offers.
The first match wins. Avoid duplicate app IDs. A package gets one permission.

| Permission | Available actions |
| --- | --- |
| `display` | Return keys and InfoBar content. |
| `folders` | On a press, set `folder` to Home, Projects, Downloads, Documents, Desktop, Pictures, Music or Videos. The Dolphin plugin targets the active Dolphin window and reuses a matching tab. Other plugins launch Dolphin with the requested folder. |
| `telemetry` | Read a local JSON snapshot and send a short command to a companion on a press. |
| `t3code` | API 3, T3 Code only. Request a fixed T3 shortcut or the host project picker. |
| `konsole` | API 2, Konsole only. Invoke one of the window actions below on a key press. |

The `konsole` permission requires ID `konsole` and app identifiers limited to
`konsole` and `org.kde.konsole`. An active plugin may set the frame's `konsole`
field to `new_tab`, `previous_tab`, `next_tab`, `next_pane`, `split_left_right`,
`split_top_bottom` or `maximize_pane`. The host finds the active Konsole
window on the session bus and supplies the corresponding action name.
Initial renders and inactive previews cannot invoke actions.

For the [T3 Code plugin](../registry/v3/t3code), the `t3code` frame field accepts
`previous`, `next`, `new_chat`, `projects`, `model`, `provider`, `less`, `more`, or `slot1`
through `slot6`. Only the installed plugin with ID `t3code` and matching
T3 app identifiers can request these actions on a key press. The Apps watcher tracks KWin focus continuously.
Each shortcut checks that its T3 focus session is still active immediately
before dispatch. Switching away revokes pending shortcuts.
These are desktop shortcuts, so custom bindings and focus changes can affect
where they go. Project selection uses host-owned keys and a local path list.

## Rendering and events

Define `fn render(page, key, data)`. The first call gets page 0 and key −1.
Afterwards `page` is the integer returned by the previous frame, defaulting to
0. A press on a populated key passes its zero-based index (0–3 above 4–7).
Telemetry plugins also refresh every 500 ms with key −1. State resets on focus
loss. The host owns the touch points, device writes and rendering.

Return a Rhai map with strings `heading` and `detail` (up to 128 bytes each),
and a `keys` array with at most eight entries. Each key is either `()` for blank
or a map with `label`, `value` (up to 48 bytes each), `accent` (three RGB bytes)
and optional `selected` (boolean) and `gauge` (0–100). Optional `symbol` values
`search`, `terminal`, `branch`, `split`, `files`, `folder`, `extensions` and
`build` draw a line icon in place of the value. The `problems` symbol
displays a value such as `3 / 4` as separate error and warning counts.
The map can also contain
`page`, `folder` or `command` as described above.

## Companion protocol

The companion runs separately and owns the game integration. Write a JSON
object to `data/<id>/state.json` under the Deckium data directory. Replace the
file atomically. Use at most 16 KiB, avoid nulls and refresh within three
seconds. Missing, stale or invalid input becomes an empty map. Race Demo
expects this shape, with fuel expressed as an integer percentage.

```json
{"speed":86,"gear":4,"rpm":3100,"fuel":73,"lights":true}
```

A returned `command` replaces `data/<id>/command` with 1–64 ASCII letters,
digits, hyphens or underscores. This is a single latest-command slot. The
companion should consume and delete it once, enforce freshness, check game
focus and accept only known actions. Never interpret the text as shell code.
Race Demo sends `toggle_lights` from the second key. It ships without a game
or companion and is excluded from discovery until copied to the catalog.

### Session-aware companions

[Cities](../registry/cities) declares the optional `"session_file": "city.json"`
with telemetry permission. The filename must be a valid ID followed by
`.json`. This replaces `state.json` and requests 250 ms polling. While active,
Deckium writes `active` every two seconds in the existing data directory.
The companion should stop publishing if the heartbeat expires.

Each snapshot needs a `session` string of 32 hexadecimal characters.
Commands become `session:command`. A stale snapshot, invalid session or
session change suppresses pending input. The companion must also verify the
session and focus before acting. Package checks never start a heartbeat.

## Bundled editor companion

The host reserves the `vscode` ID for [VS Code](vscode). The panel and
extension are compiled into Deckium. A second install prompt authorizes
the host to package the extension in a temporary directory and install it
through the local `code` CLI. Catalog packages cannot supply installer code.
The focused window publishes `editor.json` using the session protocol above.
The extension accepts a fixed list of editor actions and task names.
Run `node --test plugins/vscode/extension.test.js` and
`cargo test --locked editor_panels` to test both sides.

## Registry companions

The optional `companion` field requests a host-approved component from the registry.
The only current identifier is `cities-v1`, for the Cities package.
The host defines the Steam app, supported build, target paths and approved DLL hash
in [companion.rs](../src/plugins/companion.rs). A local catalog entry cannot
select an executable, supply native code or invoke an installer. The host
checks for conflicts and asks for separate approval before committing changes.
Installation records which files were created in the pinned package receipt.

To reproduce the Cities DLL, run `plugins/cities/build.sh` from the repository
root with the supported game assemblies, .NET runtime, curl and unzip present.
The script downloads a pinned Roslyn compiler on the first build. Compare
`target/cities/Deckium.dll` with `registry/cities/Deckium.dll` using `cmp`.
When shipping a new game build, test the new DLL, update the registry DLL,
host checksum and supported build together, and rebuild Deckium.

## Trust and limits

Use local development packages you trust. They bypass registry signing.
Updates from GitHub always require approval. The
runtime uses Rhai with module loading and eval disabled and limits script
operations, recursion and data sizes. Plugins share the controller process.
These limits do not provide OS-level isolation. Plugin errors are logged
and shown on the InfoBar. Only the approved local copy runs on focus.

## Licensing

The [MIT License](LICENSE) applies to the first-party plugin examples under
`examples/` and the Cities companion under `cities/`. The
[public registry](../registry) carries its own MIT notice. Independent
plugins may use a license chosen by their authors. The controller’s built-in
plugin runtime and the registry signing tool use [MPL 2.0](../LICENSE).
