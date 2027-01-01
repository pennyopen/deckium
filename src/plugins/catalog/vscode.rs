// SPDX-License-Identifier: MPL-2.0
//! The editor integration is shipped with Deckium. No downloaded package
//! supplies an extension, CLI arguments, or code for the installer.
use super::*;
use std::process::Command;

const SCRIPT: &str = include_str!("../../../plugins/vscode/main.rhai");
const JS: &str = include_str!("../../../plugins/vscode/extension.js");
const META: &str = include_str!("../../../plugins/vscode/package.json");
const ID: &str = "deckium.deckium";

pub(super) fn package() -> Package {
    Package {
        manifest: serde_json::from_str(include_str!("../../../plugins/vscode/manifest.json"))
            .expect("bundled VS Code manifest"),
        source: SCRIPT.into(),
        receipt: None,
        managed_extension: None,
    }
}

fn code(args: &[&str]) -> Result<String> {
    let output = Command::new("code")
        .args(args)
        .output()
        .context("Cannot launch code CLI")?;
    if !output.status.success() {
        eprintln!("code: {}", String::from_utf8_lossy(&output.stderr));
        anyhow::bail!("VS Code extension command failed");
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

fn installed() -> Result<Option<PathBuf>> {
    if !code(&["--list-extensions"])?.lines().any(|id| id == ID) {
        return Ok(None);
    }
    let dir = PathBuf::from(code(&["--locate-extension", ID])?);
    ensure!(
        dir.is_absolute() && dir.is_dir(),
        "Cannot locate Deckium extension"
    );
    Ok(Some(dir))
}

fn matches(dir: &Path) -> bool {
    text(&dir.join("extension.js")).is_ok_and(|js| js == JS)
        && text(&dir.join("package.json")).is_ok_and(|meta| {
            let Ok(mut actual) =
                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&meta)
            else {
                return false;
            };
            actual.remove("__metadata");
            actual == serde_json::from_str(META).expect("bundled extension manifest")
        })
}

pub(super) fn install(root: &Path) -> Result<()> {
    let mut pkg = package();
    let path = pkg.installed_path(root);
    ensure!(!path.exists(), "Already installed");
    pkg.validate()?;
    runtime::Runtime::new(root, &pkg)?.frame(None)?;
    fs::create_dir_all(root.join("data/vscode"))?;
    if let Some(dir) = installed()? {
        ensure!(matches(&dir), "Different Deckium extension installed");
    } else {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        fs::write(dir.join("extension.js"), JS)?;
        fs::write(dir.join("package.json"), META)?;
        let status = Command::new("python3")
            .args([
                "-I",
                "-c",
                include_str!("../../../plugins/vscode/package.py"),
            ])
            .arg(dir)
            .status()
            .context("Cannot launch python3")?;
        ensure!(status.success(), "Cannot package extension");
        let vsix = dir.join("deckium.vsix");
        code(&[
            "--install-extension",
            vsix.to_str().context("Invalid VSIX path")?,
        ])?;
        let location = installed()?.context("Extension installation failed")?;
        ensure!(matches(&location), "Extension verification failed");
        pkg.managed_extension = Some(location);
    }
    if let Err(err) = save(&path, &serde_json::to_vec(&pkg)?) {
        remove(&pkg)?;
        return Err(err);
    }
    Ok(())
}

pub(super) fn remove(pkg: &Package) -> Result<()> {
    if let Some(dir) = &pkg.managed_extension
        && matches(dir)
        && installed()?.as_ref() == Some(dir)
    {
        code(&["--uninstall-extension", ID])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn editor_panels_follow_session_and_debug_transitions() -> Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("data/vscode");
        let mut rt = runtime::Runtime::new(root.path(), &package())?;
        assert!(rt.frame(None)?.keys.iter().all(Option::is_none));
        let mut data = json!({
            "session": "a".repeat(32), "workspace":"deckium", "branch":"main",
            "file":"● main.rs", "language":"rust", "git":true, "changes":5,
            "ahead":2, "behind":1, "errors":3, "warnings":4, "debugging":false,
            "debugName":"test", "hasPreview":true, "preview":true, "terminal":true, "tools":"Cargo"
        });
        let publish =
            |d: &serde_json::Value| save(&dir.join("editor.json"), &serde_json::to_vec(d)?);
        publish(&data)?;
        rt.activate();
        let home = rt.frame(Some(0))?;
        assert!(!dir.join("command").exists());
        assert_eq!(home.heading, "deckium · main");
        assert_eq!(home.keys[5].as_ref().unwrap().value, "3 / 4");
        assert!(home.keys[3].as_ref().unwrap().selected);
        let check = |cmd: &str| -> Result<()> {
            assert_eq!(
                text(&dir.join("command"))?,
                format!("{}:{cmd}", "a".repeat(32))
            );
            fs::remove_file(dir.join("command"))?;
            Ok(())
        };
        rt.frame(Some(1))?;
        check("next")?;
        assert_eq!(rt.frame(Some(4))?.keys[5].as_ref().unwrap().value, "↑ 2");
        rt.frame(Some(5))?;
        check("push")?;
        rt.frame(Some(7))?;
        assert!(rt.frame(Some(7))?.keys[6].as_ref().unwrap().selected);
        rt.frame(Some(6))?;
        check("preview")?;
        rt.frame(Some(7))?;
        assert_eq!(rt.frame(Some(6))?.keys[3].as_ref().unwrap().label, "Clippy");
        rt.frame(Some(3))?;
        check("lint")?;
        rt.frame(Some(4))?;
        check("debug")?;
        data["debugging"] = json!(true);
        publish(&data)?;
        assert_eq!(rt.frame(Some(6))?.keys[6].as_ref().unwrap().label, "Stop");
        assert!(!dir.join("command").exists());
        rt.frame(Some(2))?;
        check("into")?;
        rt.frame(Some(7))?;
        assert_eq!(rt.frame(None)?.keys[0].as_ref().unwrap().label, "Prev tab");
        data["session"] = json!("b".repeat(32));
        data["debugging"] = json!(false);
        data["tools"] = json!("npm");
        publish(&data)?;
        rt.frame(Some(1))?;
        assert!(!dir.join("command").exists());
        assert_eq!(rt.frame(Some(6))?.keys[1].as_ref().unwrap().label, "Dev");
        Ok(())
    }
}
