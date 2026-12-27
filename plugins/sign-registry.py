#!/usr/bin/env python3
"""Build a signed local registry from reviewed package directories."""
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

project = Path(__file__).resolve().parents[1]
registry = project / "registry"
key = Path.home() / ".config/deckium/registry-signing.pem"
public = project / "src/plugins/registry.pub"
raw = subprocess.check_output(["openssl", "pkey", "-in", key, "-pubout", "-outform", "DER"])
if raw[:-32] != bytes.fromhex("302a300506032b6570032100") or raw[-32:] != public.read_bytes():
    raise SystemExit("Expected the Ed25519 key matching Deckium's pinned public key")

packages = []
for manifest in sorted(registry.glob("*/manifest.json")):
    folder = manifest.parent
    meta = json.loads(manifest.read_text())
    if meta["id"] != folder.name:
        raise SystemExit(f"Wrong plugin ID in {manifest}")
    packages.append(dict(manifest=meta, sha256=hashlib.sha256((folder / "main.rhai").read_bytes()).hexdigest()))

with tempfile.TemporaryDirectory(dir=registry) as tmp:
    index = Path(tmp) / "registry.json"
    index.write_text(json.dumps(dict(schema=1, packages=packages), indent=2, ensure_ascii=False) + "\n")
    signature = subprocess.check_output(["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", index])
    (registry / "registry.sig").write_bytes(signature)
    index.replace(registry / index.name)
