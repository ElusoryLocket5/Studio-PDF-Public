//! Synthetic clips, XObjects, and colours. No external document is needed.
use lopdf::{dictionary, Document, Object, Stream};
use studio_pdf::{photo::Editor, Engine, Kind, Result, Snapshot};

const START: [i32; 2] = [36, 78];
const COPY: [i32; 2] = [236, 104];

#[derive(Clone, Copy)]
enum Photo {
    Direct,
    Form,
}

fn engine() -> Result<Engine> {
    Engine::load(std::path::Path::new(
        &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))
}

// The bitmap occupies 96 x 80 pt. Only its centre, 64 x 56 pt, is visible.
fn visible([x, y]: [i32; 2]) -> [f32; 4] {
    [x + 16, y + 12, x + 80, y + 68].map(|v| v as f32)
}

fn draw(photo: Photo, [x, y]: [i32; 2]) -> String {
    let scale = match photo {
        Photo::Direct => "96 0 0 80",
        Photo::Form => "1 0 0 1",
    };
    format!("q {scale} {x} {y} cm /Photo Do Q")
}

fn isolated(photo: Photo, origin: [i32; 2], curved: bool) -> String {
    let [l, b, r, t] = visible(origin);
    let path = if curved {
        // Rounded corners. A rectangular approximation would expose the
        // original image in the corners and fail the pixel comparison.
        let (x0, x1, y0, y1) = (l + 12., r - 12., b + 12., t - 12.);
        format!(
            "{x0} {b} m {x1} {b} l {r} {b} {r} {b} {r} {y0} c
             {r} {y1} l {r} {t} {r} {t} {x1} {t} c
             {x0} {t} l {l} {t} {l} {t} {l} {y1} c
             {l} {y0} l {l} {b} {l} {b} {x0} {b} c h"
        )
    } else {
        format!("{l} {b} 64 56 re")
    };
    format!("q {path} W n {} Q", draw(photo, origin))
}

fn fixture(photo: Photo, content: &str) -> Result<Snapshot> {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "ColorSpace" => "DeviceRGB",
            "Width" => 2, "Height" => 2, "BitsPerComponent" => 8,
        },
        vec![0, 55, 202, 242, 117, 56, 88, 129, 19, 110, 23, 131],
    ));
    let object = match photo {
        Photo::Direct => image,
        Photo::Form => doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 96.into(), 80.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Tile" => image } },
            },
            b"q 96 0 0 80 0 0 cm /Tile Do Q".to_vec(),
        )),
    };
    // Both pages and both calls on the same page use the same objects.
    // A CMYK white field over a blue panel reveals lossy colour regeneration.
    let content =
        format!("{content}\nq 0.13 0.52 0.72 rg 0 0 384 36 re f 0 0 0 0 k 24 6 76 24 re f Q\n");
    let stream = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let resources = doc.add_object(dictionary! { "XObject" => dictionary! { "Photo" => object } });
    let page = dictionary! {
        "Type" => "Page", "Parent" => pages, "Resources" => resources, "Contents" => stream,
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
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let mut bytes = vec![];
    doc.save_to(&mut bytes)?;
    Ok(bytes.into())
}

// Reference pages are generated directly at their final coordinates, without
// using the transformation code under test.
fn reference(photo: Photo, origin: [i32; 2], curved: bool) -> Result<Snapshot> {
    fixture(
        photo,
        &format!(
            "{}\n{}",
            isolated(photo, origin, curved),
            isolated(photo, COPY, curved)
        ),
    )
}

fn check_preview(engine: &Engine, data: &[u8], origin: [i32; 2]) -> Result<usize> {
    let preview = engine.preview(data, 0)?;
    let images: Vec<_> = preview
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item.kind, Kind::Image))
        .collect();
    assert_eq!(images.len(), 2);
    for ((_, item), expected) in images.iter().zip([visible(origin), visible(COPY)]) {
        assert!(
            item.bounds
                .into_iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() <= 0.05),
            "visible bounds {:?}, expected {expected:?}",
            item.bounds
        );
    }
    Ok(images[0].0)
}

fn repeated_move(photo: Photo, curved: bool) -> Result<()> {
    let engine = engine()?;
    let mut data = reference(photo, START, curved)?;
    let unchanged = engine.render_page(&data, 1, 384)?;
    let mut start = START;
    let mut index = check_preview(&engine, &data, start)?;
    for end in [[86, 110], [48, 172], START] {
        let selection = engine.select_item(&data, 0, index)?;
        data = engine.transform(&data, &selection, visible(start), visible(end))?;
        index = check_preview(&engine, &data, end)?;
        let expected = reference(photo, end, curved)?;
        let actual = engine.render_page(&data, 0, 384)?;
        assert_eq!(actual.get_pixel(50, 270).0, [255, 255, 255, 255]);
        assert!(
            actual == engine.render_page(&expected, 0, 384)?,
            "movement {start:?} to {end:?}"
        );
        assert!(
            engine.render_page(&data, 1, 384)? == unchanged,
            "shared page changed"
        );
        start = end;
    }
    Ok(())
}

#[test]
fn move_rectangular_clip_with_its_image() -> Result<()> {
    repeated_move(Photo::Direct, false)
}

#[test]
fn move_bezier_clip_with_its_image() -> Result<()> {
    repeated_move(Photo::Direct, true)
}

#[test]
fn move_single_photo_form_with_its_outer_clip() -> Result<()> {
    repeated_move(Photo::Form, true)
}

// Edit the second invocation, then reopen and crop it. The first invocation
// and the other page share the original resources and content stream.
fn edit_clipped_photo(photo: Photo) -> Result<()> {
    let engine = engine()?;
    let initial = reference(photo, START, true)?;
    let first = check_preview(&engine, &initial, START)?;
    let index = first + 1;
    let original = engine.render_page(&initial, 0, 384)?;
    let selection = engine.select_item(&initial, 0, index)?;
    let mut editor = Editor::new(engine.photo_image(&selection)?)?;
    assert_eq!(editor.pixels(), [2, 2]);
    editor.apply_mask(&[0, 128, 255, 255])?;
    let masked = engine.replace_photo(&initial, &selection, &editor)?;
    check_preview(&engine, &masked, START)?;
    let selection = engine.select_item(&masked, 0, index)?;
    let pixels = engine.photo_image(&selection)?;
    assert_eq!(pixels.get_pixel(0, 0)[3], 0);
    assert!(pixels.get_pixel(1, 0)[3].abs_diff(128) <= 1);
    assert_eq!(pixels.get_pixel(1, 1).0, [110, 23, 131, 255]);

    let mut editor = Editor::new(pixels)?;
    editor.crop([1, 0, 1, 2])?;
    let cropped = engine.replace_photo(&masked, &selection, &editor)?;
    let pixels = engine.photo_image(&engine.select_item(&cropped, 0, index)?)?;
    assert_eq!(pixels.dimensions(), (1, 2));
    assert!(pixels.get_pixel(0, 0)[3].abs_diff(128) <= 1);

    // At 72 dpi the second photo spans x=252..316 and y=116..172.
    // Retain every original white corner of the curved clip as well.
    let white = [255; 4];
    for (data, cut) in [(&masked, false), (&cropped, true)] {
        let page = engine.render_page(data, 0, 384)?;
        assert_eq!(page.get_pixel(266, 130).0, white);
        assert_eq!(page.get_pixel(266, 158).0 == white, cut);
        assert_ne!(page.get_pixel(302, 158).0, white);
        for (x, y, old) in original.enumerate_pixels() {
            if !(252..316).contains(&x) || !(116..172).contains(&y) || old.0 == white {
                assert_eq!(page.get_pixel(x, y), old, "unrelated pixel ({x}, {y})");
            }
        }
        assert!(engine.render_page(data, 1, 384)? == original);
    }
    Ok(())
}

#[test]
fn mask_and_crop_only_the_selected_photo_form() -> Result<()> {
    edit_clipped_photo(Photo::Form)
}

#[test]
fn mask_and_crop_only_the_selected_direct_photo() -> Result<()> {
    edit_clipped_photo(Photo::Direct)
}

#[test]
fn refuse_to_move_a_mask_shared_by_two_photos() -> Result<()> {
    let engine = engine()?;
    let before = fixture(
        Photo::Direct,
        &format!(
            "q 52 96 264 50 re W n {} {} Q",
            draw(Photo::Direct, START),
            draw(Photo::Direct, COPY)
        ),
    )?;
    let unchanged = engine.render_page(&before, 0, 384)?;
    let preview = engine.preview(&before, 0)?;
    // The blue panel and white CMYK field are vector objects in the preview.
    let images: Vec<_> = preview
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item.kind, Kind::Image))
        .collect();
    assert_eq!(images.len(), 2);
    for (index, item) in images {
        let selection = engine.select_item(&before, 0, index)?;
        let [l, b, r, t] = item.bounds;
        let result = engine.transform(
            &before,
            &selection,
            item.bounds,
            [l + 8., b + 7., r + 8., t + 7.],
        );
        assert!(
            result.is_err(),
            "shared clip must not follow just one photo"
        );
    }
    assert!(engine.render_page(&before, 0, 384)? == unchanged);
    Ok(())
}

#[test]
fn rotate_mask_with_photo_without_touching_other_calls() -> Result<()> {
    let e = engine()?;
    for photo in [Photo::Direct, Photo::Form] {
        for curved in [true, false] {
            let input = fixture(
                photo,
                &format!("{} {}", isolated(photo, START, curved), draw(photo, COPY)),
            )?;
            let selection = [studio_pdf::Element::Item(0)];
            let result = e.rotate_elements(&input, 0, &selection, 90.)?;
            let after = e.preview(&result, 0)?;
            let before = e.preview(&input, 0)?;
            assert_ne!(after.rgba, before.rgba);
            assert_eq!(after.items[0].bounds, [56., 86., 112., 150.]);
            assert_eq!(after.items[1].bounds, before.items[1].bounds);
            let restored = e.rotate_elements(&result, 0, &selection, -90.)?;
            assert_eq!(e.preview(&restored, 0)?.rgba, before.rgba);
            assert_eq!(e.preview(&result, 1)?.rgba, e.preview(&input, 1)?.rgba);
        }
    }
    Ok(())
}

#[test]
fn rotate_never_captures_other_items_under_the_same_mask() -> Result<()> {
    let e = engine()?;
    let source = fixture(
        Photo::Direct,
        &format!(
            "q 52 96 264 50 re W n {} {} Q",
            draw(Photo::Direct, START),
            draw(Photo::Direct, COPY)
        ),
    )?;
    let baseline = e.render_page(&source, 0, 384)?;
    for item in [0, 1] {
        let selection = [studio_pdf::Element::Item(item)];
        assert!(e.rotate_elements(&source, 0, &selection, 180.).is_err());
    }
    assert!(e.render_page(&source, 0, 384)? == baseline);
    Ok(())
}

#[test]
fn rotate_mask_at_custom_angles_and_across_page_edge() -> Result<()> {
    let e = engine()?;
    let selected = [studio_pdf::Element::Item(0)];
    let src = fixture(Photo::Direct, &isolated(Photo::Direct, START, true))?;
    let turned = e.rotate_elements(&src, 0, &selected, 18.75)?;
    assert_ne!(e.preview(&turned, 0)?.rgba, e.preview(&src, 0)?.rgba);
    let restored = e.rotate_elements(&turned, 0, &selected, -18.75)?;
    let before = e.preview(&src, 0)?;
    let after = e.preview(&restored, 0)?;
    for (x, y) in before.items[0]
        .bounds
        .into_iter()
        .zip(after.items[0].bounds)
    {
        assert!((x - y).abs() < 0.01);
    }
    let near_edge = fixture(Photo::Direct, &draw(Photo::Direct, [2, 205]))?;
    let over = e.rotate_elements(&near_edge, 0, &selected, 90.)?;
    let restored = e.rotate_elements(&over, 0, &selected, -90.)?;
    assert_eq!(
        e.preview(&near_edge, 0)?.rgba,
        e.preview(&restored, 0)?.rgba
    );
    Ok(())
}

#[test]
fn shared_page_frame_allows_one_picture_off_sheet_and_back() -> Result<()> {
    let e = engine()?;
    for kind in [Photo::Direct, Photo::Form] {
        let first = draw(kind, START);
        let other = draw(kind, COPY);
        let before = fixture(kind, &format!("q 0 0 384 288 re W n {first} {other} Q"))?;
        let reference = fixture(kind, &format!("q 0 0 384 288 re W n {other} Q"))?;
        let expected = e.preview(&before, 0)?;
        let from = expected.items[0].bounds;
        let [l, b, r, t] = from;
        let to = [l - 200., b, r - 200., t];
        let selected = e.select_item(&before, 0, 0)?;
        let off = e.transform(&before, &selected, from, to)?;
        let actual = e.preview(&off, 0)?;
        assert_eq!(actual.items[0].bounds, to);
        assert!(actual.rgba == e.preview(&reference, 0)?.rgba);
        assert!(e.preview(&off, 1)?.rgba == expected.rgba);
        let layer = e.workspace_layer(&off, 0, &[studio_pdf::Element::Item(0)], to, false, None)?;
        assert!(layer.pixels().any(|pixel| pixel[3] == 255));
        let back = e.transform(&off, &e.select_item(&off, 0, 0)?, to, from)?;
        assert!(e.preview(&back, 0)?.rgba == expected.rgba);
        assert!(e.preview(&back, 1)?.rgba == expected.rgba);
    }
    Ok(())
}
