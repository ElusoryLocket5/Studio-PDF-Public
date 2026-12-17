<p align="center">
  <img src="strumenti/studio-pdf.svg" width="100%" alt="Studio PDF · Editor di documenti per macOS 13 e successivi · Apple silicon e Intel">
</p>

<p align="center">
  <strong>Modifica il testo, ritocca le foto e sposta la grafica direttamente nel PDF.</strong><br>
  Scegli fra Classico e Liquid Glass. I comandi restano nello stesso posto.
</p>

<p align="center">
  <a href="https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.6.0/Studio-PDF-2.6.0-universale.dmg"><img src="strumenti/scarica-mac.svg" width="216" alt="Scarica Studio PDF 2.6.0 per Mac · DMG universale"></a>&nbsp;
  <a href="https://github.com/ElusoryLocket5/Studio-PDF-Public/releases"><img src="strumenti/novita.svg" width="184" alt="Tutte le novità e le versioni su GitHub"></a>
</p>

<p align="center">
  <a href="#primi-passi">Primi passi</a> &nbsp;·&nbsp;
  <a href="#strumenti">Strumenti</a> &nbsp;·&nbsp;
  <a href="#guida-rapida">Guida rapida</a> &nbsp;·&nbsp;
  <a href="BUILD.md">Compilazione</a>
</p>

<a id="primi-passi"></a>
## 🚀 Primi passi

1. Apri il **DMG universale** e trascina **Studio PDF** in **Applicazioni**. Se hai già l’app, scegli **Studio PDF → Verifica aggiornamenti…** e premi **Installa**.
2. Scegli **☰ → Apri i due esempi** per fare una prova. Nel documento A, passa a **Modifica** e seleziona l’immagine del paesaggio.
3. Tieni premuto <kbd>⇧</kbd> o <kbd>⌘</kbd> mentre fai clic sugli altri elementi. Trascina la selezione per spostarli insieme.

<p align="center">
  <a href="strumenti/studio-anteprima.png"><img src="strumenti/studio-anteprima.png" width="100%" alt="Aspetto Classico. La selezione comprende il paesaggio, il titolo e il percorso disegnato sul documento di esempio."></a>
</p>

<a id="strumenti"></a>
## 🎨 Strumenti

| Testo e caratteri | Editor foto |
| :--- | :--- |
| [![Barra del testo con ricerca e anteprima del carattere](strumenti/studio-caratteri.png)](strumenti/studio-caratteri.png) | [![Editor foto con ritaglio, timbro clone e strumenti per lo sfondo](strumenti/studio-editor.png)](strumenti/studio-editor.png) |
| Fai doppio clic su una riga e scegli il carattere dall’anteprima. Con **¶** puoi riunire più righe e regolare rientri, allineamento e interlinea. | Apri **Modifica immagine → Apri editor foto…**. Ritaglia, clona una zona o rimuovi lo sfondo. Confronta il risultato con l’originale e conferma con **Applica foto**. |

<sub>Schermate di Studio PDF 2.0.8 su documenti di esempio. Fai clic sulle immagini per ingrandirle.</sub>

- **Liquid Glass** · Nella barra **Isole** ogni gruppo di strumenti condivide un unico sfondo in vetro. Il selettore scorre tra le categorie e i pannelli si aprono dal lato dei comandi. Durante il trascinamento il contorno segue il puntatore. Per disattivare questi movimenti usa **Riduci movimento** in macOS o scegli **Classico**.
- **Colori** · Scegli **A** per il testo o la freccia accanto ad **ab** per l’evidenziatore. Ogni tavolozza offre 56 colori e **Altri colori…** per una tinta personalizzata. Per le evidenziazioni a mano libera usa la freccia accanto a **Commento → Evidenzia**.
- **Dimensioni del testo** · Trascina un angolo per mantenere le proporzioni. Per impostare separatamente larghezza e altezza, seleziona la riga con un clic, apri **Proprietà → Dimensioni testo** sulla destra e disattiva **Mantieni proporzioni**.
- **Allineamento** · Mentre sposti un elemento, le guide indicano bordi, centri e spazi uguali. Tieni premuto **⌥** per ignorarle. Le guide scompaiono al rilascio e restano fuori dal PDF.
- **Foto e grafica** · Trascina le maniglie per mantenere le proporzioni. Nel pannello laterale puoi bloccare le dimensioni o impostarle in punti, pixel e centimetri. Per raggiungere un fondo coperto dalla foto scegli **Modifica sfondo**. Per spostarli insieme, premi **Seleziona foto e sfondo**.
- **Scansioni e conversioni** · Con l’OCR locale puoi rendere ricercabile una scansione. Controlla nomi, importi e tabelle dopo la conversione. Per riprodurre la disposizione originale in Word, esporta le pagine come immagini.
- **Strumenti del Mac** · Inserisci una foto da iPhone o iPad, usa il trackpad per lo zoom e passa da un documento all’altro per trasferire testo, foto e oggetti.

---

<a id="guida-rapida"></a>
## ⌨️ Guida rapida

| Operazione | Comando |
| :--- | :--- |
| Sposta la selezione di 1 punto | <kbd>←</kbd> <kbd>↑</kbd> <kbd>↓</kbd> <kbd>→</kbd> |
| Sposta la selezione di 10 punti | <kbd>⇧</kbd> + freccia |
| Trascina senza aggancio alle guide | <kbd>⌥</kbd> + trascinamento |
| Raggruppa la selezione | <kbd>⌘</kbd> <kbd>G</kbd> |
| Separa il gruppo | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>G</kbd> |
| Salva il PDF aperto | <kbd>⌘</kbd> <kbd>S</kbd> |
| Salva con nome e continua sul nuovo file | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>S</kbd> |
| Salva una copia e continua sull’originale | <kbd>⌥</kbd> <kbd>⌘</kbd> <kbd>S</kbd> |
| Scegli intervallo di recupero, cronologia e aspetto | Studio PDF → Impostazioni |
| Consulta una copia del documento corrente | Finestra → Apri istantanea in nuova finestra |
| Riapri una versione salvata in una nuova scheda | File → Versioni precedenti |

> [!TIP]
> Se il PDF è cambiato sul disco mentre lavoravi, usa **Salva con nome** e scegli un nome nuovo per conservare entrambe le versioni.

<details>
<summary><strong>Salvataggio, recupero e cronologia locale</strong></summary>

Il recupero dopo una chiusura imprevista usa l’ultima bozza completa. In **Impostazioni** puoi scegliere fra 5, 10, 30 e 60 secondi. Le modifiche successive all’ultima copia e i ritocchi fotografici ancora da applicare possono andare persi.

La cronologia dei salvataggi è separata dalle bozze automatiche. È facoltativa e inizialmente disattivata. Conserva sul Mac fino a 10 copie per file e 50 in totale, senza cifratura aggiuntiva. Il limite è 64 MiB a copia e 256 MiB in totale. L’app elimina le copie più vecchie di 30 giorni all’avvio o al salvataggio.

</details>

<details>
<summary><strong>Aggiornamenti e documenti aperti</strong></summary>

Dalla versione 2.0.9, a ogni avvio Studio PDF controlla in background se ci sono aggiornamenti. Se trovi una nuova versione puoi installarla subito oppure rimandare. Il **pallino rosso con !** in alto a destra permette di riaprire la proposta. Puoi sempre usare **Studio PDF → Verifica aggiornamenti…**.

Gli aggiornamenti sono firmati e arrivano dal canale pubblico. Non servono un account GitHub, un token o l’accesso al Portachiavi. La firma dell’app è locale e il pacchetto non è notarizzato da Apple.

Prima di installare un aggiornamento, applica o annulla i ritocchi dell’editor foto. L’app verifica la sessione prima del riavvio per ripristinare schede, modifiche e bozze di testo. La cronologia di Annulla riparte dalla versione salvata e dallo stato corrente.

Una sessione può contenere fino a 128 schede, 512 MiB per PDF e 2 GiB complessivi, contando sia le basi salvate sia le revisioni correnti. Se la verifica non riesce, salva il lavoro prima di riprovare.

</details>

<details>
<summary><strong>Requisiti e limiti di modifica</strong></summary>

Studio PDF richiede **macOS 13** o successivo. La rimozione automatica dello sfondo usa Vision da macOS 14. In macOS 13 puoi usare gli strumenti manuali.

L’elaborazione fotografica avviene sul dispositivo. Una modifica raster produce un’immagine RGBA a 8 bit. Il profilo ICC e la profondità colore originali potrebbero cambiare.

I PDF firmati o protetti hanno limitazioni di modifica. Il progetto non certifica la firma remota E-Sign né la conformità PDF/A.

</details>

## ✨ Novità

### 2.6.0

Studio PDF segue Aumenta contrasto e Riduci movimento di macOS. Usa Home e Fine oppure ⌘↑ e ⌘↓ per passare alla prima o all’ultima pagina quando non stai scrivendo. Le miniature hanno un indicatore di selezione da tastiera.

Per rendere più rapido il ritorno alle pagine già viste, Studio PDF conserva fino a due anteprime aggiuntive della stessa revisione, entro 32 MiB di texture. Il cambio di documento o una modifica rende inutilizzabili le anteprime precedenti.

### 2.5.0

In Protezione → Firma digitale puoi verificare le date del certificato prima di firmare. Il rapporto copiabile distingue l’integrità dei dati, le revisioni successive alla firma, il periodo di validità e la fiducia nella catena sul Mac. La verifica locale mostra anche l’impronta SHA-256 del certificato.

Il controllo offline non accerta la revoca, la marca temporale o la qualifica della firma. Il risultato dipende dai certificati disponibili sul Mac e da quelli inclusi nella firma.

### 2.4.0

Studio PDF legge le anteprime, le miniature e le ricerche nel pacchetto Mac in un processo isolato. Lo stesso vale per le sei operazioni in lotto. I raster richiesti a PDFium sono limitati a 4.096 pixel per lato e 16 megapixel. Le anteprime si adattano al limite. Se una conversione richiede una risoluzione esatta superiore, scegli meno DPI.

Le bozze e la cronologia locale sono riservate al tuo utente del Mac. Gli allegati estratti ricevono la quarantena di macOS. Per eliminare dati riservati usa Protezione → Applica redazione. Il comando Sbianca copre soltanto l’area visibile.

A partire da questa versione, l’app controlla in memoria la firma dell’aggiornamento prima di consegnare l’archivio a Sparkle. Non servono account o token.

Nei PDF cifrati il messaggio di sola lettura include Autorizza modifica… Con la password del proprietario puoi aprire una copia modificabile in una nuova scheda. La copia e le sue bozze locali sono prive di cifratura. I documenti con firma digitale restano protetti.

Se il puntatore all’indice è spostato, l’editor può recuperare in memoria una tabella completa e verificabile. La selezione segue anche i ritagli decentrati delle pagine ruotate.

In Vista scegli Pagina singola, Pagine affiancate, Scorrimento continuo verticale oppure Scorrimento continuo orizzontale. Con Raddrizza pagine ruotate leggi e modifichi il foglio in verticale senza cambiare la rotazione salvata nel PDF. Quando passi a Modifica ritrovi la pagina attiva.

Seleziona testo evidenzia il passaggio trascinato. Usa Copia o ⌘C per metterlo negli appunti. Il doppio clic seleziona la parola. In Modifica, le lettere separate con font e posizione compatibili formano una riga. Se il carattere del documento non è disponibile, l’editor propone in anteprima una sostituzione compatibile, con preferenza per Arial. Le righe originali restano invariate finché non confermi.

Puoi selezionare e spostare forme, curve e gruppi ritagliati. In Proprietà trovi anche l’elenco Elementi grafici per raggiungere forme sovrapposte e sfondi. Le curve si selezionano sul tratto visibile. L’editor conserva la trasparenza delle foto e la compilazione protegge bordi e sfondi dei moduli compatibili.

Da Commento → Avanzato → Rivedi commenti puoi modificare testo e riquadro di note e annotazioni di testo libero compatibili. Da Segnalibri puoi rinominare le voci e, nella sezione Allegati, estrarre o sostituire i file incorporati senza aprirli. Sono supportati allegati fino a 32 MiB senza compressione o con compressione Flate.

Aggiungi testo resta attivo dopo Invio. Fai clic dove vuoi scrivere la prossima riga. Per uscire, premi di nuovo Aggiungi testo oppure usa Esc. Il secondo clic sul pulsante conferma la riga, Esc annulla quella ancora in modifica. Puoi digitare e correggere più spazi consecutivi.

Anche gli strumenti compatibili per commenti, disegno, campi modulo, spunte e croci restano attivi per altri inserimenti. Ogni inserimento ha il proprio Annulla. La posa delle firme resta singola per evitare duplicati accidentali.

In Modifica immagine usa le frecce a sinistra di Larghezza e Altezza per cambiare subito la misura di un punto, pixel o centimetro. Puoi anche digitare un valore con la virgola e confermare con Invio, passando a un altro campo o scegliendo Applica. Mantieni proporzioni collega le due misure. Ogni modifica confermata può essere annullata.

Dal Finder seleziona uno o più PDF e scegli Servizi → Elabora in lotto con Studio PDF… Controlla l’elenco, scegli l’operazione e premi Avvia. Se necessario, abilita il servizio in Impostazioni di Sistema → Tastiera → Abbreviazioni da tastiera → Servizi.

Nel pannello In lotto → Finder e Comandi Rapidi trovi uno script da copiare nell’azione Esegui script shell. Passa i file come argomenti. Puoi comprimere, estrarre testo oppure esportare in Word, Excel e PowerPoint, come testo o immagini. Ogni esecuzione crea una cartella separata per i risultati e lascia intatti gli originali.

### 2.3.0

Le firme tracciate con Trackpad o Disegna si possono selezionare anche dopo la riapertura del PDF. Trascina per spostarle, usa le frecce o scegli Riduci e Ingrandisci. Le maniglie conservano le proporzioni. Funziona anche sulle firme compatibili delle versioni precedenti e lascia protette le firme digitali.

Durante la modifica di una riga di testo, Tab e Maiusc+Tab passano alla riga successiva o precedente della stessa pagina. I gruppi restano separati. Se un controllo impedisce la modifica, la bozza rimane nell’editor.

In OCR → Solo testo puoi rileggere il testo riconosciuto da Apple Vision, filtrare le righe con numeri o con correzioni, ripristinare una riga, copiare il testo o esportare il TXT. Le correzioni lasciano invariato il PDF.

### 2.2.0

In Compila e Firma → Riconosci campi puoi esaminare la pagina corrente, compilare campi PDF vuoti e trasformare righe o caselle riconosciute in campi modificabili. I suggerimenti usano il profilo locale solo quando li richiedi. Controlla l’anteprima e scegli Applica. Un solo Annulla ripristina la pagina.

Il controllo confronta anche le aree esterne ai campi. Il riconoscimento esclude scansioni, moduli XFA dinamici e campi condivisi o protetti. I suggerimenti lasciano intatti i valori già compilati.

### 2.1.0

Apri Compila e Firma → Firma o E-Sign → La mia firma. In Trackpad porta il puntatore sul riquadro, premi Spazio e firma con il dito senza premere. In iPhone o iPad scegli Aggiungi disegno e tocca Fine sul dispositivo. Puoi usare Apple Pencil su un iPad compatibile. Per Continuity servono lo stesso account Apple con autenticazione a due fattori, Wi-Fi e Bluetooth.

Puoi anche importare una foto, togliere il bianco della carta, ruotarla, ritagliare i margini o ripristinare l’originale. Controlla l’anteprima e scegli Posiziona. Un clic inserisce la firma, un trascinamento sceglie la dimensione. Il profilo si salva sul Mac solo su richiesta. La firma grafica è distinta dalla firma digitale con certificato.

### 2.0.13

In Modifica, fai doppio clic sui dati salvati in un blocco di solo testo per correggerli. Puoi anche spostare il blocco, ridimensionarlo o eliminarlo. Studio PDF controlla che il resto della pagina rimanga invariato e conserva le altre copie di uno stesso blocco. I contenuti misti, nascosti o con ritagli non isolabili restano protetti.

In Modulistica → Firma, il riquadro vuoto mostra l’etichetta scelta. Selezionalo per spostarlo con il mouse o con le frecce e per ridimensionarlo. Il doppio clic consente di rinominarlo. Le firme digitali già applicate restano protette.

### 2.0.12

Le Impostazioni riuniscono Aspetto, Recupero automatico, Versioni precedenti e Aggiornamenti in quattro schede. L’accento scelto fra Ambra, Blu e Giada si applica ai controlli in Classico e Liquid Glass.

Dividi il PDF separa il metodo dalle pagine e mostra quante parti verranno create per i tagli manuali e a intervallo fisso. I pannelli di dialogo hanno titoli, margini, campi e pulsanti coordinati.

Le tendine di scelta usano i menu di macOS. Da macOS 14 le tavolozze native offrono 56 colori e resta disponibile la scelta RGB. L’ordine dei comandi non cambia. Nessun invio di telemetria.

### 2.0.11

Senza un PDF aperto, Studio PDF resta nella Home. Le categorie rimangono al loro posto e si attivano quando apri o crei un documento. Chiudendo l’ultimo PDF torni alla Home.

Classico e Liquid Glass condividono icone, gruppi di comandi e animazioni. File e Home hanno lo stesso diametro dei comandi rapidi. Nella scheda Pagina le icone di Dimensione, Margine ed Esporta immagini sono equidistanti. I nomi dei PDF sono centrati nelle schede finché la × è nascosta. L’illustrazione della Home e il pulsante Apri un file seguono il colore scelto in entrambi gli stili.

### 2.0.10

La barra Isole di Liquid Glass riunisce i comandi affini. Le etichette restano visibili e l’ordine delle categorie è invariato. Il selettore scorre fra le categorie e segue l’opzione Riduci movimento di macOS.

Le frecce di navigazione sono circolari e i bordi del vetro sono più uniformi anche sugli schermi a densità standard. I riflessi della barra seguono il colore scelto fra Ambra, Blu e Giada. L’icona del Dock segue l’aspetto scelto in macOS.

Nell’editor foto ingrandisci fino a 16× i dettagli con due dita sul trackpad, con ⌘ o Ctrl e la rotella, oppure con − e +. Tieni premuta la barra spaziatrice e trascina per esplorare la foto. Adatta mostra di nuovo l’immagine intera. Il pennello traccia un segno continuo che resta dentro la foto, senza accumulare intensità durante la stessa passata. «Rimuovi oggetto» riconosce anche lo sfondo trasparente.

Ridimensiona il testo con le maniglie o dal pannello Dimensioni testo. Il corpo del carattere è corretto anche nei testi ruotati. Studio PDF conserva la posizione delle righe vicine e dei frammenti di testo sulla stessa riga. Se la verifica rileva variazioni nel resto della pagina, il documento rimane invariato.

Dalla prossima versione disponibile, Studio PDF può avvisarti anche nel Centro Notifiche del Mac. Al primo avviso puoi scegliere se consentire le notifiche. Restano disponibili la finestra di aggiornamento e il pallino rosso.

### 2.0.9

All’apertura compare un avviso se è disponibile una nuova versione. Se rimandi, fai clic sul **pallino rosso con !** in alto a destra per rivedere le novità e scegliere quando aggiornare.

### 2.0.8

- **Grafica e testo** · Puoi ridimensionare i simboli circolari riconosciuti insieme al loro bordo. Quando modifichi una scritta o un bollino, Studio PDF preserva i colori del resto della pagina e mantiene separate le numerazioni. Se non riesce a isolare la modifica, la interrompe.
- **Liquid Glass** · In **Impostazioni** scegli **Ambra**, **Blu** o **Giada**. Il colore si applica ai comandi e lascia invariato il PDF. Le barre laterali iniziano entrambe sotto le schede. Le dieci icone della Home distinguono anche la creazione di un PDF vuoto dall’unione di più file.
- **Editor foto** · **Rimuovi sfondo automaticamente** rifinisce i contorni e attenua gli aloni. Per una foto su fondo a tinta unita prova **Sfondo uniforme**. Il comando parte dai margini e conserva le aree chiuse. Controlla l’anteprima e usa **Ripristina bordi** per recuperare i dettagli prima di applicare il risultato.

### 2.0.7

Quando cambi carattere, Studio PDF conserva i comandi che disegnano immagini e sfondi e confronta la pagina prima e dopo, escludendo dal controllo solo il testo interessato. Se il testo fa parte di una maschera che modifica la grafica, la modifica viene fermata. Per le spunte codificate come simboli privati, seleziona la scritta accanto per cambiarne il carattere.

In **Modifica** puoi spostare un bollino riconosciuto insieme al bordo, all’ombra, all’eventuale illustrazione e a tutte le righe di testo. La foto sottostante resta al suo posto.

Per creare un gruppo, aggiungi gli elementi alla selezione con **Maiuscole + clic** o **⌘ + clic**. Scegli **Raggruppa** nella barra o premi **⌘G**. Salva il PDF e, quando lo riapri in Studio PDF, ritrovi il gruppo. Per tornare ai singoli elementi scegli **Separa** o premi **⇧⌘G**.

<details>
<summary><strong>Cronologia delle versioni precedenti · 0.8.7 – 2.0.6</strong></summary>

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

</details>

Scarica l’app dalla pagina [Release](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases).

---

## 🛠️ Sorgenti e licenza

Studio PDF è sviluppato in **Rust** con integrazioni native **AppKit** e **Vision**. Per compilare e verificare l’app sul Mac, segui la [guida alla compilazione](BUILD.md).

Questo repository contiene sorgenti, test e campioni sintetici. Non contiene cronologie di lavoro precedenti, documenti personali, credenziali, chiavi di firma o schermate di applicazioni di terzi.

[Licenza GPL-3.0](LICENSE) &nbsp;·&nbsp; [Dipendenze e font dei campioni](THIRD_PARTY.md) &nbsp;·&nbsp; [Versioni pubblicate](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases)
