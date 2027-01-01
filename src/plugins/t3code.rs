// SPDX-License-Identifier: MPL-2.0
//! T3's desktop shortcuts and a host-owned chooser for local projects.
use super::{Dashboard, Provider, Tile};
use anyhow::{Context, Result, ensure};
use evdev::{AttributeSet, KeyCode as K, KeyEvent, uinput::VirtualDevice};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, Weak, mpsc},
    thread,
    time::{Duration, Instant},
};

pub(super) fn matches(id: &str) -> bool {
    [
        "com.t3tools.T3Code",
        "t3code",
        "T3 Code",
        "T3 Code (Beta)",
        "t3-code",
    ]
    .iter()
    .any(|name| name.eq_ignore_ascii_case(id))
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Previous,
    Next,
    NewChat,
    Model,
    Provider,
    Less,
    More,
    Projects,
    Slot1,
    Slot2,
    Slot3,
    Slot4,
    Slot5,
    Slot6,
}

impl Action {
    fn chord(self) -> Option<(bool, K)> {
        Some(match self {
            Self::Previous => (true, K::KEY_TAB),
            Self::Next => (false, K::KEY_TAB),
            Self::NewChat => (true, K::KEY_O),
            Self::Provider => (true, K::KEY_DOWN),
            Self::Model => (true, K::KEY_M),
            Self::Less => (true, K::KEY_COMMA),
            Self::More => (true, K::KEY_DOT),
            Self::Slot1 => (false, K::KEY_1),
            Self::Slot2 => (false, K::KEY_2),
            Self::Slot3 => (false, K::KEY_3),
            Self::Slot4 => (false, K::KEY_4),
            Self::Slot5 => (false, K::KEY_5),
            Self::Slot6 => (false, K::KEY_6),
            Self::Projects => return None,
        })
    }
}

// Owned only by the Apps watcher. Leaving T3 or losing the watcher revokes
// every queued shortcut immediately, even before the next HID frame.
#[derive(Default)]
pub(super) struct Focus(Option<Arc<()>>);

impl Focus {
    pub fn update(&mut self, ids: &[String; 3]) -> Weak<()> {
        if ids.iter().any(|id| matches(id)) {
            Arc::downgrade(self.0.get_or_insert_with(Default::default))
        } else {
            self.0 = None;
            Weak::new()
        }
    }
}

fn keyboard() -> Result<VirtualDevice> {
    let mut keys = AttributeSet::new();
    // Advertise the standard typing block so Linux recognizes a keyboard.
    for code in K::KEY_ESC.code()..=K::KEY_SPACE.code() {
        keys.insert(K(code));
    }
    keys.insert(K::KEY_DOWN);
    let device = VirtualDevice::builder()?
        .name("Deckium T3 shortcuts")
        .with_keys(&keys)?
        .build()?;
    thread::sleep(Duration::from_millis(250));
    Ok(device)
}

// T3's normal Codex picker hides legacy entries until expanded. Use its
// display order, not the differently ordered list in the Codex CLI cache.
fn userdata() -> Result<PathBuf> {
    let base = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".t3")))
        .context("Missing T3 directory")?;
    Ok(base.join("userdata"))
}

#[cfg(test)]
fn model_names() -> Result<Vec<String>> {
    parse_models(&std::fs::read(userdata()?.join("model-manifest.json"))?)
}

#[cfg(test)]
fn parse_models(raw: &[u8]) -> Result<Vec<String>> {
    provider_models(raw, "codex")
}

fn provider_models(raw: &[u8], driver: &str) -> Result<Vec<String>> {
    let data: serde_json::Value = serde_json::from_slice(raw)?;
    let rows = data
        .pointer(&format!("/manifest/providers/{driver}/models"))
        .and_then(|v| v.as_array())
        .context("Missing provider models")?;
    let names: Vec<_> = rows
        .iter()
        .filter(|m| m["status"] == "current")
        .take(6)
        .map(|m| {
            m["name"]
                .as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
                .context("Missing model name")
        })
        .collect::<Result<_>>()?;
    ensure!(!names.is_empty(), "No current models");
    Ok(names)
}

// Keep AT-SPI scans off the input worker. The helper also exits on stdin
// hangup if Deckium stops without running Drop.
struct Observer<T> {
    child: Child,
    updates: mpsc::Receiver<T>,
}

impl<T: serde::de::DeserializeOwned + Send + 'static> Observer<T> {
    fn start(mode: &str) -> std::io::Result<Self> {
        let mut child = Command::new("python3")
            .args(["-I", "-c", include_str!("../../assets/t3-provider.py")])
            .arg(mode)
            .env_remove("NO_AT_BRIDGE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = child.stdout.take().unwrap();
        let (tx, updates) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                let Ok(snapshot) = serde_json::from_str(&line) else {
                    continue;
                };
                if tx.send(snapshot).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, updates })
    }
}

impl<T> Drop for Observer<T> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const FALLBACK_DELAY: Duration = Duration::from_millis(1200);

// App focus changes recreate the runtime. Keep only confirmed shortcut rows
// in memory across those sessions, scoped to the plugin data directory.
type ModelCache = BTreeMap<(PathBuf, String), Vec<String>>;
static LIVE_MODELS: Mutex<ModelCache> = Mutex::new(BTreeMap::new());

struct Picker {
    has_live_names: bool,
    pending_since: Option<Instant>,
    observer: Option<Observer<(String, Vec<String>)>>,
    tabs: Vec<String>,
    current: usize,
    names: Vec<String>,
}

impl Picker {
    fn open(dir: &Path, selected: Option<&str>) -> Self {
        let config = super::catalog::text(&dir.join("providers.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .filter(|v| !v.is_empty());
        let tabs = config.unwrap_or_else(|| {
            let settings = userdata()
                .ok()
                .and_then(|p| std::fs::read(p.join("settings.json")).ok())
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .unwrap_or_default();
            let mut tabs = vec!["favorites".to_owned()];
            for id in ["codex", "claudeAgent", "githubCopilot", "antigravity"] {
                let item = &settings["providerInstances"][id];
                if (id == "codex" || item.is_object()) && item["enabled"] != false {
                    tabs.push(id.into());
                }
            }
            tabs
        });
        let current = tabs
            .iter()
            .position(|id| id == selected.unwrap_or("codex"))
            .unwrap_or(0);
        let mut picker = Self {
            observer: None,
            has_live_names: false,
            pending_since: None,
            tabs,
            current,
            names: Vec::new(),
        };
        picker.refresh(dir);
        picker
    }

    fn refresh(&mut self, dir: &Path) {
        let id = &self.tabs[self.current];
        let cached = LIVE_MODELS
            .lock()
            .unwrap()
            .get(&(dir.to_owned(), id.clone()))
            .cloned();
        self.has_live_names = cached.is_some();
        if let Some(names) = cached {
            self.names = names;
            return;
        }
        self.names = super::catalog::text(&dir.join("models.json"))
            .ok()
            .and_then(|raw| {
                serde_json::from_str::<std::collections::HashMap<String, Vec<String>>>(&raw).ok()
            })
            .and_then(|mut map| map.remove(id))
            .or_else(|| {
                let base = userdata().ok()?;
                if id == "favorites" {
                    let settings: serde_json::Value = serde_json::from_slice(
                        &std::fs::read(base.join("client-settings.json")).ok()?,
                    )
                    .ok()?;
                    return settings["favorites"]
                        .as_array()?
                        .iter()
                        .take(6)
                        .map(|v| v["model"].as_str().map(String::from))
                        .collect();
                }
                // Antigravity's catalog can be unrelated to the account's live models.
                if id == "antigravity" {
                    return None;
                }
                provider_models(&std::fs::read(base.join("model-manifest.json")).ok()?, id).ok()
            })
            .unwrap_or_default();
    }

    fn wait_for_models(&mut self) {
        self.pending_since = (self.observer.is_some() && !self.has_live_names).then(Instant::now);
    }

    fn expire_wait(&mut self, now: Instant) -> bool {
        if self
            .pending_since
            .is_some_and(|start| now.duration_since(start) >= FALLBACK_DELAY)
        {
            self.pending_since = None;
            return true;
        }
        false
    }

    fn sync(&mut self, dir: &Path, id: &str, names: Vec<String>) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab == id) else {
            return false;
        };
        let switched = self.current != index;
        self.current = index;
        if names.is_empty() {
            if switched {
                self.refresh(dir);
                self.wait_for_models();
            }
            return switched;
        }
        let changed = self.pending_since.take().is_some() || switched || self.names != names;
        if changed || !self.has_live_names {
            LIVE_MODELS
                .lock()
                .unwrap()
                .insert((dir.to_owned(), id.to_owned()), names.clone());
            self.has_live_names = true;
            self.names = names;
        }
        changed
    }

    fn advance(&mut self, dir: &Path) {
        // Discard observations from before the shortcut was sent.
        if let Some(observer) = &self.observer {
            observer.updates.try_iter().for_each(drop);
        }
        self.current = (self.current + 1) % self.tabs.len();
        self.refresh(dir);
        self.wait_for_models();
    }

    fn render(&self, panel: &mut Dashboard) {
        if self.pending_since.is_some() {
            panel.keys[..6].fill(None);
            panel.heading = "T3 Code".into();
            panel.detail = "Loading models…".into();
            return;
        }
        let (title, icon) = provider_info(&self.tabs[self.current]);
        panel.heading = title.into();
        panel.icon = icon;
        if self.names.is_empty() {
            panel.detail = "Use T3’s numbered slots".into();
            return;
        }
        label_models(panel, &self.names);
    }
}

fn provider_info(id: &str) -> (&str, Option<Provider>) {
    match id {
        "codex" => ("Codex", Some(Provider::Codex)),
        "antigravity" => ("Antigravity", Some(Provider::Antigravity)),
        "claudeAgent" => ("Claude", Some(Provider::Claude)),
        "githubCopilot" => ("GitHub Copilot", Some(Provider::Copilot)),
        "favorites" => ("★ Favorites", None),
        other => (other, None),
    }
}

fn label_models(panel: &mut Dashboard, names: &[String]) {
    panel.detail = "Choose a model".into();
    for (i, key) in panel.keys[..6].iter_mut().enumerate() {
        let Some(name) = names.get(i) else {
            *key = None;
            continue;
        };
        if let Some(tile) = key {
            let (family, variant) = name.split_once(' ').unwrap_or((&panel.heading, name));
            tile.label = family.into();
            tile.value = variant.into();
            tile.accent = [101, 227, 183];
            tile.provider = panel.icon;
        }
    }
}

#[derive(Deserialize, PartialEq)]
struct Limit {
    id: String,
    label: String,
    used: u8,
    remaining: u8,
    countdown: Option<String>,
}

#[derive(Deserialize, PartialEq)]
struct Usage {
    instance: String,
    show_used: bool,
    windows: Vec<Limit>,
}

#[derive(Deserialize)]
struct ChatStatus {
    title: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    effort: Option<String>,
    usage: Option<Usage>,
}

#[derive(Default)]
pub(super) struct Controls {
    chat_observer: Option<Observer<ChatStatus>>,
    thread_title: Option<String>,
    model: Option<String>,
    provider: Option<Provider>,
    effort: Option<String>,
    usage: Option<Usage>,
    limit_index: usize,
    device: Option<VirtualDevice>,
    focus: Weak<()>,
    picker: Option<Picker>,
    selected: Option<String>,
    projects: Vec<PathBuf>,
    offset: Option<usize>,
}

impl Controls {
    pub fn prepare(&mut self, focus: Weak<()>) {
        self.focus = focus;
        if self.focus.strong_count() > 0 {
            self.chat_observer = Observer::start("chat")
                .map_err(|e| eprintln!("T3 chat status: {e}"))
                .ok();
            self.device = keyboard().map_err(|e| eprintln!("T3 keyboard: {e:#}")).ok();
        }
    }

    fn check_focus(&self) -> Result<()> {
        ensure!(self.focus.strong_count() > 0, "Focus T3 Code");
        Ok(())
    }

    pub fn waiting_for_models(&self) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|p| p.pending_since.is_some())
    }

    fn update_usage(&mut self, reading: Option<Usage>) {
        // Preserve the selected window across refreshes and preference changes.
        self.limit_index = self
            .usage
            .as_ref()
            .zip(reading.as_ref())
            .filter(|(old, new)| old.instance == new.instance)
            .and_then(|(old, new)| {
                let current = old.windows.get(self.limit_index)?;
                new.windows.iter().position(|w| w.id == current.id)
            })
            .unwrap_or(0);
        self.usage = reading;
    }

    fn update_chat(&mut self, status: ChatStatus) {
        self.thread_title = status.title;
        self.model = status.model;
        self.provider = status
            .provider
            .as_deref()
            .and_then(|id| provider_info(id).1);
        self.effort = status.effort;
        if self.usage != status.usage {
            self.update_usage(status.usage);
        }
    }

    pub fn poll(&mut self, dir: &Path) -> bool {
        if let Some(status) = self
            .chat_observer
            .as_ref()
            .and_then(|o| o.updates.try_iter().last())
        {
            self.update_chat(status);
            if self.picker.is_none() && self.offset.is_none() {
                return true;
            }
        }
        let Some(picker) = &mut self.picker else {
            return false;
        };
        let Some(observer) = &picker.observer else {
            return false;
        };
        let update = observer.updates.try_iter().last();
        let changed = update.is_some_and(|(id, names)| picker.sync(dir, &id, names));
        picker.expire_wait(Instant::now()) || changed
    }

    pub fn labels(
        &mut self,
        action: Option<Action>,
        key: Option<usize>,
        panel: &mut Dashboard,
        dir: &Path,
    ) {
        match (action, key) {
            (Some(Action::Model), Some(7)) => self.picker = None,
            (Some(Action::Model), _) => {
                let mut picker = Picker::open(dir, self.selected.as_deref());
                if self.check_focus().is_ok() {
                    picker.observer = Observer::start("picker")
                        .map_err(|e| eprintln!("T3 accessibility: {e}"))
                        .ok();
                }
                picker.wait_for_models();
                self.picker = Some(picker);
            }
            (Some(Action::Provider), _) => {
                if let Some(picker) = &mut self.picker {
                    picker.advance(dir);
                }
            }
            (_, Some(0..=5)) => {
                if let Some(picker) = &self.picker {
                    let id = &picker.tabs[picker.current];
                    if id != "favorites" {
                        self.selected = Some(id.clone());
                    }
                }
            }
            _ => (),
        }
        if let Some(picker) = &self.picker {
            picker.render(panel);
            return;
        }
        if let Some(tile) = &mut panel.keys[4]
            && tile.label == "Model"
        {
            if let Some(title) = &self.thread_title {
                panel.detail.clone_from(title);
            }
            if let Some(model) = &self.model {
                if let Some(provider) = self.provider {
                    tile.provider = Some(provider);
                    tile.value.clone_from(model);
                } else {
                    tile.caption = Some(model.clone());
                }
            }
        }
        if let Some(tile) = &mut panel.keys[5]
            && tile.label == "Effort"
        {
            tile.caption = Some(self.effort.as_deref().unwrap_or("—").into());
        }
        if let Some(tile) = &mut panel.keys[6]
            && tile.label == "Usage"
            && let Some(usage) = &self.usage
            && !usage.windows.is_empty()
        {
            if key == Some(6) && action.is_none() {
                self.limit_index = (self.limit_index + 1) % usage.windows.len();
            }
            let limit = &usage.windows[self.limit_index];
            let (mode, percent) = if usage.show_used {
                ("used", limit.used)
            } else {
                ("left", limit.remaining)
            };
            tile.label = format!("{} {mode}", limit.label);
            tile.value = format!("{percent}%");
            tile.gauge = Some(percent);
            tile.caption = limit.countdown.as_ref().map(|time| format!("↻ {time}"));
            tile.accent = match limit.used {
                90.. => [255, 106, 106],
                75.. => [255, 195, 106],
                _ => [101, 227, 183],
            };
        }
    }

    pub fn run(&mut self, action: Action, dir: &Path, panel: &mut Dashboard) -> Result<()> {
        let Some((shift, key)) = action.chord() else {
            let paths: Vec<PathBuf> = serde_json::from_str(
                &super::catalog::text(&dir.join("projects.json"))
                    .context("Set up projects.json")?,
            )?;
            self.projects = paths
                .into_iter()
                .filter(|p| p.is_absolute() && p.is_dir())
                .collect();
            ensure!(!self.projects.is_empty(), "No local projects");
            self.offset = Some(0);
            *panel = self.menu(0);
            return Ok(());
        };
        if self.device.is_none() {
            self.device = Some(keyboard().context("Check /dev/uinput")?);
        }
        self.check_focus()?;
        let device = self.device.as_mut().unwrap();
        let mut chord = vec![K::KEY_LEFTCTRL];
        if shift {
            chord.push(K::KEY_LEFTSHIFT);
        }
        chord.push(key);
        let down = chord
            .iter()
            .map(|k| *KeyEvent::new(*k, 1))
            .collect::<Vec<_>>();
        let up = chord
            .iter()
            .rev()
            .map(|k| *KeyEvent::new(*k, 0))
            .collect::<Vec<_>>();
        if let Err(e) = device.emit(&down).and_then(|_| {
            thread::sleep(Duration::from_millis(16));
            device.emit(&up)
        }) {
            self.device = None;
            return Err(e.into());
        }
        Ok(())
    }

    fn menu(&self, offset: usize) -> Dashboard {
        let mut panel = Dashboard::message("T3 Code · Projects", "Choose a local project");
        let tile = |label: &str, value: &str, accent| {
            Some(Tile {
                label: label.into(),
                value: value.into(),
                accent,
                selected: false,
                gauge: None,
                caption: None,
                provider: None,
                symbol: None,
            })
        };
        for (i, p) in self.projects.iter().skip(offset).take(6).enumerate() {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            panel.keys[i] = tile("Project", &name, [100, 198, 255]);
        }
        if self.projects.len() > 6 {
            panel.keys[6] = tile("More", "→", [101, 227, 183]);
        }
        panel.keys[7] = tile("Back", "←", [255, 195, 106]);
        panel
    }

    // Consume menu keys here. Scripts never receive filesystem paths.
    pub fn project_key(&mut self, key: &mut Option<usize>) -> Option<Dashboard> {
        let offset = self.offset?;
        match key.take() {
            Some(7) => self.offset = None,
            Some(6) => {
                self.offset = Some(if offset + 6 < self.projects.len() {
                    offset + 6
                } else {
                    0
                })
            }
            Some(i) if i < 6 && offset + i < self.projects.len() => {
                let path = &self.projects[offset + i];
                let result = self.check_focus().and_then(|_| {
                    ensure!(path.is_dir(), "Missing project");
                    crate::action::launch(
                        "t3",
                        &["app".into(), path.to_str().context("Invalid path")?.into()],
                    )
                });
                if let Err(err) = result {
                    let mut panel = self.menu(offset);
                    panel.detail = err.to_string();
                    return Some(panel);
                }
                self.offset = None;
            }
            _ => (),
        }
        self.offset.map(|n| self.menu(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn model_labels_keep_picker_order_and_leave_navigation_intact() -> Result<()> {
        let names = parse_models(
            br#"{"manifest":{"providers":{"codex":{"models":[
            {"name":"GPT-6.3 Astra","status":"current"},{"name":"Older","status":"legacy"},
            {"name":"GPT-6.2 Sol","status":"current"},{"name":"GPT-6.1 Terra","status":"current"},
            {"name":"GPT-6 Luna","status":"current"}]}}}}"#,
        )?;
        let mut panel = Dashboard::message("T3 Code", "Jump");
        panel.keys.fill(Some(Tile {
            label: "Ctrl".into(),
            value: "1".into(),
            accent: [0; 3],
            selected: false,
            gauge: None,
            caption: None,
            provider: None,
            symbol: None,
        }));
        let nav = panel.keys[6..].to_vec();
        panel.icon = Some(super::super::Provider::Codex);
        label_models(&mut panel, &names);
        for (i, (family, variant)) in [
            ("GPT-6.3", "Astra"),
            ("GPT-6.2", "Sol"),
            ("GPT-6.1", "Terra"),
            ("GPT-6", "Luna"),
        ]
        .into_iter()
        .enumerate()
        {
            let tile = panel.keys[i].as_ref().unwrap();
            assert_eq!(
                (tile.label.as_str(), tile.value.as_str()),
                (family, variant)
            );
        }
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../../assets/font.ttf"))?;
        for key in panel.keys[..4].iter().flatten() {
            assert!(key.provider == Some(super::super::Provider::Codex));
            let bytes = super::super::tile(&font, Some(key))?;
            let frame = image::load_from_memory(&bytes)?.to_rgb8();
            assert_eq!(frame.dimensions(), (96, 96));
            // Neo JPEGs are sent upside down. Check the user-facing orientation.
            let upright = image::imageops::rotate180(&frame);
            let white = |p: &image::Rgb<u8>| p.0.iter().all(|v| *v > 190);
            assert!(
                upright
                    .enumerate_pixels()
                    .any(|(_, y, p)| y < 26 && p[1] > 170 && p[0] < 145)
            );
            assert!(
                upright
                    .enumerate_pixels()
                    .filter(|(_, y, p)| (28..68).contains(y) && white(p))
                    .count()
                    > 200
            );
            assert!(
                upright
                    .enumerate_pixels()
                    .any(|(_, y, p)| y >= 70 && white(p))
            );
        }
        assert!(panel.keys[4..6].iter().all(Option::is_none));
        assert!(panel.keys[6..] == nav);
        Ok(())
    }

    #[test]
    #[ignore = "reads the local T3 model manifest"]
    fn live_t3_names() -> Result<()> {
        assert_eq!(
            model_names()?,
            [
                "GPT-6.3 Astra",
                "GPT-6.2 Sol",
                "GPT-6.1 Terra",
                "GPT-6 Luna"
            ]
        );
        Ok(())
    }

    #[test]
    fn queued_taps_expire_even_after_returning_to_t3() {
        let mut focus = Focus::default();
        let t3 = ["t3code".into(), String::new(), String::new()];
        let old = focus.update(&t3);
        focus.update(&t3);
        assert!(old.upgrade().is_some());
        focus.update(&Default::default());
        let new = focus.update(&t3);
        assert!(old.upgrade().is_none());
        assert!(new.upgrade().is_some());
        drop(focus);
        assert!(new.upgrade().is_none());
    }

    #[test]
    fn thread_title_only_overrides_the_main_panel_detail() -> Result<()> {
        let mut controls = Controls::default();
        let mut home = Dashboard::message("T3 Code", "Threads and models");
        home.keys[4] = Some(serde_json::from_str(
            r#"{"label":"Model","value":"◇","accent":[101,227,183]}"#,
        )?);
        let mut jump = Dashboard::message("T3 Code", "Choose a thread");
        for title in [Some("Deckium"), Some("A renamed thread"), None] {
            controls.update_chat(serde_json::from_value(serde_json::json!({"title": title}))?);
            let mut panel = home.clone();
            controls.labels(None, None, &mut panel, Path::new("."));
            assert_eq!(panel.detail, title.unwrap_or("Threads and models"));
            controls.labels(None, None, &mut jump, Path::new("."));
            assert_eq!(jump.detail, "Choose a thread");
        }
        Ok(())
    }

    #[test]
    fn model_key_follows_the_chat_provider_even_for_shared_models() -> Result<()> {
        let home: Tile =
            serde_json::from_str(r#"{"label":"Model","value":"◇","accent":[101,227,183]}"#)?;
        let mut panel = Dashboard::message("T3 Code", "");
        let mut controls = Controls::default();
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../../assets/font.ttf"))?;
        for (driver, expected) in [
            ("codex", Some(Provider::Codex)),
            ("githubCopilot", Some(Provider::Copilot)),
            ("antigravity", Some(Provider::Antigravity)),
            ("claudeAgent", Some(Provider::Claude)),
            ("other", None),
        ] {
            panel.keys[4] = Some(home.clone());
            controls.update_chat(ChatStatus {
                title: None,
                model: Some("6.3 Astra".into()),
                provider: Some(driver.into()),
                effort: None,
                usage: None,
            });
            controls.labels(None, None, &mut panel, Path::new("."));
            let tile = panel.keys[4].as_ref().unwrap();
            assert!(tile.provider == expected);
            assert_eq!(tile.label, "Model");
            assert_eq!(tile.caption.as_deref().unwrap_or(&tile.value), "6.3 Astra");
            let jpeg = super::super::tile(&font, Some(tile))?;
            let frame = image::imageops::rotate180(&image::load_from_memory(&jpeg)?.to_rgb8());
            assert!(
                frame
                    .enumerate_pixels()
                    .any(|(_, y, p)| y >= 69 && p[1] > 170)
            );
        }
        let mut slot = home;
        slot.label = "Ctrl".into();
        slot.value = "5".into();
        panel.keys[4] = Some(slot.clone());
        controls.labels(None, None, &mut panel, Path::new("."));
        assert!(panel.keys[4] == Some(slot));
        Ok(())
    }

    #[test]
    fn effort_caption_follows_the_composer_and_leaves_other_pages_alone() -> Result<()> {
        let mut controls = Controls::default();
        let mut panel = Dashboard::message("T3 Code", "");
        panel.keys[5] = Some(Tile {
            label: "Effort".into(),
            value: "↻".into(),
            accent: [101, 227, 183],
            selected: false,
            gauge: None,
            caption: None,
            provider: None,
            symbol: None,
        });
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../../assets/font.ttf"))?;
        assert_eq!(Action::More.chord(), Some((true, K::KEY_DOT)));
        for level in [Some("Medium"), Some("Extra High"), Some("Persistent"), None] {
            controls.effort = level.map(String::from);
            controls.labels(None, None, &mut panel, Path::new("."));
            let key = panel.keys[5].as_ref().unwrap();
            assert_eq!(key.value, "↻");
            assert_eq!(key.caption.as_deref(), Some(level.unwrap_or("—")));
            let jpeg = super::super::tile(&font, Some(key))?;
            let image = image::imageops::rotate180(&image::load_from_memory(&jpeg)?.to_rgb8());
            assert_eq!(image.dimensions(), (96, 96));
            for band in [4..25, 26..65, 66..94] {
                assert!(
                    image
                        .enumerate_pixels()
                        .any(|(_, y, p)| band.contains(&y) && p[1] > 170)
                );
            }
        }
        let slot = panel.keys[5].as_mut().unwrap();
        slot.label = "Ctrl".into();
        slot.value = "6".into();
        slot.caption = None;
        controls.effort = Some("High".into());
        controls.labels(None, None, &mut panel, Path::new("."));
        assert!(panel.keys[5].as_ref().unwrap().caption.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires a T3 chat with a readable effort level, sends no keys"]
    fn live_t3_effort() -> Result<()> {
        let observer = Observer::<ChatStatus>::start("chat")?;
        let status = observer.updates.recv_timeout(Duration::from_secs(5))?;
        let level = status.effort.context("Missing composer effort")?;
        ensure!(!level.is_empty() && level.chars().count() <= 32);
        Ok(())
    }

    #[test]
    fn usage_only_updates_the_usage_key() {
        let mut controls = Controls::default();
        let reading = |instance: &str, show_used| {
            Some(Usage {
                instance: instance.into(),
                show_used,
                windows: vec![
                    Limit {
                        id: "primary".into(),
                        label: "Session".into(),
                        used: 83,
                        remaining: 17,
                        countdown: Some("2h 14m".into()),
                    },
                    Limit {
                        id: "secondary".into(),
                        label: "Weekly".into(),
                        used: 25,
                        remaining: 75,
                        countdown: Some("6d 12h".into()),
                    },
                ],
            })
        };
        controls.update_usage(reading("codex", true));
        let mut panel = Dashboard::message("T3 Code", "");
        panel.keys[6] = Some(Tile {
            label: "Usage".into(),
            value: "—".into(),
            accent: [0; 3],
            selected: false,
            gauge: None,
            caption: None,
            provider: None,
            symbol: None,
        });
        let home = panel.clone();
        controls.labels(None, None, &mut panel, Path::new("."));
        let tile = panel.keys[6].as_ref().unwrap();
        assert_eq!(tile.label, "Session used");
        assert_eq!(tile.value, "83%");
        assert_eq!(tile.gauge, Some(83));
        assert_eq!(tile.caption.as_deref(), Some("↻ 2h 14m"));
        let font =
            ab_glyph::FontRef::try_from_slice(include_bytes!("../../assets/font.ttf")).unwrap();
        super::super::tile(&font, Some(tile)).unwrap();
        for (instance, key, label, percent) in [
            ("codex", Some(6), "Weekly left", 75),
            ("codex", None, "Weekly left", 75),
            ("codex", Some(6), "Session left", 17),
            ("codex", Some(6), "Weekly left", 75),
            ("other", None, "Session left", 17),
        ] {
            controls.update_usage(reading(instance, false));
            panel = home.clone();
            controls.labels(None, key, &mut panel, Path::new("."));
            let tile = panel.keys[6].as_ref().unwrap();
            assert_eq!(tile.label, label);
            assert_eq!(tile.gauge, Some(percent));
            assert_eq!(
                tile.caption.as_deref(),
                Some(if percent == 17 {
                    "↻ 2h 14m"
                } else {
                    "↻ 6d 12h"
                })
            );
            if percent == 17 {
                assert_eq!(tile.accent, [255, 195, 106]);
            }
        }
        panel.keys[6].as_mut().unwrap().label = "Picker".into();
        controls.labels(None, None, &mut panel, Path::new("."));
        assert_eq!(panel.keys[6].as_ref().unwrap().label, "Picker");
    }

    #[test]
    fn live_models_survive_switches_and_reopening() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        std::fs::write(dir.join("providers.json"), r#"["codex","antigravity"]"#)?;
        std::fs::write(dir.join("models.json"), r#"{"codex":["Luna"]}"#)?;
        let mut picker = Picker::open(dir, None);
        assert!(!picker.has_live_names);
        // Even a live list matching a fallback should warm the cache.
        assert!(!picker.sync(dir, "codex", vec!["Luna".into()]));
        picker.advance(dir);
        assert!(!picker.has_live_names);
        assert!(picker.sync(dir, "antigravity", vec!["Gemini Helium".into()]));
        picker.advance(dir);
        assert!(picker.has_live_names);
        assert_eq!(picker.names, ["Luna"]);
        assert!(picker.sync(dir, "antigravity", vec![]));
        assert_eq!(picker.names, ["Gemini Helium"]);
        assert!(picker.sync(dir, "antigravity", vec!["Gemini Hydrogen".into()]));
        let reopened = Picker::open(dir, Some("antigravity"));
        assert!(reopened.has_live_names);
        assert_eq!(reopened.names, ["Gemini Hydrogen"]);
        Ok(())
    }

    #[test]
    fn picker_hides_fallback_until_live_rows_or_timeout() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        std::fs::write(dir.join("providers.json"), r#"["codex"]"#)?;
        std::fs::write(dir.join("models.json"), r#"{"codex":["GPT-6 Luna"]}"#)?;
        let mut picker = Picker::open(dir, None);
        let start = Instant::now();
        picker.pending_since = Some(start);
        let mut panel = Dashboard::default();
        panel.keys.fill(Some(Tile {
            label: "Ctrl".into(),
            value: "1".into(),
            accent: [0; 3],
            selected: false,
            gauge: None,
            caption: None,
            provider: None,
            symbol: None,
        }));
        let mut loading = panel.clone();
        picker.render(&mut loading);
        assert!(loading.keys[..6].iter().all(Option::is_none));
        assert!(loading.keys[6..] == panel.keys[6..]);
        assert!(!picker.sync(dir, "codex", vec![]));
        assert!(!picker.expire_wait(start + FALLBACK_DELAY / 2));
        // Identical live and fallback labels still need a redraw.
        assert!(picker.sync(dir, "codex", picker.names.clone()));
        assert!(picker.pending_since.is_none());
        picker.pending_since = Some(start);
        assert!(picker.expire_wait(start + FALLBACK_DELAY));
        assert!(!picker.expire_wait(start + FALLBACK_DELAY));
        picker.render(&mut panel);
        assert_eq!(panel.keys[0].as_ref().unwrap().value, "Luna");
        assert!(picker.sync(dir, "codex", vec!["GPT-6.3 Astra".into()]));
        Ok(())
    }

    #[test]
    fn provider_cycle_keeps_slots_and_back_in_sync() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        std::fs::write(
            dir.join("providers.json"),
            r#"["favorites","codex","githubCopilot","antigravity"]"#,
        )?;
        std::fs::write(
            dir.join("models.json"),
            r#"{"favorites":[],"codex":["GPT-6.3 Astra"],"githubCopilot":[],"antigravity":["Gemini 4 Carbon"]}"#,
        )?;
        let mut c = Controls::default();
        let mut frame = Dashboard::default();
        frame.keys.fill(Some(Tile {
            label: "Ctrl".into(),
            value: "1".into(),
            accent: [0; 3],
            selected: false,
            gauge: None,
            caption: None,
            provider: None,
            symbol: None,
        }));
        assert_eq!(Action::Provider.chord(), Some((true, K::KEY_DOWN)));
        for (i, (title, value)) in [
            ("Codex", "Astra"),
            ("GitHub Copilot", "1"),
            ("Antigravity", "4 Carbon"),
            ("★ Favorites", "1"),
            ("Codex", "Astra"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut d = frame.clone();
            let (action, key) = if i == 0 {
                (Action::Model, 4)
            } else {
                (Action::Provider, 6)
            };
            c.labels(Some(action), Some(key), &mut d, dir);
            assert_eq!(d.heading, title);
            assert_eq!(d.keys[0].as_ref().unwrap().value, value);
            assert!(d.keys[6..] == frame.keys[6..]);
            let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../../assets/font.ttf"))?;
            super::super::bar(&font, &d)?;
        }
        let picker = c.picker.as_mut().unwrap();
        assert!(picker.sync(dir, "antigravity", vec![]));
        assert!(!picker.sync(dir, "antigravity", vec![]));
        assert!(!picker.sync(dir, "unknown", vec![]));
        c.labels(None, None, &mut frame, dir);
        assert_eq!(frame.heading, "Antigravity");
        assert_eq!(frame.keys[0].as_ref().unwrap().value, "4 Carbon");
        let live = vec!["Gemini Helium".into(), "Gemini Hydrogen".into()];
        let picker = c.picker.as_mut().unwrap();
        assert!(picker.sync(dir, "antigravity", live.clone()));
        assert!(!picker.sync(dir, "antigravity", live));
        assert!(!picker.sync(dir, "antigravity", vec![]));
        let mut refreshed = frame.clone();
        refreshed.keys[..6].fill(frame.keys[0].clone());
        c.labels(None, None, &mut refreshed, dir);
        assert_eq!(refreshed.keys[0].as_ref().unwrap().value, "Helium");
        assert_eq!(refreshed.keys[1].as_ref().unwrap().value, "Hydrogen");
        assert!(refreshed.keys[2..6].iter().all(Option::is_none));
        assert!(refreshed.keys[6..] == frame.keys[6..]);
        c.labels(Some(Action::Model), Some(7), &mut frame, dir);
        assert!(c.picker.is_none());
        Ok(())
    }

    #[test]
    fn restricted_bindings() {
        assert!(matches("com.t3tools.T3Code"));
        assert!(!matches("t3code-editor"));
        assert!(serde_json::from_str::<Action>(r#""enter""#).is_err());
        assert_eq!(Action::Model.chord(), Some((true, K::KEY_M)));
        assert_eq!(Action::Previous.chord(), Some((true, K::KEY_TAB)));
        assert_eq!(Action::Slot6.chord(), Some((false, K::KEY_6)));
    }

    #[test]
    fn project_picker_consumes_navigation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut controls = Controls::default();
        let mut panel = Dashboard::default();
        let paths = (0..7)
            .map(|i| temp.path().join(format!("project{i}")))
            .collect::<Vec<_>>();
        for path in &paths {
            std::fs::create_dir(path)?;
        }
        std::fs::write(
            temp.path().join("projects.json"),
            serde_json::to_vec(&paths)?,
        )?;
        controls.run(Action::Projects, temp.path(), &mut panel)?;
        assert_eq!(panel.keys[0].as_ref().unwrap().value, "project0");
        let page = controls.project_key(&mut Some(6)).unwrap();
        assert_eq!(page.keys[0].as_ref().unwrap().value, "project6");
        let mut back = Some(7);
        assert!(controls.project_key(&mut back).is_none());
        assert!(back.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires T3 focus, KWin and writable uinput, sends no keys"]
    fn live_t3_ready() -> Result<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, done) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let mut focus = Focus::default();
            crate::kwin::watch_focus(
                move |ids| {
                    let _ = tx.send(focus.update(&ids));
                },
                done,
            )
        });
        let mut controls = Controls::default();
        controls.prepare(rx.recv_timeout(Duration::from_secs(3))?);
        assert!(controls.device.is_some());
        for _ in 0..100 {
            controls.check_focus()?;
        }
        drop(stop);
        worker.join().unwrap()?;
        assert!(controls.check_focus().is_err());
        Ok(())
    }
}
