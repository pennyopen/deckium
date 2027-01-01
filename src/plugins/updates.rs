// SPDX-License-Identifier: MPL-2.0
use super::{Dashboard, Plugin, Tile};
use crate::update::{Release, Updates, VERSION};

struct Panel {
    updates: Updates,
    confirm: Option<Release>,
    notes: Option<Vec<String>>,
    page: usize,
}

pub(super) fn panel(updates: Updates) -> Box<dyn Plugin> {
    Box::new(Panel {
        updates,
        confirm: None,
        notes: None,
        page: 0,
    })
}

fn key(label: &str, value: &str, accent: [u8; 3]) -> Option<Tile> {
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

const BLUE: [u8; 3] = [95, 195, 255];
const GREEN: [u8; 3] = [90, 225, 171];
const GOLD: [u8; 3] = [250, 188, 90];

impl Plugin for Panel {
    fn dashboard(&mut self) -> Dashboard {
        if let Some(notes) = &self.notes {
            let mut d = Dashboard::message(
                &format!("Notes · {} / {}", self.page + 1, notes.len()),
                &notes[self.page],
            );
            if self.page > 0 {
                d.keys[4] = key("Previous", "←", BLUE);
            }
            if self.page + 1 < notes.len() {
                d.keys[5] = key("Next", "→", BLUE);
            }
            d.keys[7] = key("Back", "←", BLUE);
            return d;
        }
        if let Some(r) = &self.confirm {
            let mut d = Dashboard::message(
                &format!("Install v{}?", r.version),
                "User install · Restarts Deckium",
            );
            d.keys[4] = key("Cancel", "×", GOLD);
            d.keys[7] = key("Confirm", "✓", GREEN);
            return d;
        }
        let s = self.updates.state.lock().unwrap();
        let mut d = Dashboard::message(
            "Deckium updates",
            if s.message.is_empty() {
                "Touch either side to exit"
            } else {
                &s.message
            },
        );
        d.keys[0] = key("Installed", VERSION, BLUE);
        if !s.busy {
            d.keys[4] = key("Check", "↻", BLUE);
        }
        if let Some(r) = &s.release {
            d.keys[1] = key("Latest", &r.version, if r.newer() { GREEN } else { BLUE });
            if !s.busy {
                d.keys[5] = key("Notes", "≡", BLUE);
                if r.newer() {
                    d.keys[6] = key("Install", "↓", GREEN);
                }
            }
        }
        d
    }

    fn press(&mut self, k: usize) {
        if let Some(notes) = &self.notes {
            match k {
                4 => self.page = self.page.saturating_sub(1),
                5 => self.page = (self.page + 1).min(notes.len() - 1),
                7 => self.notes = None,
                _ => (),
            }
        } else if self.confirm.is_some() {
            match k {
                4 => self.confirm = None,
                7 => self.updates.run(self.confirm.take()),
                _ => (),
            }
        } else if k == 4 {
            self.updates.run(None);
        } else if let Some(r) = &self.updates.state.lock().unwrap().release {
            if k == 6 && r.newer() {
                self.confirm = Some(r.clone());
            }
            if k == 5 {
                let mut lines = vec![String::new()];
                for c in r.notes.chars() {
                    if lines.last().unwrap().chars().count() >= 28 {
                        lines.push(String::new());
                    }
                    lines.last_mut().unwrap().push(c);
                }
                self.notes = Some(lines);
                self.page = 0;
            }
        }
    }
}

#[test]
fn confirmation_can_be_cancelled_without_downloading() {
    let updates = Updates::default();
    updates.state.lock().unwrap().release = Some(
        serde_json::from_value(serde_json::json!({
            "version":"99.0.0", "notes":"An update for the Stream Deck Neo", "digest":""
        }))
        .unwrap(),
    );
    let mut screen = panel(updates.clone());
    screen.press(5);
    assert!(screen.dashboard().heading.contains("1 / 2"));
    screen.press(7);
    screen.press(6);
    assert_eq!(
        screen.dashboard().keys[7].as_ref().unwrap().label,
        "Confirm"
    );
    screen.press(4);
    assert!(!updates.state.lock().unwrap().busy);
    assert_eq!(
        screen.dashboard().keys[6].as_ref().unwrap().label,
        "Install"
    );
}
