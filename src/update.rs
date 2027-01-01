// SPDX-License-Identifier: MPL-2.0
use crate::plugins::catalog::{root, save};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const API: &str = "https://api.github.com/repos/pennyopen/deckium/releases/latest";
const DOWNLOAD: &str = "https://github.com/pennyopen/deckium/releases/download";
const DAY: Duration = Duration::from_secs(86400);

#[derive(Clone, Deserialize, Serialize)]
pub struct Release {
    pub version: String,
    pub notes: String,
    digest: String,
}

fn version(raw: &str) -> Result<Version> {
    let value = Version::parse(raw)?;
    ensure!(
        value.pre.is_empty() && value.build.is_empty(),
        "Expected stable version"
    );
    Ok(value)
}

fn archive(v: &str) -> String {
    format!("deckium-{v}-linux-{}", env::consts::ARCH)
}

impl Release {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let data: serde_json::Value = serde_json::from_slice(bytes)?;
        let v = data["tag_name"]
            .as_str()
            .and_then(|s| s.strip_prefix('v'))
            .context("Missing tag")?;
        version(v)?;
        let name = format!("{}.tar.gz", archive(v));
        let asset = data["assets"]
            .as_array()
            .context("Missing assets")?
            .iter()
            .find(|a| a["name"] == name)
            .context("No archive for this CPU")?;
        let digest = asset["digest"]
            .as_str()
            .and_then(|s| s.strip_prefix("sha256:"))
            .context("Missing GitHub digest")?;
        ensure!(
            digest.len() == 64 && hex::decode(digest).is_ok(),
            "Bad GitHub digest"
        );
        Ok(Self {
            version: v.into(),
            digest: digest.into(),
            notes: data["body"]
                .as_str()
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        })
    }
    pub fn newer(&self) -> bool {
        version(&self.version).is_ok_and(|v| v > version(VERSION).unwrap())
    }
}

fn download(url: &str, max: usize) -> Result<Vec<u8>> {
    let output = Command::new("curl")
        .args([
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--max-time",
            "90",
            "--connect-timeout",
            "10",
            "--max-filesize",
            &max.to_string(),
            "-A",
            "Deckium",
            url,
        ])
        .output()?;
    ensure!(
        output.status.success() && output.stdout.len() <= max,
        "Download failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn latest() -> Result<Release> {
    Release::parse(&download(API, 1_000_000)?)
}

fn verify(bytes: &[u8], digest: &str) -> Result<()> {
    let actual = ring::digest::digest(&ring::digest::SHA256, bytes);
    ensure!(hex::encode(actual) == digest, "Archive SHA-256 mismatch");
    Ok(())
}

fn stage(dir: &Path, release: &Release, layout: Option<&Path>) -> Result<()> {
    ensure!(release.newer(), "No newer version");
    let v = &release.version;
    let base = archive(v);
    let bytes = download(&format!("{DOWNLOAD}/v{v}/{base}.tar.gz"), 128 * 1024 * 1024)?;
    unpack(dir, release, layout, &bytes)
}

fn unpack(dir: &Path, release: &Release, layout: Option<&Path>, bytes: &[u8]) -> Result<()> {
    verify(bytes, &release.digest)?;
    let v = &release.version;
    version(v)?;
    let base = archive(v);
    fs::create_dir_all(dir)?;
    let temp = tempfile::tempdir_in(dir)?;
    let file = temp.path().join("release.tar.gz");
    fs::write(&file, bytes)?;
    let binary = temp.path().join("deckium");
    let out = fs::File::create_new(&binary)?;
    ensure!(
        Command::new("tar")
            .arg("-xOzf")
            .arg(&file)
            .arg(format!("{base}/deckium"))
            .env_remove("TAR_OPTIONS")
            .stdout(out)
            .status()?
            .success(),
        "Archive extraction failed"
    );
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700))?;
    let info = Command::new(&binary)
        .arg("--version")
        .env("DECKIUM_DIRECT", "1")
        .output()?;
    ensure!(
        info.status.success() && String::from_utf8(info.stdout)?.trim() == format!("Deckium {v}"),
        "Version mismatch"
    );
    ensure!(
        Command::new(&binary)
            .arg("--check")
            .args(layout)
            .env("DECKIUM_DIRECT", "1")
            .status()?
            .success(),
        "New version rejected layout"
    );
    fs::rename(binary, dir.join(v))?;
    Ok(())
}

fn directory() -> Result<PathBuf> {
    Ok(root()?.join("updates"))
}

// A newer system package always wins over a per-user install.
pub fn dispatch() -> Result<()> {
    if env::var_os("DECKIUM_DIRECT").is_some() {
        return Ok(());
    }
    let dir = directory()?;
    if let Ok(raw) = fs::read_to_string(dir.join("current"))
        && let Ok(v) = version(&raw)
        && v > version(VERSION)?
    {
        let err = Command::new(dir.join(raw))
            .env("DECKIUM_DIRECT", "1")
            .args(env::args_os().skip(1))
            .exec();
        eprintln!("Cannot start updated Deckium: {err}");
    }
    Ok(())
}

fn trial(binary: &Path, layout: Option<&Path>) -> Result<()> {
    let mut child = Command::new(binary)
        .arg("--probe")
        .args(layout)
        .env("DECKIUM_DIRECT", "1")
        .spawn()?;
    for _ in 0..200 {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "Startup check failed");
            return Ok(());
        }
        thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    child.wait()?;
    anyhow::bail!("Startup check timed out")
}

fn activate(dir: &Path, v: &str, layout: Option<&Path>) -> Result<()> {
    version(v)?;
    let binary = dir.join(v);
    trial(&binary, layout)?;
    save(&dir.join("current"), v.as_bytes())?;
    Ok(())
}

pub fn restart(v: &str, layout: Option<&Path>) -> Result<()> {
    let dir = directory()?;
    let current = dir.join("current");
    let previous = fs::read(&current).ok();
    let result: Result<()> = activate(&dir, v, layout).and_then(|()| {
        let err = Command::new(dir.join(v)).args(layout).exec();
        if let Some(old) = previous {
            save(&current, &old)?;
        } else {
            fs::remove_file(&current)?;
        }
        Err(err.into())
    });
    eprintln!("Update rolled back: {result:?}");
    let _ = save(&dir.join("rollback"), v.as_bytes());
    Err(Command::new("/proc/self/exe")
        .args(layout)
        .env("DECKIUM_DIRECT", "1")
        .exec()
        .into())
}

#[derive(Default)]
pub struct Status {
    pub release: Option<Release>,
    pub message: String,
    pub busy: bool,
    pub ready: Option<String>,
}
#[derive(Clone, Default)]
pub struct Updates {
    pub state: Arc<Mutex<Status>>,
    pub available: Arc<AtomicBool>,
    layout: Option<PathBuf>,
}

impl Updates {
    pub fn start(layout: Option<&Path>) -> Self {
        let this = Self {
            layout: layout.map(Path::to_owned),
            ..Self::default()
        };
        if let Ok(dir) = directory() {
            let failed = dir.join("rollback");
            if failed.exists() {
                this.state.lock().unwrap().message =
                    "Update rolled back · Previous build active".into();
                let _ = fs::remove_file(failed);
            }
        }
        let worker = this.clone();
        thread::spawn(move || {
            loop {
                let mut wait = DAY;
                if let Ok(dir) = directory() {
                    let cache = dir.join("latest.json");
                    if let Ok(age) = fs::metadata(&cache)
                        .and_then(|m| m.modified())
                        .map(|t| t.elapsed())
                        && let Ok(age) = age
                        && age < DAY
                        && let Ok(bytes) = fs::read(cache)
                        && let Ok(r) = serde_json::from_slice::<Release>(&bytes)
                    {
                        let mut s = worker.state.lock().unwrap();
                        if !s.busy && s.release.is_none() {
                            worker.available.store(r.newer(), Ordering::Relaxed);
                            s.release = Some(r);
                        }
                        wait = DAY - age;
                    } else {
                        worker.run(None);
                    }
                }
                thread::sleep(wait);
            }
        });
        this
    }

    pub fn run(&self, install: Option<Release>) {
        let mut s = self.state.lock().unwrap();
        if s.busy || s.ready.is_some() {
            return;
        }
        s.busy = true;
        s.message = if install.is_some() {
            "Downloading and verifying…"
        } else {
            "Checking GitHub…"
        }
        .into();
        let worker = self.clone();
        thread::spawn(move || {
            let result = (|| -> Result<Release> {
                let dir = directory()?;
                let release = latest()?;
                save(&dir.join("latest.json"), &serde_json::to_vec(&release)?)?;
                if let Some(expected) = &install {
                    ensure!(
                        expected.version == release.version && expected.digest == release.digest,
                        "Release changed, check again"
                    );
                    stage(&dir, &release, worker.layout.as_deref())?;
                }
                Ok(release)
            })();
            let mut s = worker.state.lock().unwrap();
            s.busy = false;
            match result {
                Ok(r) => {
                    worker.available.store(r.newer(), Ordering::Relaxed);
                    if install.is_some() {
                        s.ready = Some(r.version.clone());
                    }
                    s.message = if r.newer() {
                        "Update available"
                    } else {
                        "Up to date"
                    }
                    .into();
                    s.release = Some(r);
                }
                Err(e) => {
                    eprintln!("Deckium update: {e:#}");
                    s.message = "Update failed · Check log and retry".into();
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stable_native_archives_only() -> Result<()> {
        let data = json!({"tag_name":"v99.1.0", "body":"New features", "assets":[{
            "name":format!("{}.tar.gz",archive("99.1.0")), "digest":format!("sha256:{}","a".repeat(64))
        }]});
        let release = Release::parse(&serde_json::to_vec(&data)?)?;
        assert!(release.newer());
        assert_eq!(release.notes, "New features");
        for bad in ["99.1.0-beta.1", "99.1.0+build", "../99.1.0", "v99.1.0"] {
            assert!(version(bad).is_err());
        }
        let mut missing = data;
        missing["assets"][0]["digest"] = json!(null);
        assert!(Release::parse(&serde_json::to_vec(&missing)?).is_err());
        Ok(())
    }

    #[test]
    fn archive_install_and_failed_device_probe_preserve_previous_version() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let v = "99.1.0";
        let base = archive(v);
        fs::create_dir(root.join(&base))?;
        fs::write(
            root.join(&base).join("deckium"),
            r#"#!/bin/sh
case "$1" in
--version) echo 'Deckium 99.1.0' ;;
--check) test "$2" = 'my layout' ;;
--probe) test "$2" = 'my layout' && test -e "$0.ok" ;;
*) exit 1 ;;
esac
"#,
        )?;
        let tgz = Command::new("tar")
            .current_dir(root)
            .args(["-czf", "-", &base])
            .output()?;
        assert!(tgz.status.success());
        let release = Release {
            version: v.into(),
            notes: String::new(),
            digest: hex::encode(ring::digest::digest(&ring::digest::SHA256, &tgz.stdout)),
        };
        let layout = Some(Path::new("my layout"));
        save(&root.join("current"), b"1.0.0")?;
        assert!(unpack(root, &release, layout, b"tampered").is_err());
        assert!(!root.join(v).exists());
        assert!(unpack(root, &release, None, &tgz.stdout).is_err());
        unpack(root, &release, layout, &tgz.stdout)?;
        assert!(activate(root, v, layout).is_err());
        assert_eq!(fs::read_to_string(root.join("current"))?, "1.0.0");
        fs::write(root.join(format!("{v}.ok")), b"1")?;
        activate(root, v, layout)?;
        assert_eq!(fs::read_to_string(root.join("current"))?, v);
        Ok(())
    }
}
