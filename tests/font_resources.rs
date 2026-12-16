//! Distinct embedded subsets sharing one family must not share regenerated resources.
use lopdf::{
    content::{Content, Operation},
    dictionary, Document, Object, Stream,
};
use studio_pdf::{Engine, Kind, Result};
const SAMPLE: &[u8] = include_bytes!("../output/pdf/A-origine.pdf");
fn fixture() -> Result<Vec<u8>> {
    let mut doc = Document::load_mem(SAMPLE)?;
    let page = *doc.get_pages().get(&1).unwrap();
    let (resources, _) = doc.get_page_resources(page)?;
    let resources = resources.ok_or("Missing resources")?;
    let fonts = doc.dereference(resources.get(b"Font")?)?.1.as_dict()?;
    let embedded = fonts
        .iter()
        .find_map(|(_, f)| {
            let (_, f) = doc.dereference(f).ok()?;
            let f = f.as_dict().ok()?;
            f.has(b"FontDescriptor").then(|| f.clone())
        })
        .ok_or("Missing synthetic embedded font")?;
    let mut ids = Vec::new();
    for (prefix, letter) in [("AAAAAA", "A"), ("BBBBBB", "B")] {
        let mut f = embedded.clone();
        f.set(
            "BaseFont",
            Object::Name(format!("{prefix}+BitstreamVeraSans-Roman").into_bytes()),
        );
        f.set("Encoding", dictionary!{"Type"=>"Encoding", "BaseEncoding"=>"WinAnsiEncoding", "Differences"=>vec![Object::Integer(65),Object::Name(letter.as_bytes().into())]});
        let cmap = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /Subset def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 1 beginbfchar <41> <{:04X}> endbfchar endcmap CMapName currentdict /CMap defineresource pop end end",letter.as_bytes()[0]);
        let cmap = doc.add_object(Stream::new(dictionary! {}, cmap.into_bytes()));
        f.set("ToUnicode", cmap);
        ids.push(doc.add_object(f));
    }
    let resource = doc.add_object(dictionary! {"Font"=>dictionary!{"FA"=>ids[0],"FB"=>ids[1]}});
    doc.get_dictionary_mut(page)?.set("Resources", resource);
    let mut operations = Vec::new();
    for (name, y) in [(b"FA".as_slice(), 700.), (b"FB".as_slice(), 650.)] {
        operations.extend([
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(name.into()), Object::Real(12.)]),
            Operation::new("Td", vec![Object::Real(50.), Object::Real(y)]),
            Operation::new(
                "Tj",
                vec![Object::String(vec![65], lopdf::StringFormat::Hexadecimal)],
            ),
            Operation::new("ET", vec![]),
        ]);
    }
    let content = doc.add_object(Stream::new(
        dictionary! {},
        Content { operations }.encode()?,
    ));
    doc.get_dictionary_mut(page)?.set("Contents", content);
    doc.get_dictionary_mut(page)?.remove(b"Annots");
    doc.prune_objects();
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(out)
}
fn texts(engine: &Engine, bytes: &[u8]) -> Result<Vec<String>> {
    Ok(engine
        .preview(bytes, 0)?
        .items
        .into_iter()
        .filter_map(|i| {
            if let Kind::Text(s) = i.kind {
                Some(s)
            } else {
                None
            }
        })
        .collect())
}
fn streams(bytes: &[u8]) -> Result<Vec<Vec<u8>>> {
    let doc = Document::load_mem(bytes)?;
    let mut values = std::collections::BTreeSet::new();
    for font in doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Type")
                .and_then(Object::as_name)
                .is_ok_and(|v| v == b"Font")
        })
    {
        if let Ok(o) = font.get(b"ToUnicode") {
            let stream = doc.dereference(o)?.1.as_stream()?;
            values.insert(
                stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone()),
            );
        }
        if let Ok(o) = font.get(b"FontDescriptor") {
            let d = doc.dereference(o)?.1.as_dict()?;
            if let Ok(o) = d.get(b"FontFile2") {
                let stream = doc.dereference(o)?.1.as_stream()?;
                values.insert(
                    stream
                        .decompressed_content()
                        .unwrap_or_else(|_| stream.content.clone()),
                );
            }
        }
    }
    Ok(values.into_iter().collect())
}
#[test]
#[ignore = "requires PDFIUM_LIB"]
fn subset_fonts_keep_separate_encodings_when_text_or_image_geometry_changes() -> Result<()> {
    let engine = Engine::load(&std::path::PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))?;
    let source = fixture()?;
    assert_eq!(texts(&engine, &source)?, vec!["A", "B"]);
    let old = engine.style_at(&source, 0, 0)?;
    let unchanged = engine.edit_line(&source, 0, 0, "A", old)?;
    assert_eq!(source.as_slice(), unchanged.as_ref());
    let mut style = old;
    style.size = 18.;
    let changed = engine.edit_line(&source, 0, 0, "A", style)?;
    assert_eq!(texts(&engine, &changed)?, vec!["A", "B"]);
    assert_eq!(engine.style_at(&changed, 0, 0)?.face, old.face);
    assert_eq!(streams(&source)?, streams(&changed)?);
    assert!(!changed
        .windows(b"-StudioPDF-".len())
        .any(|x| x == b"-StudioPDF-"));
    assert!(!changed
        .windows(b"StudioPDFOriginalBaseFont".len())
        .any(|x| x == b"StudioPDFOriginalBaseFont"));
    let image = image::DynamicImage::new_rgb8(5, 3);
    let added = engine.add_image(&changed, 0, [100., 100., 150., 130.], &image)?;
    assert_eq!(texts(&engine, &added)?, vec!["A", "B"]);
    let selected = engine.select_item(&added, 0, 2)?;
    let moved = engine.transform(
        &added,
        &selected,
        [100., 100., 150., 130.],
        [120., 110., 170., 140.],
    )?;
    assert_eq!(texts(&engine, &moved)?, vec!["A", "B"]);
    assert_eq!(streams(&source)?, streams(&moved)?);
    let snapshot: studio_pdf::Snapshot = source.clone().into();
    let group = engine.select(&snapshot, 0, [0., 600., 200., 750.])?;
    let pasted = engine.paste(
        &engine.blank()?,
        0,
        &group,
        studio_pdf::Offset { x: 0., y: 0. },
    )?;
    assert_eq!(texts(&engine, &pasted)?, vec!["A", "B"]);
    assert_eq!(streams(&source)?, streams(&pasted)?);
    Ok(())
}
