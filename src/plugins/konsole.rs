//! Only named window actions are exposed. A plugin cannot choose a D-Bus
//! destination, send terminal input, or access session contents.
use anyhow::{Result, bail, ensure};
use dbus::blocking::{Connection, stdintf::org_freedesktop_dbus::Properties};
use serde::Deserialize;
use std::time::Duration;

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

const TIMEOUT: Duration = Duration::from_millis(500);
const WINDOW: &str = "org.kde.KMainWindow";

fn windows(xml: &str) -> impl Iterator<Item = &str> {
    xml.split("<node name=\"")
        .skip(1)
        .filter_map(|s| s.split_once('"').map(|(name, _)| name))
        .filter(|name| {
            name.strip_prefix("MainWindow_")
                .is_some_and(|id| id.parse::<u32>().is_ok())
        })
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
        let bus = conn.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
        let (names,): (Vec<String>,) = bus.method_call("org.freedesktop.DBus", "ListNames", ())?;
        for service in names.iter().filter(|s| {
            s.strip_prefix("org.kde.konsole-")
                .is_some_and(|id| id.parse::<u32>().is_ok())
        }) {
            let app = conn.with_proxy(service.as_str(), "/konsole", TIMEOUT);
            let Ok((xml,)): Result<(String,), _> =
                app.method_call("org.freedesktop.DBus.Introspectable", "Introspect", ())
            else {
                continue;
            };
            for window in windows(&xml) {
                let proxy =
                    conn.with_proxy(service.as_str(), format!("/konsole/{window}"), TIMEOUT);
                if !proxy
                    .get::<bool>("org.qtproject.Qt.QWidget", "isActiveWindow")
                    .unwrap_or(false)
                {
                    continue;
                }
                let (ok,): (bool,) = proxy.method_call(WINDOW, "activateAction", (self.name(),))?;
                ensure!(ok, "Konsole action unavailable");
                return Ok(());
            }
        }
        bail!("No active Konsole window")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_konsole_windows_and_named_controls() {
        let xml = r#"<node><node name="MainWindow_2"/><node name="actions"/><node name="MainWindow_1/other"/><node name="MainWindow_10"/></node>"#;
        assert_eq!(
            windows(xml).collect::<Vec<_>>(),
            ["MainWindow_2", "MainWindow_10"]
        );
        for name in ["close-session", "paste", "runCommand", "new-tab"] {
            assert!(serde_json::from_value::<Action>(name.into()).is_err());
        }
    }
}
