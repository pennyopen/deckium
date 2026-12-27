// SPDX-License-Identifier: MPL-2.0
use super::{
    Dashboard, Tile,
    catalog::{Package, Permission},
};
use anyhow::{Context, Result, ensure};
use rhai::{AST, Dynamic, Engine, Scope};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    heading: String,
    detail: String,
    keys: Vec<Option<Tile>>,
    #[serde(default)]
    page: i64,
    folder: Option<String>,
    command: Option<String>,
    t3code: Option<super::t3code::Action>,
    konsole: Option<super::konsole::Action>,
}

pub(super) struct Runtime {
    engine: Engine,
    ast: AST,
    permission: Permission,
    dolphin: bool,
    t3: super::t3code::Controls,
    dir: PathBuf,
    page: i64,
    session_file: Option<String>,
    session: Option<String>,
    active: bool,
    heartbeat: Option<Instant>,
}

impl Runtime {
    pub fn new(root: &Path, pkg: &Package) -> Result<Self> {
        let mut engine = Engine::new();
        engine
            .set_max_operations(30_000)
            .set_max_call_levels(12)
            .set_max_expr_depths(48, 48)
            .set_max_functions(32)
            .set_max_variables(64)
            .set_max_array_size(128)
            .set_max_map_size(128)
            .set_max_string_size(2048)
            .disable_symbol("eval")
            .on_print(|_| {})
            .on_debug(|_, _, _| {});
        let ast = engine
            .compile(&pkg.source)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Self {
            engine,
            ast,
            permission: pkg.manifest.permission,
            t3: Default::default(),
            dolphin: pkg.manifest.id == "dolphin",
            dir: root.join("data").join(&pkg.manifest.id),
            page: 0,
            session_file: pkg.manifest.session_file.clone(),
            session: None,
            active: false,
            heartbeat: None,
        })
    }

    pub fn prepare_t3(&mut self, focus: std::sync::Weak<()>) {
        if self.permission == Permission::T3code {
            self.t3.prepare(focus);
        }
    }

    pub fn poll_t3(&mut self) -> bool {
        self.t3.poll(&self.dir)
    }

    pub fn interval(&self) -> Duration {
        Duration::from_millis(if self.t3.waiting_for_models() {
            40
        } else if self.permission == Permission::T3code {
            100
        } else if self.session_file.is_some() {
            250
        } else {
            500
        })
    }

    // Only installed, focused packages may signal their companion. Package
    // validation and the initial preview never touch the heartbeat.
    pub fn activate(&mut self) {
        self.active = true;
        self.keep_alive();
    }

    fn keep_alive(&mut self) {
        if self.active
            && self.session_file.is_some()
            && self.dir.is_dir()
            && self
                .heartbeat
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            if let Err(e) = super::catalog::save(&self.dir.join("active"), b"1") {
                eprintln!("Companion heartbeat: {e}");
            }
            self.heartbeat = Some(Instant::now());
        }
    }

    fn telemetry(&self) -> rhai::Map {
        let path = self
            .dir
            .join(self.session_file.as_deref().unwrap_or("state.json"));
        if self.permission == Permission::Telemetry
            && let Ok(meta) = path.symlink_metadata()
            && meta.is_file()
            && meta.len() <= 16384
            && meta
                .modified()
                .and_then(|t| t.elapsed().map_err(std::io::Error::other))
                .is_ok_and(|age| age < Duration::from_secs(3))
            && let Ok(raw) = super::catalog::text(&path)
            && let Ok(map) = self.engine.parse_json(&raw, false)
        {
            return map;
        }
        rhai::Map::new()
    }

    pub fn frame(&mut self, key: Option<usize>) -> Result<Dashboard> {
        self.keep_alive();
        let mut data = self.telemetry();
        let mut key = key;
        if let Some(menu) = self.t3.project_key(&mut key) {
            return Ok(menu);
        }
        if self.session_file.is_some() {
            let session = data
                .get("session")
                .and_then(|v| v.clone().try_cast::<String>())
                .filter(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()));
            if session.is_none() {
                data.clear();
            }
            if session.is_none() || session != self.session {
                key = None;
            }
            self.session = session;
        }
        let result = self
            .engine
            .call_fn::<Dynamic>(
                &mut Scope::new(),
                &self.ast,
                "render",
                (self.page, key.map_or(-1, |k| k as i64), data),
            )
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let frame: Frame =
            rhai::serde::from_dynamic(&result).map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(
            frame.keys.len() <= 8 && frame.heading.len() <= 128 && frame.detail.len() <= 128,
            "Panel too large"
        );
        let mut d = Dashboard::message(&frame.heading, &frame.detail);
        for (i, key) in frame.keys.into_iter().enumerate() {
            if let Some(tile) = &key {
                ensure!(
                    tile.label.len() <= 48
                        && tile.value.len() <= 48
                        && tile.gauge.is_none_or(|n| n <= 100),
                    "Invalid tile"
                );
            }
            d.keys[i] = key;
        }
        if let Some(action) = frame.t3code {
            ensure!(
                self.active
                    && key.is_some()
                    && self.permission == Permission::T3code
                    && frame.konsole.is_none()
                    && frame.folder.is_none()
                    && frame.command.is_none(),
                "T3 Code access denied"
            );
            if let Err(e) = self.t3.run(action, &self.dir, &mut d) {
                eprintln!("T3 Code: {e:#}");
                // Keep the visible keys on the prior page if opening the picker failed.
                let mut previous = self.frame(None)?;
                previous.detail = e.to_string();
                return Ok(previous);
            }
        }
        if self.permission == Permission::T3code {
            self.t3.labels(frame.t3code, key, &mut d, &self.dir);
        }
        if let Some(action) = frame.konsole {
            ensure!(
                self.active
                    && key.is_some()
                    && self.permission == Permission::Konsole
                    && frame.folder.is_none()
                    && frame.command.is_none(),
                "Konsole access denied"
            );
            if let Err(e) = action.run() {
                eprintln!("Konsole: {e:#}");
                d.detail = "Check active Konsole window".into();
            }
        }
        if let Some(folder) = frame.folder {
            ensure!(
                self.active && key.is_some() && self.permission == Permission::Folders,
                "Folder access denied"
            );
            ensure!(
                matches!(
                    folder.as_str(),
                    "Home"
                        | "Downloads"
                        | "Projects"
                        | "Documents"
                        | "Desktop"
                        | "Pictures"
                        | "Music"
                        | "Videos"
                ),
                "Unknown folder"
            );
            let mut path = PathBuf::from(std::env::var_os("HOME").context("Missing home folder")?);
            if folder != "Home" {
                path.push(folder);
            }
            if !path.is_dir() {
                d.detail = "Folder unavailable".into();
            } else if self.dolphin {
                if let Err(e) = super::kde::open_folder(&path) {
                    eprintln!("Dolphin: {e:#}");
                    d.detail = "Check active Dolphin window".into();
                }
            } else {
                crate::action::launch("dolphin", &[path.to_string_lossy().into_owned()])?;
            }
        }
        if let Some(command) = frame.command {
            ensure!(
                key.is_some() && self.permission == Permission::Telemetry,
                "Companion access denied"
            );
            ensure!(
                command.len() <= 64
                    && !command.is_empty()
                    && command
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)),
                "Invalid command"
            );
            let command = match &self.session {
                Some(id) => format!("{id}:{command}"),
                None => command,
            };
            super::catalog::save(&self.dir.join("command"), command.as_bytes())?;
        }
        self.page = frame.page;
        Ok(d)
    }
}
