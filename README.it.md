<p align="center">
  <a href="README.md">English</a> · <strong>Italiano</strong>
</p>

<h1 align="center">
  <img src="strumenti/studio-pdf.svg" width="100%" alt="Studio PDF · Editor PDF per macOS 13 e successivi · Apple silicon e Intel">
</h1>

<p align="center">
  <strong>Correggi il testo, ritocca le foto e firma i PDF sul Mac.</strong><br>
  Gratuito e open source · macOS 13+ · Apple silicon e Intel · Italiano e inglese
</p>

<p align="center">
  <a href="https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.8.2/Studio-PDF-2.8.2-universale.dmg"><img src="strumenti/scarica-mac.svg" width="216" alt="Scarica Studio PDF 2.8.2 per Mac · DMG universale"></a>
  <a href="#novità-della-282"><img src="strumenti/novita.svg" width="184" alt="Novità di Studio PDF 2.8.2"></a>
</p>

## Perché Studio PDF?

| Operazione | Cosa puoi fare |
| --- | --- |
| Correggere un PDF | Modifica una riga, sposta una foto o raggruppa la grafica. Per le modifiche supportate, Studio PDF controlla che il resto della pagina resti invariato. |
| Cercare in una scansione | L’OCR di Apple Vision riconosce il testo sul Mac. Puoi rileggerlo o creare un PDF ricercabile. |
| Confrontare due versioni | Usa **Commento → Confronta** per vedere le differenze di testo e immagini tra due bozze, anche prima di salvare. |
| Oscurare dati riservati | Seleziona un’area con **Protezione → Crea redazione** e scegli **Applica redazione** per rimuovere i contenuti. **Sbianca** si limita a coprirli. |
| Convertire più file | Seleziona i PDF nel Finder o usa Comandi Rapidi per comprimerli, estrarre testo o esportarli in Word, Excel e PowerPoint. |
| Lavorare sul Mac | Non serve un account. Anteprime, ricerca e conversioni in lotto usano un processo isolato. L’app non invia rapporti diagnostici. |

## Primi passi

Apri il **[DMG universale](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.8.2/Studio-PDF-2.8.2-universale.dmg)**, trascina **Studio PDF** in **Applicazioni** e aprilo. Se lo usi già, scegli **Studio PDF → Verifica aggiornamenti…** per cercare gli aggiornamenti firmati.

> [!NOTE]
> **Primo avvio.** L’app ha una firma locale e non è notarizzata da Apple. Verifica la provenienza e l’[impronta SHA-256](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases/download/v2.8.2/Studio-PDF-2.8.2.sha256).
> Se al primo avvio macOS non può verificare lo sviluppatore e ti fidi della copia, scegli **Impostazioni di Sistema → Privacy e sicurezza → Apri comunque**. [Guida alla sicurezza di Apple](https://support.apple.com/it-it/102445).

**Prova una modifica.** Scegli **☰ → Apri i due esempi**. Passa alla scheda **A-origine** e seleziona **Modifica**. Fai doppio clic su una riga, correggi il testo e premi <kbd>Invio</kbd>. Con **File → Salva una copia…** ottieni un PDF separato.

### Homebrew

La lingua si sceglie in **Studio PDF → Impostazioni… → Aspetto**. Per installare da Homebrew puoi usare il cask del progetto. Leggilo prima di autorizzarlo. Se usi una versione precedente di Homebrew senza il comando trust, ometti la seconda riga.

```sh
brew tap elusorylocket5/studio-pdf https://github.com/ElusoryLocket5/Studio-PDF-Public
brew trust --cask elusorylocket5/studio-pdf/studio-pdf
brew install --cask elusorylocket5/studio-pdf/studio-pdf
```

## Classico o Liquid Glass

Scegli lo stile in **Studio PDF → Impostazioni… → Aspetto**. Gli strumenti restano nella stessa posizione. Fai clic sulle immagini per ingrandirle.

| Classico | Liquid Glass |
| :---: | :---: |
| [![Studio PDF con la barra in stile Classico](strumenti/studio-classico.png)](strumenti/studio-classico.png) | [![Studio PDF con la barra in stile Liquid Glass](strumenti/studio-glass.png)](strumenti/studio-glass.png) |

## Novità della 2.8.2

- I PDF aperti dal Finder si caricano in background. Per i file più pesanti puoi controllare l’avanzamento e premere Esc o Annulla. La nuova scheda compare quando la prima pagina è pronta.
- Corretto un arresto durante la scelta di un PDF con gesti del trackpad in corso. Apri, Unisci e In lotto usano il selettore di macOS senza interrompere la gestione dei gesti.
- Seleziona testo, foto, grafica o un gruppo compatibile e scegli Ruota selezione con il tasto destro. Nelle proprietà puoi anche indicare l’angolo in gradi. Un valore positivo ruota in senso orario.
- Trascina la maniglia circolare sopra la foto per ruotarla. Tieni premuto Maiuscole per procedere a scatti di 15°. Esc interrompe il gesto e ⌘Z annulla la rotazione.
- Trascina un elemento oltre il bordo per appoggiarlo nel margine grigio. Alla riapertura del PDF puoi usare **Vista → Seleziona elemento fuori pagina** e **Vista → Riporta selezione sul foglio**. Il contenuto esterno resta nel file. In stampa si vede solo la parte sul foglio.
- La lingua inglese si applica ai comandi di modifica, ai menu, alle finestre, ai messaggi di errore e alle notifiche di aggiornamento. Il testo dei documenti e i nomi dei file restano nella lingua originale.

[Cronologia completa](CHANGELOG.md) · [Tutte le versioni e le impronte di verifica](https://github.com/ElusoryLocket5/Studio-PDF-Public/releases)

<details>
<summary><strong>Modifica, firma e scorciatoie da tastiera</strong></summary>

| Operazione | Comando |
| --- | --- |
| Aggiungere più caselle di testo | Scegli **Modifica → Aggiungi testo**, premi <kbd>Invio</kbd> dopo ogni inserimento e fai clic nel punto successivo. <kbd>Esc</kbd> disattiva lo strumento e annulla la riga ancora da confermare. |
| Selezionare e copiare il testo | Scegli **Modifica → Seleziona testo**, trascina sulle parole, poi premi <kbd>⌘C</kbd>. |
| Raggruppare o separare gli oggetti | Tieni premuto <kbd>⇧</kbd> mentre fai clic. Premi <kbd>⌘G</kbd> per raggruppare oppure <kbd>⇧⌘G</kbd> per separare. |
| Spostare un oggetto | Usa le frecce per spostarlo di 1 punto o tieni premuto <kbd>⇧</kbd> per 10 punti. Per ignorare le guide di allineamento, trascina tenendo premuto <kbd>⌥</kbd>. |
| Compilare e firmare | **Compila e Firma → Riconosci campi** individua i campi compatibili. Con **Firma** puoi disegnare sul trackpad, su iPhone o su iPad. Per firmare con un certificato scegli **Protezione → Firma digitale**. |
| Configurare Comandi Rapidi | Copia lo script da **In lotto → Finder e Comandi Rapidi** nell’azione **Esegui script shell**. Passa i file come argomenti. |
| Salvare il lavoro | <kbd>⌘S</kbd> salva il file corrente. <kbd>⇧⌘S</kbd> salva con nome e passa al nuovo file. <kbd>⌥⌘S</kbd> salva una copia e lascia aperto l’originale. |

</details>

<details>
<summary><strong>Privacy, recupero e limiti</strong></summary>

- L’anteprima del rapporto contiene la versione dell’app, la versione principale di macOS e due codici per operazione ed errore. Restano esclusi PDF, percorso, firma e testo dell’errore. La ricerca di aggiornamenti contatta GitHub.
- Il recupero riparte dall’ultima bozza locale completa. Applica i ritocchi fotografici prima di riavviare. La cronologia facoltativa è inizialmente disattivata e conserva copie sul Mac senza cifratura aggiuntiva.
- Nei PDF cifrati compatibili aperti in sola lettura, **Autorizza modifica…** richiede la password del proprietario e crea una **copia senza cifratura**. Anche le bozze della copia restano in chiaro. I PDF firmati digitalmente restano protetti.
- Applica la redazione su una copia e verifica il risultato salvato prima di condividerlo. La redazione può eliminare oggetti interi, metadati e allegati. Per rimuovere automaticamente lo sfondo di una foto serve macOS 14 o successivo.
- L’isolamento riguarda specifiche operazioni di lettura e in lotto. La modifica, il salvataggio e alcune esportazioni avvengono nel processo principale. Leggi i [limiti del lettore](BUILD.md#isolamento-e-limiti-del-lettore).

</details>

## Sorgenti e contributi

Studio PDF usa Rust, egui, AppKit, Apple Vision e PDFium. La [guida alla compilazione](BUILD.md) descrive dipendenze, test e creazione del pacchetto. Per segnalare un problema, indica le versioni dell’app e di macOS, i passaggi per riprodurlo e il risultato atteso. Usa un [documento di esempio](output/pdf) ed evita di condividere file privati o password.

[Licenza GNU GPL v3](LICENSE) · [Dipendenze e licenze](THIRD_PARTY.md) · [Test](tests)
