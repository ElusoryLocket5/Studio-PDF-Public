#!/bin/bash
# Pin the complete official Sparkle SDK; never use an unverified local framework.
set -euo pipefail
cd "$(dirname "$0")/.."
base="$PWD"
destination="${1:?Indica Contents/Frameworks di destinazione}"
shift
architectures=("$@")
[[ ${#architectures[@]} -gt 0 ]] || architectures=(arm64 x86_64)
version=2.11.0
expected=34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e
archive="$base/target/Sparkle-$version.tar.xz"
sdk="$base/target/sparkle-sdk-$version"
mkdir -p "$base/target" "$destination" "$base/target/swift-updater-cache"
if [[ ! -f "$archive" ]]; then
    partial="$(mktemp "$base/target/sparkle-download.XXXXXXXX")"
    trap 'rm -f "$partial"' EXIT
    curl --fail --location --proto '=https' --tlsv1.2 --max-time 180 \
        "https://github.com/sparkle-project/Sparkle/releases/download/$version/Sparkle-$version.tar.xz" -o "$partial"
    [[ "$(shasum -a 256 "$partial" | awk '{print $1}')" == "$expected" ]] || { echo 'Checksum Sparkle non valido.' >&2; exit 1; }
    mv "$partial" "$archive"
    trap - EXIT
fi
[[ "$(shasum -a 256 "$archive" | awk '{print $1}')" == "$expected" ]] || { echo 'Checksum Sparkle non valido.' >&2; exit 1; }
mkdir -p "$sdk"
tar -xJf "$archive" -C "$sdk" './Sparkle.framework' './bin' './LICENSE'
codesign --verify --deep --strict "$sdk/Sparkle.framework"
ditto "$sdk/Sparkle.framework" "$destination/Sparkle.framework"
pieces=()
for architecture in "${architectures[@]}"; do
    case "$architecture" in arm64|x86_64) ;; *) echo 'Architettura Sparkle non valida.' >&2; exit 1 ;; esac
    output="$base/target/libStudioUpdater-$architecture.dylib"
    swiftc -swift-version 5 -O -module-cache-path "$base/target/swift-updater-cache" \
        -parse-as-library -emit-library -module-name StudioUpdater \
        -target "$architecture-apple-macos13" -F "$sdk" \
        -framework Sparkle -framework AppKit \
        -Xlinker -install_name -Xlinker '@rpath/libStudioUpdater.dylib' \
        -Xlinker -rpath -Xlinker '@loader_path' \
        "$base/strumenti/aggiornamenti/StudioUpdater.swift" -o "$output"
    pieces+=("$output")
done
lipo -create "${pieces[@]}" -output "$destination/libStudioUpdater.dylib"
lipo "$destination/libStudioUpdater.dylib" -verify_arch "${architectures[@]}"
lipo "$destination/Sparkle.framework/Sparkle" -verify_arch "${architectures[@]}"
codesign --force --sign - "$destination/libStudioUpdater.dylib"
# Sparkle's own signed nested helpers remain intact; the host bundle seals them.
codesign --verify --deep --strict "$destination/Sparkle.framework"
install -m 644 "$sdk/LICENSE" "$destination/../Resources/Licenze/Sparkle.txt"
