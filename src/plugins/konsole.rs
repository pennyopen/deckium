// SPDX-License-Identifier: MPL-2.0
//! Only named window actions are exposed. A plugin cannot choose a D-Bus
//! destination, send terminal input, or access session contents.
use super::kde;
use anyhow::{Result, ensure};
use dbus::blocking::Connection;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    NewTab,
    PreviousTab,
    NextTab,
    SplitLeftRight,
    SplitTopBottom,
    NextPane,
    MaximizePane,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::NewTab => "new-tab",
            Self::PreviousTab => "previous-tab",
            Self::NextTab => "next-tab",
            Self::SplitLeftRight => "split-view-left-right",
            Self::SplitTopBottom => "split-view-top-bottom",
            Self::NextPane => "focus-view-next",
            Self::MaximizePane => "toggle-maximize-current-view",
        }
    }

    pub(super) fn run(self) -> Result<()> {
        let conn = Connection::new_session()?;
        let proxy = kde::active(&conn, kde::App::Konsole)?;
        let (ok,): (bool,) =
            proxy.method_call("org.kde.KMainWindow", "activateAction", (self.name(),))?;
        ensure!(ok, "Konsole action unavailable");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_controls() {
        for name in ["close-session", "paste", "runCommand", "new-tab"] {
            assert!(serde_json::from_value::<Action>(name.into()).is_err());
        }
    }
}
