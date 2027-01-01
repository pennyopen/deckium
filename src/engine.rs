// SPDX-License-Identifier: MPL-2.0
use crate::{
    action::Action,
    config::{KEYS, Panel},
};
use elgato_streamdeck::DeviceStateUpdate as Event;

#[derive(PartialEq, Clone, Copy)]
pub enum Overlay {
    Plugins,
    Updates,
}

#[derive(Default, Clone, Copy)]
pub struct State {
    pub status: crate::media::Status,
    pub lyrics: bool,
    pub video: Option<crate::jellyfin::Controls>,
    pub overlay: Option<Overlay>,
    pub available: bool,
    pub page: usize,
    pub held: [bool; KEYS],
    pub loading: [Option<usize>; KEYS],
}

impl State {
    pub fn update<'a>(&mut self, event: Event, panels: &'a [Panel]) -> Option<&'a Action> {
        let forward = match event {
            Event::TouchPointDown(0) => false,
            Event::TouchPointDown(1) => true,
            Event::ButtonUp(key) => {
                *self.held.get_mut(key as usize)? = false;
                return None;
            }
            Event::ButtonDown(key) => {
                let key = key as usize;
                if std::mem::replace(self.held.get_mut(key)?, true) {
                    return None;
                }
                if self.overlay.is_some() {
                    return None;
                }
                let button = panels[self.page]
                    .buttons
                    .iter()
                    .find(|b| b.position == key)?;
                let action = if self.status != crate::media::Status::Idle {
                    &button.action
                } else {
                    button.idle.as_ref().unwrap_or(&button.action)
                };
                match action {
                    Action::Blank {} => return None,
                    Action::ToggleLyrics {} if self.video.is_some() => return Some(action),
                    Action::ToggleLyrics {} => {
                        self.lyrics = !self.lyrics;
                        return None;
                    }
                    Action::OpenPlugins {} => {
                        self.overlay = Some(Overlay::Plugins);
                        return None;
                    }
                    Action::OpenUpdates {} => {
                        self.overlay = Some(Overlay::Updates);
                        return None;
                    }
                    Action::OpenSystem {} => {
                        if let Some(index) = panels.iter().position(|p| p.name == "System") {
                            self.page = index;
                        }
                        return None;
                    }
                    Action::NextPanel {} => true,
                    Action::PreviousPanel {} => false,
                    action => return Some(action),
                }
            }
            _ => return None,
        };
        if self.overlay.is_some() {
            self.overlay = None;
            return None;
        }
        let count = panels.len();
        self.page = (self.page + if forward { 1 } else { count - 1 }) % count;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    #[test]
    fn manager_captures_keys_and_returns_to_home() {
        let panels = config::load(None).unwrap();
        for side in [0, 1] {
            let mut state = State::default();
            assert!(state.update(Event::ButtonDown(6), &panels).is_none());
            assert!(state.overlay.is_some());
            assert!(state.update(Event::ButtonDown(1), &panels).is_none());
            state.update(Event::ButtonDown(7), &panels);
            state.update(Event::TouchPointDown(side), &panels);
            assert!(!state.overlay.is_some());
            assert_eq!(state.page, 0);
            assert!(state.update(Event::ButtonDown(1), &panels).is_none());
            state.update(Event::ButtonUp(1), &panels);
            assert!(state.update(Event::ButtonDown(1), &panels).is_some());
        }
    }

    #[test]
    fn wraps_and_ignores_duplicate_presses_across_pages() {
        let panels = config::load(None).unwrap();
        let mut state = State::default();
        state.update(Event::TouchPointDown(0), &panels);
        assert_eq!(panels[state.page].name, "Media");
        state.update(Event::ButtonDown(3), &panels);
        state.update(Event::ButtonDown(3), &panels);
        state.update(Event::ButtonUp(3), &panels);
        assert!(state.lyrics);
        assert!(state.update(Event::ButtonDown(7), &panels).is_none());
        state.update(Event::ButtonUp(7), &panels);
        assert_eq!(panels[state.page].name, "Media");
        state.update(Event::TouchPointDown(1), &panels);
        assert_eq!(state.page, 0);
        assert!(state.lyrics);
        state.update(Event::ButtonDown(7), &panels);
        state.update(Event::ButtonDown(7), &panels);
        assert_eq!(state.page, 1);
        state.update(Event::TouchPointDown(0), &panels);
        state.update(Event::ButtonUp(7), &panels);
        assert!(matches!(
            state.update(Event::ButtonDown(1), &panels),
            Some(Action::LaunchApplication { .. })
        ));
        state.update(Event::TouchPointDown(1), &panels);
        assert_eq!(state.page, 1);
        assert!(state.update(Event::ButtonDown(1), &panels).is_none());
        assert!(state.update(Event::ButtonUp(1), &panels).is_none());
        assert!(!state.held[1]);
        assert!(state.update(Event::ButtonDown(255), &panels).is_none());
    }
}
