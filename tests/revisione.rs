//! Solo documenti sintetici creati in memoria. Nessuna condivisione.
use lopdf::{Document, Object};
use std::path::PathBuf;
use studio_pdf::{
    review::{review_tsv, ReviewState},
    Engine, Mark, Result, Snapshot, Style,
};

fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Imposta PDFIUM_LIB")?,
    ))
}

fn page(engine: &Engine, text: &str) -> Result<Snapshot> {
    engine.insert_text(&engine.blank()?, 0, [32., 540.], text, Style::default())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn inserted_and_removed_pages_do_not_shift_the_remaining_comparison() -> Result<()> {
    let e = engine()?;
    let first = page(&e, "Prima")?;
    let last = page(&e, "Ultima")?;
    let middle = page(&e, "Aggiunta")?;
    let before = e.import_pages(&first, &last, 1, false)?;
    let after = e.import_pages(&before, &middle, 1, false)?;
    let mut previous = 0;
    let report = e.compare_documents(&before, &after, |n, total| {
        assert!(n >= previous && n <= total);
        previous = n;
        true
    })?;
    assert_eq!(
        (report.original, report.revised, report.unchanged),
        (2, 3, 2)
    );
    assert_eq!(report.aligned_pages, [Some(0), Some(2)]);
    assert_eq!(report.changes.len(), 1);
    assert_eq!(
        (report.changes[0].left, report.changes[0].right),
        (None, Some(1))
    );
    assert!(report.to_tsv().contains("Aggiunta"));
    let reverse = e.compare_documents(&after, &before, |_, _| true)?;
    assert_eq!(reverse.aligned_pages, [Some(0), None, Some(1)]);
    assert_eq!(
        (reverse.changes[0].left, reverse.changes[0].right),
        (Some(1), None)
    );
    assert!(e.compare_documents(&before, &after, |n, _| n < 2).is_err());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn distinguishes_text_images_and_unmodified_pages() -> Result<()> {
    let e = engine()?;
    let first = page(&e, "Vecchio importo")?;
    let second = page(&e, "Nuovo importo")?;
    assert!(e
        .compare_documents(&first, &first, |_, _| true)?
        .changes
        .is_empty());
    let report = e.compare_documents(&first, &second, |_, _| true)?;
    assert_eq!(report.changes.len(), 1);
    let change = &report.changes[0];
    assert!(change.visual && change.text_changed);
    let table = report.to_tsv();
    assert!(table.contains("Vecchio") && table.contains("Nuovo"));
    let picture = image::DynamicImage::new_rgb8(48, 18);
    let edited = e.add_image(&first, 0, [55., 88., 166., 145.], &picture)?;
    let report = e.compare_documents(&first, &edited, |_, _| true)?;
    assert!(report.changes[0].visual && !report.changes[0].text_changed);
    let mut left = e.comparison_image(&first, 0)?;
    let mut right = e.comparison_image(&edited, 0)?;
    let pct = studio_pdf::review::highlight_changes(&mut left, &mut right).unwrap();
    assert!(pct > 0. && pct < 20.);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn replies_and_statuses_roundtrip_without_rewriting_original_comment() -> Result<()> {
    let e = engine()?;
    let pdf = e.annotate(
        &e.blank()?,
        0,
        Mark::Note,
        [22., 50., 48., 76.],
        "Verificare il totale",
        &[],
    )?;
    let original = e.review_threads(&pdf)?;
    assert_eq!(original.len(), 1);
    let id = original[0].id;
    let first = e.review_comment(
        &pdf,
        id,
        "Anna",
        "Confermo la quantità.",
        ReviewState::Completed,
    )?;
    let second = e.review_comment(&first, id, "=B1", "@Risposta", ReviewState::Open)?;
    let read = e.review_threads(&second)?;
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].state, ReviewState::Open);
    assert_eq!(read[0].events.len(), 4);
    assert_eq!(read[0].text, "Verificare il totale");
    assert_eq!(read[0].events[0].message, "Confermo la quantità.");
    assert_eq!(read[0].events[1].state, Some(ReviewState::Completed));
    let table = review_tsv(&read);
    assert!(table.contains("'=B1") && table.contains("'@Risposta"));
    let restored = Document::load_mem(&second)?;
    let page = restored.get_pages()[&1];
    let entries = restored.get_page_annotations(page)?;
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[1].get(b"IRT")?.as_reference()?, id);
    assert_eq!(entries[1].get(b"RT")?.as_name()?, b"R");
    assert_eq!(entries[2].get(b"StateModel")?.as_str()?, b"Review");
    assert_eq!(entries[2].get(b"State")?.as_str()?, b"Completed");
    assert!(e.review_threads(&pdf)?[0].events.is_empty());
    assert!(e
        .review_comment(&second, id, "", "", ReviewState::Open)
        .is_err());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn skips_hidden_annotations_and_refuses_locked_comments_or_stale_references() -> Result<()> {
    let e = engine()?;
    let pdf = e.annotate(
        &e.blank()?,
        0,
        Mark::Note,
        [22., 50., 48., 76.],
        "Non modificare",
        &[],
    )?;
    let id = e.review_threads(&pdf)?[0].id;
    let mut doc = Document::load_mem(&pdf)?;
    doc.get_dictionary_mut(id)?.set("F", 128);
    let mut locked = Vec::new();
    doc.save_to(&mut locked)?;
    assert!(!e.review_threads(&locked)?[0].editable);
    assert!(e
        .review_comment(&locked, id, "", "Risposta", ReviewState::Open)
        .is_err());
    doc.get_dictionary_mut(id)?.set("F", 2);
    let mut hidden = Vec::new();
    doc.save_to(&mut hidden)?;
    assert!(e.review_threads(&hidden)?.is_empty());
    doc.get_dictionary_mut(id)?.set("F", 0);
    doc.get_dictionary_mut(id)?
        .set("IRT", Object::Reference(id));
    let mut cycle = Vec::new();
    doc.save_to(&mut cycle)?;
    assert!(e.review_threads(&cycle)?.is_empty());
    assert!(e
        .review_comment(&pdf, (99, 0), "", "Risposta", ReviewState::Accepted)
        .is_err());
    Ok(())
}
