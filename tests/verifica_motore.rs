//! Prove riproducibili su documenti generati interamente in memoria.
//! Impostare PDFIUM_LIB ed eseguire cargo test --test verifica_motore -- --include-ignored --test-threads=1
use lopdf::{dictionary, Document, Stream};
use std::path::Path;
use studio_pdf::{Element::Item, Engine, History, Kind, PageOp, Result, Snapshot, Style};

fn engine() -> Result<Engine> {
    let path = std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?;
    Engine::load(Path::new(&path))
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn selezione_spazi_gruppi_e_riapertura_senza_alterare_il_secondo_foglio() -> Result<()> {
    let e = engine()?;
    let two = e.page_op(&e.blank()?, 0, PageOp::Blank)?;
    let base = e.insert_text(
        &two,
        1,
        [80., 400.],
        "Foglio di controllo",
        Style::default(),
    )?;
    let control = e.render_page(&base, 1, 600)?;
    let first = e.insert_text(&base, 0, [100., 500.], "13  2", Style::default())?;
    let both = e.insert_text(&first, 0, [100., 400.], "Seconda", Style::default())?;
    let before = e.edit_line(&both, 0, 0, "13   24", Style::default())?;
    let mut selection = e.selectable_text(&before, 0)?;
    assert!(!selection.has_selection());
    selection.all();
    assert!(selection.has_selection() && !selection.spans().is_empty());
    let selected = selection.selected_text().ok_or("Testo non selezionato")?;
    assert!(selected.contains("13") && selected.contains("24") && selected.contains("Seconda"));
    selection.clear();
    assert!(selection.selected_text().is_none());
    let elements = [Item(0), Item(1)];
    let grouped = e.group_elements(&before, 0, &elements, true)?;
    let moved = e.translate_elements(&grouped, 0, &elements, [7., -4.])?;
    assert_eq!(e.element_groups(&moved, 0)?, vec![elements.to_vec()]);
    let ungrouped = e.group_elements(&moved, 0, &elements, false)?;
    let reopened: Snapshot = ungrouped.to_vec().into();
    assert!(e.element_groups(&reopened, 0)?.is_empty());
    assert_eq!(e.page_count(&reopened)?, 2);
    assert!(e.render_page(&reopened, 1, 600)? == control);
    let a = e.preview(&before, 0)?;
    let b = e.preview(&reopened, 0)?;
    assert_eq!(a.items.len(), 2);
    assert_eq!(b.items.len(), 2);
    for (old, new) in a.items.iter().zip(&b.items) {
        assert!(matches!((&old.kind, &new.kind), (Kind::Text(x),Kind::Text(y)) if x == y));
        for (i, d) in [7., -4., 7., -4.].into_iter().enumerate() {
            assert!((new.bounds[i] - old.bounds[i] - d).abs() < 0.02);
        }
    }
    let mut undo = History::new(before.clone());
    undo.apply(reopened.clone());
    assert!(undo.undo() && undo.current() == &before);
    assert!(undo.redo() && undo.current() == &reopened);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn tavola_vettoriale_densa_e_raster_con_limiti() -> Result<()> {
    use std::fmt::Write;
    let e = engine()?;
    let mut d = Document::load_mem(&e.blank()?)?;
    let mut content = String::from("0.3 w\n");
    for i in 0..16_384 {
        let (x, y) = (30 + (i % 128) * 4, 28 + (i / 128) * 5);
        writeln!(content, "{x} {y} m {} {} l S", x + 3, y + 2)?;
    }
    let commands = d.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page = d.get_pages()[&1];
    d.get_dictionary_mut(page)?.set("Contents", commands);
    let mut bytes = vec![];
    d.save_to(&mut bytes)?;
    let view = e.preview(&bytes, 0)?;
    assert_eq!(view.items.len(), 16_384);
    assert!(view.items.iter().all(|i| matches!(i.kind, Kind::Path)));
    assert_eq!(view.graphics.len(), 16_384);
    for width in [i32::MIN, 0, 15, 4097, i32::MAX] {
        assert!(e.render_page(&bytes, 0, width).is_err());
    }
    let (w, h) = e.render_page(&bytes, 0, 4096)?.dimensions();
    assert!(w <= 4096 && h <= 4096 && w * h <= 16_000_000);
    assert!(e.render_page(&bytes, 1, 600).is_err());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn password_e_permessi_non_vengono_elusi_dopo_l_apertura() -> Result<()> {
    use studio_pdf::crypto::{protect, Protection};
    let e = engine()?;
    let source = e.insert_text(&e.blank()?, 0, [20., 200.], "Esempio", Style::default())?;
    let options = Protection {
        opening_password: "test-lettura".into(),
        owner_password: "test-permessi".into(),
        allow_copying: false,
        ..Default::default()
    };
    let protected = protect(&source, &options)?;
    let initial = protected.to_vec();
    assert!(e.page_count(&protected).is_err());
    e.authenticate(&protected, &options.opening_password)?;
    assert!(e.preview(&protected, 0)?.read_only);
    assert!(e.check_extraction(&protected).is_err());
    assert!(e.selectable_text(&protected, 0).is_err());
    assert!(e
        .insert_text(&protected, 0, [20., 120.], "Altro", Style::default())
        .is_err());
    assert!(e.sanitize(&protected, true).is_err());
    e.forget_password(&protected);
    assert!(e.page_count(&protected).is_err());
    assert_eq!(protected.as_ref(), initial.as_slice());
    Ok(())
}
