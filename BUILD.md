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

### Metal e controlli grafici

Il desktop sceglie una GPU Metal disponibile con preferenza per il basso consumo.
La GPU compone le pagine durante zoom e scorrimento e disegna Liquid Glass.
Il processo isolato con PDFium continua a interpretare e rasterizzare le pagine.
Se il Mac non offre un dispositivo compatibile, l'app usa OpenGL. Per ripetere
le prove con il percorso precedente avvia l'eseguibile dalla shell con
`STUDIO_PDF_OPENGL=1`.

I filtri fotografici usano il dispositivo Metal condiviso se supporta buffer
leggibili direttamente. Il calcolo avviene in background a partire da 262.144
pixel per nitidezza e riduzione del rumore o 1.048.576 pixel per il solo colore.
Il limite è di 64 MiB per buffer RGBA. La CPU gestisce i casi fuori soglia,
le richieste concorrenti e gli errori di calcolo. Il test confronta anche i bordi
semitrasparenti e le immagini con dimensioni non multiple dei gruppi di lavoro.

```sh
STUDIO_TEST_REQUIRE_METAL=1 STUDIO_TEST_METAL_TIMING=1 cargo test --locked --release --features desktop --lib photo::metal:: -- --nocapture
cargo test --locked --features desktop --bin studio-pdf metal::
```

### Apertura dal Finder

Esegui il binario del pacchetto con `--prova-finder` per verificare in
background la ricezione di un evento Apri documenti di macOS, le anteprime
di due PDF sintetici e il servizio In lotto. Il controllo usa una sessione
separata e non apre finestre.

Il test seguente genera 107 pagine con una scansione da 1 MiB per pagina.
Misura il tempo di risposta del comando e quello di preparazione della prima
pagina. Verifica le impronte del documento originale e della copia in memoria.
Il file di prova viene eliminato alla fine. Scegli un valore da 1 a 250.
Con Cargo il lettore gira nello stesso processo. Per collaudare anche il
lettore isolato esegui il binario dei test da una cartella temporanea
`Contents/MacOS` con `Contents/Helpers` e `Contents/Frameworks` del pacchetto.

```sh
STUDIO_PDF_TEST_SCAN_MIB=107 cargo test --release --locked --features desktop --bin studio-pdf -- --ignored --nocapture opening::tests::finder_scans
```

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

## Isolamento e limiti del lettore

Il pacchetto contiene `Contents/Helpers/StudioPDFWorker.app`, con un identificatore
proprio e il solo entitlement App Sandbox. Il processo non riceve percorsi, URL,
variabili di ambiente o accesso di rete. Una coppia di socket Unix anonimi
collega l’app e il lettore tramite il descrittore 0. La finestra legge solo il
documento scelto e inoltra una copia dei byte e, se presente, la password della
sessione. Le risposte contengono metadati JSON limitati e dati binari a lunghezza
dichiarata. Il chiamante verifica dimensioni, indici, coordinate e lunghezza dei
pixel prima di creare la texture. I vertici dei contorni viaggiano in un blocco
binario separato, con un massimo di 2.097.152 punti. Prima dell’uso il chiamante
verifica sia la lunghezza del blocco sia le coordinate di ogni punto.
Solo l’app scrive nella destinazione scelta.

Il lettore gestisce conteggio e geometria delle pagine, anteprime con oggetti,
campi e gruppi, miniature, ricerca e le sei conversioni in lotto. La geometria,
le anteprime e gli oggetti modificabili possono riutilizzare lo stesso lettore
per la revisione attiva. In questo modo un cambio pagina evita di ritrasmettere
l'intero PDF. Per i PDF grandi il lettore conserva l'indice verificato e
rilascia gli stream del testo e dei caratteri dopo ogni pagina. Una sessione
che ha ricevuto una password viene chiusa alla fine dell'operazione. Al massimo
un lettore rimane in attesa, per circa 15 secondi di inattività. Ricerca e
conversioni hanno sessioni separate.

Le viste continue riservano fino a 32 MiB alle anteprime vicine allo schermo e
altri 32 MiB a un massimo di 24 anteprime recenti. Le viste modificabili già
visitate condividono un limite di 8 pagine e 96 MiB di immagini, anche in
modalità affiancata. Questi limiti riguardano le immagini conservate in memoria.
Vanno conteggiati a parte il documento, la pagina attiva, i dati degli oggetti
e le operazioni in corso. Cambiare scheda o revisione invalida le copie.
Lo scorrimento dà priorità alle pagine visibili e attende 100 ms di pausa
prima di attivare automaticamente la pagina centrale.

La scadenza per pagina è 12 s. Nelle elaborazioni con avanzamento
per pagina la scadenza dell’intero lavoro è 90 s. L’app campiona la memoria
residente del processo e lo interrompe oltre 768 MiB. Il campionamento può
lasciar passare picchi transitori. Se un lettore riutilizzato supera il limite,
l’app riprova una sola volta la lettura interrotta in un processo nuovo, entro
la scadenza della pagina. Le pagine già consegnate non vengono inviate di nuovo.

Il limite di 16 milioni di pixel e 4.096 per
lato riguarda le bitmap richieste esplicitamente, non ogni allocazione interna
del decoder. Documenti oltre 256 MiB e input o output del lotto oltre 128 MiB
sono fuori limite. Il ritaglio visibile e la rotazione determinano la forma
dell’anteprima. UserUnit si applica alle misure fisiche e ai DPI.

L’app confezionata interrompe la richiesta in caso di errore del lettore.
I test Cargo e gli eseguibili fuori dal pacchetto macOS usano il motore
diretto. La modifica degli oggetti, il salvataggio, le verifiche di firma e
alcune esportazioni singole usano ancora librerie nel processo principale.
Questa versione non offre isolamento completo per ogni operazione. Per
estenderlo, aggiungere una richiesta tipizzata per ogni modifica, riferita
alla copia corrente e ai suoi indici. Ricontrollare il risultato in un nuovo
lettore prima di adottarlo nella cronologia. Conservare autorizzazione dei
percorsi, conferme e chiavi di firma nel processo principale.

## Controlli riproducibili

Le prove in `tests/verifica_motore.rs` e `tests/protezione.rs` usano documenti
sintetici. Il comando Cargo sopra include i test dei protocolli del lettore,
delle geometrie, dei limiti di profondità e della quarantena allegati.
Per provare anche il confine di processo, eseguire il pacchetto macOS
compilato, avviare In lotto, annullare una conversione e verificare che
il documento di origine non sia cambiato. Controllare le autorizzazioni con
`codesign --display --entitlements - "Studio PDF.app/Contents/Helpers/StudioPDFWorker.app"`.
Una firma locale non equivale alla notarizzazione Apple.

L’aggiornamento richiede il feed firmato e la chiave Ed25519 incorporata
nel bridge. Solo dopo il controllo della firma sui byte in memoria un
endpoint di loopback, vincolato a 127.0.0.1 e con un solo GET e scadenza
di 30 s, consegna lo stesso ZIP a Sparkle. Il passaggio locale si ferma
se richiede un proxy. Sparkle verifica nuovamente la firma prima di estrarre.
Il primo aggiornamento da una versione precedente usa il suo vecchio updater.
