# Componenti e campioni

- In `vendor/lopdf` si trovano i sorgenti di lopdf 0.38.0 con licenza MIT,
  il README originale e il manifesto senza gli esempi e le dipendenze di test.
  In `src/parser/mod.rs` la lettura di un oggetto indiretto parte dal suo
  offset verificato. Questo evita di contare le righe di tutto il prefisso
  per ogni voce dell’indice. Restano invariati gli offset assoluti dei flussi.
  Il nuovo metodo di sola lettura `Reader::read_index` in `src/reader.rs`
  consente di consultare i flussi dal PDF in memoria senza duplicarli.
  Per le modifiche locali, `Reader::read_delta` rilegge solo la nuova
  sezione prodotta dall’app e verifica il riferimento all’indice precedente.
  Per le pagine senza nuovi oggetti la dimensione dell’indice viene
  verificata usando anche l’identificativo massimo precedente.
  Il controllo delle risorse usa poi l’intero documento aggiornato.
  I documenti cifrati richiedono la lettura completa.
  In `src/object.rs` dizionari e flussi hanno memoria separata, così anche
  le tabelle con milioni di celle vuote occupano meno spazio. Il parser
  legge in blocco le sequenze di valori nulli e riduce la capacità inutilizzata
  dei grandi array. La lettura e la scrittura
  degli indici conservano i valori nulli e le posizioni dei riferimenti.
  In `src/writer.rs` la scrittura incrementale può leggere il PDF originale
  direttamente dalla memoria condivisa, evitando una seconda copia completa.

- Le dipendenze Rust sono fissate in Cargo.lock; le relative licenze sono in
  strumenti/Licenze-Rust.txt.
- Il packaging usa Sparkle 2.11.0 dalla distribuzione ufficiale verificata e ne
  include la licenza nel bundle.
- PDFium è una dipendenza esterna: fornire anche le licenze della distribuzione
  usata tramite PDFIUM_LICENSES. Il pacchetto dell’app le include senza modificarle.
- I sette PDF in output/pdf sono campioni sintetici del progetto. Il generatore
  usa ReportLab e incorpora porzioni del font Bitstream Vera; i relativi avvisi
  sono in LICENSES/Bitstream-Vera.txt.
- Le icone StudioPDF sono risorse del progetto. Le copie pubbliche PNG e ICNS
  conservano gli stessi pixel e sono prive dei metadati di creazione personali.

Le licenze dei componenti non vengono sostituite dalla licenza del progetto.
