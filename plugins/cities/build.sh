#!/usr/bin/env bash
# Build against the installed game's own Mono reference assemblies.
set -euo pipefail
cd "$(dirname "$0")/../.."
steam=${STEAM_LIBRARY:-/data/SteamLibrary}
managed="$steam/steamapps/common/Cities Skylines II/Cities2_Data/Managed"
data="${DECKIUM_CITIES_DATA:-$steam/steamapps/compatdata/949230/pfx/drive_c/users/steamuser/AppData/LocalLow/Colossal Order/Cities Skylines II}"
link_companion() {
    local bridge="$data/ModsData/Deckium"
    local link="${XDG_DATA_HOME:-$HOME/.local/share}/deckium/data/cities"
    test -d "$data" || { echo "Missing Cities user directory: $data" >&2; exit 1; }
    mkdir -p "$bridge" "$(dirname "$link")"
    if [[ ! "$bridge" -ef "$link" ]]; then
        ln -sT "$(realpath "$bridge")" "$link"
    fi
    echo "Linked $link to $bridge"
}
if [[ ${1:-} == --link ]]; then
    link_companion
    exit 0
fi
out=target/cities
mkdir -p "$out"
csc=${CSC_DLL:-$out/tasks/netcore/bincore/csc.dll}
if [[ ! -f "$csc" ]]; then
    version=4.14.0
    curl -fsSL "https://api.nuget.org/v3-flatcontainer/microsoft.net.compilers.toolset/$version/microsoft.net.compilers.toolset.$version.nupkg" -o "$out/compiler.zip"
    echo "941a9cf3ea618d88d01a3dd6b1a45a06bcf07716a9f81ce4031caa3edd24a845  $out/compiler.zip" | sha256sum --check
    unzip -qo "$out/compiler.zip" 'tasks/netcore/bincore/*' -d "$out"
fi
refs=()
for lib in mscorlib netstandard System System.Core Game Colossal.Core Colossal.Collections Colossal.Logging UnityEngine.CoreModule Unity.Entities Unity.Collections Unity.Mathematics Newtonsoft.Json; do
    refs+=("-r:$managed/$lib.dll")
done
dotnet --roll-forward Major "$csc" -nologo -nostdlib -target:library -optimize+ -deterministic -out:"$out/Deckium.dll" "${refs[@]}" plugins/cities/Deckium.cs
if [[ ${1:-} == --install ]]; then
    test -d "$data" || { echo "Missing Cities user directory: $data" >&2; exit 1; }
    install -Dm644 "$out/Deckium.dll" "$data/Mods/Deckium/Deckium.dll"
    echo "Installed in $data/Mods/Deckium"
    link_companion
fi
