//! The two pages share streams, two marks share a single Form, and one
//! photo is itself wrapped in a Form. No test uses customer files.
use lopdf::{dictionary, Document, Stream};
use studio_pdf::{
    Element::{self, Item},
    Engine, GraphicEdit, GraphicKind, Result, Snapshot,
};

fn sample() -> Result<(Engine, Snapshot)> {
    sample_with(lopdf::xref::XrefType::CrossReferenceStream)
}

fn sample_with(kind: lopdf::xref::XrefType) -> Result<(Engine, Snapshot)> {
    let engine = Engine::load(std::path::Path::new(
        &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))?;
    let mut doc = Document::with_version("1.7");
    doc.reference_table.cross_reference_type = kind;
    let pages = doc.new_object_id();
    let marks = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Form",
            "BBox"=>vec![0.into(),0.into(),200.into(),100.into()],
            "Resources"=>dictionary!{},
        },
        b"1 0 0 rg 10 10 8 12 re f 20 10 10 12 re f 100 10 8 12 re f 110 10 10 12 re f".to_vec(),
    ));
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>"DeviceRGB",
            "Width"=>1,"Height"=>1,"BitsPerComponent"=>8,
        },
        vec![0, 60, 140],
    ));
    let wrapped = doc.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Form",
            "BBox"=>vec![0.into(),0.into(),40.into(),40.into()],
            "Resources"=>dictionary!{"XObject"=>dictionary!{"P"=>image}},
        },
        b"q 40 0 0 40 0 0 cm /P Do Q".to_vec(),
    ));
    let font =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"
        q 1 0 0 1 20 150 cm /Marks Do Q
        q 1 0 0 1 20 40 cm /Wrapped Do Q
        q 40 0 0 40 90 40 cm /Image Do Q
        BT /F 10 Tf 20 100 Td (Text) Tj ET
        1 0.6 0 rg 180 100 32 32 re f
        1 g 186 120 20 6 re f
        BT /F 8 Tf 190 105 Td (AB) Tj ET
        BT /F 8 Tf 3 Tr 190 40 Td (Invisible) Tj ET"
            .to_vec(),
    ));
    let page = dictionary! {
        "Type"=>"Page","Parent"=>pages,"Contents"=>content,
        "MediaBox"=>vec![0.into(),0.into(),256.into(),256.into()],
        "Resources"=>dictionary!{
            "XObject"=>dictionary!{"Marks"=>marks,"Wrapped"=>wrapped,"Image"=>image},
            "Font"=>dictionary!{"F"=>font},
        },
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
    Ok((engine, save(doc)?))
}

fn save(mut file: Document) -> Result<Snapshot> {
    let mut bytes = Vec::new();
    file.save_to(&mut bytes)?;
    Ok(bytes.into())
}

#[test]
fn legacy_and_mixed_groups_coexist_and_merge_only_when_complete() -> Result<()> {
    let (e, src) = sample()?;
    let view = e.preview(&src, 0)?;
    assert!(view.items[1].photo_form);
    let graphics: Vec<_> = view.graphics.iter().map(|g| g.element()).collect();
    assert_eq!(graphics.len(), 3);
    let [a, b, badge] = [
        graphics[0].clone(),
        graphics[1].clone(),
        graphics[2].clone(),
    ];
    assert_eq!(view.graphics[0].indices, view.graphics[1].indices);
    assert_eq!(view.graphics[2].kind, GraphicKind::Badge);

    let photos = e.select_items(&src, 0, &[1, 2])?;
    let grouped = e.group_objects(&src, &photos, true)?;
    let single = e.select_item(&grouped, 0, 2)?;
    assert!(e.remove(&grouped, &single).is_err());
    assert!(e
        .order_objects(&grouped, &single, studio_pdf::LayerOrder::Front)
        .is_err());
    let first = vec![Item(3), a.clone()];
    let second = vec![b.clone(), badge.clone()];
    let grouped = e.group_elements(&grouped, 0, &first, true)?;
    let grouped = e.group_elements(&grouped, 0, &second, true)?;
    let sets = e.element_groups(&grouped, 0)?;
    assert_eq!(sets.len(), 3);
    assert!(sets.contains(&first) && sets.contains(&second));
    assert!(e.element_groups(&grouped, 1)?.is_empty());
    assert!(e.expand_groups(e.select_item(&grouped, 0, 1)?)?.is_group());
    assert!(e.select_items(&grouped, 0, &[1, 2])?.is_group());
    assert!(e.select_items(&grouped, 0, &[1]).is_err());
    assert!(e.expand_groups(e.select_item(&grouped, 0, 3)?).is_err());
    assert!(e
        .group_elements(&grouped, 0, &[Item(1), Item(3)], true)
        .is_err());
    assert!(e
        .group_elements(&grouped, 0, &[Item(4), Item(5)], true)
        .is_err());
    assert!(e
        .group_elements(&grouped, 0, &[a.clone(), b.clone()], false)
        .is_err());
    let mut all = vec![Item(1), Item(2), Item(3), a, b, badge];
    all.reverse();
    let merged = e.group_elements(&grouped, 0, &all, true)?;
    all.sort_unstable();
    assert_eq!(e.element_groups(&merged, 0)?, vec![all.clone()]);
    let ungrouped = e.group_elements(&merged, 0, &all, false)?;
    assert!(e.element_groups(&ungrouped, 0)?.is_empty());
    for page in [0, 1] {
        let expected = e.render_page(&src, page, 256)?;
        for pdf in [&grouped, &merged, &ungrouped] {
            assert!(e.render_page(pdf, page, 256)? == expected);
        }
    }
    Ok(())
}

#[test]
fn metadata_tracks_nested_edits_and_rejects_stale_streams() -> Result<()> {
    let (e, src) = sample()?;
    let view = e.preview(&src, 0)?;
    let logo = &view.graphics[0];
    let elements = vec![Item(1), Item(3), logo.element()];
    let grouped = e.group_elements(&src, 0, &elements, true)?;
    let changed = e.edit_graphic(
        &grouped,
        0,
        logo,
        GraphicEdit::Color {
            original: [255, 0, 0],
            new: [0, 0, 255],
        },
    )?;
    assert_eq!(e.element_groups(&changed, 0)?, vec![elements]);
    assert!(e.render_page(&changed, 1, 256)? == e.render_page(&src, 1, 256)?);
    for form in [false, true] {
        let mut pdf = Document::load_mem(&grouped)?;
        let page = pdf.get_pages()[&1];
        let id = if form {
            pdf.get_dictionary(page)?
                .get(b"Resources")?
                .as_dict()?
                .get(b"XObject")?
                .as_dict()?
                .get(b"Marks")?
                .as_reference()?
        } else {
            pdf.get_page_contents(page)[0]
        };
        let stream = pdf.get_object_mut(id)?.as_stream_mut()?;
        let mut bytes = stream.get_plain_content()?;
        bytes.extend_from_slice(b"\n% external edit\n");
        stream.set_plain_content(bytes);
        assert!(e.element_groups(&save(pdf)?, 0)?.is_empty());
    }
    Ok(())
}

#[test]
fn refuses_invalid_members_and_unselectable_objects() -> Result<()> {
    let (e, src) = sample()?;
    for indices in [&[][..], &[1, 1], &[2, 1], &[7], &[0], &[100]] {
        assert!(e.select_items(&src, 0, indices).is_err(), "{indices:?}");
    }
    for bad in [
        Item(0),
        Item(1),
        Item(7),
        Item(100),
        Element::Graphic {
            indices: vec![0],
            children: vec![1, 2],
        },
    ] {
        assert!(e.group_elements(&src, 0, &[Item(1), bad], true).is_err());
    }
    let badge = e.preview(&src, 0)?.graphics[2].element();
    assert!(e.group_elements(&src, 0, &[Item(4), badge], true).is_err());
    Ok(())
}

#[test]
fn translate_a_persisted_group_including_two_marks_in_one_form() -> Result<()> {
    let (e, src) = sample()?;
    let view = e.preview(&src, 0)?;
    let mut group = vec![Item(1), Item(3)];
    group.extend(view.graphics.iter().map(|g| g.element()));
    let grouped = e.group_elements(&src, 0, &group, true)?;
    assert!(e
        .translate_elements(&grouped, 0, &group[..2], [4., 5.])
        .is_err());
    let moved = e.translate_elements(&grouped, 0, &group, [4., 5.])?;
    assert_eq!(e.element_groups(&moved, 0)?, vec![group.clone()]);
    assert!(e.render_page(&moved, 1, 256)? == e.render_page(&src, 1, 256)?);
    let next = e.preview(&moved, 0)?;
    assert_eq!(view.items[2].bounds, next.items[2].bounds);
    for i in [1, 3] {
        assert!((next.items[i].bounds[0] - view.items[i].bounds[0] - 4.).abs() < 0.05);
    }
    for (from, to) in view.graphics.iter().zip(&next.graphics) {
        assert!((to.bounds[1] - from.bounds[1] - 5.).abs() < 0.05);
    }
    let split = e.group_elements(&moved, 0, &group, false)?;
    assert!(e.element_groups(&split, 0)?.is_empty());
    assert!(e.render_page(&moved, 0, 256)? == e.render_page(&split, 0, 256)?);
    Ok(())
}

#[test]
fn permissions_and_page_rotation_are_respected() -> Result<()> {
    use studio_pdf::crypto::{protect, Protection};
    let (e, src) = sample()?;
    let elements = [Item(1), Item(2)];
    let locked = protect(
        &src,
        &Protection {
            owner_password: "test-owner".into(),
            allow_copying: false,
            ..Default::default()
        },
    )?;
    assert!(e.select_items(&locked, 0, &[1, 2]).is_err());
    assert!(e.group_elements(&locked, 0, &elements, true).is_err());
    let mut rotated = src.clone();
    for turns in 1..=3 {
        rotated = e.page_op(&rotated, 0, studio_pdf::PageOp::Rotate)?;
        let grouped = e.group_elements(&rotated, 0, &elements, true)?;
        assert_eq!(e.element_groups(&grouped, 0)?, vec![elements.to_vec()]);
        assert_eq!(e.preview(&grouped, 0)?.rotation, turns);
        assert!(e.render_page(&rotated, 0, 512)? == e.render_page(&grouped, 0, 512)?);
        let moved = e.translate_elements(&grouped, 0, &elements, [4., 5.])?;
        assert_eq!(e.preview(&moved, 0)?.rotation, turns);
        assert!(e.render_page(&rotated, 1, 512)? == e.render_page(&moved, 1, 512)?);
        let split = e.group_elements(&moved, 0, &elements, false)?;
        assert!(e.element_groups(&split, 0)?.is_empty());
        assert!(e.render_page(&moved, 0, 512)? == e.render_page(&split, 0, 512)?);
    }
    Ok(())
}

#[test]
fn colored_highlights_follow_text_and_leave_area_comments_independent() -> Result<()> {
    use studio_pdf::{Offset, HIGHLIGHT_RGB};
    let (e, src) = sample()?;
    let rect = e.line_geometry(&src, 0, 3)?.bounds;
    let base = e.highlight(&src, 0, rect, HIGHLIGHT_RGB)?;
    assert_eq!(e.line_geometry(&base, 0, 3)?.marks, [false; 3]);
    let marks = [true, false, false];
    let mint = [35, 223, 142];
    let pink = [242, 89, 175];
    let first = e.set_colored_line_marks(base, 0, 3, marks, mint)?;
    assert_eq!(e.line_geometry(&first, 0, 3)?.highlight_rgb, mint);
    let next = e.set_colored_line_marks(first.clone(), 0, 3, marks, pink)?;
    assert_ne!(
        e.render_page(&first, 0, 512)?,
        e.render_page(&next, 0, 512)?
    );
    let doc = Document::load_mem(&next)?;
    let annotations = doc.get_page_annotations(doc.get_pages()[&1])?;
    assert_eq!(annotations.len(), 2);
    for (item, expected) in annotations.iter().zip([HIGHLIGHT_RGB, pink]) {
        assert_eq!(item.get(b"Subtype")?.as_name()?, b"Highlight");
        assert!((item.get(b"CA")?.as_float()? - 0.48).abs() < 0.001);
        for (c, byte) in item.get(b"C")?.as_array()?.iter().zip(expected) {
            assert_eq!((c.as_float()? * 255.).round() as u8, byte);
        }
    }
    let next = e.set_line_marks(next, 0, 3, [true, false, true])?;
    let members = [Item(1), Item(3)];
    let grouped = e.group_elements(&next, 0, &members, true)?;
    let moved = e.translate_elements(&grouped, 0, &members, [4., 25.])?;
    let line = e.line_geometry(&moved, 0, 3)?;
    assert_eq!(line.highlight_rgb, pink);
    assert_eq!(line.marks, [true, false, true]);
    let copy = e.paste(
        &e.blank()?,
        0,
        &e.select_item(&next, 0, 3)?,
        Offset { x: 8., y: 12. },
    )?;
    assert_eq!(e.line_geometry(&copy, 0, 0)?.highlight_rgb, pink);
    let removed = e.set_line_marks(next, 0, 3, [false; 3])?;
    let doc = Document::load_mem(&removed)?;
    assert_eq!(doc.get_page_annotations(doc.get_pages()[&1])?.len(), 1);
    assert_eq!(e.line_geometry(&removed, 0, 3)?.marks, [false; 3]);
    Ok(())
}

#[test]
fn highlighted_spans_survive_recovery_and_paragraph_layout() -> Result<()> {
    use studio_pdf::{InlineStyle, Paragraph, ParagraphEdit, Style, HIGHLIGHT_RGB};
    let (e, _) = sample()?;
    let base = InlineStyle {
        style: Style::default(),
        marks: [true, false, false],
        highlight_rgb: [105, 224, 240],
    };
    let alt = InlineStyle {
        highlight_rgb: [253, 158, 95],
        ..base
    };
    let mut paragraph = Paragraph::new(280.);
    paragraph.set_styles(&[base, base, alt, alt], base);
    let mut saved = serde_json::to_value(&paragraph)?;
    let restored: Paragraph = serde_json::from_value(saved.clone())?;
    saved["spans"][0]
        .as_object_mut()
        .unwrap()
        .remove("highlight_rgb");
    let old: Paragraph = serde_json::from_value(saved)?;
    assert_eq!(old.style_at(2, base).highlight_rgb, HIGHLIGHT_RGB);
    let (pdf, frame) = e.edit_paragraph(
        &e.blank()?,
        0,
        ParagraphEdit {
            options: &restored,
            original: None,
            anchor: [60., 390.],
            text: "ABCD",
            style: base.style,
            marks: base.marks,
            highlight_rgb: base.highlight_rgb,
        },
    )?;
    assert_eq!(frame.highlight_rgb, base.highlight_rgb);
    for (i, paint) in [base, alt].into_iter().enumerate() {
        let line = e.line_geometry(&pdf, 0, i)?;
        assert_eq!(line.marks, paint.marks);
        assert_eq!(line.highlight_rgb, paint.highlight_rgb);
    }
    Ok(())
}

#[test]
fn grouping_with_a_displaced_table_pointer_keeps_shared_streams() -> Result<()> {
    let (e, valid) = sample_with(lopdf::xref::XrefType::CrossReferenceTable)?;
    let table = valid.windows(5).rposition(|w| w == b"\nxref").unwrap() + 1;
    let marker = valid.windows(9).rposition(|w| w == b"startxref").unwrap();
    let mut input = b"% extra\n".to_vec();
    input.extend_from_slice(&valid[..marker]);
    input.extend_from_slice(format!("startxref\n{}\n%%EOF\n% app\n", table + 5).as_bytes());
    assert!(Document::load_mem(&input).is_err());
    let saved = e.group_elements(&input, 0, &[Item(1), Item(2)], true)?;
    assert_eq!(e.element_groups(&saved, 0)?, vec![vec![Item(1), Item(2)]]);
    assert!(Document::load_mem(&saved).is_ok());
    for page in [0, 1] {
        assert!(e.render_page(&saved, page, 512)? == e.render_page(&valid, page, 512)?);
    }
    let split = e.group_elements(&saved, 0, &[Item(1), Item(2)], false)?;
    assert!(e.element_groups(&split, 0)?.is_empty());
    assert!(e.render_page(&split, 0, 512)? == e.render_page(&valid, 0, 512)?);
    Ok(())
}

#[test]
fn rotate_mixed_selection_and_retain_shared_content_groups_and_page_rotation() -> Result<()> {
    let (e, bytes) = sample()?;
    for turn in [0, 90, 180, 270] {
        let mut pdf = Document::load_mem(&bytes)?;
        let page = *pdf.get_pages().get(&1).unwrap();
        let dict = pdf.get_dictionary_mut(page)?;
        dict.set("Rotate", turn);
        dict.set(
            "CropBox",
            lopdf::Object::Array(vec![1.into(), 3.into(), 250.into(), 247.into()]),
        );
        let src = save(pdf)?;
        let items = [Item(1), Item(2), Item(3)];
        let grouped = e.group_elements(&src, 0, &items, true)?;
        let before = e.preview(&grouped, 0)?;
        let after = e.rotate_elements(&grouped, 0, &items, 90.)?;
        let view = e.preview(&after, 0)?;
        let area = before.items[3].bounds;
        let y = (area[3] + 40.) * 0.5;
        let expected = [75. + 60. - y, y + 75. - 40.];
        let b = view.items[1].bounds;
        assert!(((b[0] + b[2]) * 0.5 - expected[0]).abs() < 0.01);
        assert!(((b[1] + b[3]) * 0.5 - expected[1]).abs() < 0.01);
        assert_eq!(view.rotation, before.rotation);
        assert_eq!(view.origin, before.origin);
        assert_eq!(view.items[4].bounds, before.items[4].bounds);
        assert_eq!(e.preview(&after, 1)?.rgba, e.preview(&grouped, 1)?.rgba);
        assert_eq!(e.element_groups(&grouped, 0)?, e.element_groups(&after, 0)?);
        assert!(e.rotate_elements(&grouped, 0, &items[..1], -90.).is_err());
        let reverted = e.rotate_elements(&after, 0, &items, -90.)?;
        assert_eq!(e.preview(&reverted, 0)?.rgba, before.rgba);
    }
    Ok(())
}

#[test]
fn rotate_isolated_items_at_custom_and_cardinal_angles() -> Result<()> {
    let (e, src) = sample()?;
    let before = e.preview(&src, 0)?;
    for item in [Item(1), Item(2), Item(3), Item(4)] {
        for angle in [90., -90., 180., 21.5] {
            let after = e
                .rotate_elements(&src, 0, std::slice::from_ref(&item), angle)
                .map_err(|error| format!("{item:?} {angle}: {error}"))?;
            let view = e.preview(&after, 0)?;
            assert_eq!(view.items.len(), before.items.len());
            assert_eq!(view.items[7].bounds, before.items[7].bounds);
            assert_eq!(e.preview(&after, 1)?.rgba, e.preview(&src, 1)?.rgba);
        }
    }
    assert!(e.rotate_elements(&src, 0, &[Item(7)], 90.).is_err());
    assert!(e.rotate_elements(&src, 0, &[Item(3)], f32::NAN).is_err());
    assert!(e.rotate_elements(&src, 0, &[Item(99)], 90.).is_err());
    Ok(())
}

#[test]
fn rotate_only_one_nested_vector() -> Result<()> {
    let (e, src) = sample()?;
    let view = e.preview(&src, 0)?;
    let selection = [view.graphics[0].element()];
    let other = view.graphics[1].bounds;
    let rotated = e.rotate_elements(&src, 0, &selection, 90.)?;
    let after = e.preview(&rotated, 0)?;
    assert_eq!(after.graphics[1].bounds, other);
    assert_ne!(after.graphics[0].bounds, view.graphics[0].bounds);
    assert_eq!(e.preview(&rotated, 1)?.rgba, e.preview(&src, 1)?.rgba);
    Ok(())
}

#[test]
fn rotate_preserves_a_highlight_shared_with_the_other_page() -> Result<()> {
    let (e, src) = sample()?;
    let data = e.set_line_marks(src, 0, 3, [true, false, false])?;
    let mut pdf = Document::load_mem(&data)?;
    let pages = pdf.get_pages();
    let annots = pdf.get_dictionary(pages[&1])?.get(b"Annots")?.clone();
    pdf.get_dictionary_mut(pages[&2])?.set("Annots", annots);
    let joined = save(pdf)?;
    let before = e.preview(&joined, 1)?;
    let rotated = e.rotate_elements(&joined, 0, &[Item(3)], 90.)?;
    assert_eq!(before.rgba, e.preview(&rotated, 1)?.rgba);
    assert_eq!(e.line_geometry(&rotated, 0, 3)?.marks, [true, false, false]);
    assert_eq!(e.line_geometry(&rotated, 1, 3)?.marks, [true, false, false]);
    Ok(())
}

#[test]
fn transfer_mixed_group_preserves_both_pages_and_fonts() -> Result<()> {
    let (e, src) = sample()?;
    let base = e.preview(&src, 0)?;
    let elements = [Item(1), Item(2), Item(3), base.graphics[2].element()];
    let data = e.group_elements(&src, 0, &elements, true)?;
    let translate = [1., 0., 0., 1., -4., 60.];
    assert!(e
        .transfer_elements(&data, 0, 1, &elements[..2], translate)
        .is_err());
    let (next, moved) = e.transfer_elements(&data, 0, 1, &elements, translate)?;
    assert_eq!(e.element_groups(&next, 1)?, vec![moved.clone()]);
    assert!(e.element_groups(&next, 0)?.is_empty());
    let out = e.preview(&next, 1)?;
    let old_count = base.items.len();
    assert_eq!(out.items.len(), old_count + 6);
    assert!(out.items[old_count].photo_form);
    assert!(matches!(&out.items[old_count+2].kind,studio_pdf::Kind::Text(s) if s=="Text"));
    assert_eq!(e.object_count(&next, 0)?, old_count - 6);
    let (back, _) = e.transfer_elements(&next, 1, 0, &moved, [1., 0., 0., 1., 4., -60.])?;
    for page in [0, 1] {
        assert!(e.render_page(&back, page, 512)? == e.render_page(&src, page, 512)?);
    }
    Ok(())
}

#[test]
fn transfer_text_and_photo_with_resource_collisions_and_rotated_destination() -> Result<()> {
    let (e, src) = sample()?;
    let mut pdf = Document::load_mem(&src)?;
    let dest = pdf.get_pages()[&2];
    let other_font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier"});
    let res = pdf
        .get_dictionary_mut(dest)?
        .get_mut(b"Resources")?
        .as_dict_mut()?;
    res.get_mut(b"Font")?.as_dict_mut()?.set("F", other_font);
    let d = pdf.get_dictionary_mut(dest)?;
    d.set("Rotate", 90);
    d.set("UserUnit", 2);
    let data = save(pdf)?;
    let original = e.preview(&data, 0)?;
    let result = e
        .transfer_elements(
            &data,
            0,
            1,
            &[Item(2), Item(3)],
            [0., 0.5, -0.5, 0., 150., 50.],
        )?
        .0;
    let new = e.preview(&result, 1)?;
    let n = original.items.len();
    assert_eq!(new.items.len(), n + 2);
    assert_eq!(new.rotation, 1);
    assert!(matches!(new.items[n].kind, studio_pdf::Kind::Image));
    assert!(matches!(&new.items[n+1].kind,studio_pdf::Kind::Text(t) if t=="Text"));
    assert_eq!(
        new.items[n + 1].font.as_ref().unwrap().0,
        original.items[3].font.as_ref().unwrap().0
    );
    assert_ne!(
        new.items[n + 1].font.as_ref().unwrap().0,
        new.items[3].font.as_ref().unwrap().0
    );
    assert_eq!(new.items[n].bounds, [110., 95., 130., 115.]);
    Ok(())
}

#[test]
fn transfer_single_nested_logo_and_group_without_changing_shared_form() -> Result<()> {
    for linked in [false, true] {
        let (e, src) = sample()?;
        let view = e.preview(&src, 0)?;
        let mut elements = vec![view.graphics[0].element()];
        let untouched = vec![Item(1), view.graphics[1].element()];
        let src = e.group_elements(&src, 0, &untouched, true)?;
        let src = if linked {
            elements.push(Item(3));
            e.group_elements(&src, 0, &elements, true)?
        } else {
            src
        };
        let (next, moved) =
            e.transfer_elements(&src, 0, 1, &elements, [1., 0., 0., 1., 0., -50.])?;
        assert_eq!(e.preview(&next, 0)?.graphics.len(), 2);
        let after = e.preview(&next, 1)?;
        assert_eq!(after.graphics.len(), 4);
        assert!(after.graphics.iter().any(|g| moved.contains(&g.element())));
        assert_eq!(e.element_groups(&next, 0)?.len(), 1);
        assert_eq!(e.element_groups(&next, 1)?.len(), usize::from(linked));
        let (back, _) = e.transfer_elements(&next, 1, 0, &moved, [1., 0., 0., 1., 0., 50.])?;
        for page in [0, 1] {
            assert!(e.render_page(&back, page, 512)? == e.render_page(&src, page, 512)?);
        }
    }
    Ok(())
}

#[test]
fn single_photo_drop_reads_rotated_target_without_a_cached_preview() -> Result<()> {
    let (e, src) = sample()?;
    let mut pdf = Document::load_mem(&src)?;
    let dest = pdf.get_pages()[&2];
    let d = pdf.get_dictionary_mut(dest)?;
    d.set("Rotate", 90);
    d.set("UserUnit", 2);
    d.set("CropBox", vec![8.into(), 12.into(), 248.into(), 240.into()]);
    let data = save(pdf)?;
    let matrix = [0., 0.5, -0.5, 0., 150., 50.];
    for index in [1, 2] {
        let (next, moved) =
            e.transfer_to_page(&data, 0, 1, &[Item(index)], |origin, size, turns| {
                assert_eq!(origin, [8., 12.]);
                assert_eq!(size, [228., 240.]);
                assert_eq!(turns, 1);
                matrix
            })?;
        let original = e.preview(&data, 1)?;
        let result = e.preview(&next, 1)?;
        assert_eq!(moved, vec![Item(original.items.len())]);
        assert_eq!(result.items.len(), original.items.len() + 1);
        assert_eq!(result.items[3].font, original.items[3].font);
        if index == 2 {
            assert_eq!(result.items.last().unwrap().bounds, [110., 95., 130., 115.]);
        }
    }
    for bad in [[0.; 6], [1., 0., 0., 1., f64::NAN, 0.]] {
        assert!(e
            .transfer_to_page(&data, 0, 1, &[Item(2)], |_, _, _| bad)
            .is_err());
    }
    let mut invalid = Document::load_mem(&data)?;
    invalid
        .get_dictionary_mut(dest)?
        .set("StudioPDFOriginalBaseFont", "Foreign");
    let err = e
        .transfer_elements(&save(invalid)?, 0, 1, &[Item(2)], matrix)
        .unwrap_err();
    assert!(err.to_string().contains("Risorsa font temporanea inattesa"));
    Ok(())
}
