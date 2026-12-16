use image::{DynamicImage, Rgba, RgbaImage};
use pdfium_render::prelude::*;
use std::{path::PathBuf, sync::Arc};
use studio_pdf::{photo::Editor, Engine, History, Result, Snapshot, Style};

fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Serve PDFIUM_LIB")?,
    ))
}

fn source_image() -> RgbaImage {
    RgbaImage::from_fn(8, 6, |x, y| {
        Rgba([
            (24 + x * 25) as u8,
            (35 + y * 31) as u8,
            81,
            [0, 64, 128, 255][(x % 4) as usize],
        ])
    })
}

fn fixture(engine: &Engine) -> Result<Snapshot> {
    let first = DynamicImage::ImageRgba8(source_image());
    let bytes = engine.add_image(&engine.blank()?, 0, [40., 50., 120., 110.], &first)?;
    let second = DynamicImage::ImageRgba8(RgbaImage::from_pixel(3, 5, Rgba([17, 91, 233, 255])));
    let bytes = engine.add_image(&bytes, 0, [200., 100., 230., 150.], &second)?;
    engine.insert_text(
        &bytes,
        0,
        [40., 200.],
        "Sentinella foto 47",
        Style::default(),
    )
}

fn close_pixels(actual: &RgbaImage, expected: &RgbaImage) {
    assert_eq!(actual.dimensions(), expected.dimensions());
    for (a, b) in actual.pixels().zip(expected.pixels()) {
        assert!(
            (i16::from(a[3]) - i16::from(b[3])).abs() <= 1,
            "alpha {a:?} != {b:?}"
        );
        // RGB in fully transparent pixels has no visual meaning to PDFium.
        if a[3] > 0 {
            for channel in 0..3 {
                assert!(
                    (i16::from(a[channel]) - i16::from(b[channel])).abs() <= 2,
                    "RGB {a:?} != {b:?}"
                );
            }
        }
    }
}

fn matrix_and_other_objects(bytes: &[u8]) -> Result<([f32; 6], Vec<String>)> {
    let pdfium = Pdfium::default();
    let doc = pdfium.load_pdf_from_byte_slice(bytes, None)?;
    let page = doc.pages().get(0)?;
    let object = page.objects().get(0)?;
    let m = object.matrix()?;
    let matrix = [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()];
    let mut others = Vec::new();
    for index in 1..page.objects().len() {
        let object = page.objects().get(index)?;
        let m = object.matrix()?;
        let data = if let Some(text) = object.as_text_object() {
            format!("text:{}", text.text())
        } else if let Some(image) = object.as_image_object() {
            format!("image:{:?}", image.get_raw_image()?.to_rgba8())
        } else {
            format!("{:?}", object.object_type())
        };
        others.push(format!("{index}:{m:?}:{data}"));
    }
    Ok((matrix, others))
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn foto_alpha_ritaglio_rotazione_e_unico_annulla_pdf() -> Result<()> {
    let engine = engine()?;
    let original = fixture(&engine)?;
    let parsed = lopdf::Document::load_mem(&original)?;
    assert!(parsed
        .objects
        .values()
        .any(|object| object.as_stream().is_ok_and(|s| s.dict.has(b"SMask"))));
    let selection = engine.select_item(&original, 0, 0)?;
    let raster = engine.photo_image(&selection)?;
    close_pixels(&raster, &source_image());
    let mut editor = Editor::new(raster)?;
    let unchanged = engine.replace_photo(&original, &selection, &editor)?;
    assert!(Arc::ptr_eq(&unchanged, &original));
    editor.clone_stroke([1.5, 1.5], &[[5.5, 1.5]], 1., 1.)?;
    editor.erase_stroke(&[[6.5, 2.5]], 1., 0.5)?;
    editor.crop([2, 1, 4, 3])?;
    editor.rotate_clockwise()?;
    let before = matrix_and_other_objects(&original)?;
    let result = engine.replace_photo(&original, &selection, &editor)?;
    assert_eq!(engine.object_count(&result, 0)?, 3);
    let after = matrix_and_other_objects(&result)?;
    assert_eq!(after.0, editor.placement(before.0)?);
    assert_eq!(
        after.1, before.1,
        "Gli altri oggetti e il loro ordine devono restare identici"
    );
    close_pixels(
        &engine.photo_image(&engine.select_item(&result, 0, 0)?)?,
        editor.image(),
    );
    let mut history = History::new(original.clone());
    history.apply(result.clone());
    assert!(history.undo());
    assert!(Arc::ptr_eq(history.current(), &original));
    assert!(!history.can_undo());
    assert!(history.redo());
    assert!(Arc::ptr_eq(history.current(), &result));
    assert!(engine.replace_photo(&result, &selection, &editor).is_err());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn foto_estrazione_senza_rotazione_riflesso_opacita_duplicata() -> Result<()> {
    let engine = engine()?;
    let initial = fixture(&engine)?;
    let pdfium = Pdfium::default();
    let doc = pdfium.load_pdf_from_byte_slice(&initial, None)?;
    let mut page = doc.pages().get(0)?;
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    let mut object = page.objects().get(0)?;
    let matrix = [0., -80., -60., 0., 180., 160.];
    object.reset_matrix(PdfMatrix::new(
        matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5],
    ))?;
    object
        .set_fill_color(PdfColor::new(0, 0, 0, 127))
        .map_err(|e| format!("fixture set fill: {e}"))?;
    drop(object);
    page.regenerate_content()?;
    drop(page);
    let original: Snapshot = doc.save_to_bytes()?.into();
    drop(doc);
    let selection = engine.select_item(&original, 0, 0)?;
    let pixels = engine.photo_image(&selection)?;
    close_pixels(&pixels, &source_image());
    let mut editor = Editor::new(pixels)?;
    editor.apply_mask(&[128; 8 * 6])?;
    let result = engine.replace_photo(&original, &selection, &editor)?;
    let after = matrix_and_other_objects(&result)?;
    assert_eq!(
        after.0, matrix,
        "Ritocco e maschera non cambiano la matrice PDF"
    );
    assert_eq!(after.1, matrix_and_other_objects(&original)?.1);
    let parsed = lopdf::Document::load_mem(&result)?;
    assert!(parsed
        .objects
        .values()
        .any(|object| object.as_dict().is_ok_and(|dict| dict
            .get(b"ca")
            .and_then(|v| v.as_float())
            .is_ok_and(|alpha| (alpha - 127. / 255.).abs() < 0.001))));
    close_pixels(
        &engine.photo_image(&engine.select_item(&result, 0, 0)?)?,
        editor.image(),
    );
    Ok(())
}
