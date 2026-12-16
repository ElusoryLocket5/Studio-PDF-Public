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
