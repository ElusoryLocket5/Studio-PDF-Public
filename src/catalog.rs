//! Coordinate dei centri delle icone nelle dieci acquisizioni a zoom 100%.
pub struct Entry {
    pub center: f32,
    pub label: &'static str,
    pub icon: &'static str,
    pub command: &'static str,
    pub arrow: bool,
}
const fn entry(
    x: i32,
    label: &'static str,
    icon: &'static str,
    command: &'static str,
    arrow: bool,
) -> Entry {
    Entry {
        center: x as f32,
        label,
        icon,
        command,
        arrow,
    }
}
pub const BARS: [&[Entry]; 10] = [
    &[
        entry(64, "Pagina singola", "paper", "single", true),
        entry(171, "Schermo intero", "expand", "full", false),
        entry(260, "Affiancata", "spread", "spread", false),
        entry(373, "Adatta pagina", "fit", "fit", false),
        entry(478, "Adatta larghezza", "width", "width", false),
        entry(591, "Dimensione reale", "real", "actual", false),
        entry(712, "Ruota vista", "rotate", "rotate", false),
        entry(817, "Istantanea", "camera", "snapshot", false),
        entry(939, "Leggi ad alta voce", "speaker", "read", false),
    ],
    &[
        entry(34, "Nuovo", "paper", "new", true),
        entry(118, "File in PDF", "file", "convert", false),
        entry(214, "Scansione in PDF", "scan", "scan", false),
        entry(323, "Appunti in PDF", "clip", "clipboard", false),
        entry(425, "Unisci", "combine", "merge", false),
        entry(493, "Dividi il PDF", "extract", "split", false),
        entry(573, "Comprimi", "compress", "compress", false),
        entry(676, "PDF a Word", "word", "docx", false),
        entry(761, "PDF a Excel", "excel", "xlsx", false),
        entry(862, "PDF a PowerPoint", "power", "pptx", false),
        entry(976, "PDF a Immagine", "photo", "png", false),
        entry(1091, "Avanzato", "multi", "advanced_convert", true),
    ],
    &[
        entry(31, "Firma", "sign", "signature", true),
        entry(101, "Iniziali", "initial", "initial", true),
        entry(199, "Nome firmatario", "user", "name", false),
        entry(291, "Data firma", "date", "date", false),
        entry(408, "Riconosci campi", "fields", "smart-fill", false),
    ],
    &[
        entry(56, "Aggiungi testo", "text", "text", false),
        entry(166, "Inserisci immagine", "photo", "image", false),
        entry(273, "Collegamento", "link", "url", false),
        entry(395, "Copia formato", "paint", "format", false),
        entry(520, "Seleziona testo", "select", "select", false),
        entry(648, "Numero pagina", "number", "number", false),
        entry(734, "Filigrana", "water", "watermark", false),
        entry(
            852,
            "Intestazione e piè di pagina",
            "footer",
            "footer",
            false,
        ),
        entry(984, "Numeri Bates", "bates", "bates", false),
        entry(1143, "Rimuovi contrassegni pagina", "clear", "unmark", true),
        entry(1333, "Controllo ortografico", "spell", "spell", true),
        entry(1472, "Righello", "ruler", "ruler", false),
        entry(1531, "Griglia", "grid", "grid", false),
    ],
    &[
        entry(49, "Inserimento", "insert", "insert", false),
        entry(116, "Estrai", "extract", "extract", false),
        entry(184, "Sostituzione", "width", "replace", false),
        entry(255, "Muovi", "move", "move", false),
        entry(308, "Inverti", "extract", "reverse", false),
        entry(362, "Sfondo", "bucket", "background", false),
        entry(435, "Dimensione", "size", "size", false),
        entry(517, "Margine", "margin", "margin", false),
        entry(599, "Esporta immagini", "photo", "images", false),
        entry(733, "Ritaglia pagina", "crop", "crop", false),
        entry(831, "Rimuovi taglio", "uncrop", "restore", false),
    ],
    &[
        entry(31, "Testo", "text", "free", false),
        entry(117, "Evidenzia", "marker", "highlight", true),
        entry(178, "Barra", "strike", "strike", false),
        entry(240, "Sottolinea", "underline", "underline", false),
        entry(349, "Nota adesiva", "note", "note", false),
        entry(422, "Matita", "pen", "ink", false),
        entry(482, "Allegato", "attach", "attachment", false),
        entry(545, "Timbro", "stamp", "stamp", false),
        entry(598, "Linea", "line", "line", true),
        entry(666, "Ovale", "ellipse", "oval", true),
        entry(744, "Avanzato", "measure", "advanced_comment", true),
        entry(829, "Sbianca", "erase", "white", false),
        entry(922, "Confronta", "compare", "compare", false),
        entry(1044, "Esporta commenti", "export", "comments", false),
    ],
    &[
        entry(74, "Restringi permessi", "lock", "permissions", false),
        entry(213, "Firma digitale", "certificate", "digital", false),
        entry(333, "Crea redazione", "erase", "redact", false),
        entry(442, "Applica redazione", "erase", "redapply", false),
        entry(547, "Cerca e redigi", "search", "redsearch", false),
        entry(676, "Rimuovi metadati", "metadata", "metadata", false),
        entry(765, "Sanifica", "clean", "sanitize", false),
    ],
    &[
        entry(51, "Campo testo", "field", "field", false),
        entry(156, "Casella combinata", "combo", "combo", false),
        entry(260, "Casella lista", "list", "list", false),
        entry(328, "Firma", "signature", "sigfield", false),
        entry(416, "Casella di controllo", "check", "check", false),
        entry(527, "Pulsante radio", "radio", "radio", false),
        entry(611, "Pulsante", "button", "button", true),
        entry(741, "Evidenzia campi", "fields", "fields", false),
        entry(858, "Dati modulo", "data", "data", true),
        entry(941, "Reset", "undo", "reset", false),
    ],
    &[
        entry(69, "Firma il documento", "certificate", "esignsign", false),
        entry(184, "Richiedi la firma", "send", "esignrequest", false),
        entry(311, "Posta in arrivo", "inbox", "inbox", true),
        entry(421, "La mia firma", "signature", "my_signature", false),
        entry(521, "Gestisci firmatari", "users", "signers", false),
    ],
    &[
        entry(46, "Documento", "note", "ocr", false),
        entry(157, "Scansiona e riconosci", "recognize", "scanocr", false),
        entry(283, "Immagine esterna", "photo", "ocrimage", false),
        entry(411, "Opzioni OCR", "ocr", "ocrsettings", false),
    ],
];
pub const HELP: &[(&str, &str)] = &[
    (
        "permissions",
        "Verifica le restrizioni o salva una copia protetta con password e permessi.",
    ),
    (
        "digital",
        "Firma con un’identità PKCS#12, scegli dove mostrare il riquadro o verifica le firme presenti.",
    ),
    (
        "redact",
        "Traccia le aree da rimuovere; poi scegli Applica redazione.",
    ),
    (
        "redapply",
        "Applica la rimozione permanente delle aree marcate.",
    ),
    (
        "redsearch",
        "Cerca il testo e prepara le marcature da controllare.",
    ),
    (
        "sanitize",
        "Rimuovi dati nascosti, allegati, azioni e metadati.",
    ),
    (
        "scan",
        "Acquisisci pagine dallo scanner nel pannello macOS.",
    ),
    (
        "scanocr",
        "Acquisisci dallo scanner e riconosci il testo con OCR.",
    ),
    (
        "my_signature",
        "Configura firma, iniziali e aspetto sul tuo computer.",
    ),
    ("signers", "Aggiungi, modifica e conserva i firmatari."),
    (
        "esignsign",
        "Posiziona firma o iniziali dal profilo salvato.",
    ),
    (
        "esignrequest",
        "Prepara un pacchetto locale; invio email non collegato.",
    ),
    (
        "inbox",
        "Importa e consulta richieste locali. Servizio remoto non collegato.",
    ),
    (
        "advanced_convert",
        "Esporta in testo, HTML o prepara una copia per l’archivio PDF/A-2b con verifica locale opzionale.",
    ),
    (
        "advanced_comment",
        "Misura, rivedi i commenti, aggiungi risposte e aggiorna gli stati.",
    ),
    (
        "measure_distance",
        "Fai clic su inizio, fine e posizione della quota.",
    ),
    (
        "measure_perimeter",
        "Fai clic sui vertici; clic destro per completare.",
    ),
    (
        "measure_area",
        "Indica almeno tre vertici; clic destro per completare.",
    ),
    (
        "ocr",
        "Riconosci pagine o aree ed esporta PDF ricercabili, testo o tabelle Excel.",
    ),
    (
        "ocrimage",
        "Esporta PDF ricercabili, testo o tabelle Excel da una foto PNG, JPEG o HEIC/HEIF.",
    ),
    (
        "ocrsettings",
        "Imposta lingua, correzione, contrasto e risoluzione del riconoscimento.",
    ),
    (
        "read",
        "Leggi ad alta voce il testo estraibile della pagina su macOS. Premi di nuovo per fermare.",
    ),
    (
        "docx",
        "Esporta in Word con testo e immagini modificabili o con una copia visiva di ogni pagina.",
    ),
    (
        "xlsx",
        "Esporta la trascrizione originale e le tabelle riconosciute. Nel foglio Dati puoi calcolare importi e percentuali.",
    ),
    (
        "pptx",
        "Crea diapositive con testo modificabile o conserva ogni pagina come immagine.",
    ),
    ("text", "Scrivi sul foglio e premi Invio per inserire un’altra casella. Esc o un secondo clic su Aggiungi testo per uscire."),
    (
        "image",
        "Inserisci un’immagine PNG, JPEG o HEIC/HEIF con le sue proporzioni. Le misure si regolano nel pannello Modifica immagine.",
    ),
    (
        "select",
        "Trascina sul testo o fai doppio clic su una parola. Per copiarlo scegli Copia. Esc per uscire.",
    ),
    ("url", "Traccia il riquadro di un collegamento web."),
    (
        "format",
        "Seleziona prima un testo per acquisire font e dimensione per la prossima riga.",
    ),
    (
        "crop",
        "Traccia l’area visibile. Il contenuto esterno resta nel PDF.",
    ),
    (
        "white",
        "Sbianca copre il contenuto, che resta recuperabile. Per eliminarlo usa Protezione → Crea redazione e poi Applica redazione.",
    ),
    (
        "signature",
        "Firma con il profilo locale, una foto o un disegno. Inserisci spunte e croci o salva una copia firmata.",
    ),
    (
        "snapshot",
        "Trascina un riquadro. L’immagine viene copiata negli appunti.",
    ),
    (
        "merge",
        "Aggiungi tutte le pagine di un altro PDF in fondo a questo documento.",
    ),
    (
        "insert",
        "Inserisci una pagina vuota o un PDF dopo la pagina corrente.",
    ),
    (
        "replace",
        "Sostituisci questa pagina con le pagine di un altro PDF.",
    ),
    (
        "metadata",
        "Rimuove Info e XMP del documento. Altri dati possono restare nel PDF.",
    ),
    ("png", "Esporta la pagina visualizzata come PNG."),
    ("images", "Estrai le immagini originali di questa pagina."),
    (
        "compare",
        "Confronta due schede per testo, pagine e differenze visive o affiancale.",
    ),
    ("split", "Dividi dopo le pagine indicate, ogni N pagine o per segnalibri."),
    (
        "extract",
        "Apri un intervallo o un elenco di pagine come documento separato.",
    ),
    (
        "combo",
        "Disegna una casella combinata e inserisci le voci separate da |.",
    ),
    ("list", "Crea un elenco a scelta singola."),
    (
        "button",
        "Aggiungi un pulsante che contiene un collegamento HTTPS.",
    ),
    (
        "sigfield",
        "Inserisci un campo firma vuoto. Trascina il riquadro per spostarlo o fai doppio clic per rinominarlo.",
    ),
    (
        "radio",
        "Trascina un riquadro per il gruppo di opzioni, una per riga.",
    ),
    (
        "fields",
        "Mostra i campi modulo della pagina. Fai clic per modificare quelli supportati.",
    ),
    (
        "clipboard",
        "Crea una pagina a partire dall’ultima selezione di oggetti interna.",
    ),
    ("highlight", "Trascina sul testo da evidenziare."),
    ("smart-fill", "Individua campi, righe e caselle di questa pagina. Verifica l’anteprima prima di applicare i dati."),
    ("ink", "Traccia a mano libera sulla pagina."),
    (
        "reset",
        "Ripristina i valori iniziali dei campi supportati su questa pagina.",
    ),
];
pub fn help(cmd: &str) -> &'static str {
    crate::language::tr(
        HELP.iter()
            .find(|(k, _)| *k == cmd)
            .map_or("Trascina un riquadro sulla pagina.", |(_, s)| s),
    )
}
