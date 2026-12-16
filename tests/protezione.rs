//! Rimozione effettiva dei dati, conservazione degli oggetti estranei e modalità raster esplicita.
use lopdf::{dictionary, Dictionary, Document, Object, Stream};
use std::path::PathBuf;
use studio_pdf::{security::RedactionMode, Engine, History, Kind, Result, Snapshot, Style};

const A: &[u8] = include_bytes!("../output/pdf/A-origine.pdf");
const B: &[u8] = include_bytes!("../output/pdf/B-destinazione.pdf");
const SECRET: &str = "RISERVATO-9847";
fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Serve PDFIUM_LIB")?,
    ))
}
fn serialized(mut d: Document) -> Result<Snapshot> {
    let mut bytes = Vec::new();
    d.save_to(&mut bytes)?;
    Ok(bytes.into())
}
fn no_payload(pdf: &[u8], tokens: &[&str]) -> Result<()> {
    let d = Document::load_mem(pdf)?;
    let mut buffers = vec![pdf.to_vec()];
    for object in d.objects.values() {
        if let Ok(stream) = object.as_stream() {
            buffers.push(
                stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone()),
            );
        }
    }
    for token in tokens {
        let hex = token
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        for bytes in &buffers {
            for value in [
                token.as_bytes(),
                hex.as_bytes(),
                hex.to_uppercase().as_bytes(),
            ] {
                assert!(
                    !bytes.windows(value.len()).any(|part| part == value),
                    "Dati residui: {token}"
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn redazione_vettoriale_rimuove_dati_e_conserva_modificabilita() -> Result<()> {
    let e = engine()?;
    let source = e.insert_text(B, 0, [350., 410.], SECRET, Style::default())?;
    let region = e.find(&source, SECRET)?[0].rect.unwrap();
    let marked = e.mark_redaction(&source, 0, region)?;
    assert_eq!(e.redactions(&marked)?.len(), 1);
    assert!(
        e.readable_text(&marked, 0)?.contains(SECRET),
        "La marcatura non applica ancora la rimozione"
    );
    let clean = e.apply_redactions(&marked, RedactionMode::PreserveObjects)?;
    assert!(e.redactions(&clean)?.is_empty());
    assert!(!e.readable_text(&clean, 0)?.contains(SECRET));
    let remaining = e.readable_text(&clean, 0)?;
    assert!(
        remaining.contains("Roma"),
        "Regione {region:?}, testo {remaining:?}"
    );
    assert_eq!(e.fields(&clean, 0)?[0].value, "IT-042");
    assert_eq!(e.readable_text(&clean, 1)?, e.readable_text(B, 1)?);
    // Un testo estraneo resta un vero oggetto correggibile, senza appiattimento.
    let changed = e.replace_text(&clean, 0, "Roma", "Torino")?;
    assert!(e.readable_text(&changed, 0)?.contains("Torino"));
    no_payload(&clean, &[SECRET])?;
    let path = std::env::temp_dir().join(format!(
        "studio-redazione-{}-{}.pdf",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    History::new(clean).save_copy(&path)?;
    let reopened = std::fs::read(&path)?;
    std::fs::remove_file(path)?;
    no_payload(&reopened, &[SECRET])?;
    assert_eq!(e.fields(&reopened, 0)?[0].value, "IT-042");
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn immagini_richiedono_raster_esplicito_solo_sulla_pagina_marcata() -> Result<()> {
    let e = engine()?;
    let image = e.images(A, 0)?.remove(0);
    let source = e.add_image(B, 0, [300., 200., 450., 300.], &image)?;
    let marked = e.mark_redaction(&source, 0, [330., 230., 360., 260.])?;
    assert!(e
        .apply_redactions(&marked, RedactionMode::PreserveObjects)
        .is_err());
    let clean = e.apply_redactions(&marked, RedactionMode::RasterizePages)?;
    assert_eq!(e.page_count(&clean)?, 2);
    let first = e.preview(&clean, 0)?;
    assert_eq!(first.items.len(), 1);
    assert!(matches!(first.items[0].kind, Kind::Image));
    assert!(e.readable_text(&clean, 0)?.trim().is_empty());
    assert!(e.fields(&clean, 0)?.is_empty());
    assert_eq!(e.readable_text(&clean, 1)?, e.readable_text(B, 1)?);
    let p = Document::load_mem(&clean)?;
    assert_eq!(
        p.get_dictionary(p.get_pages()[&2])?
            .get(b"Rotate")?
            .as_i64()?,
        90
    );
    let rendered = e.render_page(&clean, 0, 620)?;
    let pixel = rendered.get_pixel(345, 235);
    assert!(
        pixel[0] < 5 && pixel[1] < 5 && pixel[2] < 5,
        "Il riquadro deve essere bruciato nei pixel"
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn ricerca_marca_tutte_le_occorrenze_senza_applicarle() -> Result<()> {
    let e = engine()?;
    let (marked, n) = e.mark_text_redactions(A, "Città di Forlì")?;
    assert!(n >= 1);
    assert_eq!(e.redactions(&marked)?.len(), n);
    assert!(e.readable_text(&marked, 0)?.contains("Città di Forlì"));
    let clean = e.apply_redactions(&marked, RedactionMode::PreserveObjects)?;
    assert!(!e.readable_text(&clean, 0)?.contains("Città di Forlì"));
    assert_eq!(e.images(&clean, 0)?.len(), 1);
    assert!(e.readable_text(&clean, 0)?.contains("Percorso fluviale"));
    // La ricerca non salta silenziosamente le pagine ruotate.
    assert!(e.mark_text_redactions(B, "Roma").is_err());
    assert!(e.mark_text_redactions(A, "").is_err());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn sanificazione_elimina_backups_azioni_allegati_e_campi_nascosti() -> Result<()> {
    let e = engine()?;
    let mut d = Document::load_mem(B)?;
    let info = d.add_object(dictionary! {"Author"=>Object::string_literal("PRIVATE-AUTHOR-9847")});
    d.trailer.set("Info", info);
    let metadata = d.add_object(Stream::new(
        dictionary! {"Type"=>"Metadata","Subtype"=>"XML"},
        b"<private>XMP-SECRET-9847</private>".to_vec(),
    ));
    d.catalog_mut()?.set("Metadata", metadata);
    let action = d
        .add_object(dictionary! {"S"=>"JavaScript","JS"=>Object::string_literal("JS-SECRET-9847")});
    d.catalog_mut()?.set("OpenAction", action);
    let payload = d.add_object(Stream::new(
        dictionary! {"Type"=>"EmbeddedFile"},
        b"ATTACHED-SECRET-9847".to_vec(),
    ));
    let file=d.add_object(dictionary!{"Type"=>"Filespec","F"=>Object::string_literal("privato.txt"),"EF"=>dictionary!{"F"=>payload}});
    d.catalog_mut()?.set("Names",dictionary!{"EmbeddedFiles"=>dictionary!{"Names"=>vec![Object::string_literal("privato.txt"),Object::Reference(file)]}});
    d.add_object(Stream::new(
        Dictionary::new(),
        b"ORPHAN-SECRET-9847".to_vec(),
    ));
    let page = d.get_pages()[&1];
    let hidden=d.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Widget","FT"=>"Tx","T"=>Object::string_literal("nascosto"),"V"=>Object::string_literal("FIELD-SECRET-9847"),"Rect"=>vec![0.into(),0.into(),10.into(),10.into()],"F"=>2,"P"=>page});
    let mut annots = d.get_dictionary(page)?.get(b"Annots")?.as_array()?.clone();
    annots.push(hidden.into());
    d.get_dictionary_mut(page)?.set("Annots", annots);
    let form = d.catalog()?.get(b"AcroForm")?.clone();
    let mut form = d.dereference(&form)?.1.as_dict()?.clone();
    let mut fields = form.get(b"Fields")?.as_array()?.clone();
    fields.push(hidden.into());
    form.set("Fields", fields);
    form.set("CO", vec![Object::Reference(hidden)]);
    d.catalog_mut()?.set("AcroForm", form);
    let source = serialized(d)?;
    let (clean, report) = e.sanitize(&source, false)?;
    assert!(
        report.metadata >= 2
            && report.actions > 0
            && report.attachments > 0
            && report.hidden_fields > 0
    );
    assert_eq!(e.fields(&clean, 0)?.len(), 1);
    assert_eq!(e.fields(&clean, 0)?[0].value, "IT-042");
    assert_eq!(e.readable_text(&clean, 0)?, e.readable_text(B, 0)?);
    assert_eq!(e.readable_text(&clean, 1)?, e.readable_text(B, 1)?);
    no_payload(
        &clean,
        &[
            "PRIVATE-AUTHOR-9847",
            "XMP-SECRET-9847",
            "JS-SECRET-9847",
            "ATTACHED-SECRET-9847",
            "ORPHAN-SECRET-9847",
            "FIELD-SECRET-9847",
        ],
    )?;
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn dati_strutturati_richiedono_appiattimento_esplicito() -> Result<()> {
    let e = engine()?;
    let mut d = Document::load_mem(B)?;
    let tags=d.add_object(dictionary!{"Type"=>"StructTreeRoot","ActualText"=>Object::string_literal("TAG-SECRET-9847")});
    d.catalog_mut()?.set("StructTreeRoot", tags);
    let source = serialized(d)?;
    assert!(e.sanitize(&source, false).is_err());
    let (clean, report) = e.sanitize(&source, true)?;
    assert_eq!(report.flattened_pages, 2);
    assert_eq!(e.page_count(&clean)?, 2);
    for page in 0..2 {
        assert!(e.readable_text(&clean, page)?.trim().is_empty());
        assert_eq!(
            e.render_page(&clean, page, 620)?.dimensions(),
            e.render_page(B, page, 620)?.dimensions()
        );
    }
    no_payload(&clean, &["TAG-SECRET-9847"])?;
    Ok(())
}
