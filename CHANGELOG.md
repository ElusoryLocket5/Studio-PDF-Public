# Studio PDF · Changelog

[English overview](README.md) · [Guida in italiano](README.it.md) · [GitHub Releases](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases)

The latest changes appear in English and Italian. Earlier release notes are preserved in Italian, newest first.

## 3.0.4

**English**

- Studio PDF now reuses verified page data for more edits, including object rotation, resizing, text, vector graphics, groups, annotations and page rotation. Complex changes still go through a full rewrite when required.
- Undo and Redo can reuse recent verified changes. A typing preview has its own working data until you confirm it.
- Save, Save As and Save a Copy run in the background for large documents. When replacing an original, Studio PDF checks the file for external changes before committing. Later edits remain unsaved.

**Italiano**

- Studio PDF riutilizza i dati verificati delle pagine per più operazioni, tra cui rotazione e ridimensionamento degli oggetti, testo, grafica vettoriale, gruppi, annotazioni e rotazione delle pagine. Quando serve, continua a riscrivere e verificare il documento completo.
- Annulla e Ripeti possono riutilizzare i dati delle modifiche recenti già verificate. L’anteprima del testo resta separata fino alla conferma.
- Salva, Salva con nome e Salva una copia lavorano in background sui PDF pesanti. Prima di sostituire l’originale, Studio PDF verifica che il file non sia cambiato sul disco. Le modifiche successive restano da salvare.

## 3.0.3

**English**

- Moving photos within a page or across pages in large PDFs is faster. Studio PDF reuses data from the verified document and checks the edited pages before applying the move.
- When you drop a photo onto a blank page, a first preview can appear while the full-resolution image loads. The PDF retains the original image data.
- Selection outlines now follow the edges of the photo with square corners, even while dragging.

**Italiano**

- Spostare le foto nei PDF pesanti è più veloce, anche tra pagine diverse. Studio PDF riutilizza i dati già verificati e controlla le pagine interessate prima di applicare lo spostamento.
- Quando trascini una foto su una pagina vuota, puoi già vederla mentre si completa la visualizzazione a piena risoluzione. Il PDF conserva i dati originali della foto.
- Il contorno della selezione segue i bordi della foto con angoli retti anche durante il trascinamento.

## 3.0.2

**English**

- Studio PDF uses Metal to display pages during scrolling and zooming and to draw Liquid Glass. All controls stay in place.
- The photo editor accelerates sharpening, noise reduction and color adjustments on larger images using the GPU. Small photos stay on the CPU.
- The app uses OpenGL if Metal is unavailable. PDFium continues to process documents in its own isolated process.

**Italiano**

- Studio PDF usa Metal per visualizzare le pagine durante lo scorrimento e lo zoom e per disegnare Liquid Glass. I comandi restano nelle stesse posizioni.
- L’editor foto usa la GPU per accelerare nitidezza, riduzione del rumore e regolazioni del colore sulle immagini più grandi. Per le foto piccole usa la CPU.
- Se Metal non è disponibile, l’app usa OpenGL. PDFium continua a elaborare i documenti in un processo isolato.

## 3.0.1

**English**

- Move and resize photos faster in large PDFs. Studio PDF reuses checked page data and verifies each edited page before committing changes.
- Tap another photo or a visible neighbouring page while a move is being checked. Studio PDF applies the selection to the verified page, even if object numbers change.
- Large temporary buffers now release their memory as soon as the last owner lets go. Sparse tables in tagged PDFs load in batches without changing their references.

**Italiano**

- Spostare e ridimensionare le foto nei PDF pesanti è più veloce. Studio PDF riutilizza i dati già controllati e verifica la pagina prima di confermare ogni modifica.
- Mentre uno spostamento è in verifica puoi toccare un’altra foto o una pagina visibile accanto. L’app applica la selezione sulla pagina verificata, anche se cambia la numerazione degli oggetti.
- I blocchi di memoria più grandi vengono liberati appena l’app smette di usarli. Le lunghe sequenze di celle vuote nei PDF con tag vengono lette in blocco, conservando tutti i riferimenti.

## 3.0.0

**English**

- Move a photo, change its size and rotate it in sequence. Repeated size changes waiting for the same selection use the latest dimensions.
- Large documents prepare history changes in the background. Results are accepted only for the matching document and revision, with the same toolbar layout.
- Choose Edit → Rotate Page to turn the current page left or right by 90°, or by 180°. Undo and redo are available. Save to keep the new orientation.
- Move and resize photos in large tagged PDFs with less memory. Previews defer font matching until you edit text. Cropped photos keep their clipping masks.

**Italiano**

- Sposta una foto, cambiane le dimensioni e ruotala in sequenza. Se modifichi più volte le misure in attesa sulla stessa selezione vengono usate le ultime impostate.
- Nei documenti pesanti la cronologia delle modifiche viene preparata in sottofondo. I risultati si applicano solo al documento e alla revisione corretti. La disposizione dei comandi resta invariata.
- Con Modifica → Ruota pagina puoi ruotare il foglio di 90° a sinistra o a destra, oppure di 180°. Puoi annullare o ripetere l’operazione. Salva il PDF per mantenere l’orientamento.
- Spostare e ridimensionare le foto nei cataloghi complessi richiede meno memoria. La ricerca del font sul Mac avviene quando modifichi il testo. Le foto ritagliate conservano la maschera.

## 2.9.3

**English**

- Save an existing large document in the background. The file receives the exact confirmed revision, and later edits remain marked as unsaved.
- Recovery keeps the previous checkpoint during replacement. A conflicting change on disk stops the save without overwriting the external file.
- Open PDFs whose last compressed index ends at a flush boundary when the full table is present. Incomplete tables are rejected and the original file stays untouched.
- A more compact representation reduces memory use in tagged PDFs with large sparse tables, preserving each entry and its position.

**Italiano**

- Salva i documenti pesanti già aperti da disco in sottofondo. Il file riceve la versione confermata e le modifiche successive restano contrassegnate come da salvare.
- Il recupero conserva la bozza precedente durante la sostituzione. Se il file cambia sul disco, il salvataggio si interrompe senza sovrascrivere le modifiche esterne.
- Si aprono anche i PDF il cui ultimo indice compresso termina senza chiusura standard, dopo la verifica di tutte le righe. Le tabelle incomplete vengono respinte e l’originale resta intatto.
- I PDF con tabelle di accessibilità molto estese usano meno memoria. Ogni voce della tabella mantiene la propria posizione.

## 2.9.2

**English**

- Continuous views reuse the on-screen images of unaffected pages after local edits. Editing data is loaded for the current revision.
- Prefetch up to three neighbouring pages while idle when memory allows. Optional drag textures are released before evicting complete page previews.

**Italiano**

- Le viste continue riutilizzano le anteprime delle pagine vicine dopo una modifica locale. I dati modificabili vengono caricati per la revisione corrente.
- Nei tempi di inattività si preparano fino a tre pagine vicine se c’è memoria disponibile. Le immagini ausiliarie del trascinamento vengono rilasciate prima delle anteprime complete.

## 2.9.1

**English**

- Undo, Redo and Paste now prepare the resulting page in the background on large PDFs. You can queue successive edits or use Escape to cancel a pending operation.
- History shares unchanged data between revisions. The displayed PDF is replaced only once its new page has been rendered.

**Italiano**

- Nei PDF pesanti Annulla, Ripeti e Incolla preparano la pagina in sottofondo. Puoi usare i comandi in sequenza o premere Esc per fermare l’operazione in corso.
- La cronologia condivide i dati tra revisioni. La sostituzione avviene solo quando la nuova pagina è pronta.

## 2.9.0

**English**

- Keep typing while Studio PDF checks text and paragraph changes in large documents. A late preview cannot overwrite a newer draft.
- Press Return and choose the next text box. Studio PDF keeps the writing tool active until you leave it and waits for verification before applying the next action.
- A window close requested during a pending edit waits for the full operation before asking about unsaved changes.

**Italiano**

- Nei documenti pesanti puoi continuare a scrivere durante i controlli su testi e paragrafi. Una risposta in ritardo lascia intatta la bozza più recente.
- Premi Invio e scegli la prossima casella. Lo strumento di scrittura rimane attivo e l’azione successiva attende la verifica.
- La chiusura della finestra attende la fine delle operazioni in corso prima di chiedere cosa fare delle modifiche non salvate.

## 2.8.9

**English**

- Resize or rotate objects, and group or move selections on large documents while page checks run in the background.
- Arrow keys also move grouped items. Escape cancels a pending change, and Save waits for the checked position.

**Italiano**

- Ridimensionamento, rotazione, raggruppamento e spostamento delle selezioni nei documenti pesanti con controlli in sottofondo.
- Le frecce spostano anche i gruppi. Esc annulla una modifica in corso e Salva attende la verifica della posizione.

## 2.8.8

**English**

- Grab a photo again immediately after dropping it, including on a neighbouring page in a large PDF.
- The arrow keys and alignment guides use the position on screen. Hold Option to move freely.
- Rapid adjustments to one photo are combined. Save waits for the final position to pass the document checks.
- Opening from a disk image also works through macOS temporary folder aliases.

**Italiano**

- Nei PDF pesanti puoi riprendere una foto appena la lasci, anche sulla pagina accanto.
- Frecce e guide di allineamento seguono la posizione visibile. Tieni premuto Opzione per spostare liberamente la foto.
- Le correzioni ravvicinate sulla stessa foto si possono annullare insieme. Salva attende i controlli sulla posizione definitiva.
- Il lettore si avvia anche dai dischi di installazione montati tramite i percorsi temporanei di macOS.

## 2.8.7

**English**

- Drag a photo within a large PDF page or onto a neighbouring page. A preview follows the pointer while Studio PDF checks the move in the background.
- Press Esc to cancel a pending move. If you choose Save while checks are running, Studio PDF waits for them to pass before writing the file.
- Overlapping photos get separate previews. If a preview is unavailable, an outline shows the proposed position. A failed check leaves the previous version intact.

**Italiano**

- Nei PDF pesanti puoi trascinare una foto sulla stessa pagina o su quella accanto. L’anteprima segue il puntatore e Studio PDF verifica lo spostamento in background.
- Premi Esc per annullare uno spostamento in corso. Se premi Salva durante i controlli, Studio PDF scrive il file solo dopo l’esito positivo.
- Le foto sovrapposte hanno anteprime separate. Se l’anteprima non è disponibile, un contorno indica la nuova posizione. Se la verifica fallisce, il documento resta invariato.

## 2.8.6

**English**

- Move text, photos and graphics faster in large PDFs. Studio PDF prepares the new preview while it checks the edit.
- The next move can reuse checks on unchanged data. Studio PDF still verifies the page before showing the result.
- Undo more consecutive moves in large files. Where possible, the history keeps only the blocks that changed, within the same memory budget.

**Italiano**

- Spostare testi, foto e grafiche nei PDF pesanti è più veloce. Studio PDF prepara la nuova anteprima mentre controlla la modifica.
- Per gli spostamenti successivi, Studio PDF riutilizza le verifiche sui dati rimasti identici e controlla la pagina prima di mostrare il risultato.
- Puoi annullare più spostamenti consecutivi nei file grandi. Quando possibile, la cronologia conserva solo i blocchi modificati, con lo stesso limite di memoria.

## 2.8.5

**English**

- Studio PDF prepares up to two nearby pages for editing while you read. Visible pages take priority, and switching documents or editing clears the old previews.
- Selecting text, photos and graphics in large PDFs reuses information from the page reader. Text changes are previewed after a short pause while you type.
- Dragging the rotation handle snaps near quarter turns. You can still enter an exact angle.
- A light trackpad tap selects an object on another visible page in a spread or in either scrolling direction.

**Italiano**

- Mentre leggi, Studio PDF prepara fino a due pagine vicine per la modifica. Le pagine visibili hanno la precedenza. Se modifichi il PDF o cambi documento, le vecchie anteprime vengono scartate.
- Nei PDF pesanti, la selezione di testi, foto e grafiche riutilizza le informazioni già lette. L’anteprima del testo si aggiorna dopo una breve pausa nella digitazione.
- Trascinando la maniglia, la rotazione si aggancia vicino ai multipli di 90°. Puoi sempre inserire un angolo preciso.
- Un tocco leggero sul trackpad seleziona un oggetto su un’altra pagina visibile nelle viste affiancata, verticale e orizzontale.

## 2.8.4

**English**

- Large PDFs scroll more smoothly in both directions. Studio PDF loads visible pages first and reuses the open document as you scroll.
- When you go back, recent previews and editable pages can appear from memory. The cache has separate size limits for each and clears when the document changes.
- Pages with thousands of vector paths use less memory during analysis. You can see the page while Studio PDF prepares its editing tools.

**Italiano**

- Lo scorrimento verticale e orizzontale è più fluido nei PDF pesanti. Studio PDF carica prima le pagine visibili e riutilizza il documento già aperto.
- Quando torni indietro, puoi rivedere le anteprime e le pagine modificabili conservate in memoria. L’app limita lo spazio dedicato a ciascuna e scarta le copie quando il documento cambia.
- Le pagine con migliaia di tracciati vettoriali richiedono meno memoria durante l’analisi. Puoi leggerle mentre Studio PDF prepara gli strumenti di modifica.

## 2.8.3

**English**

- Large PDF catalogs open faster and use less memory. The reader loads data for the current page as needed.
- In horizontal and vertical scrolling views, visible pages load together. Scroll with the mouse or trackpad to continue reading. The bottom page arrows are hidden in both views.
- Drag a picture, text, logo, compatible group or handwritten signature onto another visible page. Release over the page to move the selection, or over the gray margin to keep it on its original page. Press ⌘Z to undo the move on both pages.

**Italiano**

- I cataloghi PDF pesanti si aprono più rapidamente e occupano meno memoria. Il lettore carica i dati della pagina quando servono.
- Nello scorrimento orizzontale e verticale le pagine visibili si caricano insieme. Per proseguire usa la rotella o il trackpad. In queste due viste le frecce in basso sono nascoste.
- Trascina una foto, un testo, un logo, un gruppo compatibile o una firma a mano su un’altra pagina visibile. Rilascia sul foglio per trasferire la selezione o nel margine grigio per lasciarla associata alla pagina di partenza. Con ⌘Z annulli lo spostamento su entrambe le pagine.

## 2.8.2

**English**

- PDFs opened from Finder load in the background. For larger files, follow the progress and press Esc or Cancel to stop. The new tab appears when the first page is ready.
- Fixed a crash when choosing a PDF during a trackpad gesture. Open, Merge and Batch now use the macOS picker without interrupting gesture handling.
- Right-click selected text, pictures, graphics or compatible groups and choose Rotate Selection. Enter a custom angle in Properties. Positive values turn clockwise.
- Drag the circular handle above a photo to rotate it. Hold Shift to snap to 15° increments. Press Esc to cancel or ⌘Z to undo.
- Drag an object past the page edge to park it in the gray workspace. After reopening a PDF, use **View → Select Off-Page Object** and **View → Bring Selection Back to Page**. Off-page content stays in the file. Only the part on the page prints.
- Switch to English in Settings for the editing tools, menus, dialogs, alerts and update notifications. Document text and filenames stay in their original language.

**Italiano**

- I PDF aperti dal Finder si caricano in background. Per i file più pesanti puoi controllare l’avanzamento e premere Esc o Annulla. La nuova scheda compare quando la prima pagina è pronta.
- Corretto un arresto durante la scelta di un PDF con gesti del trackpad in corso. Apri, Unisci e In lotto usano il selettore di macOS senza interrompere la gestione dei gesti.
- Seleziona testo, foto, grafica o un gruppo compatibile e scegli Ruota selezione con il tasto destro. Nelle proprietà puoi anche indicare l’angolo in gradi. Un valore positivo ruota in senso orario.
- Trascina la maniglia circolare sopra la foto per ruotarla. Tieni premuto Maiuscole per procedere a scatti di 15°. Esc interrompe il gesto e ⌘Z annulla la rotazione.
- Trascina un elemento oltre il bordo per appoggiarlo nel margine grigio. Alla riapertura del PDF puoi usare **Vista → Seleziona elemento fuori pagina** e **Vista → Riporta selezione sul foglio**. Il contenuto esterno resta nel file. In stampa si vede solo la parte sul foglio.
- La lingua inglese si applica ai comandi di modifica, ai menu, alle finestre, ai messaggi di errore e alle notifiche di aggiornamento. Il testo dei documenti e i nomi dei file restano nella lingua originale.

## 2.8.1

**English**

- Choose Italiano or English under Settings → Appearance. Studio PDF remembers the language on this Mac without changing document contents. Main menus, ribbon categories and common panels are bilingual. Some technical messages remain in Italian.
- A Homebrew cask is available through the project’s own tap. The DMG is locally signed and has not been notarized by Apple.

**Italiano**

- In Impostazioni → Aspetto scegli Italiano o English. La preferenza resta sul Mac e non modifica il testo dei PDF. I menu principali, le categorie e i pannelli più usati sono bilingui. Alcuni messaggi tecnici restano in italiano.
- Aggiunto il cask per Homebrew nel repository del progetto. Il DMG conserva la firma locale e non è notarizzato da Apple.

## 2.8.0

**English**

- Use Modifica → Trova e sostituisci (⌥⌘F) or the search panel. Preview changes on one page or across the document, choose rows and undo the operation in one step.
- Match whole words or case, including text split into compatible fragments. Works on editable text, up to 512 rows per operation and 8,192 characters per row.
- Adjust space before and after paragraphs independently of line spacing.

**Italiano**

- Apri Modifica → Trova e sostituisci (⌥⌘F) o il pannello Cerca. Scegli la pagina corrente o tutto il documento, controlla l’anteprima e seleziona le righe da modificare. Puoi annullare l’intera operazione in un passaggio.
- La ricerca riunisce i frammenti di testo compatibili e permette di distinguere maiuscole e parole intere. Lavora sul testo modificabile, fino a 512 righe per volta e 8.192 caratteri per riga.
- In Paragrafo puoi regolare lo spazio prima e dopo ciascun paragrafo, mantenendo l’interlinea per gli a capo automatici.

## 2.7.2

**English**

- New visual regression tests cover paragraph wrapping and repeated edits in table cells before distribution.
- Tests compare pixels at two resolutions outside the edited area and on a second page sharing the same resources, including masks and transparency. Editor and controls remain as in 2.7.1.

**Italiano**

- Nuovi test visivi prima della distribuzione controllano come cambia un paragrafo quando va a capo e come vengono modificate più celle di una tabella.
- A due risoluzioni vengono confrontati i pixel fuori dalla zona modificata e sulla pagina che condivide gli stessi contenuti, inclusi sfondi, maschere e trasparenze. Restano invariati i comandi e l’editor della 2.7.1.

## 2.7.1

**English**

- Session recovery keeps vertical or horizontal scrolling, upright display and the active page in a two-page spread.
- Password prompts now reflect the reader’s response. Read errors, unsupported protection and timeouts are reported separately.

**Italiano**

- Il recupero della sessione conserva lo scorrimento verticale o orizzontale, l’orientamento della vista e la pagina attiva nella coppia affiancata.
- La richiesta di password appare quando il lettore segnala che il PDF la richiede. Errori di lettura, protezioni non supportate e tempi di attesa scaduti hanno messaggi distinti.

## 2.7.0

- **Page views.** Keep editing in a vertical or horizontal scroll view. In two-page view, select either page and advance one page at a time, from 1–2 to 2–3.
- **Navigation.** Smoother scrolling through long PDFs and steadier zoom.
- **Protected PDFs.** Fixed an opening issue when entering a valid password. Document permissions still apply.
- **Quick clicks.** Temporary messages without buttons now let clicks through, even when you select two nearby shapes in quick succession.
- **Local diagnostics.** In **Impostazioni → Privacy**, you can opt in to preview a brief error report. You can copy or discard it. This release cannot send reports.

### Italiano

- **Viste.** Puoi modificare il PDF mantenendo lo scorrimento verticale o orizzontale. Nella vista affiancata puoi intervenire su ciascuna pagina e avanzare di una pagina alla volta, da 1–2 a 2–3.
- **Navigazione.** Scorrimento più fluido nei PDF lunghi e zoom più stabile.
- **PDF protetti.** Corretto un problema di apertura con password valida. Restano in vigore i permessi del documento.
- **Clic rapidi.** Gli avvisi temporanei senza pulsanti lasciano passare i clic sul documento anche quando selezioni due forme vicine in rapida successione.

In Impostazioni → Privacy puoi scegliere se preparare rapporti di errore sul Mac. La funzione è disattivata all’inizio. Per gli errori riconosciuti puoi esaminare la versione dell’app, la versione principale di macOS e due codici per operazione ed errore. Puoi copiare il rapporto sul Mac o scartarlo. Il documento, il percorso, la firma e il testo dell’errore restano esclusi.

L’invio è disabilitato in questa versione. L’eventuale attivazione richiederà una nuova versione dopo la revisione del servizio e un consenso specifico per ogni rapporto.

## 2.6.0

Studio PDF segue Aumenta contrasto e Riduci movimento di macOS. Usa Home e Fine oppure ⌘↑ e ⌘↓ per passare alla prima o all’ultima pagina quando non stai scrivendo. Le miniature hanno un indicatore di selezione da tastiera.

Per rendere più rapido il ritorno alle pagine già viste, Studio PDF conserva fino a due anteprime aggiuntive della stessa revisione, entro 32 MiB di texture. Il cambio di documento o una modifica rende inutilizzabili le anteprime precedenti.

## 2.5.0

In Protezione → Firma digitale puoi verificare le date del certificato prima di firmare. Il rapporto copiabile distingue l’integrità dei dati, le revisioni successive alla firma, il periodo di validità e la fiducia nella catena sul Mac. La verifica locale mostra anche l’impronta SHA-256 del certificato.

Il controllo offline non accerta la revoca, la marca temporale o la qualifica della firma. Il risultato dipende dai certificati disponibili sul Mac e da quelli inclusi nella firma.

## 2.4.0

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

## 2.3.0

Le firme tracciate con Trackpad o Disegna si possono selezionare anche dopo la riapertura del PDF. Trascina per spostarle, usa le frecce o scegli Riduci e Ingrandisci. Le maniglie conservano le proporzioni. Funziona anche sulle firme compatibili delle versioni precedenti e lascia protette le firme digitali.

Durante la modifica di una riga di testo, Tab e Maiusc+Tab passano alla riga successiva o precedente della stessa pagina. I gruppi restano separati. Se un controllo impedisce la modifica, la bozza rimane nell’editor.

In OCR → Solo testo puoi rileggere il testo riconosciuto da Apple Vision, filtrare le righe con numeri o con correzioni, ripristinare una riga, copiare il testo o esportare il TXT. Le correzioni lasciano invariato il PDF.

## 2.2.0

In Compila e Firma → Riconosci campi puoi esaminare la pagina corrente, compilare campi PDF vuoti e trasformare righe o caselle riconosciute in campi modificabili. I suggerimenti usano il profilo locale solo quando li richiedi. Controlla l’anteprima e scegli Applica. Un solo Annulla ripristina la pagina.

Il controllo confronta anche le aree esterne ai campi. Il riconoscimento esclude scansioni, moduli XFA dinamici e campi condivisi o protetti. I suggerimenti lasciano intatti i valori già compilati.

## 2.1.0

Apri Compila e Firma → Firma o E-Sign → La mia firma. In Trackpad porta il puntatore sul riquadro, premi Spazio e firma con il dito senza premere. In iPhone o iPad scegli Aggiungi disegno e tocca Fine sul dispositivo. Puoi usare Apple Pencil su un iPad compatibile. Per Continuity servono lo stesso account Apple con autenticazione a due fattori, Wi-Fi e Bluetooth.

Puoi anche importare una foto, togliere il bianco della carta, ruotarla, ritagliare i margini o ripristinare l’originale. Controlla l’anteprima e scegli Posiziona. Un clic inserisce la firma, un trascinamento sceglie la dimensione. Il profilo si salva sul Mac solo su richiesta. La firma grafica è distinta dalla firma digitale con certificato.

## 2.0.13

In Modifica, fai doppio clic sui dati salvati in un blocco di solo testo per correggerli. Puoi anche spostare il blocco, ridimensionarlo o eliminarlo. Studio PDF controlla che il resto della pagina rimanga invariato e conserva le altre copie di uno stesso blocco. I contenuti misti, nascosti o con ritagli non isolabili restano protetti.

In Modulistica → Firma, il riquadro vuoto mostra l’etichetta scelta. Selezionalo per spostarlo con il mouse o con le frecce e per ridimensionarlo. Il doppio clic consente di rinominarlo. Le firme digitali già applicate restano protette.

## 2.0.12

Le Impostazioni riuniscono Aspetto, Recupero automatico, Versioni precedenti e Aggiornamenti in quattro schede. L’accento scelto fra Ambra, Blu e Giada si applica ai controlli in Classico e Liquid Glass.

Dividi il PDF separa il metodo dalle pagine e mostra quante parti verranno create per i tagli manuali e a intervallo fisso. I pannelli di dialogo hanno titoli, margini, campi e pulsanti coordinati.

Le tendine di scelta usano i menu di macOS. Da macOS 14 le tavolozze native offrono 56 colori e resta disponibile la scelta RGB. L’ordine dei comandi non cambia. Nessun invio di telemetria.

## 2.0.11

Senza un PDF aperto, Studio PDF resta nella Home. Le categorie rimangono al loro posto e si attivano quando apri o crei un documento. Chiudendo l’ultimo PDF torni alla Home.

Classico e Liquid Glass condividono icone, gruppi di comandi e animazioni. File e Home hanno lo stesso diametro dei comandi rapidi. Nella scheda Pagina le icone di Dimensione, Margine ed Esporta immagini sono equidistanti. I nomi dei PDF sono centrati nelle schede finché la × è nascosta. L’illustrazione della Home e il pulsante Apri un file seguono il colore scelto in entrambi gli stili.

## 2.0.10

La barra Isole di Liquid Glass riunisce i comandi affini. Le etichette restano visibili e l’ordine delle categorie è invariato. Il selettore scorre fra le categorie e segue l’opzione Riduci movimento di macOS.

Le frecce di navigazione sono circolari e i bordi del vetro sono più uniformi anche sugli schermi a densità standard. I riflessi della barra seguono il colore scelto fra Ambra, Blu e Giada. L’icona del Dock segue l’aspetto scelto in macOS.

Nell’editor foto ingrandisci fino a 16× i dettagli con due dita sul trackpad, con ⌘ o Ctrl e la rotella, oppure con − e +. Tieni premuta la barra spaziatrice e trascina per esplorare la foto. Adatta mostra di nuovo l’immagine intera. Il pennello traccia un segno continuo che resta dentro la foto, senza accumulare intensità durante la stessa passata. «Rimuovi oggetto» riconosce anche lo sfondo trasparente.

Ridimensiona il testo con le maniglie o dal pannello Dimensioni testo. Il corpo del carattere è corretto anche nei testi ruotati. Studio PDF conserva la posizione delle righe vicine e dei frammenti di testo sulla stessa riga. Se la verifica rileva variazioni nel resto della pagina, il documento rimane invariato.

Dalla prossima versione disponibile, Studio PDF può avvisarti anche nel Centro Notifiche del Mac. Al primo avviso puoi scegliere se consentire le notifiche. Restano disponibili la finestra di aggiornamento e il pallino rosso.

## 2.0.9

All’apertura compare un avviso se è disponibile una nuova versione. Se rimandi, fai clic sul **pallino rosso con !** in alto a destra per rivedere le novità e scegliere quando aggiornare.

## 2.0.8

- **Grafica e testo** · Puoi ridimensionare i simboli circolari riconosciuti insieme al loro bordo. Quando modifichi una scritta o un bollino, Studio PDF preserva i colori del resto della pagina e mantiene separate le numerazioni. Se non riesce a isolare la modifica, la interrompe.
- **Liquid Glass** · In **Impostazioni** scegli **Ambra**, **Blu** o **Giada**. Il colore si applica ai comandi e lascia invariato il PDF. Le barre laterali iniziano entrambe sotto le schede. Le dieci icone della Home distinguono anche la creazione di un PDF vuoto dall’unione di più file.
- **Editor foto** · **Rimuovi sfondo automaticamente** rifinisce i contorni e attenua gli aloni. Per una foto su fondo a tinta unita prova **Sfondo uniforme**. Il comando parte dai margini e conserva le aree chiuse. Controlla l’anteprima e usa **Ripristina bordi** per recuperare i dettagli prima di applicare il risultato.

## 2.0.7

Quando cambi carattere, Studio PDF conserva i comandi che disegnano immagini e sfondi e confronta la pagina prima e dopo, escludendo dal controllo solo il testo interessato. Se il testo fa parte di una maschera che modifica la grafica, la modifica viene fermata. Per le spunte codificate come simboli privati, seleziona la scritta accanto per cambiarne il carattere.

In **Modifica** puoi spostare un bollino riconosciuto insieme al bordo, all’ombra, all’eventuale illustrazione e a tutte le righe di testo. La foto sottostante resta al suo posto.

Per creare un gruppo, aggiungi gli elementi alla selezione con **Maiuscole + clic** o **⌘ + clic**. Scegli **Raggruppa** nella barra o premi **⌘G**. Salva il PDF e, quando lo riapri in Studio PDF, ritrovi il gruppo. Per tornare ai singoli elementi scegli **Separa** o premi **⇧⌘G**.

## 2.0.6

In Modifica puoi selezionare loghi, icone e sfondi vettoriali riconosciuti, cambiarne i colori, spostarli o eliminarli. Per raggiungere un fondo coperto dalla foto, scegli la foto e poi Modifica sfondo nel pannello a destra. Il doppio clic apre l’editor foto. Solo se applichi un ritocco la grafica selezionata diventa un’immagine. Un singolo Annulla ripristina la modifica.

## 2.0.5

L’editor foto ora si apre anche sulle immagini ritagliate e sulle foto racchiuse in una cornice PDF singola. Puoi ritoccare, regolare, ritagliare e rimuovere lo sfondo della sola foto selezionata. Studio PDF controlla che gli altri elementi della pagina e i campi dei moduli restino invariati. Il comando Ritaglia apre lo stesso editor sulle immagini con cornice.

## 2.0.4

Ora puoi trascinare le foto ritagliate e quelle racchiuse in una cornice PDF singola. Il ritaglio segue la foto e le didascalie restano ferme. Studio PDF controlla la pagina prima di applicare lo spostamento e lo blocca se il ritaglio è condiviso con altri elementi.

## 2.0.3

Corretto lo spostamento delle foto che poteva annerire celle e campi o spostare altri elementi. Il trascinamento agisce sulla foto in primo piano e rispetta i gruppi espliciti. Studio PDF controlla l’aspetto della pagina prima di confermare la modifica e la annulla se rileva alterazioni estranee. La disposizione dei comandi resta invariata.

## 2.0.2

Pagine e Segnalibri ora si trovano sotto le schede. L’icona ⓘ apre le proprietà del documento. In Liquid Glass le categorie hanno bordi a capsula, i pulsanti con sola icona sono circolari e gli strumenti hanno più spazio tra icone, bordi e scritte.

## 2.0.1

Liquid Glass ora piega e ingrandisce il contenuto dell’app, con dispersione RGB sui bordi. In Impostazioni → Aspetto trovi Luce, Rifrazione, Profondità, Dispersione, Satinatura e Apertura, con anteprima e ripristino. La scrivania resta nascosta. I comandi conservano posizione e nome e il recupero ricorda la barra delle miniature o dei segnalibri per le sessioni create da questa versione.

## 2.0.0

Le miniature si caricano in piccoli gruppi in background sui PDF non cifrati, con una cache limitata e separata per documento. Ricerca e anteprima evitano letture ripetute. Migliorati il contrasto dei comandi e la transizione del pannello foto. Restano invariati ordine, nomi e posizione dei comandi, con Liquid Glass e Classico selezionabili.

## 1.9.0

Liquid Glass usa grigi caldi opachi, riflessi satinati e selezioni arancioni. Le transizioni di 190 ms rispettano Riduci movimento. Restano disponibili Classico e modalità scura, con le stesse posizioni dei comandi. Personalizza apre le Impostazioni e la busta apre la condivisione di macOS senza inviare nulla in automatico.

## 1.8.0

Controlli sui permessi e sui metadati, campo di firma digitale posizionabile e verifica dell’integrità delle revisioni. L’esportazione per archivio crea una copia immagine, senza testo selezionabile né moduli interattivi. La conformità PDF/A-2b richiede una verifica positiva con veraPDF locale.

## 1.7.0

Confronta due schede anche con modifiche in corso. Le pagine corrispondenti vengono affiancate e le differenze di testo e immagine evidenziate. In Commento → Avanzato puoi cercare, filtrare, rispondere, impostare lo stato ed esportare il riepilogo in TSV.

## 1.6.0

OCR locale per pagina, intervallo o area da tracciare e ripetere su più pagine. Puoi regolare lingua, orientamento, contrasto e risoluzione, copiare il testo, creare un PDF ricercabile o esportare in Excel le colonne riconosciute. Verifica le celle in anteprima.

## 1.5.0

Excel riceve una scheda Dati con tabelle filtrabili, importi e percentuali. In PowerPoint puoi scegliere tra testo modificabile e aspetto fedele della pagina. In lotto crea copie numerate in background, con annullamento e resoconto. La compressione riconosce le immagini duplicate. Le Impostazioni aperte non bloccano più il riavvio.

## 1.4.0

Segnalibri PDF navigabili, estrazione di pagine in ordine personalizzato e divisione in parti per intervalli, numero di pagine o segnalibri principali. Puoi riordinare gli oggetti in primo piano e sullo sfondo e raggrupparli per spostarli insieme.

## 1.3.0

Il timbro clone segue il movimento tra tratti, con lente e correzione locale di luce e colore. Per lo sfondo puoi selezionare un colore, regolare la tolleranza e attenuare gli aloni. Ottimizza scansione corregge le ombre a colori, in grigio o in bianco e nero.

## 1.2.0

Compila e Firma permette di aggiungere spunte e croci, disegnare una firma grafica e salvare una copia firmata. Con Tab e Maiusc-Tab passi tra i campi della pagina. Migliorata la gestione dei campi a più righe e delle proprietà ereditate.

## 1.1.0

In Paragrafo puoi formattare una parola o una selezione dalla barra dei caratteri, giustificare il testo e impostare rientri, elenchi puntati e numerati. Il recupero conserva gli stili della bozza. Nel PDF definitivo i segmenti restano oggetti di testo distinti.

## 1.0.1

Le foto conservano il blocco delle dimensioni dopo le modifiche al testo e al ripristino della sessione. Una volta riattivate le proporzioni, i bordi riprendono subito il rapporto originale. Avviso più chiaro per i caratteri incompatibili.

## 1.0.0

Il salvataggio rileva anche modifiche esterne della stessa lunghezza. Il recupero conserva i font di sistema e protegge le bozze anche se l’app si interrompe durante il riavvio. I PDF generati chiedono di essere salvati. Il controllo manuale cerca le release appena pubblicate. Categorie e comandi restano nelle stesse posizioni.

## 0.9.3

Modalità scura indipendente da Classico e Liquid Glass e barra scorrevole nelle finestre strette. Il menu File offre Condividi e Versioni precedenti con cronologia locale facoltativa. Il menu Finestra apre istantanee PDF in sola lettura. Word conserva anche le scansioni con scritte sovrapposte.

## 0.9.2

L’OCR di Apple Vision crea PDF ricercabili o testo TXT da documenti e foto, con avanzamento e annullamento. PDF a Word offre contenuto modificabile o una copia visiva delle pagine. PDF a Excel riconosce tabelle semplici in fogli separati.

## 0.9.1

Nell’editor foto trovi regolazioni di luce e colore, maschere, confronto con l’originale, raddrizzamento e correzione prospettica. Rimuovi oggetto interpola i colori vicini ed è adatto a piccoli difetti. È disponibile anche l’apertura di immagini HEIC e HEIF.

## 0.9.0

Il pulsante ¶ e il menu Paragrafo permettono di includere righe vicine, regolare larghezza, allineamento e interlinea e vedere l’anteprima. Puoi scegliere un font compatibile quando quello del PDF è incompleto. Ogni blocco usa uno stile uniforme e resta sulla stessa pagina.

## 0.8.7

⌘S salva il documento aperto, ⇧⌘S cambia nome e ⌥⌘S salva una copia separata. Il recupero automatico conserva le bozze in locale. La cronologia limita la memoria usata dai PDF grandi.
