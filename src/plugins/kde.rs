// SPDX-License-Identifier: MPL-2.0
//! Find the active KDE window at dispatch time, including in multi-window processes.
use anyhow::{Result, bail};
use dbus::blocking::{Connection, Proxy, stdintf::org_freedesktop_dbus::Properties};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_millis(500);
pub(super) enum App {
    Konsole,
    Dolphin,
}

fn windows<'a>(xml: &'a str, prefix: &str) -> impl Iterator<Item = &'a str> {
    xml.split("<node name=\"")
        .skip(1)
        .filter_map(|s| s.split_once('"').map(|(name, _)| name))
        .filter(move |name| {
            name.strip_prefix(prefix)
                .is_some_and(|id| id.parse::<u32>().is_ok())
        })
}

pub(super) fn active(conn: &Connection, app: App) -> Result<Proxy<'static, &Connection>> {
    let (service_prefix, path, window_prefix) = match app {
        App::Konsole => ("org.kde.konsole-", "/konsole", "MainWindow_"),
        App::Dolphin => ("org.kde.dolphin-", "/dolphin", "Dolphin_"),
    };
    let bus = conn.with_proxy("org.freedesktop.DBus", "/org/freedesktop/DBus", TIMEOUT);
    let (names,): (Vec<String>,) = bus.method_call("org.freedesktop.DBus", "ListNames", ())?;
    for service in names.iter().filter(|s| {
        s.strip_prefix(service_prefix)
            .is_some_and(|id| id.parse::<u32>().is_ok())
    }) {
        let app = conn.with_proxy(service.as_str(), path, TIMEOUT);
        let Ok((xml,)): Result<(String,), _> =
            app.method_call("org.freedesktop.DBus.Introspectable", "Introspect", ())
        else {
            continue;
        };
        for window in windows(&xml, window_prefix) {
            let proxy = conn.with_proxy(service.clone(), format!("{path}/{window}"), TIMEOUT);
            if !proxy
                .get::<bool>("org.qtproject.Qt.QWidget", "isActiveWindow")
                .unwrap_or(false)
            {
                continue;
            }
            return Ok(proxy);
        }
    }
    bail!("No active window for {path}")
}

pub(super) fn open_folder(path: &std::path::Path) -> Result<()> {
    let url =
        reqwest::Url::from_file_path(path).map_err(|_| anyhow::anyhow!("Invalid folder path"))?;
    let conn = Connection::new_session()?;
    let window = active(&conn, App::Dolphin)?;
    let (): () = window.method_call(
        "org.kde.dolphin.MainWindow",
        "openDirectories",
        (vec![url.as_str()], false),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_top_level_application_windows() {
        let xml = r#"<node><node name="MainWindow_2"/><node name="Dolphin_3"/><node name="MainWindow_1/other"/><node name="Dolphin_"/><node name="MainWindow_10"/></node>"#;
        assert_eq!(
            windows(xml, "MainWindow_").collect::<Vec<_>>(),
            ["MainWindow_2", "MainWindow_10"]
        );
        assert_eq!(windows(xml, "Dolphin_").collect::<Vec<_>>(), ["Dolphin_3"]);
    }
}
