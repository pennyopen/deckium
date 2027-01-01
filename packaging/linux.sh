#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Package the native release build on an Ubuntu runner.
set -euo pipefail

version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "deck-controller") | .version')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Expected a stable Cargo version" >&2; exit 1; }
arch=$(dpkg --print-architecture)
case "$arch" in
  amd64) cpu=x86_64 ;;
  arm64) cpu=aarch64 ;;
  *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
esac
out=dist
name="deckium-$version-linux-$cpu"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$out" "$tmp/$name"
install -m755 target/release/deck-controller "$tmp/$name/deckium"
strip --strip-unneeded "$tmp/$name/deckium"
python3 packaging/notices.py > "$tmp/THIRD-PARTY-NOTICES.txt"
docs=(README.md assets/panels.json LICENSE assets/font-LICENSE assets/icons/copilot-LICENSE
      "$tmp/THIRD-PARTY-NOTICES.txt")
install -m644 "${docs[@]}" packaging/70-deckium.rules "$tmp/$name/"
install -m644 plugins/LICENSE "$tmp/$name/plugins-LICENSE"
[[ "$(DECKIUM_DIRECT=1 "$tmp/$name/deckium" --version)" == "Deckium $version" ]]
"$tmp/$name/deckium" --check
"$tmp/$name/deckium" --check "$tmp/$name/panels.json"
tar -C "$tmp" -czf "$out/$name.tar.gz" "$name"

pkg="$tmp/pkg"
mkdir -p "$pkg/DEBIAN" "$pkg/usr/share/doc/deckium"
install -Dm755 "$tmp/$name/deckium" "$pkg/usr/bin/deckium"
install -Dm644 packaging/70-deckium.rules "$pkg/lib/udev/rules.d/70-deckium.rules"
install -m644 "${docs[@]}" "$tmp/$name/plugins-LICENSE" "$pkg/usr/share/doc/deckium/"
install -m644 LICENSE "$pkg/usr/share/doc/deckium/copyright"
cat > "$pkg/DEBIAN/control" <<CONTROL
Package: deckium
Version: $version
Architecture: $arch
Maintainer: Deckium contributors <pennyopen@users.noreply.github.com>
Section: utils
Priority: optional
Depends: libc6 (>= 2.35), libgcc-s1, libdbus-1-3, libudev1, curl, ca-certificates
Recommends: xdg-utils, ffmpeg
Suggests: python3-gi, gir1.2-atspi-2.0
Homepage: https://github.com/pennyopen/deckium
Description: Linux controller for the Elgato Stream Deck Neo
 Configurable panels, media controls, and app-aware plugins.
CONTROL
deb="$out/deckium_${version}_${arch}.deb"
dpkg-deb --root-owner-group --build "$pkg" "$deb"
dpkg-deb --extract "$deb" "$tmp/check"
"$tmp/check/usr/bin/deckium" --check
if [[ -n ${GITHUB_OUTPUT:-} ]]; then
  echo "version=$version" >> "$GITHUB_OUTPUT"
fi
