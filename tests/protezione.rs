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
    // Include bytes from decompressed streams. These synthetic tokens are
    // ASCII and therefore survive lossy UTF-8 conversion of the binary data.
    for bytes in &buffers {
        let data = String::from_utf8_lossy(bytes);
        for token in tokens {
            assert!(token.is_ascii());
            for raw in [
                token.as_bytes().to_vec(),
                token.encode_utf16().flat_map(u16::to_be_bytes).collect(),
                token.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            ] {
                let hex = raw.iter().map(|b| format!("{b:02x}")).collect::<String>();
                for value in [std::str::from_utf8(&raw)?, &hex, &hex.to_uppercase()] {
                    assert!(!data.contains(value), "Dati residui: {token}");
                }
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

fn revision_fixture(e: &Engine) -> Result<Snapshot> {
    use studio_pdf::Element::Item;
    let blank = e.page_op(&e.blank()?, 0, studio_pdf::PageOp::Size(260., 175.))?;
    let first = e.insert_text(&blank, 0, [20., 130.], SECRET, Style::default())?;
    let next = e.insert_text(&first, 0, [20., 85.], "Visibile", Style::default())?;
    let mut doc = Document::load_mem(&next)?;
    let info = doc.add_object(dictionary! {"Author" => Object::string_literal("INFO-9847")});
    doc.trailer.set("Info", info);
    doc.trailer.set(
        "ID",
        vec![
            Object::string_literal("ID-9847"),
            Object::string_literal("ID-9847"),
        ],
    );
    let page = doc.get_pages()[&1];
    let xmp = doc.add_object(Stream::new(
        dictionary! {"Type"=>"Metadata", "Subtype"=>"XML"},
        b"<secret>XMP-CATALOG-9847</secret>".to_vec(),
    ));
    doc.catalog_mut()?.set("Metadata", xmp);
    let mut packet = Stream::new(
        dictionary! {"Type"=>"Metadata", "Subtype"=>"XML"},
        b"<secret>XMP-PAGE-9847</secret>".repeat(12),
    );
    packet.compress()?;
    let packet = doc.add_object(packet);
    let pg = doc.get_dictionary_mut(page)?;
    pg.set("Metadata", packet);
    pg.set(
        "PieceInfo",
        dictionary! {"Editor"=>dictionary!{"Private"=>Object::string_literal("REVISION-9847")}},
    );
    pg.set("LastModified", Object::string_literal("MODIFIED-9847"));
    pg.set(
        "PresSteps",
        dictionary! {"Private"=>Object::string_literal("STEP-9847")},
    );
    // Il contrassegno può conservare la copia precedente delle istruzioni.
    let mut mark = Stream::new(
        dictionary! {"StudioMark"=>"Watermark","StudioOriginal"=>Object::string_literal("PREVIOUS-TEXT-9847")},
        b"q 0 g 44 44 4 4 re f Q".to_vec(),
    );
    mark.compress()?;
    let mark = doc.add_object(mark);
    let mut streams = doc
        .get_page_contents(page)
        .into_iter()
        .map(Object::Reference)
        .collect::<Vec<_>>();
    streams.push(Object::Reference(mark));
    doc.get_dictionary_mut(page)?.set("Contents", streams);
    let copy = doc.add_object(Stream::new(
        Dictionary::new(),
        b"OLD-CONTENTS-9847".to_vec(),
    ));
    doc.get_dictionary_mut(page)?.set("Thumb", copy);
    doc.add_object(Stream::new(
        Dictionary::new(),
        b"UNUSED-REVISION-9847".to_vec(),
    ));
    let grouped = e.group_elements(&serialized(doc)?, 0, &[Item(0), Item(1)], true)?;
    assert_eq!(e.element_groups(&grouped, 0)?.len(), 1);
    Ok(grouped)
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn rimuovi_metadati_elimina_anche_xmp_di_pagina_senza_toccare_il_testo() -> Result<()> {
    let e = engine()?;
    let source = revision_fixture(&e)?;
    let cleaned = e.page_op(&source, 0, studio_pdf::PageOp::Metadata)?;
    let d = Document::load_mem(&cleaned)?;
    assert!(!d.trailer.has(b"Info"));
    assert!(!d.catalog()?.has(b"Metadata"));
    assert!(!d.get_dictionary(d.get_pages()[&1])?.has(b"Metadata"));
    no_payload(
        &cleaned,
        &["INFO-9847", "XMP-CATALOG-9847", "XMP-PAGE-9847"],
    )?;
    assert_eq!(e.readable_text(&cleaned, 0)?, e.readable_text(&source, 0)?);
    assert!(e.render_page(&source, 0, 500)? == e.render_page(&cleaned, 0, 500)?);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn sbianca_e_marcatura_sono_visive_redazione_e_sanificazione_eliminano_le_revisioni() -> Result<()>
{
    let e = engine()?;
    let source = revision_fixture(&e)?;
    let area = e.find(&source, SECRET)?[0].rect.unwrap();
    let covered = e.cover(&source, 0, area)?;
    assert!(e.readable_text(&covered, 0)?.contains(SECRET));
    let marked = e.mark_redaction(&source, 0, area)?;
    assert!(e.readable_text(&marked, 0)?.contains(SECRET));
    let (sanitized, report) = e.sanitize(&source, false)?;
    assert!(report.metadata >= 3 && report.private_data >= 2 && report.thumbnails >= 1);
    assert!(e.readable_text(&sanitized, 0)?.contains(SECRET));
    let vector = e.apply_redactions(&marked, RedactionMode::PreserveObjects)?;
    assert!(e.readable_text(&vector, 0)?.contains("Visibile"));
    let raster = e.apply_redactions(&marked, RedactionMode::RasterizePages)?;
    for (out, redacted) in [(sanitized, false), (vector, true), (raster, true)] {
        let doc = Document::load_mem(&out)?;
        let pg = doc.get_dictionary(doc.get_pages()[&1])?;
        assert!(!pg.has(b"StudioObjectGroups"));
        assert!(!pg.has(b"PieceInfo"));
        assert!(!doc.trailer.has(b"Prev") && !doc.trailer.has(b"Info"));
        no_payload(
            &out,
            &[
                "INFO-9847",
                "XMP-CATALOG-9847",
                "XMP-PAGE-9847",
                "REVISION-9847",
                "MODIFIED-9847",
                "STEP-9847",
                "PREVIOUS-TEXT-9847",
                "OLD-CONTENTS-9847",
                "UNUSED-REVISION-9847",
                "ID-9847",
            ],
        )?;
        if redacted {
            no_payload(&out, &[SECRET])?;
            assert!(!e.readable_text(&out, 0)?.contains(SECRET));
            assert!(e.redactions(&out)?.is_empty());
        }
    }
    assert!(e.readable_text(&source, 0)?.contains(SECRET));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn metadati_ancora_raggiungibili_o_marcatura_esterna_bloccano_la_conferma() -> Result<()> {
    let e = engine()?;
    let source = revision_fixture(&e)?;
    let mut doc = Document::load_mem(&source)?;
    let alias = doc.trailer.get(b"Info")?.clone();
    doc.catalog_mut()?.set("ReviewerCopy", alias);
    let linked = serialized(doc)?;
    assert!(e.page_op(&linked, 0, studio_pdf::PageOp::Metadata).is_err());
    assert!(e.sanitize(&linked, false).is_err());
    let mut doc = Document::load_mem(&source)?;
    let marker=doc.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Redact","Rect"=>vec![10.into(),10.into(),1100.into(),1150.into()]});
    let id = doc.get_pages()[&1];
    doc.get_dictionary_mut(id)?
        .set("Annots", vec![Object::Reference(marker)]);
    let invalid = serialized(doc)?;
    for mode in [
        RedactionMode::PreserveObjects,
        RedactionMode::RasterizePages,
    ] {
        assert!(e.apply_redactions(&invalid, mode).is_err());
    }
    assert!(e.readable_text(&invalid, 0)?.contains(SECRET));
    Ok(())
}
