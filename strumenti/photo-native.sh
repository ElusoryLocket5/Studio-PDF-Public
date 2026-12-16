#!/bin/bash
# Build only the local Apple Vision bridge. No models or images are downloaded.
set -euo pipefail
cd "$(dirname "$0")/.."
base="$PWD"
destination="${1:?Indica Contents/Frameworks di destinazione}"
shift
architectures=("$@")
[[ ${#architectures[@]} -gt 0 ]] || architectures=(arm64 x86_64)
mkdir -p "$base/target/swift-photo-cache" "$destination"
pieces=()
for architecture in "${architectures[@]}"; do
    case "$architecture" in arm64|x86_64) ;; *) echo 'Architettura foto non valida.' >&2; exit 1 ;; esac
    output="$base/target/libStudioPhoto-$architecture.dylib"
    xcrun swiftc -swift-version 5 -O -module-cache-path "$base/target/swift-photo-cache" \
        -parse-as-library -emit-library -module-name StudioPhoto \
        -target "$architecture-apple-macos13.0" -framework Vision -framework CoreVideo \
        -Xlinker -install_name -Xlinker '@rpath/libStudioPhoto.dylib' \
        "$base/strumenti/PhotoBackground.swift" -o "$output"
    pieces+=("$output")
done
lipo -create "${pieces[@]}" -output "$destination/libStudioPhoto.dylib"
lipo "$destination/libStudioPhoto.dylib" -verify_arch "${architectures[@]}"
codesign --force --sign - "$destination/libStudioPhoto.dylib"
