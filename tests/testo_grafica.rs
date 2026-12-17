//! Text changes must leave the graphics and shared resources of both pages intact.
use lopdf::{dictionary, Document, Object, Stream};
use studio_pdf::{Engine, History, Kind, Result, Snapshot, Style, Typeface};

fn engine() -> Result<Engine> {
    Engine::load(std::path::Path::new(
        &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))
}

fn sample(split: bool, mode: u8) -> Result<Snapshot> {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let font =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let symbol =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Symbol"});
    let mask = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>"DeviceGray",
            "Width"=>2,"Height"=>2,"BitsPerComponent"=>8,
        },
        vec![0, 85, 170, 255],
    ));
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>"DeviceRGB",
            "Width"=>2,"Height"=>2,"BitsPerComponent"=>8,"SMask"=>mask,
        },
        vec![200, 30, 40, 100, 25, 100, 80, 60, 110, 30, 70, 180],
    ));
    let tint = doc.add_object(dictionary! {
        "FunctionType"=>2, "Domain"=>vec![0.into(),1.into()], "N"=>1,
        "C0"=>vec![1.into(),1.into(),1.into()],"C1"=>vec![0.into(),0.55.into(),0.4.into()],
    });
    let resources = doc.add_object(dictionary! {
        "Font"=>dictionary!{"F"=>font,"S"=>symbol},
        "XObject"=>dictionary!{"Photo"=>image},
        "ExtGState"=>dictionary!{"Fade"=>dictionary!{"ca"=>0.55}},
        "ColorSpace"=>dictionary!{"Spot"=>vec!["Separation".into(),"Sea".into(),"DeviceRGB".into(),tint.into()]},
    });

    // The title shares both BT and the line origin with a symbol in a different
    // font. Changing its width must not shift the following relative Td.
    let clipping = mode >= 4;
    let title = format!("{mode} Tr (Title) Tj\n");
    let parts = [
        "q 0.1 0.45 0.8 rg 12 12 296 96 re f
         0 0 0 0 k 24 24 64 72 re f /Spot cs 0.8 scn 100 24 80 72 re f
         /Fade gs 0.9 0.1 0.3 rg 155 32 64 52 re f Q
         q 64 0 0 72 232 24 cm /Photo Do Q
         q BT 0 g /S 14 Tf 24 195 Td (\\267) Tj /F 12 Tf\n",
        &title,
        if clipping {
            "ET 1 0 0 rg 0 0 320 240 re f Q\n"
        } else {
            "0 -42 Td (Subtitle) Tj ET Q\n"
        },
    ];
    let contents = if split {
        Object::Array(
            parts
                .iter()
                .map(|s| {
                    doc.add_object(Stream::new(dictionary! {}, s.as_bytes().to_vec()))
                        .into()
                })
                .collect(),
        )
    } else {
        doc.add_object(Stream::new(dictionary! {}, parts.concat().into_bytes()))
            .into()
    };
    let page = dictionary! {
        "Type"=>"Page","Parent"=>pages,"Resources"=>resources,"Contents"=>contents,
        "MediaBox"=>vec![0.into(),0.into(),320.into(),240.into()],
    };
    let kids = vec![
        doc.add_object(page.clone()).into(),
        doc.add_object(page).into(),
    ];
    doc.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Kids"=>kids,"Count"=>2}.into(),
    );
    let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)?;
    Ok(bytes.into())
}

fn line(engine: &Engine, data: &[u8], page: i32, text: &str) -> Result<usize> {
    let view = engine.preview(data, page)?;
    let mut indices = view.items.iter().enumerate().filter_map(|(i, item)| {
        matches!(&item.kind, Kind::Text(value) if value == text).then_some(i)
    });
    let index = indices
        .next()
        .ok_or_else(|| format!("Missing text object {text}"))?;
    assert!(indices.next().is_none(), "duplicated text object");
    Ok(index)
}

fn edit(
    engine: &Engine,
    source: &Snapshot,
    page: i32,
    text: &str,
    style: Style,
) -> Result<Snapshot> {
    let index = line(engine, source, page, text)?;
    let before = engine.line_geometry(source, page, index)?;
    let changed = engine.edit_line(source, page, index, text, style)?;
    let pdf = Document::load_mem(&changed)?;
    assert_eq!(pdf.get_pages().len(), 2);
    let result = line(engine, &changed, page, text)?;
    let loaded = engine.style_at(&changed, page, result)?;
    assert_eq!(loaded.face, style.face);
    assert!((loaded.size - style.size).abs() < 0.01);
    assert_eq!(loaded.rgb, style.rgb);
    let after = engine.line_geometry(&changed, page, result)?;
    for (a, b) in before.anchor.into_iter().zip(after.anchor) {
        assert!((a - b).abs() < 0.01, "moved baseline");
    }

    let original = engine.render_page(source, page, 640)?;
    let edited = engine.render_page(&changed, page, 640)?;
    assert_eq!(original.dimensions(), (640, 480));
    assert_eq!(edited.dimensions(), original.dimensions());
    assert_eq!(original.get_pixel(100, 360).0, [255, 255, 255, 255]);
    assert_ne!(original.get_pixel(260, 360).0, [0, 0, 0, 255]);
    let mut diff = 0;
    for (x, y, pixel) in edited.enumerate_pixels() {
        if pixel == original.get_pixel(x, y) {
            continue;
        }
        diff += 1;
        let px = x as f32 * 0.5;
        let py = 240. - y as f32 * 0.5;
        assert!(
            [before.bounds, after.bounds].iter().any(|[l, b, r, t]| {
                px >= l - 1. && px <= r + 1. && py >= b - 1. && py <= t + 1.
            }),
            "unrelated pixel changed at {x},{y} while formatting {text}"
        );
    }
    assert!(diff > 30, "no visible edit");
    assert!(
        engine.render_page(source, 1 - page, 640)?
            == engine.render_page(&changed, 1 - page, 640)?
    );
    Ok(changed)
}

fn two_lines(split: bool, page: i32) -> Result<()> {
    let e = engine()?;
    let source = sample(split, 0)?;
    let mut history = History::new(source.clone());
    let mut style = Style {
        face: Typeface::TimesBold,
        size: 12.,
        rgb: [0, 0, 0],
    };
    history.apply(edit(&e, history.current(), page, "Title", style)?);
    style.rgb = [0, 105, 220];
    history.apply(edit(&e, history.current(), page, "Title", style)?);
    style.size = 20.;
    history.apply(edit(&e, history.current(), page, "Title", style)?);
    let final_style = Style {
        face: Typeface::Courier,
        size: 14.,
        rgb: [190, 20, 45],
    };
    let prior = history.current().clone();
    history.apply(edit(&e, &prior, page, "Subtitle", final_style)?);
    let last = history.current().clone();
    assert!(history.undo());
    assert!(history.current() == &prior);
    assert!(history.redo());
    assert!(history.current() == &last);
    while history.undo() {}
    assert!(history.current() == &source);
    Ok(())
}

#[test]
fn change_font_color_and_size_without_repainting_vectors() -> Result<()> {
    two_lines(false, 0)
}

#[test]
fn relative_text_position_and_shared_streams_on_second_page() -> Result<()> {
    two_lines(true, 1)
}

#[test]
fn restyle_a_line_after_a_symbol_without_replacing_the_font() -> Result<()> {
    let e = engine()?;
    for split in [false, true] {
        let source = sample(split, 0)?;
        let index = line(&e, &source, 0, "Title")?;
        let mut style = e.style_at(&source, 0, index)?;
        style.rgb = [0, 122, 80];
        let colored = edit(&e, &source, 0, "Title", style)?;
        style.size = 18.;
        edit(&e, &colored, 0, "Title", style)?;
    }
    Ok(())
}

#[test]
fn refuse_to_restyle_text_used_as_a_graphics_clip() -> Result<()> {
    let e = engine()?;
    for (split, mode) in [(false, 7), (true, 4)] {
        let source = sample(split, mode)?;
        // 7 Tr clips without painting. The preview intentionally hides this
        // text, but a stale object index must still be rejected by the engine.
        let preview = e.preview(&source, 0)?;
        let index = preview
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.font.is_some())
            .nth(1)
            .ok_or("Missing clip text")?
            .0;
        if mode == 7 {
            assert!(matches!(preview.items[index].kind, Kind::Other));
        }
        let style = Style {
            face: Typeface::CourierBold,
            size: 18.,
            rgb: [0, 45, 120],
        };
        assert!(e.edit_line(&source, 0, index, "Title", style).is_err());
    }
    Ok(())
}

#[test]
fn edit_characters_and_resize_in_place_preserve_original_artwork() -> Result<()> {
    let e = engine()?;
    for split in [true, false] {
        let pdf = sample(split, 0)?;
        let i = line(&e, &pdf, 0, "Title")?;
        let initial = e.line_geometry(&pdf, 0, i)?;
        let text = e.edit_line(&pdf, 0, i, "Test", e.style_at(&pdf, 0, i)?)?;
        assert_eq!(i, line(&e, &text, 0, "Test")?);
        let b = e.line_geometry(&text, 0, i)?.bounds;
        let [l, y, r, t] = b;
        let to = [l, y, l + (r - l) * 1.23, y + (t - y) * 1.23];
        let saved = e.transform(&text, &e.select_item(&text, 0, i)?, b, to)?;
        let actual = e.line_geometry(&saved, 0, i)?.bounds;
        assert!(actual
            .into_iter()
            .zip(to)
            .all(|(a, b)| (a - b).abs() < 0.02));
        let base = e.render_page(&pdf, 0, 640)?;
        let new = e.render_page(&saved, 0, 640)?;
        for (x, y, p) in base.enumerate_pixels() {
            if new.get_pixel(x, y) == p {
                continue;
            }
            let (x, y) = (x as f32 / 2., 240. - y as f32 / 2.);
            assert!([initial.bounds, actual]
                .iter()
                .any(|[l, b, r, t]| x >= l - 1. && x <= r + 1. && y >= b - 1. && y <= t + 1.));
        }
    }
    Ok(())
}

#[test]
fn shift_a_pair_of_lines_independently_of_their_bullet() -> Result<()> {
    use studio_pdf::Element;
    let e = engine()?;
    let doc = sample(true, 0)?;
    let first = line(&e, &doc, 0, "Title")?;
    let second = line(&e, &doc, 0, "Subtitle")?;
    let members = [Element::Item(first), Element::Item(second)];
    let moved = e.translate_elements(&doc, 0, &members, [1., -10.])?;
    for index in [first - 1, first, second] {
        let a = e.line_geometry(&doc, 0, index)?.anchor;
        let b = e.line_geometry(&moved, 0, index)?.anchor;
        let delta = if index == first - 1 {
            [0., 0.]
        } else {
            [1., -10.]
        };
        for k in 0..2 {
            assert!((b[k] - a[k] - delta[k]).abs() < 0.01);
        }
    }
    Ok(())
}

#[test]
fn typeface_colour_and_replacement_leave_both_footer_streams_removable() -> Result<()> {
    let e = engine()?;
    for split in [true, false] {
        let clean = sample(split, 0)?;
        let numbered = e.decorate(&clean, "{pagina} / {totale}", 0)?;
        let marked = e.decorate(&numbered, "DOC-{bates}", 0)?;
        let apply = |src: &Snapshot| -> Result<Snapshot> {
            let i = line(&e, src, 0, "Title")?;
            let mut style = e.style_at(src, 0, i)?;
            style.face = Typeface::TimesBold;
            let changed = e.edit_line(src, 0, i, "Title", style)?;
            let j = line(&e, &changed, 0, "Title")?;
            style.rgb = [108, 13, 135];
            let colored = e.edit_line(&changed, 0, j, "Title", style)?;
            e.replace_text(&colored, 0, "Subtitle", "Changed")
        };
        let saved = apply(&marked)?;
        // The two labels are drawn at the same origin. PDFium can merge
        // overlapping glyphs when extracting text, so check the PDF streams.
        let marks = |src: &Snapshot| -> Result<Vec<Vec<u8>>> {
            let doc = Document::load_mem(src)?;
            let mut result = Vec::new();
            for id in doc.get_page_contents(doc.get_pages()[&1]) {
                let stream = doc.get_object(id)?.as_stream()?;
                if stream.dict.has(b"StudioMark") {
                    result.push(stream.dict.get(b"StudioOriginal")?.as_str()?.to_vec());
                }
            }
            Ok(result)
        };
        assert_eq!(marks(&saved)?.len(), 2);
        assert_eq!(marks(&saved)?, marks(&marked)?);
        let stripped = e.remove_marks(&saved, Some(0))?;
        let expected = apply(&clean)?;
        for page in [0, 1] {
            assert!(e.draft_bitmap(&stripped, page)? == e.draft_bitmap(&expected, page)?);
        }
    }
    Ok(())
}

#[test]
fn resize_vector_selection_keeps_spot_colors_masks_and_page_marks() -> Result<()> {
    let e = engine()?;
    for split in [true, false] {
        let clean = sample(split, 0)?;
        let numbered = e.decorate(&clean, "{pagina} / {totale}", 0)?;
        let marked = e.decorate(&numbered, "DOC-{bates}", 0)?;
        let view = e.preview(&marked, 0)?;
        // A CMYK path next to a spot-colour patch and a translucent overlay.
        let (i, rect) = view
            .items
            .iter()
            .enumerate()
            .find(|(_, item)| matches!(item.kind, Kind::Path) && (item.bounds[0] - 24.).abs() < 0.1)
            .ok_or("missing rectangle")?;
        let from = rect.bounds;
        let to = [34., 34., 78., 84.];
        let sel = e.select_items(&marked, 0, &[i])?;
        let out = e.transform(&marked, &sel, from, to)?;
        let ([w, h], a) = e.draft_bitmap(&marked, 0)?;
        let (dims, b) = e.draft_bitmap(&out, 0)?;
        assert_eq!(dims, [w, h]);
        assert_ne!(a, b);
        let (before, tail_a) = a.as_chunks::<4>();
        let (after, tail_b) = b.as_chunks::<4>();
        assert!(tail_a.is_empty() && tail_b.is_empty());
        for (index, (left, right)) in before.iter().zip(after).enumerate() {
            if left == right {
                continue;
            }
            let x = (index % w) as f32 * view.points[0] / w as f32;
            let y = view.points[1] - (index / w) as f32 * view.points[1] / h as f32;
            assert!(
                x >= from[0] - 1. && x <= from[2] + 1. && y >= from[1] - 1. && y <= from[3] + 1.
            );
        }
        assert!(e.draft_bitmap(&marked, 1)? == e.draft_bitmap(&out, 1)?);
        let unmarked = e.remove_marks(&out, Some(0))?;
        assert!(e.draft_bitmap(&clean, 1)? == e.draft_bitmap(&unmarked, 1)?);
    }
    Ok(())
}

// The original stream is shared by both pages. A painted rectangle under
// the text, and a stroke above it, must remain at their original depth.
fn shared_text_boxes(parts: &[&str]) -> Result<Snapshot> {
    let mut pdf = Document::load_mem(&sample(false, 0)?)?;
    let streams: Vec<Object> =
        std::iter::once("q 0.4 0.7 0.8 rg 23 111 210 83 re f Q\nBT /F 12 Tf ")
            .chain(parts.iter().copied())
            .chain(std::iter::once(
                " ET\nq 1 0 0 RG 0.7 w 15 128 m 250 128 l S Q\n",
            ))
            .map(|code| {
                pdf.add_object(Stream::new(dictionary! {}, code.as_bytes().to_vec()))
                    .into()
            })
            .collect();
    for id in pdf.get_pages().values() {
        pdf.get_dictionary_mut(*id)?
            .set("Contents", streams.clone());
    }
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes)?;
    Ok(bytes.into())
}

fn resize_box(engine: &Engine, doc: &Snapshot, index: usize, scale: f32) -> Result<Snapshot> {
    let view = engine.preview(doc, 0)?;
    let selection = engine.select_item(doc, 0, index)?;
    let from = view.items[index].bounds;
    let [l, b, r, t] = from;
    let to = [l, b, l + (r - l) * scale, b + (t - b) * scale];
    let updated = engine.transform(doc, &selection, from, to)?;
    let after = engine.preview(&updated, 0)?;
    assert_eq!(view.items.len(), after.items.len());
    for (i, (a, b)) in view.items.iter().zip(&after.items).enumerate() {
        let expected = if i == index { to } else { a.bounds };
        assert!(
            expected
                .into_iter()
                .zip(b.bounds)
                .all(|(x, y)| (x - y).abs() < 0.001),
            "wrong bounds at {i}: expected {expected:?}, got {:?}",
            b.bounds
        );
    }
    assert!(engine.draft_bitmap(doc, 1)? == engine.draft_bitmap(&updated, 1)?);
    assert!(view.rgba != after.rgba);
    Ok(updated)
}

#[test]
fn resize_preserves_fractional_baselines_in_shared_streams() -> Result<()> {
    let e = engine()?;
    let src = shared_text_boxes(&[
        "1 0 0 1 45.4 154.90701 Tm (Title A) Tj 0 -13.9 Td (Title B) Tj ",
        "0 -13.9 Td (Title C) Tj 0 -13.9 Td (D) Tj ",
        "0 -13.9 Td (Keep this line untouched) Tj",
    ])?;
    let index = line(&e, &src, 0, "D")?;
    let saved = resize_box(&e, &src, index, 1.35)?;
    let next = index + 1;
    assert_eq!(
        e.line_geometry(&src, 0, next)?.anchor,
        e.line_geometry(&saved, 0, next)?.anchor
    );
    Ok(())
}

#[test]
fn resize_independent_inline_fragments_preserves_kerning_and_leading() -> Result<()> {
    let e = engine()?;
    let src = shared_text_boxes(&[
        "80 Tz 3 Ts 1 0 0 1 45 172 Tm (A) Tj [100 (B) 20 (b)] TJ ",
        "/F 14 Tf 2 Ts [75 (C)] TJ (Keep) Tj 0 -18 TD (Next) Tj T* (Last) Tj",
    ])?;
    for index in 1..=4 {
        let saved = resize_box(&e, &src, index, 1.23)?;
        resize_box(&e, &saved, index, 0.86)?;
    }
    Ok(())
}

#[test]
fn resize_preserves_spacing_and_implicit_line_breaks() -> Result<()> {
    let e = engine()?;
    let src = shared_text_boxes(&[
        "1 0 0 1 32 189 Tm (A) Tj 0 -18 TD (Title) Tj (Keep) ' ",
        "1.25 0.3 (Change me) \" T* (Same spaces) Tj 0 -20 Td (Next line) Tj",
    ])?;
    for index in 2..=5 {
        resize_box(&e, &src, index, 1.16)?;
    }
    Ok(())
}

#[test]
fn rotate_and_scale_text_then_set_font_size_numerically() -> Result<()> {
    let e = engine()?;
    for (matrix, scale) in [
        ("1 0 0 1 32 189", 1.0),
        ("0 1 -1 0 170 70", 1.0),
        ("0 -1.5 1.5 0 170 130", 1.5),
        ("0.8 0.6 -0.6 0.8 120 135", 1.0),
        ("1.5 0 0 1.5 78 145", 1.5),
    ] {
        let code =
            format!("/F 11 Tf 85 Tz 3 Ts {matrix} Tm (One) Tj 0 -21 TD (End) Tj T* (Bottom) Tj");
        let source = shared_text_boxes(&[&code])?;
        let resized = resize_box(&e, &source, 1, 1.15)?;
        let before = e.preview(&resized, 0)?;
        let mut style = e.style_at(&resized, 0, 1)?;
        assert!((style.size - 11. * 1.15 * scale).abs() < 0.01);
        assert_eq!(before.items[1].font.as_ref().unwrap().1, style.size);
        style.size = 13.;
        let saved = e.edit_line(&resized, 0, 1, "One", style)?;
        let after = e.preview(&saved, 0)?;
        assert!((e.style_at(&saved, 0, 1)?.size - 13.).abs() < 0.01);
        assert!((after.items[1].font.as_ref().unwrap().1 - 13.).abs() < 0.01);
        for i in [2, 3] {
            assert_eq!(before.items[i].bounds, after.items[i].bounds);
        }
    }
    Ok(())
}

#[test]
fn numeric_size_of_adjacent_fragments_preserves_encoded_spaces() -> Result<()> {
    let e = engine()?;
    let source = shared_text_boxes(&[
        "/F 11 Tf 85 Tz 3 Ts 1.5 0 0 1.5 78 145 Tm (One) Tj 1 0 0 rg (Two) Tj ",
        "/F 10 Tf 2 Ts (Three) Tj 0 -21 TD (End ) Tj T* (Bottom) Tj",
    ])?;
    let strings = |data: &Snapshot| -> Result<Vec<Vec<u8>>> {
        let pdf = Document::load_mem(data)?;
        let ops = pdf
            .get_and_decode_page_content(pdf.get_pages()[&1])?
            .operations;
        Ok(ops
            .iter()
            .filter(|op| op.operator == "Tj")
            .map(|op| op.operands[0].as_str().unwrap().to_vec())
            .collect())
    };
    let original = strings(&source)?;
    assert_eq!(original[3], b"End ");
    for index in [1, 2, 4] {
        let resized = resize_box(&e, &source, index, 1.15)?;
        let mut style = e.style_at(&resized, 0, index)?;
        let mut data = resized.clone();
        for size in [13., style.size] {
            let before = e.preview(&data, 0)?;
            let Kind::Text(text) = &before.items[index].kind else {
                panic!("missing text")
            };
            style.size = size;
            data = e.edit_line(&data, 0, index, text, style)?;
            assert_eq!(strings(&data)?, original);
            assert!((e.style_at(&data, 0, index)?.size - size).abs() < 0.01);
            let after = e.preview(&data, 0)?;
            for other in 1..=5 {
                if other != index {
                    assert_eq!(before.items[other].bounds, after.items[other].bounds);
                }
            }
        }
    }
    Ok(())
}

// Regression oracle independent of the editor's visual guard. Two pages
// share the stream, a transparency mask, a spot colour and a clipped grid.
fn complex_grid() -> Result<Snapshot> {
    let mut doc = Document::load_mem(&sample(true, 0)?)?;
    let pages = doc.get_pages();
    let mut grid = String::from(
        "q 86 119 220 107 re W n 0.94 0.97 1 rg 86 119 220 107 re f 0.2 0.31 0.42 RG 0.5 w ",
    );
    for x in [87, 160, 233, 305] {
        grid.push_str(&format!("{x} 120 m {x} 225 l S "));
    }
    for y in [120, 146, 172, 198, 225] {
        grid.push_str(&format!("87 {y} m 305 {y} l S "));
    }
    for row in 0..4 {
        for col in 0..3 {
            grid.push_str(&format!(
                "BT 0 g /F 10 Tf {} {} Td (R{row}C{col}) Tj ET ",
                93 + col * 73,
                207 - row * 26
            ));
        }
    }
    grid.push('Q');
    let stream = doc.add_object(Stream::new(dictionary! {}, grid.into_bytes()));
    for id in pages.values() {
        let page = doc.get_object_mut(*id)?.as_dict_mut()?;
        page.get_mut(b"Contents")?
            .as_array_mut()?
            .push(stream.into());
    }
    let mut result = Vec::new();
    doc.save_to(&mut result)?;
    Ok(result.into())
}

fn pixel_oracle(engine: &Engine, before: &[u8], after: &[u8], rect: [u32; 4]) -> Result<()> {
    let [l, b, r, t] = rect;
    for scale in [1, 3] {
        let render = |data: &[u8], p| engine.render_page(data, p, 320 * scale as i32);
        let original = render(before, 0)?;
        let saved = render(after, 0)?;
        assert_eq!(saved.dimensions(), (320 * scale, 240 * scale));
        assert_eq!(saved.dimensions(), original.dimensions());
        let mut changed = 0;
        for (x, y, p) in saved.enumerate_pixels() {
            if p != original.get_pixel(x, y) {
                assert!(
                    (l * scale..r * scale).contains(&x)
                        && ((240 - t) * scale..(240 - b) * scale).contains(&y),
                    "Unexpected change at ({x},{y}), scale {scale}"
                );
                changed += 1;
            }
        }
        assert!(changed > 5, "No visible edit at scale {scale}");
        assert!(
            render(before, 1)? == render(after, 1)?,
            "Shared page changed"
        );
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn visual_reflow_preserves_grid_shared_stream_and_alpha() -> Result<()> {
    use studio_pdf::{Paragraph, ParagraphEdit, HIGHLIGHT_RGB};
    let e = engine()?;
    let bytes = complex_grid()?;
    let i = line(&e, &bytes, 0, "Title")?;
    let title = e.line_geometry(&bytes, 0, i)?;
    let options = Paragraph::new(47.);
    let (updated, _) = e.edit_paragraph(
        &bytes,
        0,
        ParagraphEdit {
            original: Some((i, "Title")),
            anchor: title.anchor,
            options: &options,
            text: "Alpha Bravo",
            style: Style {
                size: 11.,
                ..Default::default()
            },
            marks: [false; 3],
            highlight_rgb: HIGHLIGHT_RGB,
        },
    )?;
    let first = e.line_geometry(&updated, 0, line(&e, &updated, 0, "Alpha")?)?;
    let second = e.line_geometry(&updated, 0, line(&e, &updated, 0, "Bravo")?)?;
    assert!(first.anchor[1] > second.anchor[1] + 9.);
    let left = title.bounds[0].floor() as u32;
    assert!((29..=32).contains(&left));
    // One point for glyph antialiasing. Keep the adjacent symbol and all cell borders outside.
    pixel_oracle(&e, &bytes, &updated, [left - 1, 175, 82, 209])?;
    for page in [0, 1] {
        line(&e, &updated, page, "Subtitle")?;
        line(&e, &updated, page, "R3C2")?;
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn visual_table_edits_preserve_all_cell_boundaries_and_neighbours() -> Result<()> {
    let e = engine()?;
    let original = complex_grid()?;
    let mut history = History::new(original.clone());
    for (row, col) in [(0, 0), (1, 1), (3, 2)] {
        let old = format!("R{row}C{col}");
        let new = format!("N{row}C{col}");
        let before = history.current().clone();
        let idx = line(&e, &before, 0, &old)?;
        let updated = e.edit_line(
            &before,
            0,
            idx,
            &new,
            Style {
                size: 10.,
                ..Default::default()
            },
        )?;
        let left = 91 + 73 * col;
        let bottom = 202 - 26 * row;
        pixel_oracle(
            &e,
            &before,
            &updated,
            [left, bottom, left + 58, bottom + 17],
        )?;
        line(&e, &updated, 0, &new)?;
        line(&e, &updated, 1, &old)?;
        history.apply(updated);
    }
    let last = history.current().clone();
    for _ in 0..3 {
        assert!(history.undo());
    }
    assert!(original == *history.current());
    for _ in 0..3 {
        assert!(history.redo());
    }
    assert!(last == *history.current());
    assert_eq!(Document::load_mem(history.current())?.get_pages().len(), 2);
    Ok(())
}

#[test]
fn rotate_title_only_across_shared_streams_preserving_bullet_and_subtitle() -> Result<()> {
    let e = engine()?;
    for split in [true, false] {
        let source = sample(split, 0)?;
        let title = line(&e, &source, 0, "Title")?;
        let before = e.preview(&source, 0)?;
        let rotated = e.rotate_elements(&source, 0, &[studio_pdf::Element::Item(title)], 90.)?;
        let after = e.preview(&rotated, 0)?;
        for (index, (a, b)) in before.items.iter().zip(&after.items).enumerate() {
            if index == title {
                assert_ne!(a.bounds, b.bounds);
            } else {
                assert_eq!(a.bounds, b.bounds);
            }
        }
        assert_eq!(e.preview(&rotated, 1)?.rgba, e.preview(&source, 1)?.rgba);
        assert_eq!(
            line(&e, &rotated, 0, "Subtitle")?,
            line(&e, &source, 0, "Subtitle")?
        );
        let clipped = sample(split, 4)?;
        assert!(e
            .rotate_elements(&clipped, 0, &[studio_pdf::Element::Item(title)], 90.)
            .is_err());
    }
    Ok(())
}
