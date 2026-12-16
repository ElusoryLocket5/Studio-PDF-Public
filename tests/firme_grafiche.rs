use std::path::PathBuf;
use studio_pdf::{esign::Profile, Engine, Kind, Result};

const B: &[u8] = include_bytes!("../output/pdf/B-destinazione.pdf");
fn engine() -> Result<Engine> {
    Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Serve PDFIUM_LIB")?,
    ))
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn firma_disegnata_conserva_colore_e_tutti_i_tratti_alla_riapertura() -> Result<()> {
    let e = engine()?;
    let p = Profile {
        name: "Mario Rossi".into(),
        mode: 1,
        color: [12, 111, 203],
        strokes: vec![
            vec![[0.1, 0.2], [0.8, 0.8]],
            vec![[0.2, 0.1], [0.7, 0.2], [0.9, 0.4]],
        ],
        ..Profile::default()
    };
    let signed = e.place_signature_profile(B, 0, [100., 150., 300., 220.], &p)?;
    let d = lopdf::Document::load_mem(&signed)?;
    let annotations = d.get_page_annotations(d.get_pages()[&1])?;
    let ink = annotations
        .iter()
        .find(|a| a.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Ink"))
        .ok_or("Firma non trovata")?;
    let color = ink.get(b"C")?.as_array()?;
    for (value, expected) in color.iter().zip(p.color) {
        assert!((value.as_float()? - expected as f32 / 255.).abs() < 0.0001);
    }
    assert_eq!(ink.get(b"InkList")?.as_array()?.len(), 2);
    assert_eq!(e.readable_text(&signed, 0)?, e.readable_text(B, 0)?);
    assert_eq!(e.fields(&signed, 0)?[0].value, "IT-042");
    assert_eq!(e.readable_text(&signed, 1)?, e.readable_text(B, 1)?);
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn firma_vuota_o_invalidamente_normalizzata_non_produce_revisioni() -> Result<()> {
    let e = engine()?;
    for strokes in [
        vec![vec![]],
        vec![vec![[0.5, 0.5]]],
        vec![vec![[0.5, 0.5], [0.5, 0.5]]],
        vec![vec![[0.1, 0.2], [f32::NAN, 0.3]]],
    ] {
        let p = Profile {
            name: "Mario Rossi".into(),
            mode: 1,
            strokes,
            ..Profile::default()
        };
        assert!(e
            .place_signature_profile(B, 0, [100., 150., 300., 220.], &p)
            .is_err());
    }
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn firma_digitata_rispetta_riquadro_colore_e_modificabilita() -> Result<()> {
    let e = engine()?;
    let p = Profile {
        name: "WWWWW Mario Rossi".into(),
        color: [38, 114, 55],
        ..Profile::default()
    };
    let rect = [100., 150., 225., 185.];
    let signed = e.place_signature_profile(B, 0, rect, &p)?;
    let view = e.preview(&signed, 0)?;
    let (index, item) = view
        .items
        .iter()
        .enumerate()
        .find(|(_, i)| matches!(&i.kind,Kind::Text(s) if s==&p.name))
        .ok_or("Nome non modificabile")?;
    assert!(
        item.bounds[0] >= rect[0] - 0.1
            && item.bounds[1] >= rect[1] - 0.1
            && item.bounds[2] <= rect[2] + 0.1
            && item.bounds[3] <= rect[3] + 0.1
    );
    assert_eq!(e.style_at(&signed, 0, index)?.rgb, p.color);
    let changed = e.replace_text(&signed, 0, &p.name, "Mario")?;
    assert!(e.readable_text(&changed, 0)?.contains("Mario"));
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn decoder_immagine_firma_rifiuta_header_dimensioni_eccessive() -> Result<()> {
    let e = engine()?;
    let mut image = Vec::new();
    image::DynamicImage::new_rgba8(4097, 1).write_to(
        &mut std::io::Cursor::new(&mut image),
        image::ImageFormat::Png,
    )?;
    let p = Profile {
        name: "Mario".into(),
        mode: 2,
        image,
        ..Profile::default()
    };
    assert!(e
        .place_signature_profile(B, 0, [100., 150., 300., 220.], &p)
        .is_err());
    Ok(())
}
