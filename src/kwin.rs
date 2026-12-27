// SPDX-License-Identifier: MPL-2.0
//! Scope temporary KWin scripts to individual Deckium actions.
use anyhow::{Context, Result, ensure};
use dbus::blocking::Connection;
use std::{env, fs, io::Write, path::PathBuf, time::Duration};

const SERVICE: &str = "org.kde.KWin";
const SCRIPTING: &str = "org.kde.kwin.Scripting";
const TIMEOUT: Duration = Duration::from_secs(3);

pub struct Script {
    conn: Connection,
    name: String,
}

impl Script {
    pub fn background_sidra() -> Result<Self> {
        Self::load(include_bytes!("../assets/sidra-background.js"))
    }

    pub fn focus_browser() -> Result<Self> {
        let output = std::process::Command::new("xdg-settings")
            .args(["get", "default-web-browser"])
            .output()?;
        ensure!(output.status.success(), "Cannot determine default browser");
        let browser = std::str::from_utf8(&output.stdout)?
            .trim()
            .strip_suffix(".desktop")
            .filter(|id| !id.is_empty())
            .context("Missing browser desktop ID")?;
        let source = format!(
            "const browserId = {};\n{}",
            serde_json::to_string(&browser.to_lowercase())?,
            include_str!("../assets/focus-browser.js")
        );
        Self::load(source.as_bytes())
    }

    fn load(source: &[u8]) -> Result<Self> {
        let conn = Connection::new_session()?;
        let name = format!(
            "deckium-script-{}-{}",
            std::process::id(),
            conn.unique_name().replace('.', "-").trim_start_matches(':')
        );
        Self::named(source, conn, name)
    }

    fn named(source: &[u8], conn: Connection, name: String) -> Result<Self> {
        let path =
            PathBuf::from(env::var_os("XDG_RUNTIME_DIR").context("No session runtime directory")?)
                .join(format!("{name}.js"));
        let mut file = fs::File::create_new(&path)?;
        let result = (|| {
            file.write_all(source)?;
            let scripting = conn.with_proxy(SERVICE, "/Scripting", TIMEOUT);
            let (id,): (i32,) = scripting.method_call(
                SCRIPTING,
                "loadScript",
                (
                    path.to_str().context("Invalid runtime path")?,
                    name.as_str(),
                ),
            )?;
            ensure!(id >= 0, "KWin declined to load the script");
            let guard = Self { conn, name };
            let script = guard
                .conn
                .with_proxy(SERVICE, format!("/Scripting/Script{id}"), TIMEOUT);
            let (): () = script.method_call("org.kde.kwin.Script", "run", ())?;
            Ok(guard)
        })();
        let _ = fs::remove_file(path);
        result
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let scripting = self.conn.with_proxy(SERVICE, "/Scripting", TIMEOUT);
        let _: Result<(bool,), _> =
            scripting.method_call(SCRIPTING, "unloadScript", (self.name.as_str(),));
    }
}

pub fn watch_focus(
    mut report: impl FnMut([String; 3]) + Send + 'static,
    stop: std::sync::mpsc::Receiver<()>,
) -> Result<()> {
    use dbus::{
        channel::{MatchingReceiver, Sender},
        message::MatchRule,
    };
    let conn = Connection::new_session()?;
    let destination = conn.unique_name().to_string();
    let name = format!(
        "deckium-focus-{}",
        destination.trim_start_matches(':').replace('.', "-")
    );
    let source = format!(
        "const destination = {destination:?}, watcher = {name:?};\n{}",
        include_str!("../assets/watch-focus.js")
    );
    let rule = MatchRule::new_method_call()
        .with_path("/Deckium")
        .with_interface("org.deckium.Focus")
        .with_member("Changed");
    conn.start_receive(
        rule,
        Box::new(move |message, c| {
            if let Ok((class, instance, desktop)) = message.read3::<String, String, String>() {
                report([class, instance, desktop]);
            }
            let _ = c.send(message.method_return());
            true
        }),
    );
    let _guard = Script::named(source.as_bytes(), Connection::new_session()?, name)?;
    while matches!(stop.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
        conn.process(Duration::from_millis(250))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "requires a running Plasma session"]
    fn live_focus() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop, done) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            super::watch_focus(
                move |ids| {
                    let _ = tx.send(ids);
                },
                done,
            )
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(4));
        drop(stop);
        worker.join().unwrap().unwrap();
        assert!(result.unwrap().iter().any(|id| !id.is_empty()));
    }
}
