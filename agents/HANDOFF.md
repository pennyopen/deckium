# Deckium — development handoff

## Current environment
- Developer: Tom; CachyOS (Arch-based Linux), KDE Plasma on Wayland.
- Device: Elgato Stream Deck Neo, USB VID:PID `0fd9:009a`.
- Connected through a working Baseus USB-A male to USB-C female adapter.
- OpenDeck is installed and works. Completely exit it before running our controller to avoid competing hardware access.
- Local Rust project: `/home/toms/Projects/deck-controller` (`deck-controller` v0.1.0).
- Linux recognizes the device via `lsusb`; HID access works without root in the tested setup. Do not change udev permissions unnecessarily.

## Verified progress
Tom physically tested and confirmed all of the following work:
- HID initialization, discovery, connection, brightness control.
- Rendering individual images on all eight LCD buttons.
- Physical button press/release events, including changing button colours on press and restoring on release.
- Both capacitive navigation touch points and navigation LED control.
- InfoBar text/image rendering, live clock, and switching between placeholder pages (Home, Development, System).

The prototype is not yet a full panel engine: page changes currently update the InfoBar only, not the eight buttons. No GUI or real action execution has been implemented in this conversation.

## Dependencies and implementation notes
Dependencies added with Cargo:
- `elgato-streamdeck = 0.14.0`
- `image = 0.25`
- `anyhow`
- `imageproc = 0.25`
- `ab_glyph`
- `chrono`

Known source files: `src/main.rs`, `src/infobar.rs`, `assets/font.ttf` (copied from a locally installed font using `fc-match`, requested DejaVu Sans). Inspect actual files and Cargo.lock before editing; this handoff is based on the conversation, not direct repository inspection.

### Confirmed API details and previous compiler fixes
- `let hid = new_hidapi()?;` — returns Result, not HidApi directly.
- `list_devices(&hid)` returns device kind and serial pairs.
- `StreamDeck::connect(&hid, kind, &serial)?`.
- `set_brightness(50)`, `set_button_image(key, DynamicImage::ImageRgb8(image))`, `flush()`.
- Prototype uses `Arc<StreamDeck>`, `device.get_reader()`, and `reader.read(Some(Duration::from_millis(100)))`.
- `DeviceStateUpdate::{ButtonDown, ButtonUp, TouchPointDown, TouchPointUp}` are used in the event loop.
- `device.kind().lcd_image_format()` returns `Option<ImageFormat>`; use `.context("Device does not support an auxiliary LCD")?` with `anyhow::Context` before passing to `images::convert_image_with_format(format, image)`.
- InfoBar upload: `device.write_lcd_fill(&data)?; device.flush()?;`.
- Navigation LEDs: `device.set_touchpoint_color(0, 100, 100, 100)?` and same for point 1.
- Prototype renders 96×96 button images and 248×58 InfoBar images; both worked. Prefer library-reported dimensions when generalizing. Earlier discussion mentioned JPEG and a full LCD upload capability; verify documentation before relying on those additional details.
- Clock uses `chrono::Local`, formatted `%H:%M`; redraw only when minute changes. Touch point 0 goes back and 1 forward with wraparound.

## Product direction
Build a lightweight, independent Linux Stream Deck controller, reusing the existing hardware library rather than reverse engineering. Main differentiators: configurable data-driven panels, automatic focused-application profiles, dynamic button displays, and contextual InfoBar content (especially music). Keep resource usage low.

Proposed stack (not irrevocably decided): Rust backend, Tauri + React + TypeScript configuration UI later, JSON configuration initially, MPRIS over D-Bus for media, KDE/KWin integration for focused-window detection, systemd user service for background operation. Verify Wayland integration rather than assuming X11 APIs work.

### Proposed default Home panel
Eight keys, row-major:
| Terminal | Editor | Browser | Files |
|---|---|---|---|
| Previous track | Play/Pause | Next track | Panels |

InfoBar: time and CPU/RAM when idle; track and artist when music is playing. Touch controls navigate panels. Other proposed panels: Development (Git/build/editor), System (audio/display/VPN/performance), Penny (project dashboard and infrastructure shortcuts), application-specific profiles. These are proposals, not implemented or finalized.

## Recommended next steps
1. Inspect the repository and run `cargo check` / `cargo run` to establish the actual baseline. Check `git status`; commit the known working prototype if the user approves (a commit was suggested, not confirmed).
2. Refactor incrementally while preserving the working hardware behavior. Suggested modules: `device.rs` (hardware abstraction), `renderer.rs` (button images/icons/labels/pressed states), `infobar.rs` (existing renderer), `engine.rs` (event loop/state), `panel.rs` (definitions/navigation), `action.rs` (execution), `config.rs` (loading/validation), `main.rs` (entry point).
3. Implement a data-driven panel model with serde/serde_json (new dependencies if needed). Validate key indices and action definitions. Make navigation redraw the eight keys as well as the InfoBar.
4. Implement a reusable renderer for background colours, text and icons (SVG support can be added after choosing a library). Preserve native image orientation/format through the existing library. Cache static images; avoid unnecessary writes.
5. Implement real actions: launch applications using executable + argument arrays, media controls via MPRIS, and panel navigation. Avoid shell interpolation by default; keep arbitrary command execution explicit and user-configured. Handle action failures without crashing the event loop.
6. Ship the first functional Home panel, test all controls on physical hardware, then add dynamic widgets and contextual InfoBar.
7. Build the GUI and background-service IPC only after the backend interface is stable. Add automatic KDE Wayland application switching later; consider a KWin script or supported integration after verification.

Example proposed button configuration (schema not finalized):
```json
{
  "position": 0,
  "label": "Terminal",
  "icon": "terminal",
  "background": "#20242b",
  "action": { "type": "launch_application", "command": "konsole" }
}
```

## Working conventions and limitations
- Keep the working hardware layer intact and make small testable changes. Use actual crate source/API signatures; earlier generated code had two Result/Option type mismatches, both fixed above.
- The user has the physical device; ask them to run hardware tests when needed. This handoff does not include repository contents or claim any new code has been compiled.
- No license, configuration schema, GUI design, or release strategy has been chosen. The product name will be Deckium.
- Prioritize backend rendering/action/panel functionality over GUI work next.
