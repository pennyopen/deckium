// SPDX-License-Identifier: MPL-2.0
use crate::action::Action;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{fs, path::Path};

pub const KEYS: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    #[serde(default)]
    pub follow_focus: bool,
    pub name: String,
    pub buttons: Vec<Button>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Button {
    pub position: usize,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(deserialize_with = "color")]
    pub background: [u8; 3],
    pub action: Action,
    pub idle: Option<Action>,
}

fn color<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[u8; 3], D::Error> {
    let value = String::deserialize(d)?;
    let hex = value
        .strip_prefix('#')
        .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| serde::de::Error::custom("expected #RRGGBB"))?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16)
        .map_err(serde::de::Error::custom)?
        .to_be_bytes();
    Ok([r, g, b])
}

pub fn load(path: Option<&Path>) -> Result<Vec<Panel>> {
    match path {
        Some(path) => fs::read_to_string(path)
            .map_err(anyhow::Error::from)
            .and_then(|s| parse(&s))
            .with_context(|| format!("Loading {}", path.display())),
        None => parse(include_str!("../assets/panels.json")),
    }
}

fn parse(json: &str) -> Result<Vec<Panel>> {
    let panels: Vec<Panel> = serde_json::from_str(json)?;
    ensure!(!panels.is_empty(), "At least one panel is required");
    for panel in &panels {
        ensure!(!panel.name.trim().is_empty(), "Empty panel name");
        ensure!(
            !panel.follow_focus || panel.buttons.is_empty(),
            "A focus panel must leave all keys to plugins"
        );
        let mut used = [false; KEYS];
        for b in &panel.buttons {
            let key = b.position;
            ensure!(key < KEYS, "{} key {key} out of range", panel.name);
            ensure!(!used[key], "{} duplicate key {key}", panel.name);
            used[key] = true;
            ensure!(
                !b.label.trim().is_empty(),
                "{} key {key} needs a label",
                panel.name
            );
            if let Some(idle) = &b.idle {
                ensure!(
                    matches!(b.action, Action::Media { .. })
                        && matches!(
                            idle,
                            Action::OpenSidra {} | Action::SidraPlaylist { .. } | Action::Blank {}
                        ),
                    "{} key {key} has invalid idle action",
                    panel.name
                );
            }
            for action in std::iter::once(&b.action).chain(&b.idle) {
                if let Action::SidraPlaylist { url } = action {
                    ensure!(
                        url.starts_with("https://music.apple.com/")
                            && url.contains("/playlist/")
                            && !url.chars().any(|c| c.is_control() || c.is_whitespace()),
                        "{} key {key} requires an Apple Music playlist URL",
                        panel.name
                    );
                }
            }
            if let Action::LaunchApplication { command, args } = &b.action {
                ensure!(
                    !command.trim().is_empty()
                        && !command.contains('\0')
                        && !args.iter().any(|a| a.contains('\0')),
                    "{} key {key} has invalid command or arguments",
                    panel.name
                );
            }
        }
    }
    Ok(panels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_layouts_and_actions() {
        let defaults = include_str!("../assets/panels.json");
        assert!(parse("[]").is_err());
        assert!(
            parse(&defaults.replacen("\"Home\"", "\"Home\", \"follow_focus\":true", 1)).is_err()
        );
        assert_eq!(
            parse(defaults)
                .unwrap()
                .iter()
                .filter(|p| p.follow_focus)
                .count(),
            1
        );
        for (from, to) in [
            ("\"position\": 0", "\"position\": 8"),
            ("\"position\": 0", "\"position\": 1"),
            ("konsole", " "),
            ("launch_application", "unknown"),
            ("#253653", "#zzzzzz"),
            ("play_pause", "bad"),
        ] {
            assert!(parse(&defaults.replacen(from, to, 1)).is_err(), "{from}");
        }
    }
}
