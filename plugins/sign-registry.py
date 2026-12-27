#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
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

# Each catalog inherits earlier packages while leaving older clients a compatible index.
packages = {}
for api, directory in [(1, registry), (2, registry / "v2"), (3, registry / "v3")]:
    for manifest in sorted(directory.glob("*/manifest.json")):
        folder = manifest.parent
        meta = json.loads(manifest.read_text())
        if meta["id"] != folder.name or meta["api"] != api:
            raise SystemExit(f"Wrong plugin ID or API in {manifest}")
        digest = hashlib.sha256((folder / "main.rhai").read_bytes()).hexdigest()
        packages[meta["id"]] = dict(manifest=meta, sha256=digest)

    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        index = Path(tmp) / "registry.json"
        catalog = dict(schema=1, packages=list(packages.values()))
        index.write_text(json.dumps(catalog, indent=2, ensure_ascii=False) + "\n")
        signature = subprocess.check_output([
            "openssl", "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", index
        ])
        (directory / "registry.sig").write_bytes(signature)
        index.replace(directory / index.name)
