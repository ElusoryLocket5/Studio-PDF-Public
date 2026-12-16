use image::{DynamicImage, Rgb, RgbImage};
use std::path::PathBuf;
use studio_pdf::{Engine, OcrLine, PageOp, Result, Style};

fn artifact(name: &str, data: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(directory) = std::env::var_os("STUDIO_TEST_OCR_OUTPUT") {
        let directory = PathBuf::from(directory);
        std::fs::create_dir_all(&directory)?;
        std::fs::File::create_new(directory.join(name))?.write_all(data)?;
    }
    Ok(())
}
fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?,
    ))
}

fn line(s: &str, bounds: [f32; 4]) -> OcrLine {
    OcrLine {
        text: s.into(),
        bounds,
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn scansione_ricercabile_senza_alterare_i_pixel_o_duplicare_testo() -> Result<()> {
    let e = engine()?;
    let image = DynamicImage::ImageRgb8(RgbImage::from_fn(160, 200, |x, y| {
        Rgb([x as u8, y as u8, 155])
    }));
    let original = e.image_document(&image, [400., 500.])?;
    let a = "Città di Forlì, l’estate · 15 €";
    let lines = vec![vec![
        line(a, [0.1, 0.7, 0.8, 0.74]),
        line("Altro testo", [0.1, 0.3, 0.4, 0.34]),
    ]];
    let (ocr, n) = e.searchable_pdf(&original, &lines)?;
    assert_eq!(n, 1);
    assert!(e
        .preview(&ocr, 0)?
        .items
        .iter()
        .all(|i| !matches!(i.kind, studio_pdf::Kind::Text(_))));
    assert_eq!(
        e.render_page(&original, 0, 800)?,
        e.render_page(&ocr, 0, 800)?
    );
    assert_eq!(e.find(&ocr, "Forlì")?.len(), 1);
    assert!(e.text_at(&ocr, 0, [30., 335., 350., 389.])?.contains(a));
    assert!(!e.text_at(&ocr, 0, [30., 140., 210., 180.])?.contains(a));
    assert!(e.readable_text(&original, 0)?.is_empty());
    let (again, n) = e.searchable_pdf(&ocr, &lines)?;
    assert_eq!(n, 0);
    assert_eq!(again, ocr);
    artifact("ricercabile.pdf", &ocr)?;
    let edited = e.insert_text(&ocr, 0, [100., 235.], "Nuova riga", Style::default())?;
    let expected = e.insert_text(&original, 0, [100., 235.], "Nuova riga", Style::default())?;
    assert_eq!(
        e.render_page(&edited, 0, 500)?,
        e.render_page(&expected, 0, 500)?
    );
    let text = e.readable_text(&edited, 0)?;
    assert!(text.contains(a) && text.contains("Nuova riga"), "{text:?}");
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn ocr_misto_e_pagine_ruotate() -> Result<()> {
    let e = engine()?;
    let original = e.insert_text(&e.blank()?, 0, [60., 600.], "Fattura", Style::default())?;
    let lines = vec![vec![
        line("Fattura", [0.10, 0.71, 0.18, 0.73]),
        line("Codice 123", [0.10, 0.5, 0.4, 0.52]),
    ]];
    let (ocr, n) = e.searchable_pdf(&original, &lines)?;
    assert_eq!(n, 1);
    assert_eq!(e.readable_text(&ocr, 0)?.matches("Fattura").count(), 1);
    assert_eq!(e.find(&ocr, "codice")?.len(), 1);
    let mut rotated = e.page_op(&e.blank()?, 0, PageOp::Crop([11., 17., 543., 700.]))?;
    for _ in 0..4 {
        rotated = e.page_op(&rotated, 0, PageOp::Rotate)?;
        let (ocr, n) = e.searchable_pdf(&rotated, &lines)?;
        assert_eq!(n, 1);
        assert!(e.readable_text(&ocr, 0)?.contains("Codice 123"));
        assert_eq!(
            e.render_page(&ocr, 0, 320)?,
            e.render_page(&rotated, 0, 320)?
        );
        assert_eq!(e.searchable_pdf(&ocr, &lines)?.1, 0);
    }
    assert!(e.searchable_pdf(&original, &[]).is_err());
    assert!(e
        .searchable_pdf(&original, &[vec![line("test", [0., 0., f32::NAN, 0.2])]])
        .is_err());
    Ok(())
}

fn part(bytes: &[u8], name: &str) -> Result<String> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
    let mut s = String::new();
    archive.by_name(name)?.read_to_string(&mut s)?;
    Ok(s)
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn word_con_immagini_e_modalita_fedele() -> Result<()> {
    use studio_pdf::Office;
    let e = engine()?;
    let a = include_bytes!("../output/pdf/A-origine.pdf");
    let b = include_bytes!("../output/pdf/B-destinazione.pdf");
    let docx = e.office(a, Office::Word)?;
    let document = part(&docx, "word/document.xml")?;
    assert!(document.contains("Città di Forlì"));
    assert!(document.contains("<w:rFonts"));
    assert!(document.contains("<w:drawing>"));
    assert!(part(&docx, "word/_rels/document.xml.rels")?.contains("media/immagine1.png"));
    let visual = e.office(b, Office::WordPages)?;
    artifact("visivo.docx", &visual)?;
    let layout = part(&visual, "word/document.xml")?;
    assert_eq!(layout.matches("<w:drawing>").count(), 2);
    assert_eq!(layout.matches("<w:sectPr>").count(), 2);
    assert!(!layout.contains("<w:t "));
    assert!(part(&visual, "word/_rels/document.xml.rels")?.contains("media/immagine2.png"));
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn excel_separa_colonne_preserva_zeri_e_celle_vuote() -> Result<()> {
    use studio_pdf::Office;
    let e = engine()?;
    let mut pdf = e.blank()?;
    for (row, columns) in [
        ["Codice", "Località", "Valore"],
        ["0024", "Via Forlì", "12,50"],
        ["=2+2", "", "34,70"],
    ]
    .iter()
    .enumerate()
    {
        for (i, s) in columns.iter().enumerate() {
            if !s.is_empty() {
                pdf = e.insert_text(
                    &pdf,
                    0,
                    [45. + (i as f32) * 140., 730. - (row as f32) * 25.],
                    s,
                    Style::default(),
                )?;
            }
        }
    }
    let table_doc = e.office(&pdf, Office::WordTables)?;
    let document = part(&table_doc, "word/document.xml")?;
    assert_eq!(document.matches("<w:tbl>").count(), 1, "{document}");
    assert_eq!(document.matches("<w:tc>").count(), 9);
    assert_eq!(document.matches("Forlì").count(), 1);
    let file = e.office(&pdf, Office::Excel)?;
    artifact("tabella.docx", &table_doc)?;
    artifact("tabella.xlsx", &file)?;
    let table = part(&file, "xl/worksheets/sheet2.xml")?;
    assert!(part(&file, "xl/workbook.xml")?.contains("Tabelle"));
    assert!(part(&file, "xl/worksheets/sheet1.xml")?.contains("Forlì"));
    for (cell, s) in [
        ("C3", "0024"),
        ("D3", "Via Forlì"),
        ("E3", "12,50"),
        ("C4", "=2+2"),
        ("E4", "34,70"),
    ] {
        assert!(
            table.contains(&format!(
                r#"<c r="{cell}" t="inlineStr"><is><t xml:space="preserve">{s}</t>"#
            )),
            "{cell} in {table}"
        );
    }
    assert!(!table.contains("<f>"));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn rifiuta_il_livello_ocr_sui_documenti_protetti() -> Result<()> {
    let e = engine()?;
    let owner = std::process::id().to_string();
    let config = studio_pdf::crypto::Protection {
        owner_password: owner,
        ..Default::default()
    };
    let guarded = studio_pdf::crypto::protect(&e.blank()?, &config)?;
    assert!(e.check_ocr(&guarded, true).is_err());
    assert!(e
        .searchable_pdf(&guarded, &[vec![line("test", [0.1, 0.2, 0.5, 0.3])]])
        .is_err());
    Ok(())
}
