#!/bin/bash
# Pacchetto di sviluppo ad hoc o distribuzione privata con identità locale stabile.
set -euo pipefail

if [[ "$(uname -s)" != Darwin ]]; then
    echo "La compilazione del pacchetto richiede macOS." >&2
    exit 1
fi
cd "$(dirname "$0")/.."
base="$PWD"
dmg=no
verify=no
demo=no
universal=no
signing=sviluppo
identity="${STUDIO_SIGNING_IDENTITY_JSON:-$HOME/Library/Application Support/StudioPDFSigning/public-identity.json}"
previous_app=""
[[ -z "${STUDIO_SIGNING_IDENTITY_JSON:-}" ]] || signing=locale
while [[ $# -gt 0 ]]; do
    arg="$1"
    shift
    case "$arg" in
        --dmg) dmg=si ;;
        --verifica) dmg=si; verify=si ;;
        --apri-esempi) demo=si ;;
        --universale) universal=si ;;
        --distribuzione) signing=locale ;;
        --sviluppo) signing=sviluppo ;;
        --previous-app)
            [[ $# -gt 0 && "$1" != --* ]] || { echo 'Indica il percorso dell’app precedente dopo --previous-app.' >&2; exit 2; }
            previous_app="$1"
            shift
            ;;
        *) echo "Uso: bash strumenti/macOS.sh [--dmg] [--verifica] [--apri-esempi] [--universale] [--distribuzione|--sviluppo] [--previous-app APP]" >&2; exit 2 ;;
    esac
done
[[ -z "$previous_app" || "$signing" == locale ]] || { echo '--previous-app richiede la distribuzione con identità locale.' >&2; exit 2; }
channel="$(/usr/libexec/PlistBuddy -c 'Print :StudioPDFUpdateChannel' strumenti/Info.plist)"
[[ "$channel" == public ]] || { echo 'Questa build richiede il canale pubblico anonimo.' >&2; exit 2; }
signing_options=(--identity-json "$identity")
[[ -z "$previous_app" ]] || signing_options+=(--previous-app "$previous_app")
if [[ "$signing" == locale ]]; then
    command -v python3 >/dev/null || { echo 'Python 3 necessario per la firma locale.' >&2; exit 1; }
    python3 strumenti/firma-macos.py preflight "${signing_options[@]}"
else
    echo 'Modalità sviluppo: firma ad hoc, non destinata agli aggiornamenti privati.'
fi
export MACOSX_DEPLOYMENT_TARGET=13.0
unset STUDIO_TEST_MOVED STUDIO_TEST_PDF STUDIO_TEST_MODULO STUDIO_TEST_SCREENSHOTS STUDIO_TEST_FULL
: "${PDFIUM_LIB:?Indica il percorso assoluto di libpdfium.dylib in PDFIUM_LIB}"
if [[ "$PDFIUM_LIB" != /* || ! -f "$PDFIUM_LIB" ]]; then
    echo "La libreria PDFium deve essere un file con percorso assoluto." >&2
    exit 1
fi
for tool in cargo rustc lipo codesign plutil hdiutil ditto; do
    command -v "$tool" >/dev/null || { echo "Strumento mancante: $tool" >&2; exit 1; }
done
host="$(rustc -vV | awk '/^host: / {print $2}')"
case "$host" in
    aarch64-apple-darwin) arch=arm64 ;;
    x86_64-apple-darwin) arch=x86_64 ;;
    *) echo "Toolchain non supportata: $host" >&2; exit 1 ;;
esac
targets=("$host")
architectures=("$arch")
if [[ "$universal" == si ]]; then
    targets=(aarch64-apple-darwin x86_64-apple-darwin)
    architectures=(arm64 x86_64)
    arch=universale
fi
lipo "$PDFIUM_LIB" -verify_arch "${architectures[@]}"
export CARGO_TARGET_DIR="$base/target"
# Keep the visual baseline mandatory for local and distribution builds.
# A renamed or accidentally filtered test must not turn a release green.
visual_log="$(mktemp -t studio-pdf-visual)"
cargo test --locked --target "$host" --features desktop --test testo_grafica visual_ -- --include-ignored --format pretty | tee "$visual_log"
for check in visual_reflow_preserves_grid_shared_stream_and_alpha visual_table_edits_preserve_all_cell_boundaries_and_neighbours; do
    grep -Fqx "test $check ... ok" "$visual_log" || { echo "Test visivo mancante o fallito: $check" >&2; exit 1; }
done
rm -f "$visual_log"
cargo test --locked --target "$host" --features desktop -- --include-ignored
# Keep developer paths out of Rust panic messages, including dependencies.
# Cargo's encoded form preserves paths with spaces as a single compiler flag.
release_flags="${CARGO_ENCODED_RUSTFLAGS:-}"
if [[ -z "$release_flags" && -n "${RUSTFLAGS:-}" ]]; then
    release_flags="${RUSTFLAGS// /$'\x1f'}"
fi
for prefix in "$HOME" "${CARGO_HOME:-$HOME/.cargo}" "${RUSTUP_HOME:-$HOME/.rustup}" "$base"; do
    release_flags="${release_flags:+$release_flags$'\x1f'}--remap-path-prefix=$prefix=/build"
done
export CARGO_ENCODED_RUSTFLAGS="$release_flags"
for target in "${targets[@]}"; do
    cargo build --locked --target "$target" --release --features desktop --bin studio-pdf --bin studio-pdf-worker
done
out="$(mktemp -d "$base/target/macOS.XXXXXXXX")"
app="$out/Studio PDF.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Frameworks" "$contents/Resources"
if [[ "$universal" == si ]]; then
    lipo -create "$base/target/aarch64-apple-darwin/release/studio-pdf" \
        "$base/target/x86_64-apple-darwin/release/studio-pdf" \
        -output "$contents/MacOS/studio-pdf"
    chmod 755 "$contents/MacOS/studio-pdf"
else
    install -m 755 "$base/target/$host/release/studio-pdf" "$contents/MacOS/studio-pdf"
fi
install -m 755 "$PDFIUM_LIB" "$contents/Frameworks/libpdfium.dylib"
worker="$contents/Helpers/StudioPDFWorker.app"
worker_bin="$worker/Contents/MacOS/studio-pdf-worker"
mkdir -p "$worker/Contents/MacOS" "$worker/Contents/Frameworks"
install -m 644 "$base/strumenti/worker-info.plist" "$worker/Contents/Info.plist"
if [[ "$universal" == si ]]; then
    lipo -create "$base/target/aarch64-apple-darwin/release/studio-pdf-worker" "$base/target/x86_64-apple-darwin/release/studio-pdf-worker" -output "$worker_bin"
    chmod 755 "$worker_bin"
else
    install -m 755 "$base/target/$host/release/studio-pdf-worker" "$worker_bin"
fi
lipo "$worker_bin" -verify_arch "${architectures[@]}"
install -m 755 "$PDFIUM_LIB" "$worker/Contents/Frameworks/libpdfium.dylib"
codesign --force --sign - "$worker/Contents/Frameworks/libpdfium.dylib"
codesign --force --sign - --entitlements "$base/strumenti/worker-entitlements.plist" "$worker"
if LC_ALL=C grep -aFq -e "$HOME/" -e "$base/" "$contents/MacOS/studio-pdf" "$worker_bin"; then
    echo 'Eseguibile non distribuibile: contiene percorsi locali di compilazione.' >&2
    exit 1
fi
install -m 644 "$base/strumenti/Info.plist" "$contents/Info.plist"
install -m 644 "$base/strumenti/StudioPDF.icns" "$contents/Resources/StudioPDF.icns"
mkdir -p "$contents/Resources/en.lproj" "$contents/Resources/it.lproj"
cat > "$contents/Resources/en.lproj/InfoPlist.strings" <<'EN'
"Elabora in lotto con Studio PDF…" = "Batch Process with Studio PDF…";
"Prepara i PDF selezionati per la conversione in lotto. Scegli la cartella e conferma prima di avviare." = "Prepare the selected PDFs for batch conversion. Choose a folder and confirm before starting.";
EN
mkdir -p "$contents/Resources/Licenze"
install -m 644 "$base/strumenti/Licenze-Rust.txt" "$contents/Resources/Licenze/Licenze-Rust.txt"
install -m 644 "$base/LICENSE" "$contents/Resources/Licenze/Studio-PDF-GPL-3.0.txt"
if [[ -d "${PDFIUM_LICENSES:-}" ]]; then
    ditto "$PDFIUM_LICENSES" "$contents/Resources/Licenze/PDFium"
fi
bash "$base/strumenti/updater-native.sh" "$contents/Frameworks" "${architectures[@]}"
bash "$base/strumenti/photo-native.sh" "$contents/Frameworks" "${architectures[@]}"
lipo "$contents/MacOS/studio-pdf" -verify_arch "${architectures[@]}"
plutil -lint "$contents/Info.plist"
if [[ "$signing" == locale ]]; then
    python3 strumenti/firma-macos.py sign "$app" "${signing_options[@]}"
else
    codesign --force --sign - "$contents/Frameworks/libpdfium.dylib"
    codesign --force --sign - "$app"
fi
codesign --verify --deep --strict "$app"
printf 'Pacchetto di prova creato in %s\n' "$app"
if [[ "$dmg" == si ]]; then
    stage="$out/volume"
    version="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")"
    image="$out/Studio-PDF-$version-$arch.dmg"
    mkdir "$stage"
    ditto "$app" "$stage/Studio PDF.app"
    ln -s /Applications "$stage/Applications"
    install -m 644 "$base/strumenti/Leggimi.txt" "$stage/Leggimi.txt"
    hdiutil create -volname "Studio PDF" -srcfolder "$stage" -fs HFS+ -format UDZO "$image"
    if [[ "$verify" == si ]]; then
        bash strumenti/controlla-dmg.sh "$image" --avvio
    else
        bash strumenti/controlla-dmg.sh "$image"
    fi
    printf 'DMG per %s creato in %s\n' "$arch" "$image"
    if [[ "$demo" == si ]]; then
        open -R "$image"
    fi
fi
if [[ "$demo" == si ]]; then
    open -n "$app" --args --esempi
fi
