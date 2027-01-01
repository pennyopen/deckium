// SPDX-License-Identifier: MPL-2.0
//! On-device catalog. Only the focused Apps host activates a plugin.
use super::*;

const PAGE: usize = 6;
const BLUE: [u8; 3] = [115, 202, 255];
const GREEN: [u8; 3] = [98, 228, 167];
const RED: [u8; 3] = [250, 123, 128];
const GOLD: [u8; 3] = [235, 191, 92];

pub(super) fn tile(label: &str, value: &str, accent: [u8; 3]) -> Option<Tile> {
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
}

pub(crate) fn manager() -> Box<dyn Plugin> {
    Box::new(start(root(), Companion::detect))
}

fn start(root: Result<PathBuf>, detect: fn(Companion, &Path) -> Result<Plan>) -> Session {
    let (keys, rx) = mpsc::sync_channel(8);
    let (tx, frames) = mpsc::channel();
    thread::spawn(move || {
        let Ok(root) = root else {
            let _ = tx.send((0, Dashboard::message("Plugins", "No user data directory")));
            return;
        };
        let mut ui = Dialog {
            rx: &rx,
            tx: &tx,
            generation: 0,
        };
        let releases = registry::discover(&root, &registry::source());
        let mut page = 0;
        let mut notice = String::new();
        loop {
            let mut list = entries(&root, &releases);
            // Keep each plugin in place when its installation state changes.
            list.sort_by(|a, b| {
                (&a.manifest.name, &a.manifest.id).cmp(&(&b.manifest.name, &b.manifest.id))
            });
            let pages = list.len().div_ceil(PAGE).max(1);
            page = page.min(pages - 1);
            let mut panel = Dashboard::message(
                &format!("Plugins · {} / {}", page + 1, pages),
                if list.is_empty() {
                    "Registry unavailable · Check log"
                } else if notice.is_empty() {
                    "Touch either side to exit"
                } else {
                    &notice
                },
            );
            let mut valid = Vec::new();
            for (key, pkg) in list.iter().skip(page * PAGE).take(PAGE).enumerate() {
                let (status, color) = if pkg.update.is_some() {
                    ("Update", GOLD)
                } else if matches!(pkg.source, Source::Installed) {
                    ("Installed", GREEN)
                } else if root.join("ignored").join(&pkg.manifest.id).exists() {
                    ("Ignored", GOLD)
                } else {
                    ("Available", BLUE)
                };
                let name = pkg
                    .manifest
                    .short_name
                    .as_deref()
                    .unwrap_or(&pkg.manifest.name);
                panel.keys[key] = tile(status, name, color);
                valid.push(key);
            }
            if page > 0 {
                panel.keys[6] = tile("Previous", "←", BLUE);
                valid.push(6);
            }
            if page + 1 < pages {
                panel.keys[7] = tile("Next", "→", BLUE);
                valid.push(7);
            }
            let Ok(key) = ui.choose(panel, &valid) else {
                break;
            };
            notice.clear();
            match key {
                6 => page -= 1,
                7 => page += 1,
                _ => {
                    let pkg = &list[page * PAGE + key];
                    match inspect(&mut ui, &root, pkg, detect) {
                        Ok(message) => notice = message.into(),
                        Err(e)
                            if e.is::<mpsc::RecvError>()
                                || e.is::<mpsc::SendError<(u64, Dashboard)>>() =>
                        {
                            break;
                        }
                        Err(e) => {
                            eprintln!("Managing {}: {e:#}", pkg.manifest.id);
                            notice = format!("Failed · {e}");
                        }
                    }
                }
            }
        }
    });
    Session {
        keys,
        frames,
        shown: (0, Dashboard::message("Plugins", "Loading…")),
    }
}

fn inspect(
    ui: &mut Dialog,
    root: &Path,
    pkg: &Entry,
    detect: fn(Companion, &Path) -> Result<Plan>,
) -> Result<&'static str> {
    let m = &pkg.manifest;
    let ignore = root.join("ignored").join(&m.id);
    let installed = matches!(pkg.source, Source::Installed);
    let ignored = ignore.exists();
    let mut panel = m.prompt(true, pkg.local_offer());
    panel.keys[5] = None;
    panel.keys[6] = m.companion.and_then(|_| tile("Game mod", "DLL", GOLD));
    if installed {
        panel.keys[0] = tile("Installed", &m.id, GREEN);
        panel.keys[4] = tile("Uninstall", "×", RED);
        if let Some(update) = &pkg.update {
            panel.keys[5] = tile("Update", &update.manifest.version, GOLD);
        }
    } else {
        panel.keys[5] = if ignored {
            tile("Unignore", "✓", BLUE)
        } else {
            tile("Ignore", "×", GOLD)
        };
    }
    match ui.choose(
        panel,
        if installed && pkg.update.is_none() {
            &[4, 7]
        } else {
            &[4, 5, 7]
        },
    )? {
        4 if installed => {
            let mut confirm = Dashboard::message(
                &format!("Remove {}?", m.name),
                if m.id == "vscode" {
                    "Removes managed extension too"
                } else if m.companion.is_some() {
                    "Removes managed mod files too"
                } else {
                    "Plugin data will be kept"
                },
            );
            confirm.keys[4] = tile("Cancel", "←", BLUE);
            confirm.keys[7] = tile("Confirm", "×", RED);
            if ui.choose(confirm, &[4, 7])? == 4 {
                return Ok("Removal cancelled");
            }
            manage_at(root, &["remove".into(), m.id.clone()])?;
            Ok("Uninstalled · Plugin data kept")
        }
        4 => {
            let package = pkg.load()?;
            runtime::Runtime::new(root, &package)?.frame(None)?;
            let result = ui.install(root, package, pkg.local_offer(), detect)?;
            if matches!(result, Install::Cancelled) {
                return Ok("Install cancelled");
            }
            if ignored {
                fs::remove_file(ignore)?;
            }
            Ok(match result {
                Install::Restart => "Mod ready · Start/restart game",
                _ => "Installed · Use the Apps panel",
            })
        }
        5 if installed => {
            let release = pkg.update.as_ref().context("No update available")?;
            let next = &release.manifest;
            let mut review = next.prompt(true, false);
            review.heading = format!("{} · {} → {}", m.name, m.version, next.version);
            if m.permission != next.permission {
                review.detail = "Access changes · Review before updating".into();
            }
            review.keys[4] = tile("Cancel", "←", BLUE);
            review.keys[5] = None;
            review.keys[6] = next.companion.and_then(|_| tile("Game mod", "DLL", GOLD));
            review.keys[7] = tile("Update", "✓", GREEN);
            if ui.choose(review, &[4, 7])? == 4 {
                return Ok("Update cancelled");
            }
            update(root, m, release)?;
            Ok("Updated · Use the Apps panel")
        }
        5 if ignored => {
            fs::remove_file(ignore)?;
            Ok("App offers restored")
        }
        5 => {
            save(&ignore, b"ignored")?;
            Ok("App offers hidden")
        }
        _ => Ok(""),
    }
}

// Keep the previous pinned snapshot intact until the new one has passed
// integrity, permission review and a sandboxed first render.
fn update(root: &Path, current: &Manifest, release: &Release) -> Result<()> {
    let path = current.installed_path(root);
    let previous = text(&path)?;
    let installed: Package = serde_json::from_str(&previous)?;
    ensure!(
        installed.manifest == *current
            && release.manifest.id == current.id
            && release.newer_than(current),
        "Installation changed"
    );
    ensure!(
        current.companion == release.manifest.companion,
        "Mod changed · Reinstall"
    );
    let mut pkg = release.load(&registry::source())?;
    pkg.receipt = installed.receipt;
    pkg.validate()?;
    runtime::Runtime::new(root, &pkg)?.frame(None)?;
    ensure!(text(&path)? == previous, "Installation changed");
    save(&path, &serde_json::to_vec(&pkg)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn next(s: &mut Session) -> &Dashboard {
        s.shown = s
            .frames
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        &s.shown.1
    }
    fn press(s: &mut Session, key: usize) -> &Dashboard {
        s.press(key);
        next(s)
    }
    #[test]
    fn konsole_upgrade_requires_tab_access_approval() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let old = Package::from_dir(&registry::directory().join("konsole"))?;
        let path = old.installed_path(root);
        let original = serde_json::to_vec(&old)?;
        save(&path, &original)?;
        let mut s = start(Ok(root.into()), Companion::detect);
        let key = next(&mut s)
            .keys
            .iter()
            .position(|k| k.as_ref().is_some_and(|t| t.value == "Konsole"))
            .unwrap();
        press(&mut s, key);
        let review = press(&mut s, 5);
        assert!(review.detail.contains("Access changes"));
        assert_eq!(review.keys[1].as_ref().unwrap().value, "Tabs/splits");
        press(&mut s, 4);
        assert_eq!(fs::read(&path)?, original);
        press(&mut s, key);
        press(&mut s, 5);
        assert_eq!(
            press(&mut s, 7).keys[key].as_ref().unwrap().label,
            "Installed"
        );
        let installed: Package = serde_json::from_slice(&fs::read(path)?)?;
        assert!(installed.manifest.permission == Permission::Konsole);
        Ok(())
    }

    #[test]
    fn update_requires_review_and_keeps_old_copy_until_approved() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut old = dolphin()?;
        old.manifest.version = "0.9.0".into();
        old.manifest.permission = Permission::Display;
        let path = old.installed_path(root);
        let original = serde_json::to_vec(&old)?;
        save(&path, &original)?;
        let mut s = start(Ok(root.into()), Companion::detect);
        assert_eq!(next(&mut s).keys[1].as_ref().unwrap().label, "Update");
        assert_eq!(press(&mut s, 1).keys[5].as_ref().unwrap().value, "1.0.0");
        let review = press(&mut s, 5);
        assert!(review.detail.contains("Access changes"));
        assert_eq!(review.keys[1].as_ref().unwrap().value, "Folders");
        assert_eq!(press(&mut s, 4).detail, "Update cancelled");
        assert_eq!(fs::read(&path)?, original);
        press(&mut s, 1);
        press(&mut s, 5);
        assert_eq!(
            press(&mut s, 7).keys[1].as_ref().unwrap().label,
            "Installed"
        );
        let pinned: Package = serde_json::from_slice(&fs::read(path)?)?;
        assert!(pinned.manifest == dolphin()?.manifest);
        Ok(())
    }

    #[test]
    fn failed_update_preserves_installed_snapshot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let mut old = dolphin()?;
        old.manifest.version = "0.9.0".into();
        let path = old.installed_path(root);
        let original = serde_json::to_vec(&old)?;
        save(&path, &original)?;
        let mut bad = registry::sync(root, &registry::source())?
            .into_iter()
            .find(|r| r.manifest.id == "cities")
            .unwrap();
        bad.manifest = dolphin()?.manifest;
        assert!(update(root, &old.manifest, &bad).is_err());
        assert_eq!(fs::read(path)?, original);
        Ok(())
    }

    #[test]
    fn manage_without_focus_and_require_fresh_confirmation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let path = dolphin()?.installed_path(root);
        let mut s = start(Ok(root.into()), Companion::detect);
        assert_eq!(next(&mut s).keys[1].as_ref().unwrap().value, "Dolphin");
        assert_eq!(press(&mut s, 1).keys[1].as_ref().unwrap().value, "Folders");
        assert_eq!(press(&mut s, 5).keys[1].as_ref().unwrap().label, "Ignored");
        assert_eq!(press(&mut s, 1).keys[5].as_ref().unwrap().label, "Unignore");
        assert_eq!(
            press(&mut s, 5).keys[1].as_ref().unwrap().label,
            "Available"
        );
        press(&mut s, 1);
        press(&mut s, 5);
        press(&mut s, 1);
        assert_eq!(
            press(&mut s, 4).keys[1].as_ref().unwrap().label,
            "Installed"
        );
        assert!(path.exists() && !root.join("ignored/dolphin").exists());
        assert_eq!(
            press(&mut s, 1).keys[4].as_ref().unwrap().label,
            "Uninstall"
        );
        s.press(4);
        s.press(7); // queued before the confirmation was visible
        assert_eq!(next(&mut s).keys[7].as_ref().unwrap().label, "Confirm");
        assert_eq!(press(&mut s, 4).detail, "Removal cancelled");
        assert!(path.exists());
        press(&mut s, 1);
        press(&mut s, 4);
        assert_eq!(
            press(&mut s, 7).keys[1].as_ref().unwrap().label,
            "Available"
        );
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn cities_requires_approval_and_remains_inactive() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let data = crate::plugins::catalog::tests::fixture(root)?;
        let dll = data.join("Mods/Deckium/Deckium.dll");
        let mut s = start(Ok(root.into()), |kind, root| {
            kind.locate(root, &[root.join("Steam Library")], None)
        });
        let manifest = cities()?.manifest;
        let check_details = |panel: &Dashboard| {
            assert!(panel.keys[2] == tile("API", &manifest.api.to_string(), [164, 197, 225]));
            assert!(panel.keys[3] == tile("Version", &manifest.version, [164, 197, 225]));
            assert!(panel.keys[6] == tile("Game mod", "DLL", GOLD));
        };
        next(&mut s);
        check_details(press(&mut s, 0));
        assert_eq!(press(&mut s, 4).keys[7].as_ref().unwrap().label, "Approve");
        press(&mut s, 4);
        assert!(!dll.exists());
        press(&mut s, 0);
        press(&mut s, 4);
        assert_eq!(
            press(&mut s, 7).keys[0].as_ref().unwrap().label,
            "Installed"
        );
        assert!(dll.exists());
        assert!(!data.join("ModsData/Deckium/active").exists());
        // A script update must keep the original receipt for later removal.
        drop(s);
        let path = manifest.installed_path(root);
        let mut old: Package = serde_json::from_slice(&fs::read(&path)?)?;
        old.manifest.version = "1.0.0".into();
        save(&path, &serde_json::to_vec(&old)?)?;
        let mut s = start(Ok(root.into()), Companion::detect);
        assert_eq!(next(&mut s).keys[0].as_ref().unwrap().label, "Update");
        press(&mut s, 0);
        press(&mut s, 5);
        assert_eq!(
            press(&mut s, 7).keys[0].as_ref().unwrap().label,
            "Installed"
        );
        check_details(press(&mut s, 0));
        press(&mut s, 4);
        press(&mut s, 7);
        assert!(!dll.exists() && !root.join("data/cities").is_symlink());
        Ok(())
    }

    #[test]
    fn browse_local_packages_and_recover_from_invalid_script() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for i in 0..4 {
            let mut pkg = dolphin()?;
            pkg.manifest.id = format!("test-{i}");
            pkg.manifest.name = format!("Test {i}");
            let path = dir.path().join("catalog").join(&pkg.manifest.id);
            save(
                &path.join("manifest.json"),
                &serde_json::to_vec(&pkg.manifest)?,
            )?;
            save(&path.join("main.rhai"), b"invalid script")?;
        }
        let mut s = start(Ok(dir.path().into()), Companion::detect);
        assert_eq!(next(&mut s).heading, "Plugins · 1 / 2");
        assert_eq!(press(&mut s, 7).keys[0].as_ref().unwrap().value, "Test 2");
        assert_eq!(press(&mut s, 0).keys[0].as_ref().unwrap().label, "Local");
        assert!(press(&mut s, 4).detail.starts_with("Failed"));
        assert!(!dir.path().join("installed/test-2.json").exists());
        assert_eq!(press(&mut s, 6).heading, "Plugins · 1 / 2");
        Ok(())
    }
}
