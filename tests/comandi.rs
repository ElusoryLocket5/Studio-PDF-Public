use std::path::PathBuf;
use studio_pdf::{Engine, Mark, PageOp, Result, Snapshot, Style};
const A: &[u8] = include_bytes!("../output/pdf/A-origine.pdf");
const B: &[u8] = include_bytes!("../output/pdf/B-destinazione.pdf");
fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?,
    ))
}
fn save(var: &str, data: &Snapshot) -> Result<()> {
    if let Some(path) = std::env::var_os(var) {
        studio_pdf::History::new(data.clone()).save_copy(&PathBuf::from(path))?;
    }
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn comandi_desktop() -> Result<()> {
    let e = engine()?;
    assert_eq!(e.page_count(&e.blank()?)?, 1);
    let r = e.find(B, "roma")?;
    assert_eq!(r.len(), 2);
    let found = e.text_at(A, 0, [290., 225., 500., 260.])?;
    assert!(found.contains("Percorso"), "{found}");
    let a: Snapshot = A.into();
    let sel = e.select(&a, 0, [35., 134., 532., 276.])?;
    let aligned = e.arrange(&a, &sel, studio_pdf::Arrangement::Left)?;
    let v = e.preview(&aligned, 0)?;
    for &i in sel.indices() {
        assert!(
            (v.items[i].bounds[0] - 42.).abs() < 0.5,
            "{:?}",
            v.items[i].bounds
        );
    }
    let im = e
        .preview(A, 0)?
        .items
        .iter()
        .position(|o| matches!(o.kind, studio_pdf::Kind::Image))
        .unwrap();
    let single = e.select_item(&a, 0, im)?;
    let crop = e.crop_image(&a, &single, [42., 139., 150., 267.])?;
    let c = e.preview(&crop, 0)?.items[im].bounds;
    assert!(
        (c[0] - 42.).abs() < 0.5 && (c[2] - 150.).abs() < 0.5,
        "{c:?}"
    );
    assert_eq!(
        e.images(&crop, 0)?[0].width() * 2,
        e.selected_image(&single)?.width()
    );
    let t = e.transform(&a, &sel, [42., 139., 520., 267.], [52., 144., 291., 208.])?;
    let image = e
        .preview(&t, 0)?
        .items
        .into_iter()
        .find(|x| matches!(x.kind, studio_pdf::Kind::Image))
        .unwrap();
    assert!(
        (image.bounds[0] - 52.).abs() < 0.1 && (image.bounds[2] - 160.).abs() < 0.1,
        "{:?}",
        image.bounds
    );
    assert_eq!(
        e.object_count(&e.remove(&a, &sel)?, 0)? + 5,
        e.object_count(A, 0)?
    );
    let mut font = e.style_at(B, 0, 6)?;
    font.size = 24.;
    font.face = studio_pdf::Typeface::Bold;
    font.rgb = [130, 30, 10];
    let changed = e.edit_line(B, 0, 6, "Milano", font)?;
    assert_eq!(e.find(&changed, "Milano")?.len(), 1);
    let bounds = e.find(&changed, "Milano")?[0].rect.unwrap();
    assert!(
        (bounds[0] - 42.).abs() < 3. && (bounds[1] - 344.).abs() < 3.,
        "{bounds:?}"
    );
    let other = e.edit_line(B, 0, 6, "Città di Forlì", e.style_at(B, 0, 6)?)?;
    assert_eq!(e.find(&other, "Forlì")?.len(), 1);
    let mut test = e.insert_text(B, 0, [66., 249.], "Città di Forlì", Style::default())?;
    test = e.add_image(&test, 0, [66., 150., 200., 232.], &e.images(A, 0)?[0])?;
    assert_eq!(e.images(&test, 0)?.len(), 1);
    assert_eq!(e.find(&test, "Forlì")?.len(), 1);
    let mut pages = e.page_op(&test, 0, PageOp::Blank)?;
    assert_eq!(e.page_count(&pages)?, 3);
    pages = e.page_op(&pages, 1, PageOp::Delete)?;
    pages = e.page_op(&pages, 0, PageOp::Reverse)?;
    assert!(!e.preview(&pages, 0)?.read_only);
    assert_eq!(e.preview(&pages, 0)?.rotation, 1);
    pages = e.page_op(&pages, 0, PageOp::Move(1))?;
    assert_eq!(e.fields(&pages, 0)?[0].value, "IT-042");
    assert_eq!(e.page_count(&e.import_pages(&pages, A, 0, false)?)?, 3);
    assert_eq!(e.page_count(&e.import_pages(&pages, A, 1, true)?)?, 2);
    assert_eq!(e.page_count(&e.extract_range(&pages, 1, 1)?)?, 1);
    assert!(e.extract_range(&pages, 1, 0).is_err());
    let crop = e.page_op(&pages, 0, PageOp::Crop([10., 10., 610., 470.]))?;
    assert_eq!(e.preview(&crop, 0)?.points, [600., 460.]);
    let reset = e.page_op(&crop, 0, PageOp::Restore)?;
    assert_eq!(e.preview(&reset, 0)?.points, [620., 480.]);
    assert!(e.page_op(&pages, 0, PageOp::Delete).is_err());
    let field = e.fields(&test, 0)?.remove(0);
    test = e.fill(&test, 0, field.id, "IT-123")?;
    assert_eq!(e.fields(&test, 0)?[0].value, "IT-123");
    test = e.annotate(
        &test,
        0,
        Mark::TextField,
        [260., 212., 430., 240.],
        "luogo",
        &[],
    )?;
    test = e.annotate(
        &test,
        0,
        Mark::Check,
        [444., 215., 464., 235.],
        "visto",
        &[],
    )?;
    for (name, v) in [("luogo", "Forlì"), ("visto", "Yes")] {
        let f = e
            .fields(&test, 0)?
            .into_iter()
            .find(|f| f.name == name)
            .unwrap();
        test = e.fill(&test, 0, f.id, v)?;
    }
    assert_eq!(e.fields(&test, 0)?.len(), 3);
    assert_eq!(e.fields(&test, 0)?[1].value, "Forlì");
    assert_eq!(e.fields(&test, 0)?[2].value, "Yes");
    test = e.annotate(
        &test,
        0,
        Mark::Note,
        [505., 213., 528., 236.],
        "Nuova nota",
        &[],
    )?;
    test = e.annotate(&test, 0, Mark::Highlight, [42., 340., 102., 362.], "", &[])?;
    test = e.annotate(&test, 0, Mark::Circle, [242., 196., 488., 253.], "", &[])?;
    test = e.annotate(
        &test,
        0,
        Mark::Ink,
        [263., 135., 504., 185.],
        "",
        &[[270., 159.], [325., 173.], [363., 151.], [493., 177.]],
    )?;
    let saved = e.page_op(&test, 0, PageOp::Compress)?;
    assert_eq!(e.fields(&saved, 0)?.len(), 3);
    assert_eq!(e.render_page(&saved, 0, 620)?.width(), 620);
    let reset = e.reset_fields(&saved, 0)?;
    assert!(e.fields(&reset, 0)?[2].value.is_empty());
    assert!(e.export_entries(&saved, true)?.contains("IT-123"));
    assert!(e.export_entries(&saved, false)?.contains("Nuova nota"));
    let numbered = e.decorate(&saved, "Pag. {pagina}", 0)?;
    let marked = e.decorate(&numbered, "FILIGRANA", 2)?;
    assert_eq!(e.page_count(&marked)?, 2);
    assert!(e.readable_text(&marked, 0)?.contains("FILIGRANA"));
    let cleared = e.remove_marks(&marked, Some(2))?;
    assert!(!e.readable_text(&cleared, 0)?.contains("FILIGRANA"));
    assert!(e.readable_text(&cleared, 0)?.contains("Pag. 1"));
    let clean = e.remove_marks(&cleared, None)?;
    assert_eq!(e.readable_text(&clean, 0)?, e.readable_text(&saved, 0)?);
    assert_eq!(e.fields(&clean, 0)?.len(), 3);
    assert!(e.remove_marks(&clean, None).is_err());
    assert_eq!(
        e.page_count(&e.attach(&saved, 0, "prova.txt", b"esempio".to_vec())?)?,
        2
    );
    for (name, kind) in [
        ("docx", studio_pdf::Office::Word),
        ("xlsx", studio_pdf::Office::Excel),
        ("pptx", studio_pdf::Office::Slides),
    ] {
        let data = e.office(&saved, kind)?;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&data))?;
        assert!(archive.by_name("[Content_Types].xml").is_ok());
        if let Some(path) = std::env::var_os("STUDIO_TEST_PDF") {
            let path = PathBuf::from(path).with_extension(name);
            let mut file = std::fs::File::create_new(path)?;
            std::io::Write::write_all(&mut file, &data)?;
        }
    }
    let mut more = e.blank()?;
    for (n, (kind, opts)) in [
        (Mark::Combo, "Scelta\nUno|Due"),
        (Mark::List, "Lista\nTre|Quattro"),
        (Mark::Radio, "Gruppo\nPrimo|Secondo"),
        (Mark::Button, "Apri\nhttps://example.org"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 720. - n as f32 * 90.;
        more = e.annotate(&more, 0, kind, [50., y, 210., y + 65.], opts, &[])?;
    }
    let before = e.fields(&more, 0)?;
    assert_eq!(before.len(), 5);
    assert_eq!(&before[0].choices, &["Uno", "Due"]);
    assert!(e.fill(&more, 0, before[0].id, "Invalido").is_err());
    for (i, v) in [(0, "Due"), (1, "Tre"), (2, "Yes"), (3, "Yes")] {
        more = e.fill(&more, 0, before[i].id, v)?;
    }
    let after = e.fields(&more, 0)?;
    assert_eq!(
        after.iter().map(|f| f.value.as_str()).collect::<Vec<_>>(),
        ["Due", "Tre", "", "Secondo", ""]
    );
    assert!(!after[4].editable);
    assert!(e
        .fields(&e.reset_fields(&more, 0)?, 0)?
        .iter()
        .all(|f| f.value.is_empty()));
    more = e.annotate(
        &more,
        0,
        Mark::SignatureField,
        [50., 100., 230., 146.],
        "Firma",
        &[],
    )?;
    assert_eq!(e.fields(&more, 0)?.len(), 6);
    assert_eq!(e.render_page(&more, 0, 600)?.width(), 600);
    save("STUDIO_TEST_MODULO", &more)?;
    save("STUDIO_TEST_PDF", &saved)?;
    Ok(())
}
