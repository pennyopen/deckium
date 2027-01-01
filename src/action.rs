// SPDX-License-Identifier: MPL-2.0
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{process::Command, sync::mpsc, thread};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    LaunchApplication {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Media {
        control: Control,
    },
    OpenSidra {},
    SidraPlaylist {
        url: String,
    },
    Blank {},
    ToggleLyrics {},
    OpenPlugins {},
    OpenUpdates {},
    OpenSystem {},
    NextPanel {},
    PreviousPanel {},
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Control {
    Previous,
    PlayPause,
    Next,
}

pub enum ShortcutResult {
    Finished,
    PlaybackStarted,
}

pub enum Request {
    Transport(Control, Option<String>),
    Sidra {
        url: Option<String>,
        done: mpsc::Sender<ShortcutResult>,
    },
}

// Serialize media commands off the HID thread so rapid presses stay ordered.
pub fn media_worker() -> mpsc::SyncSender<Request> {
    let (tx, rx) = mpsc::sync_channel(16);
    thread::spawn(move || {
        for request in rx {
            let result = match request {
                Request::Transport(control, player) => media(control, player.as_deref(), bus),
                Request::Sidra { url, done } => {
                    let mut background = None;
                    let result = sidra(url.as_deref(), bus, || {
                        if url.is_some() {
                            match crate::kwin::Script::background_sidra() {
                                Ok(guard) => background = Some(guard),
                                Err(err) => eprintln!(
                                    "Background launch unavailable, opening Sidra normally: {err:#}"
                                ),
                            }
                        }
                        launch_sidra()
                    });
                    if let Some(guard) = background
                        && result.is_ok()
                    {
                        // Sidra can publish playback before showing its main
                        // window. Its splash transition waits up to 10 seconds.
                        thread::spawn(move || {
                            thread::sleep(std::time::Duration::from_secs(10));
                            drop(guard);
                        });
                    }
                    let _ = done.send(if result.is_ok() && url.is_some() {
                        ShortcutResult::PlaybackStarted
                    } else {
                        ShortcutResult::Finished
                    });
                    result
                }
            };
            if let Err(err) = result {
                eprintln!("Media control failed: {err:#}");
            }
        }
    });
    tx
}

pub fn launch(command: &str, args: &[String]) -> Result<()> {
    let mut child = Command::new(command)
        .args(args)
        .spawn()
        .with_context(|| format!("Launching {command}"))?;
    thread::spawn(move || match child.wait() {
        Ok(status) if status.success() => (),
        Ok(status) => eprintln!("Application exited with {status}"),
        Err(err) => eprintln!("Waiting for application: {err}"),
    });
    Ok(())
}

fn bus(args: &[&str]) -> Result<String> {
    let output = Command::new("busctl")
        .args(["--user", "--timeout=2s", "--no-pager", "--no-legend"])
        .args(args)
        .output()
        .context("Running busctl")?;
    ensure!(
        output.status.success(),
        "busctl: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8(output.stdout)?)
}

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
pub const SIDRA: &str = "org.mpris.MediaPlayer2.sidra";

fn launch_sidra() -> Result<()> {
    // Let Plasma start the desktop entry in its own session environment.
    for (program, args) in [
        ("kstart", &["--application", "sidra"][..]),
        ("gtk-launch", &["sidra"][..]),
    ] {
        let result = Command::new(program)
            .args(args)
            .env_remove("ELECTRON_RUN_AS_NODE")
            .env_remove("CHROME_DESKTOP")
            .env_remove("LD_LIBRARY_PATH")
            .status();
        match result {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => eprintln!("{program} exited with {status}"),
            Err(err) => eprintln!("Cannot run {program}: {err}"),
        }
    }
    anyhow::bail!("Could not launch sidra.desktop with kstart or gtk-launch")
}

fn sidra(
    url: Option<&str>,
    mut bus: impl FnMut(&[&str]) -> Result<String>,
    launch: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let ready = ["get-property", SIDRA, PATH, PLAYER, "PlaybackStatus"];
    if bus(&ready).is_err() {
        launch()?;
        // A successful launcher exit only means the request was accepted.
        // Wait for Sidra's actual MPRIS endpoint, including on logo presses.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
        while let Err(error) = bus(&ready) {
            if std::time::Instant::now() >= deadline {
                return Err(error).context("Sidra did not become ready within 45 seconds");
            }
            thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    if let Some(url) = url {
        // OpenUri has no shuffle argument. MusicKit may reset the setting
        // while replacing its queue, particularly when Sidra has just started.
        let shuffle = ["set-property", SIDRA, PATH, PLAYER, "Shuffle", "b", "true"];
        if let Err(err) = bus(&shuffle) {
            eprintln!("Could not enable Sidra shuffle: {err:#}");
        }
        bus(&["call", SIDRA, PATH, PLAYER, "OpenUri", "s", url])?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
        while std::time::Instant::now() < deadline {
            if bus(&ready)?.trim() == "s \"Playing\"" {
                if bus(&["get-property", SIDRA, PATH, PLAYER, "Shuffle"])?.trim() != "b true" {
                    bus(&shuffle)?;
                }
                return Ok(());
            }
            thread::sleep(std::time::Duration::from_millis(250));
        }
        anyhow::bail!("Sidra has not reported playback after opening the playlist");
    } else {
        bus(&["call", SIDRA, PATH, "org.mpris.MediaPlayer2", "Raise"])?;
    }
    Ok(())
}

fn media(
    control: Control,
    selected: Option<&str>,
    mut bus: impl FnMut(&[&str]) -> Result<String>,
) -> Result<()> {
    let names;
    let player = if let Some(name) = selected {
        name
    } else {
        names = bus(&["list", "--acquired"])?;
        let mut players = names
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
            .peekable();
        let first = *players.peek().context("No MPRIS player available")?;
        players
            .find(|name| {
                bus(&["get-property", name, PATH, PLAYER, "PlaybackStatus"])
                    .is_ok_and(|s| s.trim() == "s \"Playing\"")
            })
            .unwrap_or(first)
    };
    let method = match control {
        Control::Previous => "Previous",
        Control::PlayPause => "PlayPause",
        Control::Next => "Next",
    };
    bus(&["call", player, PATH, PLAYER, method])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_only_raises_or_launches_sidra() {
        let mut raised = false;
        sidra(
            None,
            |args| {
                match args {
                    ["get-property", SIDRA, PATH, PLAYER, "PlaybackStatus"] => (),
                    ["call", SIDRA, PATH, "org.mpris.MediaPlayer2", "Raise"] => raised = true,
                    _ => panic!("Unexpected command {args:?}"),
                }
                Ok(String::new())
            },
            || panic!("already running"),
        )
        .unwrap();
        assert!(raised);
        let started = std::cell::Cell::new(false);
        raised = false;
        sidra(
            None,
            |args| {
                if !started.get() {
                    anyhow::bail!("not running");
                }
                match args {
                    ["get-property", SIDRA, PATH, PLAYER, "PlaybackStatus"] => (),
                    ["call", SIDRA, PATH, "org.mpris.MediaPlayer2", "Raise"] => raised = true,
                    _ => panic!("Unexpected command {args:?}"),
                }
                Ok(String::new())
            },
            || {
                started.set(true);
                Ok(())
            },
        )
        .unwrap();
        assert!(started.get() && raised);
    }

    #[test]
    fn playlist_waits_for_sidra_and_restores_shuffle_after_queue_reset() {
        let mut started = false;
        let mut statuses = ["offline", "Stopped", "Playing"].into_iter();
        let mut sequence = vec![];
        sidra(
            Some("https://music.apple.com/lv/playlist/katru-dienu/pl.u-11zBJyatN02BPG8"),
            |args| {
                match args {
                    ["get-property", SIDRA, PATH, PLAYER, "PlaybackStatus"] => {
                        let status = statuses.next().unwrap();
                        if status == "offline" {
                            anyhow::bail!("not running");
                        }
                        return Ok(format!("s {status:?}"));
                    }
                    ["set-property", SIDRA, PATH, PLAYER, "Shuffle", "b", "true"] => {
                        sequence.push("shuffle")
                    }
                    [
                        "call",
                        SIDRA,
                        PATH,
                        PLAYER,
                        "OpenUri",
                        "s",
                        "https://music.apple.com/lv/playlist/katru-dienu/pl.u-11zBJyatN02BPG8",
                    ] => sequence.push("play"),
                    ["get-property", SIDRA, PATH, PLAYER, "Shuffle"] => return Ok("b false".into()),
                    _ => panic!("Unexpected command {args:?}"),
                }
                Ok(String::new())
            },
            || {
                started = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(started);
        assert_eq!(sequence, ["shuffle", "play", "shuffle"]);
    }

    #[test]
    fn prefers_playing_player_and_handles_empty_bus() {
        let mut called = false;
        media(Control::PlayPause, None, |args| match args {
            ["list", "--acquired"] => Ok(
                "org.example.Other 1\norg.mpris.MediaPlayer2.a 2\norg.mpris.MediaPlayer2.b 3"
                    .into(),
            ),
            ["get-property", name, ..] if name.ends_with(".a") => Ok("s \"Paused\"".into()),
            ["get-property", ..] => Ok("s \"Playing\"\n".into()),
            [
                "call",
                "org.mpris.MediaPlayer2.b",
                "/org/mpris/MediaPlayer2",
                "org.mpris.MediaPlayer2.Player",
                "PlayPause",
            ] => {
                called = true;
                Ok(String::new())
            }
            _ => panic!("Unexpected request {args:?}"),
        })
        .unwrap();
        assert!(called);
        assert!(media(Control::Next, None, |_| Ok(String::new())).is_err());
    }
}
