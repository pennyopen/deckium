// SPDX-License-Identifier: MPL-2.0
//! Only the signed index is needed to discover integrations. Scripts are
//! read and checked against the reviewed release after the user opts in.
use super::*;
use ring::{digest, signature};
use std::collections::HashSet;

const MAX_INDEX: u64 = 4 * 1024 * 1024;
const SIGNATURE: usize = 64;
const PUBLIC_KEY: &[u8] = include_bytes!("../registry.pub");

const BASE: &str = "https://raw.githubusercontent.com/pennyopen/deckium-plugins/main";
const REFRESH: std::time::Duration = std::time::Duration::from_secs(3600);

pub(in crate::plugins) enum Registry {
    GitHub,
    Local(PathBuf),
}

#[cfg(test)]
pub(super) fn directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("registry")
}

pub(in crate::plugins) fn source() -> Registry {
    #[cfg(test)]
    {
        Registry::Local(directory())
    }
    #[cfg(not(test))]
    {
        env::var_os("DECKIUM_REGISTRY")
            .filter(|s| !s.is_empty())
            .map_or(Registry::GitHub, |path| Registry::Local(path.into()))
    }
}

impl Registry {
    pub(in crate::plugins) fn fetch(&self, file: &str, max: u64) -> Result<Vec<u8>> {
        match self {
            Self::Local(dir) => read(&dir.join(file), max),
            Self::GitHub => {
                // A fixed HTTPS origin and paths derived from validated IDs only.
                // Disable curlrc so local defaults cannot add credentials or redirects.
                let output = std::process::Command::new("curl")
                    .args([
                        "-q",
                        "--fail",
                        "--silent",
                        "--show-error",
                        "--proto",
                        "=https",
                        "--connect-timeout",
                        "3",
                        "--max-time",
                        if max <= MAX_INDEX { "8" } else { "30" },
                        "--max-filesize",
                        &max.to_string(),
                    ])
                    .arg(format!("{BASE}/{file}"))
                    .output()
                    .context("Cannot start curl")?;
                ensure!(
                    output.status.success(),
                    "Registry download failed for {file}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                ensure!(output.stdout.len() as u64 <= max, "Registry file too large");
                Ok(output.stdout)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    schema: u32,
    packages: Vec<Release>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    pub manifest: Manifest,
    sha256: String,
}

impl Release {
    fn directory(&self) -> String {
        if self.manifest.api > 1 {
            format!("v{}/{}", self.manifest.api, self.manifest.id)
        } else {
            self.manifest.id.clone()
        }
    }

    pub fn load(&self, registry: &Registry) -> Result<Package> {
        let bytes = registry
            .fetch(&format!("{}/main.rhai", self.directory()), 65536)
            .context("Package unavailable")?;
        let source = String::from_utf8(bytes)?;
        ensure!(
            checksum(source.as_bytes()) == self.sha256,
            "Plugin checksum mismatch"
        );
        let pkg = Package {
            manifest: self.manifest.clone(),
            source,
            receipt: None,
            managed_extension: None,
        };
        pkg.validate()?;
        Ok(pkg)
    }

    pub fn newer_than(&self, installed: &Manifest) -> bool {
        let parse = semver::Version::parse;
        matches!((parse(&self.manifest.version), parse(&installed.version)),
            (Ok(new),Ok(old)) if new.cmp_precedence(&old).is_gt())
    }
}

pub(in crate::plugins) fn checksum(bytes: &[u8]) -> String {
    hex::encode(digest::digest(&digest::SHA256, bytes))
}

fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    ensure!(
        path.symlink_metadata()?.is_file(),
        "Expected a registry file"
    );
    fs::File::open(path)?
        .take(max + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "Registry file too large");
    Ok(bytes)
}

fn verify(bytes: &[u8]) -> Result<Vec<Release>> {
    let (sig, json) = bytes
        .split_at_checked(SIGNATURE)
        .context("Missing registry signature")?;
    signature::UnparsedPublicKey::new(&signature::ED25519, PUBLIC_KEY)
        .verify(json, sig)
        .map_err(|_| anyhow::anyhow!("Invalid registry signature"))?;
    let index: Index = serde_json::from_slice(json)?;
    ensure!(index.schema == 1, "Unsupported registry format");
    let mut seen = HashSet::new();
    for release in &index.packages {
        let m = &release.manifest;
        m.validate()?;
        semver::Version::parse(&m.version)?;
        ensure!(seen.insert(&m.id), "Duplicate registry ID");
        ensure!(
            release.sha256.len() == 64 && hex::decode(&release.sha256).is_ok(),
            "Invalid checksum"
        );
    }
    Ok(index.packages)
}

pub(super) fn sync(root: &Path, registry: &Registry) -> Result<Vec<Release>> {
    let prefix = match registry {
        Registry::Local(path) if path.join("v3").is_dir() => "v3/",
        Registry::Local(path) if path.join("v2").is_dir() => "v2/",
        Registry::Local(_) => "",
        Registry::GitHub => "v3/",
    };
    let mut bytes = registry.fetch(&format!("{prefix}registry.sig"), SIGNATURE as u64)?;
    ensure!(
        bytes.len() == SIGNATURE,
        "Invalid registry signature length"
    );
    bytes.extend(registry.fetch(&format!("{prefix}registry.json"), MAX_INDEX)?);
    let releases = verify(&bytes)?;
    // Store both halves together so an interrupted refresh cannot mix versions.
    let cache = root.join("registry/index-v3");
    save(&cache, &bytes)?;
    Ok(releases)
}

fn cached(root: &Path) -> Result<Vec<Release>> {
    let path = ["index-v3", "index-v2", "index"]
        .map(|name| root.join("registry").join(name))
        .into_iter()
        .find(|path| path.exists())
        .context("No cached registry")?;
    verify(&read(&path, MAX_INDEX + SIGNATURE as u64)?)
}

pub(super) fn discover(root: &Path, registry: &Registry) -> Vec<Release> {
    if matches!(registry, Registry::GitHub)
        && let Ok(modified) = root
            .join("registry/index-v3")
            .metadata()
            .and_then(|m| m.modified())
        && modified.elapsed().is_ok_and(|age| age < REFRESH)
        && let Ok(releases) = cached(root)
    {
        return releases;
    }
    sync(root, registry)
        .or_else(|e| {
            eprintln!("Registry refresh failed ({e:#}), trying cached index");
            cached(root)
        })
        .unwrap_or_else(|e| {
            eprintln!("Registry unavailable: {e:#}");
            vec![]
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_needs_only_signed_metadata_and_falls_back_to_verified_cache() -> Result<()> {
        let root = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let local = Registry::Local(source.path().into());
        for file in ["registry.json", "registry.sig"] {
            fs::copy(directory().join(file), source.path().join(file))?;
        }
        let releases = sync(root.path(), &local)?;
        let dolphin = releases
            .iter()
            .find(|r| r.manifest.id == "dolphin")
            .unwrap();
        assert!(dolphin.load(&local).is_err());
        assert!(!root.path().join("installed").exists());
        let index = source.path().join("registry.json");
        let tampered = fs::read_to_string(&index)?.replace("Dolphin", "Untrusted");
        fs::write(&index, tampered)?;
        assert!(sync(root.path(), &local).is_err());
        assert!(
            discover(root.path(), &local)
                .iter()
                .any(|r| r.manifest.name == "Dolphin")
        );
        fs::remove_file(index)?;
        assert_eq!(discover(root.path(), &local).len(), releases.len());
        fs::write(root.path().join("registry/index-v3"), [0; 100])?;
        assert!(discover(root.path(), &local).is_empty());
        Ok(())
    }

    #[test]
    fn verifies_selected_script_before_installation() -> Result<()> {
        let root = tempfile::tempdir()?;
        for release in sync(root.path(), &source())? {
            let expected = Package::from_dir(&directory().join(release.directory()))?;
            let pkg = release.load(&source())?;
            assert!(pkg.manifest == expected.manifest);
            assert_eq!(pkg.source, expected.source);
            let dest = root.path().join(release.directory()).join("main.rhai");
            save(&dest, b"tampered")?;
            assert!(release.load(&Registry::Local(root.path().into())).is_err());
        }
        Ok(())
    }

    #[test]
    #[ignore = "downloads the public registry and plugin scripts"]
    fn live_github_registry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let releases = sync(root.path(), &Registry::GitHub)?;
        for id in ["cities", "dolphin", "konsole", "t3code"] {
            let release = releases
                .iter()
                .find(|r| r.manifest.id == id)
                .context("Missing plugin")?;
            let package = release.load(&Registry::GitHub)?;
            runtime::Runtime::new(root.path(), &package)?.frame(None)?;
            save(
                &package.installed_path(root.path()),
                &serde_json::to_vec(&package)?,
            )?;
        }
        assert_eq!(entries(root.path(), &[]).len(), 4);
        Ok(())
    }

    #[test]
    fn semver_precedence_ignores_build_tags_and_older_releases() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut release = sync(root.path(), &source())?.remove(0);
        let mut old = release.manifest.clone();
        old.version = "1.9.0".into();
        for (v, expected) in [
            ("1.10.0", true),
            ("1.9.0+build", false),
            ("1.9.0-rc.2", false),
            ("1.8.9", false),
        ] {
            release.manifest.version = v.into();
            assert_eq!(release.newer_than(&old), expected);
        }
        Ok(())
    }
}
