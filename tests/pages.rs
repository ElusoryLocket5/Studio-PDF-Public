use studio_pdf::{
    pages::{page_numbers, Split},
    Engine, Kind, LayerOrder, PageOp, Result, Snapshot, Style,
};
fn engine() -> Result<Engine> {
    Engine::load(std::path::Path::new(
        &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))
}
fn sample(e: &Engine) -> Result<Snapshot> {
    let mut data = e.blank()?;
    for i in 0..5 {
        if i != 0 {
            data = e.page_op(&data, i - 1, PageOp::Blank)?;
        }
        data = e.insert_text(
            &data,
            i,
            [80., 600.],
            &format!("Pagina {}", i + 1),
            Style::default(),
        )?;
    }
    Ok(data)
}
#[test]
fn lists_reject_ambiguous_ranges() -> Result<()> {
    assert_eq!(page_numbers("5, 1–3; 7", 7)?, vec![4, 0, 1, 2, 6]);
    for s in ["2-1", "5,5", "1-5,4", "1,0", "8", "3,", "0-4", ""] {
        assert!(page_numbers(s, 7).is_err());
    }
    Ok(())
}
#[test]
fn bookmark_roundtrip_split_and_reorder() -> Result<()> {
    let e = engine()?;
    let bytes = sample(&e)?;
    let first = e.add_bookmark(&bytes, 0, "Introduzione")?;
    let second = e.add_bookmark(&first, 2, "Città di Forlì")?;
    let final_pdf = e.add_bookmark(&second, 4, "Fine")?;
    let rows = e.bookmarks(&final_pdf)?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].page, Some(2));
    assert_eq!(rows[1].title, "Città di Forlì");
    assert!(e.bookmarks(&bytes)?.is_empty());
    assert!(e.add_bookmark(&bytes, 5, "Oltre").is_err());
    let moved = e.page_op(&final_pdf, 0, PageOp::Move(3))?;
    assert_eq!(e.bookmarks(&moved)?[0].page, Some(3));
    for split in [Split::Bookmarks, Split::After("2,4"), Split::Every(2)] {
        let parts = e.split_pages(&final_pdf, split)?;
        let sizes = parts
            .iter()
            .map(|b| e.page_count(b))
            .collect::<Result<Vec<_>>>()?;
        assert_eq!(sizes, vec![2, 2, 1]);
    }
    assert!(e.split_pages(&final_pdf, Split::After("5")).is_err());
    assert!(e.split_pages(&final_pdf, Split::Every(0)).is_err());
    Ok(())
}
#[test]
fn non_contiguous_extraction_respects_order_crop_and_rotation() -> Result<()> {
    let e = engine()?;
    let bytes = sample(&e)?;
    let bytes = e.page_op(&bytes, 0, PageOp::Rotate)?;
    let bytes = e.page_op(&bytes, 3, PageOp::Crop([30., 30., 560., 780.]))?;
    let extracted = e.extract_pages(&bytes, "4, 1-2")?;
    assert_eq!(e.page_count(&extracted)?, 3);
    for (out, src) in [3, 0, 1].into_iter().enumerate() {
        assert_eq!(
            e.render_page(&bytes, src, 200)?,
            e.render_page(&extracted, out as i32, 200)?
        );
    }
    let rotated = e.preview(&extracted, 1)?;
    assert!(!rotated.read_only && rotated.pages_editable);
    assert_eq!(rotated.rotation, 1);
    let cropped = e.preview(&extracted, 0)?;
    assert!(!cropped.read_only && cropped.pages_editable);
    assert_eq!(cropped.origin, [30., 30.]);
    Ok(())
}
fn objects(e: &Engine) -> Result<Snapshot> {
    let mut bytes = e.blank()?;
    for (i, text) in ["Uno", "Due", "Tre", "Quattro"].into_iter().enumerate() {
        bytes = e.insert_text(
            &bytes,
            0,
            [45., 100. + i as f32 * 100.],
            text,
            Style::default(),
        )?;
    }
    Ok(bytes)
}
fn texts(e: &Engine, bytes: &[u8]) -> Result<Vec<String>> {
    Ok(e.preview(bytes, 0)?
        .items
        .into_iter()
        .filter_map(|obj| match obj.kind {
            Kind::Text(s) => Some(s),
            _ => None,
        })
        .collect())
}
#[test]
fn layers_and_persistent_group_transform() -> Result<()> {
    let e = engine()?;
    let bytes = objects(&e)?;
    let sel = e.select(&bytes, 0, [30., 75., 180., 230.])?;
    assert_eq!(sel.indices(), &[0, 1]);
    let grouped = e.group_objects(&bytes, &sel, true)?;
    let sel = e.expand_groups(e.select_item(&grouped, 0, 0)?)?;
    assert!(sel.is_group() && sel.count() == 2);
    let moved = e.transform(
        &grouped,
        &sel,
        [30., 75., 180., 230.],
        [70., 75., 220., 230.],
    )?;
    let sel = e.expand_groups(e.select_item(&moved, 0, 1)?)?;
    assert_eq!(sel.indices(), &[0, 1]);
    let front = e.order_objects(&moved, &sel, LayerOrder::Front)?.snapshot;
    assert_eq!(texts(&e, &front)?, ["Tre", "Quattro", "Uno", "Due"]);
    let sel = e.expand_groups(e.select_item(&front, 0, 3)?)?;
    assert_eq!(sel.indices(), &[2, 3]);
    let ungroup = e.group_objects(&front, &sel, false)?;
    assert_eq!(e.expand_groups(e.select_item(&ungroup, 0, 2)?)?.count(), 1);
    assert!(e.order_objects(&bytes, &sel, LayerOrder::Front).is_err());
    Ok(())
}
#[test]
fn one_step_order_preserves_content() -> Result<()> {
    let e = engine()?;
    let data = objects(&e)?;
    for (how, expected) in [
        (LayerOrder::Forward, ["Uno", "Tre", "Due", "Quattro"]),
        (LayerOrder::Backward, ["Due", "Uno", "Tre", "Quattro"]),
        (LayerOrder::Front, ["Uno", "Tre", "Quattro", "Due"]),
        (LayerOrder::Back, ["Due", "Uno", "Tre", "Quattro"]),
    ] {
        let result = e
            .order_objects(&data, &e.select_item(&data, 0, 1)?, how)?
            .snapshot;
        assert_eq!(texts(&e, &result)?, expected);
        assert_eq!(
            e.render_page(&result, 0, 240)?,
            e.render_page(&data, 0, 240)?
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn protected_document_only_allows_reading_bookmarks() -> Result<()> {
    use studio_pdf::crypto::{protect, Protection};
    let e = engine()?;
    let data = e.add_bookmark(&sample(&e)?, 1, "Da leggere")?;
    let opt = Protection {
        opening_password: "Lettura".into(),
        owner_password: "Modifica".into(),
        ..Default::default()
    };
    let protected = protect(&data, &opt)?;
    e.authenticate(&protected, &opt.opening_password)?;
    assert_eq!(e.bookmarks(&protected)?[0].page, Some(1));
    let preview = e.preview(&protected, 0)?;
    assert!(preview.read_only && !preview.pages_editable);
    assert!(e.add_bookmark(&protected, 0, "Vietato").is_err());
    assert!(e.extract_pages(&protected, "2, 4").is_err());
    assert!(e.split_pages(&protected, Split::Every(1)).is_err());
    Ok(())
}

#[test]
fn overlapping_images_change_draw_order_but_not_positions() -> Result<()> {
    use image::{DynamicImage, Rgba, RgbaImage};
    let e = engine()?;
    let image = |c| DynamicImage::ImageRgba8(RgbaImage::from_pixel(20, 20, Rgba(c)));
    let rect = [35., 80., 165., 210.];
    let base = e.add_image(&e.blank()?, 0, rect, &image([255, 0, 0, 255]))?;
    let source = e.add_image(&base, 0, rect, &image([0, 0, 255, 255]))?;
    let first = e.select_item(&source, 0, 0)?;
    let reordered = e.order_objects(&source, &first, LayerOrder::Front)?;
    assert_eq!(reordered.selection.indices(), &[1]);
    assert_eq!(reordered.positions, vec![1, 0]);
    assert_ne!(
        e.render_page(&source, 0, 250)?,
        e.render_page(&reordered.snapshot, 0, 250)?
    );
    assert_eq!(
        e.render_page(&base, 0, 250)?,
        e.render_page(&reordered.snapshot, 0, 250)?
    );
    Ok(())
}

#[test]
fn paste_and_remove_preserve_other_groups() -> Result<()> {
    let e = engine()?;
    let source = objects(&e)?;
    let sel = e.select(&source, 0, [30., 75., 180., 230.])?;
    let grouped = e.group_objects(&source, &sel, true)?;
    let sel = e.expand_groups(e.select_item(&grouped, 0, 1)?)?;
    let pasted = e.paste(&grouped, 0, &sel, studio_pdf::Offset { x: 150., y: 100. })?;
    let copy = e.expand_groups(e.select_item(&pasted, 0, 4)?)?;
    assert_eq!(copy.indices(), &[4, 5]);
    let first = e.expand_groups(e.select_item(&pasted, 0, 0)?)?;
    let removed = e.remove(&pasted, &first)?;
    let copy = e.expand_groups(e.select_item(&removed, 0, 2)?)?;
    assert_eq!(copy.indices(), &[2, 3]);
    Ok(())
}
