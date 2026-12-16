# Compilare e verificare

Servono macOS 13 o successivo, gli strumenti da riga di comando di Xcode, Rust
con Cargo e una libreria PDFium compatibile con l’API selezionata in Cargo.toml.
Per il pacchetto universale servono anche i target Rust Apple Silicon e Intel e
una libreria PDFium universale. La libreria e le sue licenze non sono incluse
nei sorgenti: vanno fornite da una distribuzione PDFium verificata.

```sh
export PDFIUM_LIB="$PWD/vendor/libpdfium.dylib"
export PDFIUM_LICENSES="$PWD/vendor/PDFium-Licenses"
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo test --locked --features desktop -- --include-ignored
cargo fmt --all -- --check
cargo clippy --locked --features desktop --all-targets -- -D warnings
bash strumenti/macOS.sh --sviluppo --universale --dmg --verifica
```

Il percorso vendor è un esempio locale; indica la posizione dei file ottenuti.
Il packaging compila i bridge Swift e scarica Sparkle 2.11.0 dalla release
ufficiale, controllandone il checksum. Non scarica foto o modelli fotografici.
Il pacchetto generato si trova sotto target; --verifica avvia anche le prove dal
DMG in sola lettura usando documenti sintetici.

Le prove aggiuntive degli strumenti Python usano le dipendenze indicate nei
file strumenti/requirements*.txt. Si possono eseguire senza credenziali reali:

```sh
python3 strumenti/test_firma_macos.py
python3 strumenti/aggiornamenti/test_prepara_feed.py
```

A e B sono generati da strumenti/campioni.py; gli altri cinque PDF sono risultati
sintetici del confronto e delle prove. Sono inclusi per riprodurre le verifiche.
I test di firma PDF generano proprie identità temporanee di prova; non usano
l’identità di firma dell’app o il Portachiavi dell’utente.

La firma ad hoc è destinata allo sviluppo. Per pubblicare un aggiornamento
occorrono la firma dell’app e la chiave Ed25519 corrispondente alla chiave pubblica
nel bundle. Le chiavi e la configurazione del firmatario rimangono fuori dal
repository. Gli strumenti di firma verificano l’app e la corrispondenza dello ZIP
prima di firmare il feed; non pubblicano automaticamente la release.

Il sorgente prepara-identita.swift è conservato come dipendenza dei test del
firmatario. Non fa parte dell’app e la compilazione ordinaria non lo esegue.
