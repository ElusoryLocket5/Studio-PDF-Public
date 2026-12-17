//! All streams and resources are synthetic and shared by two pages.
use image::{Rgba, RgbaImage};
use lopdf::{dictionary, Document, Object, Stream};
use studio_pdf::{
    photo::Editor, Engine, Graphic, GraphicEdit, GraphicKind, Kind, Result, Snapshot,
};

fn engine() -> Result<Engine> {
    Engine::load(std::path::Path::new(
        &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))
}

fn fixture() -> Result<Snapshot> {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    // Two nearby pieces of a mark and an unrelated rectangle of the same colour.
    let header = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 120.into(), 40.into()],
            "Resources" => dictionary! {},
        },
        b"1 0 0 rg 2 8 8 12 re f 12 8 10 12 re f 95 8 10 12 re f".to_vec(),
    ));
    let shadow = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 120.into(), 80.into()],
            "Resources" => dictionary! { "ExtGState" => dictionary! {
                "Dim" => dictionary! { "Type" => "ExtGState", "ca" => 0.5 }
            }},
        },
        b"/Dim gs 0 g 0 0 120 80 re f".to_vec(),
    ));
    let photo = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "ColorSpace" => "DeviceRGB",
            "Width" => 1, "Height" => 1, "BitsPerComponent" => 8,
        },
        vec![0, 0, 255],
    ));
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let resources = doc.add_object(dictionary! {
        "XObject" => dictionary! { "Header" => header, "Shadow" => shadow, "Photo" => photo },
        "Font" => dictionary! { "F1" => font },
    });
    // The second invocation of Header, the square next to the badge, and
    // the photo over the green panel must survive edits to their neighbours.
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"q 2 0 0 2 20 180 cm /Header Do Q
          q 1 0 0 1 230 230 cm /Header Do Q
          1 0 0 rg 24 106 32 32 re f
          1 g 30 126 20 6 re f
          BT /F1 8 Tf 1 0 0 1 34 111 Tm (AB) Tj ET
          1 0 0 rg 57 106 32 32 re f
          q 1 0 0 1 221 47 cm /Shadow Do Q
          0 1 0 rg 220 48 120 80 re f
          q 112 0 0 72 224 52 cm /Photo Do Q"
            .to_vec(),
    ));
    let page = dictionary! {
        "Type" => "Page", "Parent" => pages, "Resources" => resources, "Contents" => content,
        "MediaBox" => vec![0.into(), 0.into(), 384.into(), 288.into()],
    };
    let kids = vec![
        doc.add_object(page.clone()).into(),
        doc.add_object(page).into(),
    ];
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let mut bytes = vec![];
    doc.save_to(&mut bytes)?;
    Ok(bytes.into())
}

fn selected(engine: &Engine, src: &Snapshot, kind: GraphicKind) -> Result<Graphic> {
    engine
        .preview(src, 0)?
        .graphics
        .into_iter()
        .find(|g| g.kind == kind)
        .ok_or_else(|| format!("Missing {kind:?}").into())
}

// Compare both pages pixel for pixel at one pixel per PDF point. The expected
// result is calculated directly from the source pixels, without editing a PDF.
fn check(engine: &Engine, src: &Snapshot, out: &Snapshot, expected: &RgbaImage) -> Result<()> {
    let actual = engine.render_page(out, 0, 384)?;
    for (x, y, pixel) in expected.enumerate_pixels() {
        assert_eq!(actual.get_pixel(x, y), pixel, "pixel ({x}, {y})");
    }
    assert!(engine.render_page(out, 1, 384)? == engine.render_page(src, 1, 384)?);
    Ok(())
}

#[test]
fn recolour_only_one_mark_in_a_reused_header() -> Result<()> {
    let engine = engine()?;
    let src = fixture()?;
    let logo = selected(&engine, &src, GraphicKind::Logo)?;
    assert_eq!(logo.bounds, [24., 196., 64., 220.]);
    assert_eq!(logo.children, [0, 1]);
    assert_eq!(engine.graphic_colors(&src, 0, &logo)?, [[255, 0, 0]]);
    let out = engine.edit_graphic(
        &src,
        0,
        &logo,
        GraphicEdit::Color {
            original: [255, 0, 0],
            new: [0, 0, 255],
        },
    )?;
    let mut expected = engine.render_page(&src, 0, 384)?;
    for y in 68..92 {
        for x in (24..40).chain(44..64) {
            expected.put_pixel(x, y, Rgba([0, 0, 255, 255]));
        }
    }
    check(&engine, &src, &out, &expected)?;
    let saved = selected(&engine, &out, GraphicKind::Logo)?;
    assert_eq!(engine.graphic_colors(&out, 0, &saved)?, [[0, 0, 255]]);
    Ok(())
}

#[test]
fn move_mark_and_labelled_badge_as_vectors() -> Result<()> {
    let engine = engine()?;
    let src = fixture()?;
    let before = engine.render_page(&src, 0, 384)?;
    for (kind, bounds) in [
        (GraphicKind::Logo, [24, 196, 64, 220]),
        (GraphicKind::Badge, [24, 106, 56, 138]),
    ] {
        let g = selected(&engine, &src, kind)?;
        assert_eq!(g.bounds, bounds.map(|x| x as f32));
        let [l, b, r, t] = bounds;
        let to = [l + 72, b + 6, r + 72, t + 6].map(|x| x as f32);
        let out = engine.edit_graphic(&src, 0, &g, GraphicEdit::Transform(to))?;
        let mut expected = before.clone();
        for y in 288 - t..288 - b {
            for x in l..r {
                expected.put_pixel(x, y, Rgba([255; 4]));
                expected.put_pixel(x + 72, y - 6, *before.get_pixel(x, y));
            }
        }
        check(&engine, &src, &out, &expected)?;
        let saved = selected(&engine, &out, kind)?;
        assert_eq!(saved.bounds, to);
        assert_eq!(saved.indices, g.indices);
        assert_eq!(saved.children, g.children);
        assert!(engine
            .edit_graphic(&out, 0, &g, GraphicEdit::Remove)
            .is_err());
    }
    Ok(())
}

#[test]
fn remove_backing_and_shadow_but_keep_the_photo() -> Result<()> {
    let engine = engine()?;
    let src = fixture()?;
    let g = selected(&engine, &src, GraphicKind::Background)?;
    assert_eq!(g.bounds, [220., 48., 340., 128.]);
    let out = engine.edit_graphic(&src, 0, &g, GraphicEdit::Remove)?;
    let mut expected = engine.render_page(&src, 0, 384)?;
    assert_ne!(expected.get_pixel(340, 200).0, [255; 4]);
    for y in 160..241 {
        for x in 220..341 {
            if !(224..336).contains(&x) || !(164..236).contains(&y) {
                expected.put_pixel(x, y, Rgba([255; 4]));
            }
        }
    }
    check(&engine, &src, &out, &expected)
}

#[test]
fn retouch_only_the_selected_graphic_at_its_original_layer() -> Result<()> {
    let engine = engine()?;
    let src = fixture()?;
    let before = engine.render_page(&src, 0, 384)?;
    for kind in [
        GraphicKind::Logo,
        GraphicKind::Badge,
        GraphicKind::Background,
    ] {
        let g = selected(&engine, &src, kind)?;
        let pixels = engine.graphic_image(&src, 0, &g)?;
        if kind == GraphicKind::Logo {
            assert_eq!(
                pixels.get_pixel(pixels.width() * 18 / 40, pixels.height() / 2)[3],
                0
            );
        }
        if kind == GraphicKind::Background {
            assert_eq!(
                pixels.get_pixel(pixels.width() / 2, pixels.height() / 2).0,
                [0, 255, 0, 255]
            );
        }
        let mut editor = Editor::new(pixels)?;
        assert!(engine.edit_graphic(&src, 0, &g, GraphicEdit::Photo(&editor))? == src);
        let [w, h] = editor.pixels();
        editor.erase_stroke(&[[w as f32 * 0.02, h as f32 * 0.5]], h as f32 * 0.2, 1.0)?;
        let out = engine.edit_graphic(&src, 0, &g, GraphicEdit::Photo(&editor))?;
        let view = engine.preview(&out, 0)?;
        let inserted = &view.items[g.indices[0]];
        assert!(matches!(inserted.kind, Kind::Image));
        assert_eq!(inserted.bounds, g.bounds);
        let [l, b, r, t] = g.bounds.map(|x| x as u32);
        let after = engine.render_page(&out, 0, 384)?;
        assert_ne!(
            after.get_pixel(l + 1, 288 - (b + t) / 2),
            before.get_pixel(l + 1, 288 - (b + t) / 2)
        );
        for (x, y, pixel) in before.enumerate_pixels() {
            if !(l..r).contains(&x)
                || !(288 - t..288 - b).contains(&y)
                || ((224..336).contains(&x) && (164..236).contains(&y))
            {
                assert_eq!(after.get_pixel(x, y), pixel, "{kind:?} pixel ({x}, {y})");
            }
        }
        assert!(engine.render_page(&out, 1, 384)? == before);
    }
    Ok(())
}

#[test]
fn resize_paired_ring_and_symbol_but_leave_the_callout_and_other_page_alone() -> Result<()> {
    let engine = engine()?;
    let mut pdf = Document::load_mem(&fixture()?)?;
    let id = pdf.get_page_contents(pdf.get_pages()[&1])[0];
    let stream = pdf.get_object_mut(id)?.as_stream_mut()?;
    // A leader, a white backing disk, and a single compound path containing
    // the outer rim, its hole and a cross. All three are independently painted.
    let mut content = stream.content.clone();
    content.extend_from_slice(
        b"
        q 1 0 0 1 126 80 cm
        0.1 0.4 0.6 RG 0 -10 m 0 -51 l S
        1 g 10 0 m 10 5.523 5.523 10 0 10 c -5.523 10 -10 5.523 -10 0 c
            -10 -5.523 -5.523 -10 0 -10 c 5.523 -10 10 -5.523 10 0 c h f
        0 0.5 1 0 k
        10 0 m 10 5.523 5.523 10 0 10 c -5.523 10 -10 5.523 -10 0 c
            -10 -5.523 -5.523 -10 0 -10 c 5.523 -10 10 -5.523 10 0 c h
        7 0 m 7 3.866 3.866 7 0 7 c -3.866 7 -7 3.866 -7 0 c
            -7 -3.866 -3.866 -7 0 -7 c 3.866 -7 7 -3.866 7 0 c h
        -1 5 m 1 5 l 1 1 l 5 1 l 5 -1 l 1 -1 l 1 -5 l -1 -5 l
            -1 -1 l -5 -1 l -5 1 l -1 1 l h f* Q",
    );
    stream.set_plain_content(content);
    let mut bytes = vec![];
    pdf.save_to(&mut bytes)?;
    let src = engine.decorate(&bytes, "{pagina} / {totale}", 0)?;
    let ring = |src: &Snapshot| -> Result<Graphic> {
        engine
            .preview(src, 0)?
            .graphics
            .into_iter()
            .find(|g| g.kind == GraphicKind::Badge && g.indices.len() == 2 && g.children.is_empty())
            .ok_or_else(|| "Missing paired graphic".into())
    };
    let g = ring(&src)?;
    assert_eq!(g.bounds, [116., 70., 136., 90.]);
    let to = [148., 50., 188., 90.];
    let out = engine.edit_graphic(&src, 0, &g, GraphicEdit::Transform(to))?;
    let saved = ring(&out)?;
    assert_eq!(saved.indices, g.indices);
    assert_eq!(saved.bounds, to);
    assert_eq!(
        engine.graphic_colors(&src, 0, &g)?,
        engine.graphic_colors(&out, 0, &saved)?
    );
    let before = engine.render_page(&src, 0, 384)?;
    let after = engine.render_page(&out, 0, 384)?;
    assert_ne!(before.get_pixel(126, 208), after.get_pixel(126, 208));
    assert_eq!(before.get_pixel(126, 208), after.get_pixel(168, 218));
    for (x, y, pixel) in before.enumerate_pixels() {
        if !((116..136).contains(&x) && (198..218).contains(&y)
            || (148..188).contains(&x) && (198..238).contains(&y))
        {
            assert_eq!(after.get_pixel(x, y), pixel, "pixel ({x}, {y})");
        }
    }
    assert_eq!(
        engine.render_page(&src, 1, 384)?,
        engine.render_page(&out, 1, 384)?
    );
    Ok(())
}

#[test]
fn keep_independent_removable_footers_and_shared_content_after_transform() -> Result<()> {
    let engine = engine()?;
    let src = fixture()?;
    let numbered = engine.decorate(&src, "{pagina} / {totale}", 0)?;
    let marked = engine.decorate(&numbered, "DOC-{bates}", 0)?;
    let apply = |input: &Snapshot, mix: bool| -> Result<Snapshot> {
        let badge = selected(&engine, input, GraphicKind::Badge)?;
        if mix {
            let logo = selected(&engine, input, GraphicKind::Logo)?;
            engine.translate_elements(input, 0, &[badge.element(), logo.element()], [12., -3.])
        } else {
            engine.edit_graphic(
                input,
                0,
                &badge,
                GraphicEdit::Transform([96., 112., 132., 148.]),
            )
        }
    };
    for mix in [false, true] {
        let output = apply(&marked, mix)?;
        let clean = engine.remove_marks(&output, Some(0))?;
        let expected = apply(&src, mix)?;
        for page in [0, 1] {
            assert_eq!(
                engine.render_page(&clean, page, 384)?,
                engine.render_page(&expected, page, 384)?
            );
        }
        assert_eq!(
            engine.render_page(&marked, 1, 384)?,
            engine.render_page(&output, 1, 384)?
        );
        let pdf = Document::load_mem(&output)?;
        let keys = pdf.get_pages();
        let first = pdf.get_page_contents(keys[&1]);
        let second = pdf.get_page_contents(keys[&2]);
        assert_eq!((first.len(), second.len()), (3, 3));
        assert_ne!(first[0], second[0]);
        for slot in [1, 2] {
            assert!(pdf
                .get_object(first[slot])?
                .as_stream()?
                .dict
                .has(b"StudioMark"));
        }
    }
    Ok(())
}

#[test]
fn rotate_badge_shadow_background_and_header_without_moving_unselected_art() -> Result<()> {
    let e = engine()?;
    let src = fixture()?;
    let view = e.preview(&src, 0)?;
    for kind in [
        GraphicKind::Badge,
        GraphicKind::Logo,
        GraphicKind::Background,
    ] {
        let g = selected(&e, &src, kind)?;
        let result = e
            .rotate_elements(&src, 0, &[g.element()], 90.)
            .map_err(|error| format!("{kind:?}: {error}"))?;
        let after = e.preview(&result, 0)?;
        assert_ne!(after.rgba, view.rgba);
        // Photo in front of the background and shape next to the badge.
        for i in [5, 8] {
            assert_eq!(view.items[i].bounds, after.items[i].bounds);
        }
        assert_eq!(e.preview(&result, 1)?.rgba, e.preview(&src, 1)?.rgba);
    }
    Ok(())
}

#[test]
fn rotate_nested_logo_must_not_clip_it_at_the_form_edge() -> Result<()> {
    let e = engine()?;
    let mut pdf = Document::load_mem(&fixture()?)?;
    let page = pdf.get_dictionary(pdf.get_pages()[&1])?;
    let resources = page.get_deref(b"Resources", &pdf)?.as_dict()?;
    let header = resources
        .get_deref(b"XObject", &pdf)?
        .as_dict()?
        .get(b"Header")?
        .as_reference()?;
    let form = pdf.get_object_mut(header)?.as_stream_mut()?;
    form.dict.set(
        "BBox",
        Object::Array(vec![0.into(), 7.into(), 120.into(), 22.into()]),
    );
    let mut data = vec![];
    pdf.save_to(&mut data)?;
    let source: Snapshot = data.into();
    let logo = selected(&e, &source, GraphicKind::Logo)?;
    assert!(e
        .rotate_elements(&source, 0, &[logo.element()], 90.)
        .is_err());
    Ok(())
}

#[test]
fn reversed_page_form_grows_only_for_the_edited_mark() -> Result<()> {
    let e = engine()?;
    let mut pdf = Document::load_mem(&fixture()?)?;
    for object in pdf.objects.values_mut() {
        if let Object::Stream(stream) = object {
            if stream.content.starts_with(b"1 0 0 rg 2 8") {
                stream.dict.set(
                    "BBox",
                    Object::Array(vec![(-10).into(), 54.into(), 182.into(), (-90).into()]),
                );
            }
        }
    }
    let mut data = vec![];
    pdf.save_to(&mut data)?;
    let src: Snapshot = data.into();
    let g = selected(&e, &src, GraphicKind::Logo)?;
    let shifted = e.edit_graphic(&src, 0, &g, GraphicEdit::Transform([24., 260., 64., 284.]))?;
    let turned = e.rotate_elements(&shifted, 0, &[g.element()], 90.)?;
    assert_eq!(
        e.render_page(&src, 1, 384)?,
        e.render_page(&turned, 1, 384)?
    );
    let saved = selected(&e, &turned, GraphicKind::Logo)?;
    assert!(saved.bounds[3] > 288.);
    let layer = e.workspace_layer(&turned, 0, &[saved.element()], saved.bounds, false, None)?;
    assert!(layer
        .pixels()
        .any(|pixel| pixel[0] == 255 && pixel[3] == 255));
    assert!(layer.pixels().any(|pixel| pixel[3] == 0));
    Ok(())
}
