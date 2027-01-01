// SPDX-License-Identifier: MPL-2.0
//! Package discovery is local. Only a pinned copy in installed/ can run.
use super::{
    Dashboard, Plugin, Registration, Tile,
    companion::{Companion, Plan, Receipt},
    runtime,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Weak, mpsc},
    thread,
};

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Permission {
    Display,
    Folders,
    Konsole,
    T3code,
    Telemetry,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    api: u32,
    pub id: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    short_name: Option<String>,
    version: String,
    apps: Vec<String>,
    description: String,
    pub permission: Permission,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    companion: Option<Companion>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Package {
    pub manifest: Manifest,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    managed_extension: Option<PathBuf>,
}

pub(crate) fn root() -> Result<PathBuf> {
    let base = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .context("No user data directory")?;
    Ok(base.join("deckium"))
}

fn valid_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub(super) fn text(path: &Path) -> Result<String> {
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a regular file"
    );
    let mut s = String::new();
    fs::File::open(path)?.take(65537).read_to_string(&mut s)?;
    ensure!(s.len() <= 65536, "Package file exceeds 64 KiB");
    Ok(s)
}

pub(super) mod registry;
mod vscode;
use registry::Release;

#[cfg(test)]
fn dolphin() -> Result<Package> {
    Package::from_dir(&registry::directory().join("dolphin"))
}
#[cfg(test)]
fn cities() -> Result<Package> {
    Package::from_dir(&registry::directory().join("cities"))
}

impl Manifest {
    fn validate(&self) -> Result<()> {
        let m = self;
        ensure!(
            matches!(m.api, 1..=3) && valid_id(&m.id),
            "Invalid plugin ID or API version"
        );
        if m.permission == Permission::T3code {
            ensure!(
                matches!(m.api, 2 | 3)
                    && m.id == "t3code"
                    && m.apps.iter().all(|s| super::t3code::matches(s)),
                "Invalid T3 Code permission"
            );
        }
        if m.permission == Permission::Konsole {
            ensure!(
                m.api == 2
                    && m.id == "konsole"
                    && m.apps
                        .iter()
                        .all(|id| matches!(id.as_str(), "org.kde.konsole" | "konsole")),
                "Invalid Konsole permission"
            );
        }
        if let Some(kind) = m.companion {
            ensure!(
                kind.plugin() == m.id
                    && m.permission == Permission::Telemetry
                    && m.session_file.is_some(),
                "Invalid companion request"
            );
        }
        if let Some(file) = &m.session_file {
            ensure!(
                m.permission == Permission::Telemetry
                    && file.strip_suffix(".json").is_some_and(valid_id),
                "Invalid session file"
            );
        }
        ensure!(
            !m.apps.is_empty() && m.apps.len() <= 32,
            "Expected 1–32 app IDs"
        );
        for s in [&m.name, &m.version, &m.description]
            .into_iter()
            .chain(&m.short_name)
            .chain(&m.apps)
        {
            ensure!(
                !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(char::is_control),
                "Invalid manifest text"
            );
        }
        Ok(())
    }
}

impl Package {
    fn validate(&self) -> Result<()> {
        self.manifest.validate()?;
        ensure!(
            !self.source.trim().is_empty() && serde_json::to_vec(self)?.len() <= 65536,
            "Invalid plugin size"
        );
        Ok(())
    }

    fn from_dir(path: &Path) -> Result<Self> {
        let package = Self {
            receipt: None,
            managed_extension: None,
            manifest: serde_json::from_str(&text(&path.join("manifest.json"))?)?,
            source: text(&path.join("main.rhai"))?,
        };
        package.validate()?;
        ensure!(
            path.file_name().and_then(|v| v.to_str()) == Some(&package.manifest.id),
            "Folder and plugin ID differ"
        );
        Ok(package)
    }

    fn installed_path(&self, root: &Path) -> PathBuf {
        self.manifest.installed_path(root)
    }
}

impl Manifest {
    fn installed_path(&self, root: &Path) -> PathBuf {
        root.join("installed").join(format!("{}.json", self.id))
    }

    fn prompt(&self, details: bool, local: bool) -> Dashboard {
        let m = self;
        let access = match m.permission {
            Permission::Display => "Display",
            Permission::Folders => "Folders",
            Permission::T3code => "T3 keys",
            Permission::Konsole => "Tabs/splits",
            Permission::Telemetry if m.id == "vscode" => "Editor I/O",
            Permission::Telemetry => "Game I/O",
        };
        let mut d = if details {
            Dashboard::message(&format!("{} · {}", m.name, m.version), &m.description)
        } else {
            Dashboard::message("Plugin available", &m.name)
        };
        let mut set = |i: usize, label: &str, value: &str, accent| {
            d.keys[i] = Some(Tile {
                label: label.into(),
                value: value.into(),
                accent,
                gauge: None,
                caption: None,
                provider: None,
                symbol: None,
                selected: false,
            })
        };
        set(
            0,
            if m.id == "vscode" {
                "Bundled"
            } else if local {
                "Local"
            } else {
                "Registry"
            },
            &m.name,
            [115, 202, 255],
        );
        set(1, "Access", access, [235, 191, 92]);
        if details {
            set(2, "API", &m.api.to_string(), [164, 197, 225]);
            set(3, "Version", &m.version, [164, 197, 225]);
        } else if m.companion.is_some() {
            set(2, "Game mod", "DLL", [235, 191, 92]);
        }
        set(4, "Install", "✓", [98, 228, 167]);
        set(5, "Later", "…", [164, 197, 225]);
        set(6, "Ignore", "×", [250, 123, 128]);
        set(
            7,
            if details { "Back" } else { "Details" },
            if details { "←" } else { "i" },
            [115, 202, 255],
        );
        d
    }
}

pub(crate) fn save(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("Missing directory")?;
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = file.write_all(bytes).and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    Ok(result?)
}

#[derive(Clone)]
enum Source {
    Installed,
    Registry(Release),
    Local(String),
}

#[derive(Clone)]
struct Entry {
    manifest: Manifest,
    source: Source,
    update: Option<Release>,
}

impl Entry {
    fn local(pkg: Package) -> Self {
        Self {
            manifest: pkg.manifest,
            source: Source::Local(pkg.source),
            update: None,
        }
    }

    fn from_release(release: Release) -> Self {
        Self {
            manifest: release.manifest.clone(),
            source: Source::Registry(release),
            update: None,
        }
    }

    fn local_offer(&self) -> bool {
        matches!(self.source, Source::Local(_))
    }

    fn load(&self) -> Result<Package> {
        match &self.source {
            Source::Registry(release) => release.load(&registry::source()),
            Source::Local(source) => {
                let pkg = Package {
                    manifest: self.manifest.clone(),
                    source: source.clone(),
                    receipt: None,
                    managed_extension: None,
                };
                pkg.validate()?;
                Ok(pkg)
            }
            Source::Installed => anyhow::bail!("Installation changed, reopen panel"),
        }
    }
}

fn entries(root: &Path, releases: &[Release]) -> Vec<Entry> {
    let mut packages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for installed in [true, false] {
        let path = root.join(if installed { "installed" } else { "catalog" });
        if !installed {
            for release in releases {
                if release.manifest.id != "vscode" && seen.insert(release.manifest.id.clone()) {
                    packages.push(Entry::from_release(release.clone()));
                }
            }
            if seen.insert("vscode".into()) {
                packages.push(Entry::local(vscode::package()));
            }
        }
        let mut paths: Vec<_> = fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        paths.sort();
        for path in paths {
            let result = (|| -> Result<Entry> {
                if !installed {
                    return Ok(Entry::local(Package::from_dir(&path)?));
                }
                let pkg: Package = serde_json::from_str(&text(&path)?)?;
                pkg.validate()?;
                ensure!(
                    pkg.installed_path(root) == path,
                    "Unexpected installed package name"
                );
                let update = releases
                    .iter()
                    .find(|r| {
                        pkg.manifest.id != "vscode"
                            && r.manifest.id == pkg.manifest.id
                            && r.newer_than(&pkg.manifest)
                    })
                    .cloned();
                Ok(Entry {
                    manifest: pkg.manifest,
                    source: Source::Installed,
                    update,
                })
            })();
            match result {
                Ok(entry) if seen.insert(entry.manifest.id.clone()) => packages.push(entry),
                Ok(_) => (),
                Err(e) => eprintln!("Ignoring plugin {}: {e}", path.display()),
            }
        }
    }
    packages
}

pub(super) fn registrations(root: &Path) -> Vec<Registration> {
    entries(root, &registry::discover(root, &registry::source()))
        .into_iter()
        .map(|pkg| {
            let root = root.to_owned();
            Registration {
                ids: pkg.manifest.apps.clone(),
                start: Box::new(move |focus| {
                    Box::new(Session::start_with(
                        root.clone(),
                        pkg.clone(),
                        focus,
                        Companion::detect,
                    ))
                }),
            }
        })
        .collect()
}

pub(crate) fn manage(args: &[String]) -> Result<()> {
    let root = root()?;
    if let [op, path] = args
        && op == "check"
    {
        let pkg = Package::from_dir(Path::new(path))?;
        let mut rt = runtime::Runtime::new(&root, &pkg)?;
        let frame = rt.frame(None)?;
        println!(
            "{} {} · {} active keys",
            pkg.manifest.name,
            pkg.manifest.version,
            frame.keys.iter().flatten().count()
        );
        if let Some(kind) = pkg.manifest.companion {
            let plan = kind.detect(&root)?.prompt();
            for tile in plan.keys.iter().take(2).flatten() {
                println!("{} · {}", tile.label, tile.value);
            }
        }
        return Ok(());
    }
    manage_at(&root, args)
}

fn manage_at(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [] => {
            let releases = registry::discover(root, &registry::source());
            for p in entries(root, &releases) {
                let id = &p.manifest.id;
                let state = if let Some(update) = &p.update {
                    println!(
                        "{id}   {}   update → {}",
                        p.manifest.version, update.manifest.version
                    );
                    continue;
                } else if p.manifest.installed_path(root).exists() {
                    "installed"
                } else if root.join("ignored").join(id).exists() {
                    "ignored"
                } else {
                    "available"
                };
                println!("{id}   {}   {state}", p.manifest.version);
            }
        }
        [op, id] if op == "install" && id == "vscode" => vscode::install(root)?,
        [op] if op == "sync" => {
            let releases = registry::sync(root, &registry::source())?;
            println!("Verified and cached {} plugins", releases.len());
        }
        [op, id] if valid_id(id) && (op == "remove" || op == "reset") => {
            let path = if op == "remove" {
                root.join("installed").join(format!("{id}.json"))
            } else {
                root.join("ignored").join(id)
            };
            if op == "remove" {
                let pkg: Package = serde_json::from_str(&text(&path)?)?;
                ensure!(pkg.manifest.id == *id, "Unexpected package ID");
                if id == "vscode" {
                    vscode::remove(&pkg)?;
                }
                if let (Some(kind), Some(receipt)) = (pkg.manifest.companion, pkg.receipt.as_ref())
                {
                    ensure!(kind.plugin() == id, "Unexpected companion");
                    receipt.remove(root, kind)?;
                }
            }
            fs::remove_file(&path).with_context(|| format!("Removing {}", path.display()))?;
        }
        _ => anyhow::bail!(
            "Usage: --plugins [sync | check DIR | install vscode | remove ID | reset ID]"
        ),
    }
    Ok(())
}

mod manager;
pub(super) use manager::manager;

enum Install {
    Done,
    Cancelled,
    Restart,
}

struct Dialog<'a> {
    rx: &'a mpsc::Receiver<(u64, usize)>,
    tx: &'a mpsc::Sender<(u64, Dashboard)>,
    generation: u64,
}

impl Dialog<'_> {
    fn choose(&mut self, frame: Dashboard, valid: &[usize]) -> Result<usize> {
        self.generation += 1;
        self.tx.send((self.generation, frame))?;
        loop {
            let (seen, key) = self.rx.recv()?;
            if seen == self.generation && valid.contains(&key) {
                return Ok(key);
            }
        }
    }

    fn install(
        &mut self,
        root: &Path,
        mut pkg: Package,
        local: bool,
        detect: impl FnOnce(Companion, &Path) -> Result<Plan>,
    ) -> Result<Install> {
        let path = pkg.installed_path(root);
        ensure!(!path.exists(), "Already installed");
        if pkg.manifest.id == "vscode" {
            let mut prompt =
                Dashboard::message("VS Code extension", "Install bundled Deckium via code?");
            prompt.keys[4] = manager::tile("Cancel", "←", [115, 202, 255]);
            prompt.keys[7] = manager::tile("Install", "✓", [98, 228, 167]);
            if self.choose(prompt, &[4, 7])? == 4 {
                return Ok(Install::Cancelled);
            }
            vscode::install(root)?;
        } else if let Some(kind) = pkg.manifest.companion {
            ensure!(!local, "Only registry plugins may install companions");
            let plan = detect(kind, root)?;
            if self.choose(plan.prompt(), &[4, 7])? == 4 {
                return Ok(Install::Cancelled);
            }
            let restart = plan.install(root, |receipt| {
                pkg.receipt = Some(receipt.clone());
                save(&path, &serde_json::to_vec(&pkg)?)
            })?;
            if restart {
                return Ok(Install::Restart);
            }
        } else {
            save(&path, &serde_json::to_vec(&pkg)?)?;
        }
        Ok(Install::Done)
    }
}

struct Session {
    keys: mpsc::SyncSender<(u64, usize)>,
    frames: mpsc::Receiver<(u64, Dashboard)>,
    shown: (u64, Dashboard),
}

impl Session {
    #[cfg(test)]
    fn start(root: PathBuf, pkg: Entry) -> Self {
        Self::start_with(root, pkg, Weak::new(), Companion::detect)
    }

    fn start_with(
        root: PathBuf,
        pkg: Entry,
        focus: Weak<()>,
        detect: impl FnOnce(Companion, &Path) -> Result<Plan> + Send + 'static,
    ) -> Self {
        let (keys, rx) = mpsc::sync_channel(8);
        let (tx, frames) = mpsc::channel();
        let shown = (0, Dashboard::message(&pkg.manifest.name, "Loading…"));
        thread::spawn(move || {
            if let Err(e) = run(&root, &pkg, rx, &tx, focus, detect) {
                eprintln!("Plugin {}: {e:#}", pkg.manifest.id);
                let _ = tx.send((
                    0,
                    Dashboard::message(&pkg.manifest.name, "Plugin error · see log"),
                ));
            }
        });
        Self {
            keys,
            frames,
            shown,
        }
    }
}
impl Plugin for Session {
    fn dashboard(&mut self) -> Dashboard {
        if let Some(frame) = self.frames.try_iter().last() {
            self.shown = frame;
        }
        self.shown.1.clone()
    }
    fn press(&mut self, key: usize) {
        let _ = self.keys.try_send((self.shown.0, key));
    }
}

fn run(
    root: &Path,
    pkg: &Entry,
    rx: mpsc::Receiver<(u64, usize)>,
    tx: &mpsc::Sender<(u64, Dashboard)>,
    focus: Weak<()>,
    detect: impl FnOnce(Companion, &Path) -> Result<Plan>,
) -> Result<()> {
    let path = pkg.manifest.installed_path(root);
    let local = pkg.local_offer();
    let ignore = root.join("ignored").join(&pkg.manifest.id);
    let mut ui = Dialog {
        rx: &rx,
        tx,
        generation: 0,
    };
    let installed = path.exists();
    if !installed {
        if ignore.exists() {
            tx.send((0, Dashboard::message("Apps", &pkg.manifest.name)))?;
            return Ok(());
        }
        let mut details = false;
        loop {
            let mut prompt = pkg.manifest.prompt(details, local);
            // Apps uses the entire bottom row for actions.
            if details && pkg.manifest.companion.is_some() {
                prompt.heading = format!("{} · DLL", pkg.manifest.name);
            }
            let Ok(key) = ui.choose(prompt, &[4, 5, 6, 7]) else {
                return Ok(());
            };
            match key {
                4 => break,
                5 | 6 => {
                    if key == 6 {
                        save(&ignore, b"ignored")?;
                    }
                    tx.send((0, Dashboard::message("Apps", &pkg.manifest.name)))?;
                    return Ok(());
                }
                7 => details = !details,
                _ => (),
            }
        }
    }
    // Always run the exact snapshot approved by the user, even if the catalog changes.
    let pinned: Package = if installed {
        serde_json::from_str(&text(&path)?)?
    } else {
        match pkg.load() {
            Ok(pkg) => pkg,
            Err(e) => {
                eprintln!("Loading {}: {e:#}", pkg.manifest.id);
                tx.send((0, Dashboard::message("Cannot install", &e.to_string())))?;
                return Ok(());
            }
        }
    };
    pinned.validate()?;
    ensure!(
        pinned.manifest.id == pkg.manifest.id && pinned.manifest.apps == pkg.manifest.apps,
        "Plugin changed, reopen Apps"
    );
    let mut runtime = runtime::Runtime::new(root, &pinned)?;
    let mut panel = runtime.frame(None)?;
    if !installed {
        match ui.install(root, pinned.clone(), local, detect) {
            Ok(Install::Done) => (),
            Ok(Install::Cancelled) => {
                tx.send((0, Dashboard::message("Apps", "Install cancelled")))?;
                return Ok(());
            }
            Ok(Install::Restart) => {
                tx.send((
                    0,
                    Dashboard::message("Mod installed", "Restart game to activate"),
                ))?;
                return Ok(());
            }
            Err(e) => {
                eprintln!("Plugin installation: {e:#}");
                tx.send((0, Dashboard::message("Cannot install", &e.to_string())))?;
                return Ok(());
            }
        }
    }
    runtime.activate();
    let generation = ui.generation + 1;
    tx.send((generation, panel.clone()))?;
    // The panel can draw while udev registers the keyboard. An early tap
    // stays queued until the device is ready and focus is checked again.
    runtime.prepare_t3(focus);
    loop {
        let key = match rx.recv_timeout(runtime.interval()) {
            Ok((seen, k)) if seen == generation => Some(k),
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout)
                if pinned.manifest.permission == Permission::Telemetry || runtime.poll_t3() =>
            {
                None
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        };
        let next = runtime.frame(key)?;
        if next != panel {
            panel = next;
            tx.send((generation, panel.clone()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn next(s: &mut Session) -> &Dashboard {
        s.shown = s.frames.recv_timeout(Duration::from_secs(3)).unwrap();
        &s.shown.1
    }
    #[test]
    fn install_details_and_pinned_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut pkg = dolphin()?;
        let mut s = Session::start(root.into(), Entry::local(pkg.clone()));
        assert_eq!(next(&mut s).heading, "Plugin available");
        s.press(7);
        assert!(next(&mut s).heading.contains("1.0.0"));
        assert!(!pkg.installed_path(root).exists());
        s.press(4);
        assert_eq!(next(&mut s).detail, "Quick folders");
        assert!(s.shown.1.keys.iter().all(Option::is_some));
        assert!(pkg.installed_path(root).exists());
        drop(s);
        pkg.source = "invalid script".into();
        let mut s = Session::start(root.into(), Entry::local(pkg));
        assert_eq!(next(&mut s).detail, "Quick folders");
        Ok(())
    }

    #[test]
    fn installed_plugin_runs_without_index_or_catalog() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let package = dolphin()?;
        save(
            &package.installed_path(root),
            &serde_json::to_vec(&package)?,
        )?;
        let mut offline = entries(root, &[]);
        assert_eq!(offline.len(), 2);
        assert_eq!(offline[1].manifest.id, "vscode");
        let mut s = Session::start(root.into(), offline.remove(0));
        assert_eq!(next(&mut s).detail, "Quick folders");
        Ok(())
    }

    #[test]
    fn later_is_temporary_ignore_persists() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for key in [5, 6] {
            let mut s = Session::start(dir.path().into(), Entry::local(dolphin()?));
            assert_eq!(next(&mut s).heading, "Plugin available");
            s.press(key);
            assert!(next(&mut s).keys.iter().all(Option::is_none));
        }
        let mut s = Session::start(dir.path().into(), Entry::local(dolphin()?));
        assert_eq!(next(&mut s).heading, "Apps");
        assert!(!dolphin()?.installed_path(dir.path()).exists());
        Ok(())
    }

    #[test]
    #[ignore = "requires a disposable active Dolphin with Projects and Music under HOME"]
    fn live_dolphin_navigation() -> Result<()> {
        use crate::plugins::kde;
        use dbus::blocking::{Connection, stdintf::org_freedesktop_dbus::Properties};
        let service = env::var("DECKIUM_TEST_DOLPHIN")?;
        let conn = Connection::new_session()?;
        let window = kde::active(&conn, kde::App::Dolphin)?;
        assert_eq!(&*window.destination, service);
        let root = tempfile::tempdir()?;
        let mut rt = runtime::Runtime::new(root.path(), &dolphin()?)?;
        rt.frame(None)?;
        assert!(rt.frame(Some(1)).is_err());
        rt.activate();
        for (index, folder) in [(1, "Projects"), (6, "Music"), (1, "Projects")] {
            assert_eq!(rt.frame(Some(index))?.detail, folder);
            let start = std::time::Instant::now();
            while !window
                .get::<String>("org.qtproject.Qt.QWidget", "windowTitle")?
                .starts_with(folder)
            {
                ensure!(
                    start.elapsed() < Duration::from_secs(3),
                    "Folder did not change"
                );
                thread::sleep(Duration::from_millis(20));
            }
            let active = kde::active(&conn, kde::App::Dolphin)?;
            assert_eq!(window.destination, active.destination);
            assert_eq!(window.path, active.path);
        }
        Ok(())
    }

    #[test]
    fn t3_plugin_restricts_actions_and_navigates_without_input() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut pkg = Package::from_dir(&registry::directory().join("v3/t3code"))?;
        let mut rt = runtime::Runtime::new(root.path(), &pkg)?;
        assert_eq!(rt.frame(None)?.keys.iter().flatten().count(), 8);
        let home = rt.frame(None)?;
        assert_eq!(home.keys[5].as_ref().unwrap().label, "Effort");
        assert_eq!(home.keys[6].as_ref().unwrap().label, "Usage");
        assert!(rt.frame(Some(6))? == home);
        assert!(rt.frame(Some(4)).is_err());
        assert_eq!(rt.frame(Some(7))?.keys[0].as_ref().unwrap().value, "1");
        assert!(rt.frame(Some(0)).is_err());
        assert_eq!(rt.frame(Some(7))?.keys[4].as_ref().unwrap().label, "Model");
        pkg.manifest.apps.push("other".into());
        assert!(pkg.validate().is_err());
        pkg.manifest.permission = Permission::Display;
        let mut rt = runtime::Runtime::new(root.path(), &pkg)?;
        rt.activate();
        assert!(rt.frame(Some(0)).is_err());
        Ok(())
    }

    #[test]
    fn konsole_permission_and_calculator() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut p = Package::from_dir(&registry::directory().join("v2/konsole"))?;
        let mut preview = runtime::Runtime::new(root.path(), &p)?;
        assert_eq!(preview.frame(None)?.heading, "Konsole");
        assert!(preview.frame(Some(0)).is_err());
        assert_eq!(preview.frame(Some(7))?.heading, "chmod 644 <file>");
        assert_eq!(preview.frame(Some(6))?.heading, "chmod 744 <file>");
        assert_eq!(preview.frame(Some(7))?.heading, "Konsole");
        p.manifest.api = 1;
        assert!(p.validate().is_err());
        p.manifest.api = 2;
        p.manifest.apps.push("other".into());
        assert!(p.validate().is_err());
        p.manifest.permission = Permission::Display;
        let mut rt = runtime::Runtime::new(root.path(), &p)?;
        rt.activate();
        assert!(rt.frame(Some(0)).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires a disposable Konsole on a private session bus"]
    fn live_konsole_actions() -> Result<()> {
        let service = env::var("DECKIUM_TEST_KONSOLE")?;
        let conn = dbus::blocking::Connection::new_session()?;
        let proxy = conn.with_proxy(service, "/Windows/1", Duration::from_secs(2));
        let query = |method: &str| -> Result<i32> {
            let (n,): (i32,) = proxy.method_call("org.kde.konsole.Window", method, ())?;
            Ok(n)
        };
        let root = tempfile::tempdir()?;
        let pkg = Package::from_dir(&registry::directory().join("v2/konsole"))?;
        let mut rt = runtime::Runtime::new(root.path(), &pkg)?;
        let panel = rt.frame(None)?;
        rt.activate();
        let mut press = |key: usize| -> Result<()> {
            let frame = rt.frame(Some(key))?;
            assert_eq!(frame.detail, panel.keys[key].as_ref().unwrap().label);
            Ok(())
        };
        assert_eq!(query("sessionCount")?, 1);
        let first = query("currentSession")?;
        press(0)?;
        assert_eq!(query("sessionCount")?, 2);
        let second = query("currentSession")?;
        assert_ne!(first, second);
        press(1)?;
        assert_eq!(query("currentSession")?, first);
        press(2)?;
        assert_eq!(query("currentSession")?, second);
        press(4)?;
        let pane = query("currentSession")?;
        press(3)?;
        assert_ne!(query("currentSession")?, pane);
        press(6)?;
        press(6)?;
        press(5)?;
        assert_eq!(query("sessionCount")?, 4);
        let (views,): (Vec<String>,) =
            proxy.method_call("org.kde.konsole.Window", "viewHierarchy", ())?;
        assert!(views.iter().any(|v| v.contains('[') && v.contains('{')));
        Ok(())
    }

    #[test]
    fn invalid_manifests_and_failed_scripts_are_not_installed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut p = dolphin()?;
        p.manifest.api = 4;
        assert!(p.validate().is_err());
        p.manifest.api = 1;
        p.manifest.id = "../bad".into();
        assert!(p.validate().is_err());
        for script in [
            "not a valid script",
            "fn render(p,k,d){loop {}}",
            r#"fn render(p,k,d){#{heading:"Bad",detail:"",keys:[],folder:"Home"}}"#,
        ] {
            let mut p = dolphin()?;
            p.source = script.into();
            let mut s = Session::start(dir.path().into(), Entry::local(p.clone()));
            next(&mut s);
            s.press(4);
            assert!(next(&mut s).detail.contains("error"));
            assert!(!p.installed_path(dir.path()).exists());
        }
        Ok(())
    }

    #[test]
    fn local_package_can_read_telemetry_and_send_scoped_commands() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let pkg = root.join("catalog/test-game");
        fs::create_dir_all(&pkg)?;
        fs::write(
            pkg.join("manifest.json"),
            r#"{"id":"test-game","api":1,"name":"Game","version":"1","permission":"telemetry","apps":["Game.exe"],"description":"Speed"}"#,
        )?;
        fs::write(
            pkg.join("main.rhai"),
            r#"fn render(p,k,d){
            let view=#{heading:"Speed",detail:if d.contains("speed"){d.speed.to_string()}else{"Offline"},keys:[#{label:"Engine",value:"Start",accent:[255,250,100]}]};
            if k==0 { view.command="start"; }
            view
        }"#,
        )?;
        let plugins = registrations(root);
        let index =
            super::super::identify(&plugins, &["game.EXE".into(), "".into(), "".into()]).unwrap();
        assert_eq!(plugins[index].ids, ["Game.exe"]);
        let mut s = Session::start(root.into(), Entry::local(Package::from_dir(&pkg)?));
        next(&mut s);
        s.press(4);
        assert_eq!(next(&mut s).detail, "Offline");
        let data = root.join("data/test-game");
        save(&data.join("state.json"), br#"{"speed":37}"#)?;
        s.press(0);
        assert_eq!(next(&mut s).detail, "37");
        assert_eq!(text(&data.join("command"))?, "start");
        Ok(())
    }
    #[test]
    fn race_example_handles_fresh_and_expired_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pkg = Package::from_dir(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("plugins/examples/race-demo")
                .as_path(),
        )?;
        let mut runtime = runtime::Runtime::new(dir.path(), &pkg)?;
        let data = dir.path().join("data/race-demo");
        let file = data.join("state.json");
        save(
            &file,
            br#"{"speed":86,"gear":4,"rpm":3100,"fuel":73,"lights":true}"#,
        )?;
        let frame = runtime.frame(None)?;
        assert_eq!(frame.heading, "Speed   86 km/h");
        assert_eq!(frame.keys[0].as_ref().unwrap().gauge, Some(73));
        assert!(frame.keys[1].as_ref().unwrap().selected);
        runtime.frame(Some(1))?;
        assert_eq!(text(&data.join("command"))?, "toggle_lights");
        fs::File::open(&file)?.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
        assert!(runtime.frame(None)?.keys.iter().all(Option::is_none));
        Ok(())
    }
    const SAMPLE: &str = r#"{"session":"1234567890abcdef1234567890abcdef","city":"Rīga","clock":"14:32","speed":2.0,"population":124582,"happiness":74,"money":12400000,"balance":-2100,"income":1900,"expenses":4000,"flow":48,"volume":55,"production":100,"consumption":110,"water":100,"water_use":61}"#;

    #[test]
    fn cities_package_uses_existing_session_protocol() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = root.path().join("data/cities");
        let file = data.join("city.json");
        save(&file, SAMPLE.as_bytes())?;
        let pkg = cities()?;
        pkg.validate()?;
        let mut rt = runtime::Runtime::new(root.path(), &pkg)?;
        let panel = rt.frame(None)?;
        assert_eq!(panel.keys.iter().flatten().count(), 8);
        assert!(panel.keys[2].as_ref().unwrap().selected);
        assert_eq!(panel.keys[5].as_ref().unwrap().value, "-2.1K");
        assert_eq!(panel.keys[7].as_ref().unwrap().value, "110%");
        assert_eq!(panel.keys[7].as_ref().unwrap().gauge, Some(100));
        assert!(!data.join("active").exists());
        rt.activate();
        assert!(data.join("active").exists());
        for (i, key) in ["toggle", "slow", "normal", "fast"].iter().enumerate() {
            rt.frame(Some(i))?;
            assert_eq!(
                text(&data.join("command"))?,
                format!("1234567890abcdef1234567890abcdef:{key}")
            );
        }
        fs::remove_file(data.join("command"))?;
        for (i, label) in ["Rīga", "Treasury", "Traffic", "Power"].iter().enumerate() {
            let panel = rt.frame(Some(i + 4))?;
            assert!(panel.heading.contains(label));
            assert!(panel.keys[i + 4].as_ref().unwrap().selected);
            assert_eq!(rt.frame(None)?.heading, panel.heading);
        }
        save(
            &file,
            SAMPLE
                .replace("1234567890", "aaaaaaaaaa")
                .replace("2.0,", "0.0,")
                .as_bytes(),
        )?;
        let panel = rt.frame(Some(0))?;
        assert_eq!(panel.keys[0].as_ref().unwrap().label, "Resume");
        assert!(!data.join("command").exists());
        fs::File::open(&file)?.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
        assert!(rt.frame(Some(0))?.keys.iter().all(Option::is_none));
        assert!(!data.join("command").exists());
        Ok(())
    }
    #[test]
    fn cities_requires_approval_before_heartbeat() -> Result<()> {
        let root = tempfile::tempdir()?;
        let data = root.path().join("data/cities");
        let game = fixture(root.path())?;
        let dll = game.join("Mods/Deckium/Deckium.dll");
        fs::create_dir_all(dll.parent().unwrap())?;
        fs::write(
            &dll,
            fs::read(registry::directory().join("cities/Deckium.dll"))?,
        )?;
        fs::create_dir_all(game.join("ModsData/Deckium"))?;
        fs::create_dir_all(data.parent().unwrap())?;
        std::os::unix::fs::symlink(game.join("ModsData/Deckium"), &data)?;
        let mut s = offer(root.path())?;
        assert_eq!(next(&mut s).heading, "Plugin available");
        assert!(!data.join("active").exists());
        s.press(4);
        let prompt = next(&mut s);
        assert_eq!(prompt.keys[0].as_ref().unwrap().value, "Reuse");
        assert_eq!(prompt.keys[1].as_ref().unwrap().value, "Reuse");
        assert!(!data.join("active").exists());
        s.press(7);
        assert_eq!(next(&mut s).detail, "Waiting for city data…");
        assert!(data.join("active").exists());
        save(&data.join("city.json"), SAMPLE.as_bytes())?;
        let frame = next(&mut s);
        let font = ab_glyph::FontRef::try_from_slice(include_bytes!("../../assets/font.ttf"))?;
        for key in &frame.keys {
            let image = image::load_from_memory(&super::super::tile(&font, key.as_ref())?)?;
            assert_eq!((image.width(), image.height()), (96, 96));
        }
        let lcd = image::load_from_memory(&super::super::bar(&font, frame)?)?;
        assert_eq!((lcd.width(), lcd.height()), (248, 58));
        s.press(6);
        assert!(next(&mut s).heading.contains("Traffic"));
        drop(s);
        let mut resumed = Session::start(root.path().into(), Entry::local(cities()?));
        assert!(next(&mut resumed).heading.contains("Rīga"));
        drop(resumed);
        manage_at(root.path(), &["remove".into(), "cities".into()])?;
        assert!(dll.is_file() && data.is_symlink());
        Ok(())
    }
    pub(super) fn fixture(root: &Path) -> Result<PathBuf> {
        let apps = root.join("Steam Library/steamapps");
        fs::create_dir_all(apps.join("common/Cities Skylines II"))?;
        fs::write(
            apps.join("appmanifest_949230.acf"),
            r#""appid" "949230"
"installdir" "Cities Skylines II"
"buildid" "26983845""#,
        )?;
        let game=apps.join("compatdata/949230/pfx/drive_c/users/steamuser/AppData/LocalLow/Colossal Order/Cities Skylines II");
        fs::create_dir_all(&game)?;
        Ok(game)
    }

    fn offer(root: &Path) -> Result<Session> {
        Ok(Session::start_with(
            root.into(),
            entries(root, &registry::sync(root, &registry::source())?)
                .into_iter()
                .find(|p| p.manifest.id == "cities")
                .unwrap(),
            Weak::new(),
            |kind, root| kind.locate(root, &[root.join("Steam Library")], None),
        ))
    }

    #[test]
    fn companion_install_cancel_restart_and_uninstall() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let data = fixture(root)?;
        let dll = data.join("Mods/Deckium/Deckium.dll");
        let link = root.join("data/cities");
        let installed = cities()?.installed_path(root);
        for decision in [4, 7] {
            let mut s = offer(root)?;
            next(&mut s);
            s.press(4);
            let plan = next(&mut s);
            assert_eq!(plan.keys[0].as_ref().unwrap().value, "Install");
            assert_eq!(plan.keys[1].as_ref().unwrap().value, "Create");
            assert!(!installed.exists() && !dll.exists() && !link.is_symlink());
            s.press(decision);
            let result = next(&mut s);
            if decision == 4 {
                assert_eq!(result.detail, "Install cancelled");
                assert!(!installed.exists() && !dll.exists() && !link.is_symlink());
            } else {
                assert!(result.detail.contains("Restart"));
            }
        }
        assert_eq!(
            fs::read(&dll)?,
            fs::read(registry::directory().join("cities/Deckium.dll"))?
        );
        assert_eq!(fs::read_link(&link)?, data.join("ModsData/Deckium"));
        fs::write(link.join("city.json"), SAMPLE)?;
        let other = dll.with_file_name("other.dll");
        fs::write(&other, b"other mod")?;
        manage_at(root, &["remove".into(), "cities".into()])?;
        assert!(!installed.exists() && !dll.exists() && !link.is_symlink());
        assert!(other.exists() && data.join("ModsData/Deckium/city.json").is_file());
        Ok(())
    }

    #[test]
    fn companion_preserves_conflicts_and_rolls_back_failed_commit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let data = fixture(root)?;
        let dll = data.join("Mods/Deckium/Deckium.dll");
        let link = root.join("data/cities");
        let locate = || Companion::Cities.locate(root, &[root.join("Steam Library")], None);
        assert!(
            locate()?
                .install(root, |_| anyhow::bail!("Cannot persist plugin"))
                .is_err()
        );
        assert!(!dll.exists() && !link.is_symlink());
        let mut receipt = None;
        locate()?.install(root, |r| {
            receipt = Some(r.clone());
            Ok(())
        })?;
        fs::write(&dll, b"user version")?;
        fs::remove_file(&link)?;
        std::os::unix::fs::symlink(root, &link)?;
        receipt.unwrap().remove(root, Companion::Cities)?;
        assert_eq!(fs::read(&dll)?, b"user version");
        assert_eq!(fs::read_link(&link)?, root);
        assert!(locate().is_err());
        fs::remove_file(&dll)?;
        assert!(locate().is_err());
        Ok(())
    }
}
