// SPDX-License-Identifier: MPL-2.0
use anyhow::{Context, Result, ensure};
use std::{env, fs, path::Path, process::Command};

const MARK: &str = "# Managed by Deckium\n";

fn systemctl(args: &[&str]) -> Result<()> {
    ensure!(
        Command::new("systemctl")
            .arg("--user")
            .args(args)
            .status()?
            .success(),
        "systemctl --user {} failed",
        args.join(" ")
    );
    Ok(())
}

fn quote(path: &Path) -> Result<String> {
    let path = path.to_str().context("Expected UTF-8 path")?;
    ensure!(!path.chars().any(char::is_control), "Invalid path");
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
    ))
}

pub fn configure(op: &str, layout: Option<&Path>) -> Result<()> {
    let home = env::var_os("HOME").context("Missing HOME")?;
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| Path::new(&home).join(".config"));
    let unit = config.join("systemd/user/deckium.service");
    if unit.try_exists()? {
        ensure!(
            fs::read_to_string(&unit)?.starts_with(MARK),
            "Preserving existing custom unit at {}",
            unit.display()
        );
    }
    if op == "disable" && layout.is_none() {
        ensure!(unit.exists(), "Deckium startup is not configured");
        systemctl(&["disable", "--now", "deckium.service"])?;
        fs::remove_file(unit)?;
        return systemctl(&["daemon-reload"]);
    }
    ensure!(
        op == "enable",
        "Use --autostart enable [panels.json] or --autostart disable"
    );
    let mut launch = quote(&env::current_exe()?)?;
    if let Some(path) = layout {
        crate::renderer::Renderer::new(&crate::config::load(Some(path))?)?;
        launch.push(' ');
        launch.push_str(&quote(&path.canonicalize()?)?);
    }
    let body = format!(
        "{MARK}[Unit]
Description=Deckium Stream Deck Neo controller
PartOf=graphical-session.target
After=graphical-session-pre.target

[Service]
ExecStart={launch}
Restart=on-failure
RestartSec=10s
# Leave applications launched by deck buttons running on restart.
KillMode=process

[Install]
WantedBy=graphical-session.target
"
    );
    crate::plugins::catalog::save(&unit, body.as_bytes())?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "deckium.service"])?;
    systemctl(&["restart", "deckium.service"])
}
