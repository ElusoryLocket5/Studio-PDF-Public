# Studio PDF

Editor PDF per macOS, sviluppato in Rust con integrazioni native AppKit e Vision.

- Modifica e trasferimento di testo, immagini e oggetti fra documenti.
- Pannello immagini con misure, blocco delle dimensioni e proporzioni mantenute.
- Editor fotografico locale con ritaglio, timbro clone, maschera e correzione prospettica.
- Menu macOS, inserimento da iPhone/iPad e comandi di zoom.
- Aspetto Classico o Liquid Glass, conservando la disposizione dei comandi.
- Aggiornamenti firmati tramite un canale pubblico, senza token GitHub.

## Guida rapida

| Operazione | Comando |
| --- | --- |
| Salva il PDF aperto | ⌘S |
| Salva con nome e continua sul nuovo file | ⇧⌘S |
| Salva una copia e continua sull’originale | ⌥⌘S |
| Scegli intervallo di recupero, cronologia e aspetto | Studio PDF → Impostazioni |
| Consulta una copia del documento corrente | Finestra → Apri istantanea in nuova finestra |
| Riapri una versione salvata in una nuova scheda | File → Versioni precedenti |
| Verifica e installa una versione firmata | Studio PDF → Verifica aggiornamenti… |

Se il PDF è cambiato sul disco, scegli un nome nuovo per conservare le modifiche.
La cronologia è facoltativa e inizialmente disattivata. Conserva sul Mac fino a 10 copie
per file e 50 in totale, senza cifratura aggiuntiva. Il limite è 64 MiB a copia e
256 MiB in totale. La pulizia dopo 30 giorni avviene all’avvio o al salvataggio.
La cronologia dei salvataggi è separata dalle bozze automatiche per il recupero.

Per una sessione di aggiornamento sono previsti al massimo 128 schede, 512 MiB per
singolo PDF e 2 GiB complessivi contando le basi salvate e le revisioni correnti.
Se la sessione non può essere verificata, salva il lavoro prima di riprovare.
Controlla i risultati di OCR e conversione, soprattutto nomi, importi e tabelle.
Per conservare la disposizione in Word puoi esportare ogni pagina come immagine.

## Novità

### 0.8.7

⌘S salva il documento aperto, ⇧⌘S cambia nome e ⌥⌘S salva una copia separata. Il recupero automatico conserva le bozze in locale. La cronologia limita la memoria usata dai PDF grandi.

### 0.9.0

Il pulsante ¶ e il menu Paragrafo permettono di includere righe vicine, regolare larghezza, allineamento e interlinea e vedere l’anteprima. Puoi scegliere un font compatibile quando quello del PDF è incompleto. Ogni blocco usa uno stile uniforme e resta sulla stessa pagina.

### 0.9.1

Nell’editor foto trovi regolazioni di luce e colore, maschere, confronto con l’originale, raddrizzamento e correzione prospettica. Rimuovi oggetto interpola i colori vicini ed è adatto a piccoli difetti. È disponibile anche l’apertura di immagini HEIC e HEIF.

### 0.9.2

L’OCR di Apple Vision crea PDF ricercabili o testo TXT da documenti e foto, con avanzamento e annullamento. PDF a Word offre contenuto modificabile o una copia visiva delle pagine. PDF a Excel riconosce tabelle semplici in fogli separati.

### 0.9.3

Modalità scura indipendente da Classico e Liquid Glass e barra scorrevole nelle finestre strette. Il menu File offre Condividi e Versioni precedenti con cronologia locale facoltativa. Il menu Finestra apre istantanee PDF in sola lettura. Word conserva anche le scansioni con scritte sovrapposte.

### 1.0.0

Il salvataggio rileva anche modifiche esterne della stessa lunghezza. Il recupero conserva i font di sistema e protegge le bozze anche se l’app si interrompe durante il riavvio. I PDF generati chiedono di essere salvati. Il controllo manuale cerca le release appena pubblicate. Categorie e comandi restano nelle stesse posizioni.

### 1.0.1

Le foto conservano il blocco delle dimensioni dopo le modifiche al testo e al ripristino della sessione. Una volta riattivate le proporzioni, i bordi riprendono subito il rapporto originale. Avviso più chiaro per i caratteri incompatibili.

### 1.1.0

In Paragrafo puoi formattare una parola o una selezione dalla barra dei caratteri, giustificare il testo e impostare rientri, elenchi puntati e numerati. Il recupero conserva gli stili della bozza. Nel PDF definitivo i segmenti restano oggetti di testo distinti.

### 1.2.0

Compila e Firma permette di aggiungere spunte e croci, disegnare una firma grafica e salvare una copia firmata. Con Tab e Maiusc-Tab passi tra i campi della pagina. Migliorata la gestione dei campi a più righe e delle proprietà ereditate.

### 1.3.0

Il timbro clone segue il movimento tra tratti, con lente e correzione locale di luce e colore. Per lo sfondo puoi selezionare un colore, regolare la tolleranza e attenuare gli aloni. Ottimizza scansione corregge le ombre a colori, in grigio o in bianco e nero.

### 1.4.0

Segnalibri PDF navigabili, estrazione di pagine in ordine personalizzato e divisione in parti per intervalli, numero di pagine o segnalibri principali. Puoi riordinare gli oggetti in primo piano e sullo sfondo e raggrupparli per spostarli insieme.

### 1.5.0

Excel riceve una scheda Dati con tabelle filtrabili, importi e percentuali. In PowerPoint puoi scegliere tra testo modificabile e aspetto fedele della pagina. In lotto crea copie numerate in background, con annullamento e resoconto. La compressione riconosce le immagini duplicate. Le Impostazioni aperte non bloccano più il riavvio.

### 1.6.0

OCR locale per pagina, intervallo o area da tracciare e ripetere su più pagine. Puoi regolare lingua, orientamento, contrasto e risoluzione, copiare il testo, creare un PDF ricercabile o esportare in Excel le colonne riconosciute. Verifica le celle in anteprima.

### 1.7.0

Confronta due schede anche con modifiche in corso. Le pagine corrispondenti vengono affiancate e le differenze di testo e immagine evidenziate. In Commento → Avanzato puoi cercare, filtrare, rispondere, impostare lo stato ed esportare il riepilogo in TSV.

### 1.8.0

Controlli sui permessi e sui metadati, campo di firma digitale posizionabile e verifica dell’integrità delle revisioni. L’esportazione per archivio crea una copia immagine, senza testo selezionabile né moduli interattivi. La conformità PDF/A-2b richiede una verifica positiva con veraPDF locale.

### 1.9.0

Liquid Glass usa grigi caldi opachi, riflessi satinati e selezioni arancioni. Le transizioni di 190 ms rispettano Riduci movimento. Restano disponibili Classico e modalità scura, con le stesse posizioni dei comandi. Personalizza apre le Impostazioni e la busta apre la condivisione di macOS senza inviare nulla in automatico.

### 2.0.0

Le miniature si caricano in piccoli gruppi in background sui PDF non cifrati, con una cache limitata e separata per documento. Ricerca e anteprima evitano letture ripetute. Migliorati il contrasto dei comandi e la transizione del pannello foto. Restano invariati ordine, nomi e posizione dei comandi, con Liquid Glass e Classico selezionabili.

### 2.0.1

Liquid Glass ora piega e ingrandisce il contenuto dell’app, con dispersione RGB sui bordi. In Impostazioni → Aspetto trovi Luce, Rifrazione, Profondità, Dispersione, Satinatura e Apertura, con anteprima e ripristino. La scrivania resta nascosta. I comandi conservano posizione e nome e il recupero ricorda la barra delle miniature o dei segnalibri per le sessioni create da questa versione.

### 2.0.2

Pagine e Segnalibri ora si trovano sotto le schede. L’icona ⓘ apre le proprietà del documento. In Liquid Glass le categorie hanno bordi a capsula, i pulsanti con sola icona sono circolari e gli strumenti hanno più spazio tra icone, bordi e scritte.

### 2.0.3

Corretto lo spostamento delle foto che poteva annerire celle e campi o spostare altri elementi. Il trascinamento agisce sulla foto in primo piano e rispetta i gruppi espliciti. Studio PDF controlla l’aspetto della pagina prima di confermare la modifica e la annulla se rileva alterazioni estranee. La disposizione dei comandi resta invariata.

### 2.0.4

Ora puoi trascinare le foto ritagliate e quelle racchiuse in una cornice PDF singola. Il ritaglio segue la foto e le didascalie restano ferme. Studio PDF controlla la pagina prima di applicare lo spostamento e lo blocca se il ritaglio è condiviso con altri elementi.

### 2.0.5

L’editor foto ora si apre anche sulle immagini ritagliate e sulle foto racchiuse in una cornice PDF singola. Puoi ritoccare, regolare, ritagliare e rimuovere lo sfondo della sola foto selezionata. Studio PDF controlla che gli altri elementi della pagina e i campi dei moduli restino invariati. Il comando Ritaglia apre lo stesso editor sulle immagini con cornice.

### 2.0.6

In Modifica puoi selezionare loghi, icone e sfondi vettoriali riconosciuti, cambiarne i colori, spostarli o eliminarli. Per raggiungere un fondo coperto dalla foto, scegli la foto e poi Modifica sfondo nel pannello a destra. Il doppio clic apre l’editor foto. Solo se applichi un ritocco la grafica selezionata diventa un’immagine. Un singolo Annulla ripristina la modifica.

Scarica l’app dalla pagina [Release](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases).
Per compilare i sorgenti leggi [BUILD.md](BUILD.md).

L’app richiede macOS 13 o successivo. Lo sfondo automatico usa Vision da macOS 14;
le modifiche manuali restano disponibili sulle versioni supportate precedenti.
I PDF firmati o protetti hanno limitazioni di modifica. La firma remota E-Sign e
la conformità PDF/A non sono certificate da questo progetto.

L’elaborazione fotografica avviene sul dispositivo. Una modifica raster produce
RGBA a 8 bit; non garantisce di conservare il profilo ICC o la profondità colore
originaria. L’editor fotografico va applicato o annullato prima di installare un
aggiornamento. Il recupero dopo una chiusura imprevista usa la bozza privata più recente.
Le modifiche successive all’ultima copia e i ritocchi fotografici ancora da applicare
possono andare persi. In Impostazioni scegli tra 5, 10, 30 e 60 secondi.

Questo repository contiene sorgenti, test e campioni sintetici. Non contiene
cronologie di lavoro precedenti, documenti personali, credenziali, chiavi di
firma o screenshot di applicazioni di terzi.

Codice del progetto sotto [GPL-3.0](LICENSE). Dipendenze e campioni con font
incorporati sono descritti in [THIRD_PARTY.md](THIRD_PARTY.md).
