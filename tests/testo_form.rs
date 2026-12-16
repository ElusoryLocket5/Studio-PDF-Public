//! Dati sintetici. Le due pagine ereditano le stesse risorse e condividono
//! sia il contenuto che il Form, disegnato due volte con scale diverse.
use lopdf::{dictionary, Document, Stream};
use studio_pdf::{Engine, Kind, Result, Snapshot, Typeface};

fn sample(data: &[u8]) -> Result<(Engine, Snapshot)> {
    let e = Engine::load(std::path::Path::new(&std::env::var("PDFIUM_LIB")?))?;
    let mut d = Document::with_version("1.7");
    let pages = d.new_object_id();
    let font=d.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
    let mut form = Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form",
        "BBox"=>vec![0.into(),0.into(),210.into(),70.into()],
        "Resources"=>dictionary!{"Font"=>dictionary!{"ABC"=>font}}},
        data.to_vec(),
    );
    form.compress()?;
    let f = d.add_object(form);
    let res = d.add_object(dictionary! {"XObject"=>dictionary!{"Dati"=>f}});
    let c=d.add_object(Stream::new(dictionary!{},b"q .8 .9 .95 rg 0 0 450 250 re f Q q 1 0 0 1 20 130 cm /Dati Do Q q 1.25 0 0 1.25 50 20 cm /Dati Do Q".to_vec()));
    let page = dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>c,"MediaBox"=>vec![0.into(),0.into(),450.into(),250.into()]};
    let kids = vec![d.add_object(page.clone()).into(), d.add_object(page).into()];
    d.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Resources"=>res,"Kids"=>kids,"Count"=>2}.into(),
    );
    let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    d.trailer.set("Root", root);
    let mut bytes = vec![];
    d.save_to(&mut bytes)?;
    Ok((e, bytes.into()))
}

#[test]
fn shared_form_only_the_selected_use_changes() -> Result<()> {
    let (e, b) = sample(b"BT /ABC 12 Tf 12 23 Td (Vecchio) Tj ET")?;
    let before = e.preview(&b, 0)?;
    assert_eq!(before.items.len(), 3);
    assert!(matches!(&before.items[2].kind,Kind::Text(s) if s=="Vecchio"));
    assert!(e.replace_text(&b, 0, "Vecchio", "Nuovo").is_err());
    let mut style = e.style_at(&b, 0, 2)?;
    assert!((style.size - 15.).abs() < 0.01);
    style.face = Typeface::Bold;
    style.rgb = [0, 68, 124];
    let edited = e.edit_line(&b, 0, 2, "Città nuova", style)?;
    let v = e.preview(&edited, 0)?;
    assert!(matches!(&v.items[1].kind,Kind::Text(s) if s=="Vecchio"));
    assert!(matches!(&v.items[2].kind,Kind::Text(s) if s=="Città nuova"));
    assert_eq!(e.style_at(&edited, 0, 2)?.rgb, style.rgb);
    assert_eq!(e.render_page(&b, 1, 640)?, e.render_page(&edited, 1, 640)?);
    let picked = e.select_item(&edited, 0, 2)?;
    let removed = e.remove(&edited, &picked)?;
    let reference = e.remove(&b, &e.select_item(&b, 0, 2)?)?;
    assert_eq!(
        e.render_page(&removed, 0, 640)?,
        e.render_page(&reference, 0, 640)?
    );
    let old = v.items[2].bounds;
    let new = [old[0] + 5., old[1], old[2] + 5., old[3]];
    let moved = e.transform(&edited, &picked, old, new)?;
    assert!((e.preview(&moved, 0)?.items[2].bounds[0] - new[0]).abs() < 0.05);
    Ok(())
}

#[test]
fn fragmented_form_keeps_lines_and_other_positions() -> Result<()> {
    let (e,b)=sample(b"BT 1 0 0 1 10 50 Tm /ABC 12 Tf (A) Tj ET BT 1 0 0 1 30 50 Tm /ABC 12 Tf (B) Tj ET BT 1 0 0 1 12 30 Tm /ABC 12 Tf (C) Tj ET")?;
    let v = e.preview(&b, 0)?;
    assert!(matches!(&v.items[1].kind,Kind::Text(s) if s=="AB\nC"));
    let style = e.style_at(&b, 0, 1)?;
    let edited = e.edit_line(&b, 0, 1, "AZ\nC", style)?;
    let v = e.preview(&edited, 0)?;
    assert!(matches!(&v.items[1].kind,Kind::Text(s) if s=="AZ\nC"));
    assert_eq!(
        e.line_geometry(&b, 0, 1)?.stops[1],
        e.line_geometry(&edited, 0, 1)?.stops[1]
    );
    let again = e.edit_line(&edited, 0, 1, "Prima riga\nSeconda riga", style)?;
    assert!(
        matches!(&e.preview(&again,0)?.items[1].kind,Kind::Text(s) if s=="Prima riga\nSeconda riga")
    );
    assert_eq!(e.render_page(&b, 1, 640)?, e.render_page(&again, 1, 640)?);
    Ok(())
}

#[test]
fn mixed_and_invisible_forms_are_not_treated_as_plain_text() -> Result<()> {
    for s in [
        "0 0 15 15 re f BT /ABC 12 Tf 10 10 Td (X) Tj ET",
        "BT /ABC 12 Tf 3 Tr 10 10 Td (OCR) Tj ET",
    ] {
        let (e, b) = sample(s.as_bytes())?;
        let v = e.preview(&b, 0)?;
        assert!(!v.items.iter().any(|o| matches!(o.kind, Kind::Text(_))));
        assert!(e.select_item(&b, 0, 1).is_err());
    }
    Ok(())
}
