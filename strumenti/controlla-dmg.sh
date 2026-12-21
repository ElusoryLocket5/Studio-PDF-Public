#!/bin/bash
# Verifica il disco in sola lettura. Non richiede una toolchain Rust.
set -euo pipefail

if [[ "$(uname -s)" != Darwin || ! -f "${1:-}" || $# -gt 2 || ( -n "${2:-}" && "${2:-}" != --avvio ) ]]; then
    echo 'Uso su macOS: bash strumenti/controlla-dmg.sh "/percorso/Studio PDF.dmg" [--avvio]' >&2
    exit 2
fi
disk="$1"
work="$(mktemp -d "${TMPDIR:-/tmp}/studio-pdf.XXXXXXXX")"
volume="$work/disco"
mkdir "$volume"
mounted=no
finish() {
    if [[ "$mounted" == si ]]; then
        hdiutil detach "$volume" || { echo "Espelli il volume $volume dal Finder." >&2; return 1; }
    fi
    rmdir "$volume" "$work" 2>/dev/null || true
}
trap finish EXIT
hdiutil verify "$disk"
hdiutil attach -nobrowse -readonly -mountpoint "$volume" "$disk"
mounted=si
app="$volume/Studio PDF.app"
contents="$app/Contents"
test -x "$contents/MacOS/studio-pdf"
test -r "$contents/Resources/StudioPDF.icns"
test "$(readlink "$volume/Applications")" = /Applications
plutil -lint "$contents/Info.plist"
codesign --verify --deep --strict --verbose=2 "$app"
for file in "$contents/MacOS/studio-pdf" "$contents/Frameworks/libpdfium.dylib"; do
    lipo -info "$file"
    lipo "$file" -verify_arch "$(uname -m)"
done
for project in "$volume"/*-progetto-Mac.zip; do
    if [[ -f "$project" ]]; then
        /usr/bin/unzip -tq "$project"
    fi
done
if [[ "${2:-}" == --avvio ]]; then
    mkdir -p target
    shots="$(mktemp -d "$PWD/target/schermate.XXXXXXXX")"
    unset STUDIO_TEST_MOVED STUDIO_TEST_PDF STUDIO_TEST_MODULO STUDIO_TEST_FULL
    env -u PDFIUM_LIB STUDIO_TEST_SCREENSHOTS="$shots" "$contents/MacOS/studio-pdf"
    names=(home scheda-0{1..9} scheda-10 testo gruppo immagine testo-live testo-confermato segni-prima segni-dopo)
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.3.*|0.4.*|0.5.*|0.6.*|0.7.*|0.8.*|0.9.*|[1-9]*.*)
        names+=(nuovo-0{1..9} nuovo-{10..12})
        ;;
    esac
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.4.*|0.5.*|0.6.*|0.7.*|0.8.*|0.9.*|[1-9]*.*) names+=(caratteri zoom-160) ;;
    esac
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.6.*|0.7.*|0.8.*|0.9.*|[1-9]*.*) names+=(immagine-misure immagine-bloccata) ;;
    esac
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.7.*|0.8.*|0.9.*|[1-9]*.*)
        names+=(glass-scheda-0{1..9} glass-scheda-10 glass-impostazioni glass-caratteri glass-immagine glass-protezione glass-commento glass-misure)
        names+=(glass-editor-foto)
        ;;
    esac
    for name in "${names[@]}"; do
        [[ -s "$shots/$name.png" ]] || { echo "Acquisizione mancante: $name" >&2; exit 1; }
        sips -g pixelWidth -g pixelHeight "$shots/$name.png" >/dev/null
    done
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.4.*|0.5.*|0.6.*|0.7.*|0.8.*|0.9.*|[1-9]*.*)
        [[ -s "$shots/menu-macos.txt" ]] || { echo 'Menu macOS non verificato nella finestra reale.' >&2; exit 1; }
        env -u PDFIUM_LIB "$contents/MacOS/studio-pdf" --prova-menu > "$shots/menu-verifica.txt"
        ;;
    esac
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.6.*)
        /usr/bin/grep -Fq 'Finder: Open Documents registrato' "$shots/menu-macos.txt"
        /usr/bin/grep -Fq 'Finder: Apple Event Open Documents reale' "$shots/menu-verifica.txt"
        ;;
      0.7.*|0.8.*|0.9.*|[1-9]*.*)
        /usr/bin/grep -Fq 'Finder/Dock: Open Documents e Quit registrati' "$shots/menu-macos.txt"
        /usr/bin/grep -Eq '^Finder/Dock/updater: .*Open Documents, Quit e notifiche reali' "$shots/menu-verifica.txt"
        /usr/bin/grep -Fq 'contentView/delegate/responder invariati' "$shots/menu-verifica.txt"
        /usr/bin/grep -Fq 'Aggiornamenti: repository limitato' "$shots/menu-verifica.txt"
        ;;
    esac
    case "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$contents/Info.plist")" in
      0.9.3|[1-9]*.*)
        /usr/bin/grep -Fq 'PDFKit ha aperto e chiuso' "$shots/menu-verifica.txt"
        ;;
    esac
    printf 'Avvio dal disco verificato. Le %s schermate sono in %s\n' "${#names[@]}" "$shots"
fi
hdiutil detach "$volume"
mounted=no
printf 'Immagine verificata ed espulsa.\n'
