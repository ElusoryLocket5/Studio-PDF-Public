# Componenti e campioni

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
