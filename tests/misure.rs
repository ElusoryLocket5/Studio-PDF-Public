use std::{env, path::PathBuf};
use studio_pdf::measure::{Calibration, MeasureKind, MeasureUnit};
use studio_pdf::{Engine, Result};

fn engine() -> Result<Engine> {
    let path = env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?;
    Engine::load(&PathBuf::from(path))
}

fn unicode_text(object: &lopdf::Object) -> Result<String> {
    let bytes = object.as_str()?;
    if bytes.starts_with(&[0xfe, 0xff]) {
        let units = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        Ok(String::from_utf16(&units)?)
    } else {
        Ok(String::from_utf8(bytes.to_vec())?)
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn distanza_calibrata_conserva_contenuto_e_campi() -> Result<()> {
    let engine = engine()?;
    let input = include_bytes!("../output/pdf/B-destinazione.pdf");
    let before = engine.preview(input, 0)?;
    let output = engine.measure_annotation(
        input,
        0,
        MeasureKind::Distance,
        &[[80., 160.], [152., 160.]],
        Calibration {
            unit: MeasureUnit::Cm,
            scale: 2.,
            precision: 2,
        },
    )?;
    let after = engine.preview(&output, 0)?;
    assert_eq!(before.items.len(), after.items.len());
    assert_eq!(engine.fields(&output, 0)?[0].value, "IT-042");
    let pdf = lopdf::Document::load_mem(&output)?;
    let pages = pdf.get_pages();
    assert_eq!(pages.len(), 2);
    let annots = pdf.get_page_annotations(pages[&1])?;
    assert_eq!(annots.len(), 3);
    let line = annots
        .iter()
        .find(|a| {
            matches!(
                a.get(b"Subtype").and_then(lopdf::Object::as_name),
                Ok(b"Line")
            )
        })
        .unwrap();
    assert_eq!(unicode_text(line.get(b"Contents")?)?, "5.08 cm");
    let measure = line.get(b"Measure")?.as_dict()?;
    assert_eq!(measure.get(b"Subtype")?.as_name()?, b"RL");
    let axis = measure.get(b"X")?.as_array()?[0].as_dict()?;
    assert!((axis.get(b"C")?.as_float()? - 2. * 2.54 / 72.).abs() < 1e-6);
    let length = measure.get(b"D")?.as_array()?[0].as_dict()?;
    assert_eq!(length.get(b"C")?.as_float()?, 1.);
    assert!(!measure.has(b"Y"));
    let restored = engine.measurement_calibration(&output, 0)?;
    assert_eq!(restored.unit, MeasureUnit::Cm);
    assert!((restored.scale - 2.).abs() < 1e-5);
    assert_eq!(restored.precision, 2);
    let appearance = line.get(b"AP")?.as_dict()?.get(b"N")?.as_reference()?;
    assert!(!pdf.get_object(appearance)?.as_stream()?.content.is_empty());
    assert_eq!(pdf.get_dictionary(pages[&2])?.get(b"Rotate")?.as_i64()?, 90);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn calibrazione_pagina_e_tutto_documento_persistono() -> Result<()> {
    let engine = engine()?;
    let input = include_bytes!("../output/pdf/B-destinazione.pdf");
    let c = Calibration {
        unit: MeasureUnit::Cm,
        scale: 100.,
        precision: 3,
    };
    let first = engine.set_measurement_calibration(input, Some(0), c)?;
    assert_eq!(engine.measurement_calibration(&first, 0)?, c);
    assert_eq!(
        engine.measurement_calibration(&first, 1)?,
        Calibration::default()
    );
    let c = Calibration {
        unit: MeasureUnit::Inch,
        scale: 50.,
        precision: 0,
    };
    let all = engine.set_measurement_calibration(&first, None, c)?;
    for page in [0, 1] {
        assert_eq!(engine.measurement_calibration(&all, page)?, c);
    }
    // Drop only the app-specific cache: the standard /VP /Measure still carries the scale.
    let mut pdf = lopdf::Document::load_mem(&all)?;
    let id = pdf.get_pages()[&1];
    pdf.get_dictionary_mut(id)?.remove(b"StudioPDFMeasure");
    let mut output = Vec::new();
    pdf.save_to(&mut output)?;
    let restored = engine.measurement_calibration(&output, 0)?;
    assert_eq!(restored.unit, c.unit);
    assert!((restored.scale - c.scale).abs() < 1e-4);
    assert_eq!(restored.precision, 0);
    assert_eq!(engine.fields(&output, 0)?[0].value, "IT-042");
    let again = engine.set_measurement_calibration(&output, Some(0), c)?;
    let pdf = lopdf::Document::load_mem(&again)?;
    assert_eq!(
        pdf.get_dictionary(pdf.get_pages()[&1])?
            .get(b"VP")?
            .as_array()?
            .len(),
        1
    );
    assert_eq!(
        engine.measurement_calibration(&engine.blank()?, 0)?,
        Calibration::default()
    );
    assert!(engine
        .set_measurement_calibration(input, Some(3), c)
        .is_err());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn area_e_perimetro_restano_annotazioni_standard() -> Result<()> {
    let engine = engine()?;
    let input = include_bytes!("../output/pdf/B-destinazione.pdf");
    let c = Calibration {
        unit: MeasureUnit::Inch,
        scale: 1.,
        precision: 2,
    };
    let area = engine.measure_annotation(
        input,
        0,
        MeasureKind::Area,
        &[[72., 72.], [144., 72.], [144., 144.]],
        c,
    )?;
    let perimeter = engine.measure_annotation(
        &area,
        0,
        MeasureKind::Perimeter,
        &[[72., 72.], [144., 72.], [144., 144.], [72., 72.]],
        c,
    )?;
    let pdf = lopdf::Document::load_mem(&perimeter)?;
    let annots = pdf.get_page_annotations(pdf.get_pages()[&1])?;
    let labels = annots
        .iter()
        .filter_map(|a| a.get(b"Contents").ok())
        .map(unicode_text)
        .collect::<Result<Vec<_>>>()?;
    assert!(labels.contains(&"0.50 in²".to_string()));
    assert!(labels.contains(&"3.41 in".to_string()));
    for kind in [b"Polygon".as_slice(), b"PolyLine".as_slice()] {
        assert!(annots.iter().any(|a| {
            a.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(kind)
                && a.get(b"Measure").is_ok()
                && a.get(b"AP").is_ok()
        }));
    }
    assert!(engine
        .measure_annotation(
            input,
            0,
            MeasureKind::Distance,
            &[[0., 0.], [1000., 1000.]],
            c
        )
        .is_err());
    Ok(())
}
