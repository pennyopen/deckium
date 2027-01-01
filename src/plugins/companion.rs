// SPDX-License-Identifier: MPL-2.0
//! Trusted, registry-backed companion installers. A manifest can request a known
//! component but cannot supply an executable, install path, or shell command.
use super::{Dashboard, Tile, catalog::registry};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    os::unix::fs::{MetadataExt, symlink},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(super) enum Companion {
    #[serde(rename = "cities-v1")]
    Cities,
}

struct Spec {
    plugin: &'static str,
    app: &'static str,
    build: &'static str,
    game: &'static str,
    data: &'static str,
    override_var: &'static str,
    sha256: &'static str,
}

impl Companion {
    fn spec(self) -> Spec {
        match self {
            Self::Cities => Spec {
                plugin: "cities",
                app: "949230",
                build: "26983845",
                game: "Cities Skylines II",
                data: "Colossal Order/Cities Skylines II",
                override_var: "DECKIUM_CITIES_DATA",
                sha256: "208c37f973ab5acdb4aa17288cb034028d4311eae688155a35763fff8efa2c38",
            },
        }
    }

    pub fn plugin(self) -> &'static str {
        self.spec().plugin
    }

    pub fn detect(self, root: &Path) -> Result<Plan> {
        let spec = self.spec();
        let home = PathBuf::from(env::var_os("HOME").context("Missing home folder")?);
        let mut libraries = Vec::new();
        if let Some(path) = env::var_os("STEAM_LIBRARY") {
            libraries.push(path.into());
        }
        for path in [
            ".local/share/Steam",
            ".steam/steam",
            ".var/app/com.valvesoftware.Steam/data/Steam",
        ] {
            let steam = home.join(path);
            if let Ok(vdf) = fs::read_to_string(steam.join("steamapps/libraryfolders.vdf")) {
                libraries.extend(values(&vdf, "path").map(PathBuf::from));
            }
            libraries.push(steam);
        }
        let custom = env::var_os(spec.override_var).map(PathBuf::from);
        self.locate(root, &libraries, custom.as_deref())
    }

    pub(super) fn locate(
        self,
        root: &Path,
        libraries: &[PathBuf],
        custom: Option<&Path>,
    ) -> Result<Plan> {
        let spec = self.spec();
        let prefix = PathBuf::from(format!(
            "steamapps/compatdata/{}/pfx/drive_c/users/steamuser/AppData/LocalLow",
            spec.app
        ))
        .join(spec.data);
        let (library, acf) = libraries
            .iter()
            .find_map(|lib| {
                let acf =
                    fs::read_to_string(lib.join(format!("steamapps/appmanifest_{}.acf", spec.app)))
                        .ok()?;
                (values(&acf, "appid").next() == Some(spec.app)
                    && values(&acf, "installdir").next() == Some(spec.game)
                    && lib.join("steamapps/common").join(spec.game).is_dir())
                .then_some((lib, acf))
            })
            .context("Steam game not found")?;
        ensure!(
            values(&acf, "buildid").next() == Some(spec.build),
            "Unsupported game build"
        );
        let data = custom
            .map(PathBuf::from)
            .or_else(|| {
                std::iter::once(library)
                    .chain(libraries)
                    .map(|p| p.join(&prefix))
                    .find(|p| p.is_dir())
            })
            .context("Start game once first")?;
        ensure!(data.is_dir(), "Missing game data");
        Plan::inspect(root, self, data.canonicalize()?)
    }
}

fn values<'a>(vdf: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    vdf.lines().filter_map(move |line| {
        let mut parts = line.split('"');
        parts.next()?;
        if parts.next()? != key {
            return None;
        }
        parts.nth(1)
    })
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn matches_binary(path: &Path, meta: &fs::Metadata, sha256: &str) -> Result<bool> {
    Ok(meta.is_file()
        && meta.len() <= 16 * 1024 * 1024
        && registry::checksum(&fs::read(path)?) == sha256)
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Identity {
    dev: u64,
    ino: u64,
    ctime: i64,
    nsec: i64,
}
impl From<&fs::Metadata> for Identity {
    fn from(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            ctime: m.ctime(),
            nsec: m.ctime_nsec(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Receipt {
    data: PathBuf,
    dll: Option<Identity>,
    link: Option<Identity>,
}

impl Receipt {
    fn library(&self) -> PathBuf {
        self.data.join("Mods/Deckium/Deckium.dll")
    }
    fn bridge(&self) -> PathBuf {
        self.data.join("ModsData/Deckium")
    }

    pub fn remove(&self, root: &Path, kind: Companion) -> Result<()> {
        let spec = kind.spec();
        let dll = self.library();
        let link = root.join("data").join(spec.plugin);
        if let Some(identity) = self.dll
            && let Some(m) = metadata(&dll)?
        {
            if Identity::from(&m) == identity && matches_binary(&dll, &m, spec.sha256)? {
                fs::remove_file(&dll)?;
            } else {
                eprintln!("Keeping modified companion {}", dll.display());
            }
        }
        if let Some(identity) = self.link
            && let Some(m) = metadata(&link)?
        {
            if Identity::from(&m) == identity
                && m.is_symlink()
                && fs::read_link(&link)? == self.bridge()
            {
                fs::remove_file(&link)?;
            } else {
                eprintln!("Keeping changed link {}", link.display());
            }
        }
        Ok(())
    }
}

pub(super) struct Plan {
    kind: Companion,
    receipt: Receipt,
    install_dll: bool,
    create_link: bool,
}

impl Plan {
    fn inspect(root: &Path, kind: Companion, data: PathBuf) -> Result<Self> {
        let spec = kind.spec();
        let receipt = Receipt {
            data,
            dll: None,
            link: None,
        };
        for relative in ["Mods", "Mods/Deckium", "ModsData", "ModsData/Deckium"] {
            if let Some(m) = metadata(&receipt.data.join(relative))? {
                ensure!(m.is_dir(), "Mod path conflict");
            }
        }
        let dll = receipt.library();
        let link = root.join("data").join(spec.plugin);
        let existing = metadata(&dll)?;
        if let Some(m) = &existing {
            ensure!(matches_binary(&dll, m, spec.sha256)?, "Different DLL found");
        }
        let linked = metadata(&link)?;
        if let Some(m) = &linked {
            ensure!(
                m.is_symlink() && fs::read_link(&link)? == receipt.bridge(),
                "Data link conflict"
            );
        }
        Ok(Self {
            kind,
            receipt,
            install_dll: existing.is_none(),
            create_link: linked.is_none(),
        })
    }

    pub fn prompt(&self) -> Dashboard {
        let mut panel = Dashboard::message("Game companion", self.kind.spec().game);
        for (i, label, value, accent) in [
            (
                0,
                "Mod DLL",
                if self.install_dll { "Install" } else { "Reuse" },
                [115, 202, 255],
            ),
            (
                1,
                "Data link",
                if self.create_link { "Create" } else { "Reuse" },
                [235, 191, 92],
            ),
            (4, "Cancel", "×", [250, 123, 128]),
            (7, "Approve", "✓", [98, 228, 167]),
        ] {
            panel.keys[i] = Some(Tile {
                label: label.into(),
                value: value.into(),
                accent,
                gauge: None,
                caption: None,
                provider: None,
                symbol: None,
                selected: false,
            });
        }
        panel
    }

    // A running game must restart to load a newly copied DLL.
    pub fn install(
        mut self,
        root: &Path,
        commit: impl FnOnce(&Receipt) -> Result<()>,
    ) -> Result<bool> {
        let spec = self.kind.spec();
        let r = &mut self.receipt;
        let result = (|| -> Result<()> {
            let checked = Self::inspect(root, self.kind, r.data.clone())?;
            ensure!(
                checked.install_dll == self.install_dll && checked.create_link == self.create_link,
                "Installation changed"
            );
            let dll = r.library();
            if self.install_dll {
                let bytes = registry::source()
                    .fetch(&format!("{}/Deckium.dll", spec.plugin), 16 * 1024 * 1024)
                    .context("Mod unavailable")?;
                ensure!(
                    registry::checksum(&bytes) == spec.sha256,
                    "Mod checksum mismatch"
                );
                let parent = dll.parent().unwrap();
                fs::create_dir_all(parent)?;
                let mut temp = tempfile::NamedTempFile::new_in(parent)?;
                temp.write_all(&bytes)?;
                let file = temp.persist_noclobber(&dll)?;
                r.dll = Some(Identity::from(&file.metadata()?));
            }
            fs::create_dir_all(r.bridge())?;
            if self.create_link {
                let link = root.join("data").join(spec.plugin);
                fs::create_dir_all(link.parent().unwrap())?;
                symlink(r.bridge(), &link)?;
                r.link = Some(Identity::from(&link.symlink_metadata()?));
            }
            commit(r)
        })();
        if let Err(e) = result {
            r.remove(root, self.kind)
                .context("Rolling back companion")?;
            return Err(e);
        }
        Ok(self.install_dll)
    }
}
