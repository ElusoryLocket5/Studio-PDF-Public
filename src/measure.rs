//! Misure calibrate in punti PDF, salvate come annotazioni standard con /Measure.
//! Il perimetro segue i segmenti tracciati; ripetere il primo vertice per chiuderlo.
use crate::{Engine, Result, Snapshot};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasureKind {
    Distance,
    Perimeter,
    Area,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasureUnit {
    Mm,
    Cm,
    Inch,
}

impl MeasureUnit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::Inch => "in",
        }
    }

    fn per_point(self) -> f64 {
        match self {
            Self::Mm => 25.4 / 72.,
            Self::Cm => 2.54 / 72.,
            Self::Inch => 1. / 72.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    pub unit: MeasureUnit,
    /// Rapporto fra misura reale e misura del foglio (1:100 => 100).
    pub scale: f64,
    pub precision: u8,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            unit: MeasureUnit::Mm,
            scale: 1.,
            precision: 2,
        }
    }
}

fn validate(kind: MeasureKind, points: &[[f32; 2]], calibration: Calibration) -> Result<()> {
    let enough = match kind {
        MeasureKind::Distance => points.len() == 2 || points.len() == 3,
        MeasureKind::Perimeter => points.len() >= 2,
        MeasureKind::Area => points.len() >= 3,
    };
    if !enough || points.len() > 10_000 || points.iter().flatten().any(|v| !v.is_finite()) {
        return Err("Indica i punti necessari per completare la misura.".into());
    }
    if !calibration.scale.is_finite() || calibration.scale <= 0. || calibration.precision > 6 {
        return Err("Calibrazione non valida: scala positiva e precisione da 0 a 6.".into());
    }
    Ok(())
}

pub fn value(kind: MeasureKind, points: &[[f32; 2]], calibration: Calibration) -> Result<f64> {
    validate(kind, points, calibration)?;
    let factor = calibration.unit.per_point() * calibration.scale;
    let length = |a: [f32; 2], b: [f32; 2]| {
        (f64::from(a[0]) - f64::from(b[0])).hypot(f64::from(a[1]) - f64::from(b[1]))
    };
    let result = match kind {
        MeasureKind::Distance => length(points[0], points[1]) * factor,
        MeasureKind::Perimeter => {
            points.windows(2).map(|p| length(p[0], p[1])).sum::<f64>() * factor
        }
        MeasureKind::Area => {
            let twice = points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .map(|(a, b)| f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]))
                .sum::<f64>();
            twice.abs() * 0.5 * factor * factor
        }
    };
    if !result.is_finite()
        || result <= 0.
        || !(factor as f32).is_finite()
        || factor as f32 <= 0.
        || !((factor * factor) as f32).is_finite()
        || (factor * factor) as f32 <= 0.
    {
        return Err("La misura è nulla o la scala supera i valori rappresentabili.".into());
    }
    Ok(result)
}

pub fn label(kind: MeasureKind, points: &[[f32; 2]], calibration: Calibration) -> Result<String> {
    let number = value(kind, points, calibration)?;
    Ok(format!(
        "{:.*} {}{}",
        usize::from(calibration.precision),
        number,
        calibration.unit.symbol(),
        if kind == MeasureKind::Area { "²" } else { "" }
    ))
}

fn numbers(values: impl IntoIterator<Item = f32>) -> Object {
    Object::Array(values.into_iter().map(Object::Real).collect())
}

fn text(value: &str) -> Object {
    let bytes = [0xfe, 0xff]
        .into_iter()
        .chain(value.encode_utf16().flat_map(u16::to_be_bytes))
        .collect::<Vec<_>>();
    Object::string_literal(bytes)
}

fn number_format(unit: &str, factor: f64, precision: u8) -> Dictionary {
    dictionary! {
        "Type" => "NumberFormat",
        "U" => text(unit),
        "C" => Object::Real(factor as f32),
        "F" => if precision == 0 { "R" } else { "D" },
        "D" => i64::from(10_u32.pow(u32::from(precision.max(1)))),
        "FD" => true,
    }
}

fn measure_dictionary(calibration: Calibration, user_unit: f32) -> Dictionary {
    let axis = Object::Dictionary(number_format(
        calibration.unit.symbol(),
        calibration.unit.per_point() * calibration.scale * f64::from(user_unit),
        calibration.precision,
    ));
    // ISO 32000-1 Table 262: D starts from X units, A from X units squared.
    let length = Object::Dictionary(number_format(
        calibration.unit.symbol(),
        1.,
        calibration.precision,
    ));
    let area = Object::Dictionary(number_format(
        &format!("{}²", calibration.unit.symbol()),
        1.,
        calibration.precision,
    ));
    dictionary! {
        "Type" => "Measure", "Subtype" => "RL",
        "R" => text(&format!("1 {} = {} {}", calibration.unit.symbol(), calibration.scale, calibration.unit.symbol())),
        "X" => vec![axis], "D" => vec![length], "A" => vec![area],
    }
}

fn decode_text(object: &Object) -> Result<String> {
    let bytes = match object {
        Object::Name(value) => value.as_slice(),
        _ => object.as_str()?,
    };
    if bytes.starts_with(&[0xfe, 0xff]) {
        let (units, remainder) = bytes[2..].as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("Unità di misura non valida.".into());
        }
        Ok(String::from_utf16(
            &units
                .iter()
                .map(|p| u16::from_be_bytes(*p))
                .collect::<Vec<_>>(),
        )?)
    } else {
        Ok(String::from_utf8(bytes.to_vec())?)
    }
}

fn read_unit(name: &str) -> Result<MeasureUnit> {
    match name.trim().to_ascii_lowercase().as_str() {
        "mm" => Ok(MeasureUnit::Mm),
        "cm" => Ok(MeasureUnit::Cm),
        "in" | "inch" | "inches" | "pollici" => Ok(MeasureUnit::Inch),
        _ => Err("Unità di calibrazione non supportata: scegli mm, cm o in.".into()),
    }
}

fn read_private_calibration(doc: &Document, object: &Object) -> Result<Calibration> {
    let data = doc.dereference(object)?.1.as_dict()?;
    if data.get(b"Version")?.as_i64()? != 1 {
        return Err("Versione della calibrazione Studio PDF non supportata.".into());
    }
    let calibration = Calibration {
        unit: read_unit(&decode_text(data.get(b"Unit")?)?)?,
        scale: f64::from(data.get(b"Scale")?.as_float()?),
        precision: u8::try_from(data.get(b"Precision")?.as_i64()?)?,
    };
    value(MeasureKind::Distance, &[[0., 0.], [72., 0.]], calibration)?;
    Ok(calibration)
}

fn read_standard_calibration(
    doc: &Document,
    object: &Object,
    user_unit: f32,
) -> Result<Calibration> {
    let measure = doc.dereference(object)?.1.as_dict()?;
    if measure
        .get(b"Subtype")
        .and_then(Object::as_name)
        .is_ok_and(|v| v != b"RL")
    {
        return Err("La calibrazione usa un sistema di coordinate non rettilineo.".into());
    }
    let x = doc.dereference(measure.get(b"X")?)?.1.as_array()?;
    if x.len() != 1 {
        return Err(
            "La calibrazione combina più unità. Imposta una calibrazione Studio PDF.".into(),
        );
    }
    let x = doc.dereference(&x[0])?.1.as_dict()?;
    let unit_name = decode_text(x.get(b"U")?)?;
    let unit = read_unit(&unit_name)?;
    let factor = f64::from(x.get(b"C")?.as_float()?);
    if let Ok(y) = measure.get(b"Y") {
        let y = doc.dereference(y)?.1.as_array()?;
        let y = y.first().ok_or("Calibrazione asse Y assente.")?;
        let y = doc.dereference(y)?.1.as_dict()?;
        if read_unit(&decode_text(y.get(b"U")?)?)? != unit
            || (f64::from(y.get(b"C")?.as_float()?) - factor).abs() > factor.abs() * 1e-5
        {
            return Err("La calibrazione ha rapporti diversi nei due assi: imposta una nuova scala uniforme.".into());
        }
    }
    let format = doc.dereference(measure.get(b"D")?)?.1.as_array()?;
    let format = format.last().ok_or("Formato della misura assente.")?;
    let format = doc.dereference(format)?.1.as_dict()?;
    let precision = match format.get(b"F").and_then(Object::as_name).unwrap_or(b"D") {
        b"R" | b"T" => 0,
        b"D" => {
            let denominator = format.get(b"D").and_then(Object::as_i64).unwrap_or(100);
            (1..=6)
                .find(|p| 10_i64.pow(*p) == denominator)
                .ok_or("Precisione della calibrazione non supportata.")? as u8
        }
        _ => return Err("La calibrazione usa frazioni: scegli una precisione decimale.".into()),
    };
    let calibration = Calibration {
        unit,
        scale: factor / unit.per_point() / f64::from(user_unit),
        precision,
    };
    value(MeasureKind::Distance, &[[0., 0.], [72., 0.]], calibration)?;
    Ok(calibration)
}

impl Engine {
    /// Reads the page's Studio PDF calibration, then standard viewport/annotation measures.
    pub fn measurement_calibration(&self, bytes: &[u8], page: i32) -> Result<Calibration> {
        let d = crate::pdf_index::load(bytes)?;
        let key = u32::try_from(page)?
            .checked_add(1)
            .ok_or("Pagina non valida.")?;
        let id = *d.get_pages().get(&key).ok_or("Pagina non valida.")?;
        let page_dict = d.get_dictionary(id)?;
        if let Ok(data) = page_dict.get(b"StudioPDFMeasure") {
            return read_private_calibration(&d, data);
        }
        if let Ok(viewports) = page_dict.get(b"VP") {
            for viewport in d.dereference(viewports)?.1.as_array()?.iter().rev() {
                let viewport = d.dereference(viewport)?.1.as_dict()?;
                if let Ok(measure) = viewport.get(b"Measure") {
                    return read_standard_calibration(
                        &d,
                        measure,
                        crate::operations::page_unit(&d, id),
                    );
                }
            }
        }
        for annotation in d.get_page_annotations(id)?.iter().rev() {
            if let Ok(measure) = annotation.get(b"Measure") {
                return read_standard_calibration(
                    &d,
                    measure,
                    crate::operations::page_unit(&d, id),
                );
            }
        }
        Ok(Calibration::default())
    }

    /// Persists an explicit calibration on one page, or all pages with page=None.
    pub fn set_measurement_calibration(
        &self,
        bytes: &[u8],
        page: Option<i32>,
        calibration: Calibration,
    ) -> Result<Snapshot> {
        value(MeasureKind::Distance, &[[0., 0.], [72., 0.]], calibration)?;
        let original = self.structural_source(bytes)?;
        let n = original.pages().len();
        if page.is_some_and(|p| !(0..n).contains(&p)) {
            return Err("Pagina non valida.".into());
        }
        let mut d = crate::pdf_index::load(bytes)?;
        if matches!(
            d.version.as_str(),
            "1.0" | "1.1" | "1.2" | "1.3" | "1.4" | "1.5"
        ) {
            d.version = "1.6".into();
        }
        let ids = d.get_pages();
        for index in 0..n {
            if page.is_some_and(|p| p != index) {
                continue;
            }
            let id = ids[&(index as u32 + 1)];
            let p = original.pages().get(index)?;
            let bounds = p.boundaries().media()?.bounds;
            let bbox = numbers([
                bounds.left().value,
                bounds.bottom().value,
                bounds.right().value,
                bounds.top().value,
            ]);
            let mut viewports = match d.get_dictionary(id)?.get(b"VP") {
                Ok(items) => d.dereference(items)?.1.as_array()?.clone(),
                Err(_) => Vec::new(),
            };
            viewports.retain(|viewport| {
                !d.dereference(viewport)
                    .ok()
                    .and_then(|v| v.1.as_dict().ok())
                    .and_then(|v| v.get(b"StudioPDFCalibration").ok())
                    .and_then(|v| v.as_bool().ok())
                    .unwrap_or(false)
            });
            viewports.push(Object::Dictionary(dictionary! {
                "Type" => "Viewport", "Name" => text("Studio PDF"), "BBox" => bbox,
                "StudioPDFCalibration" => true, "Measure" => measure_dictionary(calibration,crate::operations::page_unit(&d,id)),
            }));
            let page_dict = d.get_dictionary_mut(id)?;
            page_dict.set("VP", viewports);
            page_dict.set(
                "StudioPDFMeasure",
                dictionary! {
                    "Version" => 1, "Unit" => calibration.unit.symbol(),
                    "Scale" => Object::Real(calibration.scale as f32),
                    "Precision" => i64::from(calibration.precision),
                },
            );
        }
        self.write_structured(d, n)
    }

    pub fn measure_annotation(
        &self,
        bytes: &[u8],
        page: i32,
        kind: MeasureKind,
        points: &[[f32; 2]],
        calibration: Calibration,
    ) -> Result<Snapshot> {
        validate(kind, points, calibration)?;
        let original = self.structural_source(bytes)?;
        let n = original.pages().len();
        if !(0..n).contains(&page) {
            return Err("Pagina non valida.".into());
        }
        let p = original.pages().get(page)?;
        let [l, b, r, t] = crate::visible_box(&p).ok_or("Limiti della pagina non riconosciuti.")?;
        if points
            .iter()
            .any(|pnt| pnt[0] < l || pnt[1] < b || pnt[0] > r || pnt[1] > t)
        {
            return Err("I punti della misura devono essere dentro la pagina.".into());
        }
        let mut d = crate::pdf_index::load(bytes)?;
        if matches!(
            d.version.as_str(),
            "1.0" | "1.1" | "1.2" | "1.3" | "1.4" | "1.5"
        ) {
            d.version = "1.6".into();
        }
        let page_id = d.get_pages()[&(page as u32 + 1)];
        let user_unit = crate::operations::page_unit(&d, page_id);
        let caption = label(
            kind,
            points,
            Calibration {
                scale: calibration.scale * f64::from(user_unit),
                ..calibration
            },
        )?;
        let l = points.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let b = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        let r = points
            .iter()
            .map(|p| p[0])
            .fold(f32::NEG_INFINITY, f32::max);
        let t = points
            .iter()
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        let caption_width = caption.chars().count() as f32 * 6.;
        let rect = [
            l - 6.,
            b - 6.,
            (r + 6.).max(l + caption_width + 12.),
            t + 22.,
        ];
        let measure = measure_dictionary(calibration, user_unit);
        let mut annotation = dictionary! {
            "Type" => "Annot", "P" => page_id,
            "Rect" => numbers(rect), "F" => 4,
            "C" => numbers([0.82, 0.07, 0.14]),
            "Contents" => text(&caption), "Measure" => measure,
            "BS" => dictionary! {"W" => 1, "S" => "S"},
        };
        match kind {
            MeasureKind::Distance => {
                annotation.set("Subtype", "Line");
                annotation.set("IT", "LineDimension");
                annotation.set("L", numbers(points[..2].iter().flatten().copied()));
                annotation.set("LE", vec![Object::Name(b"ClosedArrow".to_vec()); 2]);
                annotation.set("Cap", true);
                annotation.set("CP", "Inline");
            }
            MeasureKind::Perimeter => {
                annotation.set("Subtype", "PolyLine");
                annotation.set("IT", "PolyLineDimension");
                annotation.set("Vertices", numbers(points.iter().flatten().copied()));
            }
            MeasureKind::Area => {
                annotation.set("Subtype", "Polygon");
                annotation.set("IT", "PolygonDimension");
                annotation.set("Vertices", numbers(points.iter().flatten().copied()));
            }
        }
        let font = d.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        });
        let mut ap = String::from("q 0.82 0.07 0.14 RG 1 w\n");
        let traced = if kind == MeasureKind::Distance {
            &points[..2]
        } else {
            points
        };
        for (i, p) in traced.iter().enumerate() {
            ap.push_str(&format!(
                "{} {} {}\n",
                p[0] - rect[0],
                p[1] - rect[1],
                if i == 0 { "m" } else { "l" }
            ));
        }
        ap.push_str(if kind == MeasureKind::Area {
            "h S\n"
        } else {
            "S\n"
        });
        if kind == MeasureKind::Distance {
            let [a, z] = [points[0], points[1]];
            let delta = [z[0] - a[0], z[1] - a[1]];
            let length = delta[0].hypot(delta[1]);
            let unit = [delta[0] / length, delta[1] / length];
            ap.push_str("0.82 0.07 0.14 rg\n");
            for (p, direction) in [(a, 1.), (z, -1.)] {
                let center = [p[0] - rect[0], p[1] - rect[1]];
                let tip = [
                    center[0] + unit[0] * direction * 5.,
                    center[1] + unit[1] * direction * 5.,
                ];
                ap.push_str(&format!(
                    "{} {} m {} {} l {} {} l h f\n",
                    center[0],
                    center[1],
                    tip[0] - unit[1] * 2.,
                    tip[1] + unit[0] * 2.,
                    tip[0] + unit[1] * 2.,
                    tip[1] - unit[0] * 2.
                ));
            }
        }
        // The text is ASCII except for the square-unit glyph, encoded as WinAnsi B2.
        let mut visible = caption.replace('²', "").into_bytes();
        if kind == MeasureKind::Area {
            visible.push(0xb2);
        }
        let hex = visible
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<String>();
        let at = if kind == MeasureKind::Distance && points.len() == 3 {
            [
                (points[2][0] - rect[0] - caption_width * 0.5)
                    .clamp(3., rect[2] - rect[0] - caption_width - 3.),
                points[2][1] - rect[1],
            ]
        } else {
            [
                ((l + r) * 0.5 - rect[0] - caption_width * 0.5)
                    .clamp(3., rect[2] - rect[0] - caption_width - 3.),
                t - rect[1] + 7.,
            ]
        };
        ap.push_str(&format!(
            "0 g BT /M 10 Tf {} {} Td <{hex}> Tj ET Q\n",
            at[0], at[1]
        ));
        let appearance = d.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => numbers([0., 0., rect[2] - rect[0], rect[3] - rect[1]]),
                "Resources" => dictionary! {"Font" => dictionary! {"M" => font}},
            },
            ap.into_bytes(),
        ));
        annotation.set("AP", dictionary! {"N" => appearance});
        let id = d.add_object(annotation);
        let mut list = match d.get_dictionary(page_id)?.get(b"Annots") {
            Ok(value) => d.dereference(value)?.1.as_array()?.clone(),
            Err(_) => Vec::new(),
        };
        list.push(Object::Reference(id));
        d.get_dictionary_mut(page_id)?.set("Annots", list);
        self.write_structured(d, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unita_scala_e_geometrie() -> Result<()> {
        let c = Calibration {
            unit: MeasureUnit::Inch,
            scale: 10.,
            precision: 2,
        };
        assert_eq!(
            label(MeasureKind::Distance, &[[0., 0.], [72., 0.]], c)?,
            "10.00 in"
        );
        assert_eq!(
            value(
                MeasureKind::Area,
                &[[0., 0.], [36., 0.], [36., 72.], [0., 72.]],
                c
            )?,
            50.
        );
        assert!(
            (value(
                MeasureKind::Perimeter,
                &[[0., 0.], [21.6, 0.], [21.6, 28.8], [0., 0.]],
                Calibration { scale: 1., ..c }
            )? - 1.2)
                .abs()
                < 1e-6
        );
        assert!(value(MeasureKind::Distance, &[[0., 0.], [0., 0.]], c).is_err());
        assert!(value(MeasureKind::Area, &[[0., 0.], [1., 1.], [2., 2.]], c).is_err());
        assert!(value(
            MeasureKind::Distance,
            &[[0., 0.], [1., 1.]],
            Calibration {
                scale: f64::NAN,
                ..c
            }
        )
        .is_err());
        Ok(())
    }
}
