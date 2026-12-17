//! Regressioni su una riga di testo e sulle annotazioni di formattazione.
use std::path::PathBuf;
use studio_pdf::{Arrangement, Engine, Kind, Mark, Offset, Result, Snapshot, Typeface};

const A: &[u8] = include_bytes!("../output/pdf/A-origine.pdf");
const B: &[u8] = include_bytes!("../output/pdf/B-destinazione.pdf");
fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?,
    ))
}

fn count(e: &Engine, doc: &[u8], kind: &str) -> Result<usize> {
    Ok(e.export_entries(doc, false)?
        .lines()
        .filter(|s| s.split('\t').nth(1) == Some(kind))
        .count())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn riga_legacy_ridimensionata_e_riscritta() -> Result<()> {
    let e = engine()?;
    let old = e.line_geometry(B, 0, 6)?.bounds;
    // Come nella 0.2.1 non c'è ancora alcun riferimento alla riga.
    let mut pdf: Snapshot = B.into();
    for kind in [Mark::Underline, Mark::Strike, Mark::Highlight] {
        pdf = e.annotate(&pdf, 0, kind, old, "", &[])?;
    }
    let near = [43., 344., 63., 359.];
    pdf = e.annotate(&pdf, 0, Mark::Underline, near, "", &[])?;
    pdf = e.annotate(&pdf, 0, Mark::Note, old, "Commento indipendente", &[])?;
    let g = e.line_geometry(&pdf, 0, 6)?;
    assert_eq!(g.marks, [true, true, true]);
    let sel = e.select_item(&pdf, 0, 6)?;
    let new = [152., 216., 265., 251.];
    pdf = e.transform(&pdf, &sel, old, new)?;
    let g = e.line_geometry(&pdf, 0, 6)?;
    assert_eq!(g.marks, [true, true, true]);
    for (x, y) in g.bounds.into_iter().zip(new) {
        assert!((x - y).abs() < 0.1);
    }
    let mut style = e.style_at(&pdf, 0, 6)?;
    style.face = Typeface::BoldItalic;
    style.size = 20.;
    pdf = e.edit_line(&pdf, 0, 6, "Nuova destinazione", style)?;
    let index = e.object_count(&pdf, 0)? - 1;
    let g = e.line_geometry(&pdf, 0, index)?;
    assert_eq!(g.marks, [true, true, true]);
    assert!(g.bounds[2] - g.bounds[0] > new[2] - new[0]);
    pdf = e.set_line_marks(pdf, 0, index, [true, false, true])?;
    assert_eq!(count(&e, &pdf, "Underline")?, 2);
    assert_eq!(count(&e, &pdf, "StrikeOut")?, 0);
    assert_eq!(count(&e, &pdf, "Highlight")?, 1);
    let cut = e.select_item(&pdf, 0, index)?;
    let removed = e.remove(&pdf, &cut)?;
    assert_eq!(count(&e, &removed, "Underline")?, 1);
    assert_eq!(count(&e, &removed, "Highlight")?, 0);
    let reopened = lopdf::Document::load_mem(&removed)?;
    let anns = reopened.get_page_annotations(reopened.get_pages()[&1])?;
    let independent = anns
        .iter()
        .find(|a| a.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Underline"))
        .unwrap();
    let r = independent.get(b"Rect")?.as_array()?;
    for (x, y) in r.iter().zip(near) {
        assert!((x.as_float()? - y).abs() < 0.05);
    }
    assert!(e
        .export_entries(&removed, false)?
        .contains("Commento indipendente"));
    assert_eq!(e.fields(&removed, 0)?[0].value, "IT-042");
    let pasted = e.paste(A, 0, &cut, Offset { x: 11., y: 18. })?;
    let ii = e.object_count(&pasted, 0)? - 1;
    let new_row = e.line_geometry(&pasted, 0, ii)?;
    assert_eq!(new_row.marks, [true, false, true]);
    assert!((new_row.bounds[0] - g.bounds[0] - 11.).abs() < 0.05);
    assert_eq!(count(&e, &pasted, "Underline")?, 1);
    assert!(!e
        .export_entries(&pasted, false)?
        .contains("Commento indipendente"));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn formattazione_in_selezione_mista() -> Result<()> {
    let e = engine()?;
    let area = [35., 134., 532., 276.];
    let find = |data: &[u8]| -> Result<usize> {
        Ok(e.preview(data, 0)?
            .items
            .iter()
            .position(|o| matches!(&o.kind,Kind::Text(s) if s.contains("Percorso fluviale")))
            .unwrap())
    };
    let idx = find(A)?;
    let pdf = e.set_line_marks(A.into(), 0, idx, [false, true, true])?;
    let group = e.select(&pdf, 0, area)?;
    assert_eq!(group.count(), 5);
    let aligned = e.arrange(&pdf, &group, Arrangement::Left)?;
    assert_eq!(
        e.line_geometry(&aligned, 0, find(&aligned)?)?.marks,
        [false, true, true]
    );
    let pasted = e.paste(B, 0, &group, Offset { x: 12., y: -12. })?;
    assert_eq!(
        e.line_geometry(&pasted, 0, find(&pasted)?)?.marks,
        [false, true, true]
    );
    let moved = e.transform(&pdf, &group, area, [65., 174., 562., 316.])?;
    assert_eq!(
        e.line_geometry(&moved, 0, find(&moved)?)?.marks,
        [false, true, true]
    );
    assert_eq!(count(&e, &moved, "Underline")?, 1);
    assert_eq!(count(&e, &moved, "StrikeOut")?, 1);
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn due_righe_identiche_sovrapposte_non_si_scambiano_i_segni() -> Result<()> {
    let e = engine()?;
    let first = e.set_line_marks(B.into(), 0, 6, [false, true, false])?;
    let sel = e.select_item(&first, 0, 6)?;
    let duplicate = e.paste(&first, 0, &sel, Offset { x: 0., y: 0. })?;
    let second = e.object_count(&duplicate, 0)? - 1;
    let both = e.set_line_marks(duplicate, 0, second, [false, false, true])?;
    assert_eq!(e.line_geometry(&both, 0, 6)?.marks, [false, true, false]);
    let g = e.line_geometry(&both, 0, second)?;
    assert_eq!(g.marks, [false, false, true]);
    let moved = e.transform(
        &both,
        &e.select_item(&both, 0, second)?,
        g.bounds,
        [150., 200., 260., 230.],
    )?;
    assert_eq!(e.line_geometry(&moved, 0, 6)?.marks, [false, true, false]);
    assert_eq!(
        e.line_geometry(&moved, 0, second)?.marks,
        [false, false, true]
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn rotate_marks_follow_glyphs_not_axis_aligned_box() -> Result<()> {
    let e = engine()?;
    let document = e.insert_text(
        &e.blank()?,
        0,
        [200., 300.],
        "A short line",
        Default::default(),
    )?;
    let mut pdf = e.set_line_marks(document, 0, 0, [true, true, true])?;
    let mut cumulative = 0.0_f32;
    for angle in [90., 90., 90., 90., -28.5, 28.5] {
        pdf = e.rotate_elements(&pdf, 0, &[studio_pdf::Element::Item(0)], angle)?;
        cumulative += angle;
        assert_eq!(e.line_geometry(&pdf, 0, 0)?.marks, [true, true, true]);
        let reopened = lopdf::Document::load_mem(&pdf)?;
        let anns = reopened.get_page_annotations(reopened.get_pages()[&1])?;
        assert_eq!(anns.len(), 3);
        for annot in anns {
            let q = annot.get(b"QuadPoints")?.as_array()?;
            let dx = q[2].as_float()? - q[0].as_float()?;
            let dy = q[3].as_float()? - q[1].as_float()?;
            let (sin, cos) = (-cumulative.to_radians()).sin_cos();
            assert!(
                (dx / dx.hypot(dy) - cos).abs() < 0.001 && (dy / dx.hypot(dy) - sin).abs() < 0.001
            );
        }
    }
    Ok(())
}
