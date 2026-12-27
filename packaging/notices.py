# SPDX-License-Identifier: MPL-2.0
"""Collect notices from the exact Cargo sources for this Linux build."""
import json
from pathlib import Path
import subprocess


def output(*args):
    return subprocess.check_output(args, text=True).strip()


target = output("rustc", "-vV").split("host: ")[1].splitlines()[0]
metadata = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1",
                             "--filter-platform", target))
packages = sorted((p for p in metadata["packages"] if p["source"]),
                  key=lambda p: (p["name"], p["version"]))
print("Deckium source (MPL-2.0)")
print("https://github.com/pennyopen/deckium/tree/" + output("git", "rev-parse", "HEAD"))
print("\nRust dependencies, including build tools")
print("Each link downloads the corresponding source from crates.io.")
print("See also font-LICENSE and copilot-LICENSE for embedded assets.\n")

# Group identical texts while keeping every distinct copyright notice.
notices = {}
for package in packages:
    name, version = package["name"], package["version"]
    if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
        raise SystemExit(f"Review source URL for {name} before publishing")
    ident = f"{name} {version}"
    print(f"{ident} ({package['license']})")
    print(f"https://crates.io/api/v1/crates/{name}/{version}/download")
    root = Path(package["manifest_path"]).parent
    files = sorted(p for p in root.iterdir() if p.is_file() and p.name.lower().startswith(
        ("license", "licence", "copyright", "copying", "notice", "unlicense")))
    if not files:
        # Some dual-licensed crates omit the license files from their archives.
        if "Apache-2.0" not in (package["license"] or "").split(" OR "):
            raise SystemExit(f"Review missing license text for {ident}")
        files = [Path(__file__).with_name("Apache-2.0.txt")]
    for path in files:
        text = path.read_text(encoding="utf-8").strip()
        notices.setdefault(text, []).append(f"{ident} — {path.name}")

for text, sources in notices.items():
    print("\n" + "=" * 72)
    print("\n".join(sources))
    print("\n" + text)
