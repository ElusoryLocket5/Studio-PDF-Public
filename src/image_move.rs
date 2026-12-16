//! Trasforma una sola occorrenza della foto senza rigenerare colori, tracciati,
//! maschere, testo o campi della pagina con FPDFPage_GenerateContent.
use super::*;
use lopdf::{Document, Object};
use std::ops::Range;

const UNSAFE: &str = "Impossibile isolare questa foto in sicurezza. Documento invariato.";

fn space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn delimiter(b: u8) -> bool {
    space(b) || b"()<>[]{}/%".contains(&b)
}

// Gli oggetti immagine e Form sono disegnati in ordine da /Nome Do. Conserviamo
// gli offset nei byte originali (anche numeri, colori e stringhe rimangono
// identici). Non cercare "Do" nel testo, nei commenti o in dati binari.
fn draw_ranges(data: &[u8]) -> Result<Vec<Range<usize>>> {
    let mut draws = vec![];
    let mut name = None;
    let mut i = 0;
    while i < data.len() {
        let start = i;
        let token = data[i];
        i += 1;
        match token {
            b if space(b) => continue,
            b'%' => {
                while i < data.len() && !matches!(data[i], b'\r' | b'\n') {
                    i += 1;
                }
                continue;
            }
            b'(' => {
                let mut depth = 1;
                while depth > 0 {
                    match data.get(i).ok_or(UNSAFE)? {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'<' if data.get(i) == Some(&b'<') => i += 1,
            b'<' => i += data[i..].iter().position(|&b| b == b'>').ok_or(UNSAFE)? + 1,
            b'/' => {
                while i < data.len() && !delimiter(data[i]) {
                    i += 1;
                }
                name = Some(start);
                continue;
            }
            b if delimiter(b) => {}
            _ => {
                while i < data.len() && !delimiter(data[i]) {
                    i += 1;
                }
                match &data[start..i] {
                    b"Do" => draws.push(name.ok_or(UNSAFE)?..i),
                    // Never guess the end of binary inline image data.
                    b"BI" | b"ID" | b"EI" => return Err(UNSAFE.into()),
                    _ => {}
                }
            }
        }
        name = None;
    }
    Ok(draws)
}

// M maps the image's unit square into the page. Insert L at the call site,
// so M * L = T * M for the requested page transformation T. This also handles
// rotations, shears and flipped images. PDF numbers cannot use exponents.
fn local_matrix(m: PdfMatrix, from: [f32; 4], to: [f32; 4]) -> Result<String> {
    let [a, b, c, d, e, f] = [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()].map(f64::from);
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1e-12 {
        return Err(UNSAFE.into());
    }
    let [x, y, r, t] = from.map(f64::from);
    let [nx, ny, nr, nt] = to.map(f64::from);
    let sx = (nr - nx) / (r - x);
    let sy = (nt - ny) / (t - y);
    let dx = nx + sx * (e - x) - e;
    let dy = ny + sy * (f - y) - f;
    let values = [
        (d * sx * a - c * sy * b) / det,
        a * b * (sy - sx) / det,
        c * d * (sx - sy) / det,
        (a * sy * d - b * sx * c) / det,
        (d * dx - c * dy) / det,
        (a * dy - b * dx) / det,
    ];
    if values.iter().any(|v| !v.is_finite()) {
        return Err(UNSAFE.into());
    }
    Ok(values.map(|v| format!("{v:.12}")).join(" "))
}

impl Engine {
    pub(super) fn transform_image(
        &self,
        bytes: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<Snapshot> {
        let &[index] = sel.indices() else {
            return Err(UNSAFE.into());
        };
        let (pages, ordinal, count, matrix) = {
            let original = self.open(bytes)?;
            let p = original.pages().get(sel.page)?;
            let selected = p.objects().get(index)?;
            if selected.as_image_object().is_none() {
                return Err(UNSAFE.into());
            }
            let mut ordinal = 0;
            let mut count = 0;
            for (i, obj) in p.objects().iter().enumerate() {
                if matches!(
                    obj.object_type(),
                    PdfPageObjectType::Image | PdfPageObjectType::XObjectForm
                ) {
                    if i < index {
                        ordinal += 1;
                    }
                    count += 1;
                }
            }
            (
                original.pages().len(),
                ordinal,
                count,
                local_matrix(selected.matrix()?, from, to)?,
            )
        };

        // Clone only the affected stream. Other pages can use the very same
        // image, content stream or indirect /Contents array.
        let mut pdf = Document::load_mem(bytes)?;
        let page = structure::page_id(&pdf, sel.page)?;
        let mut ids = pdf.get_page_contents(page);
        let mut found = None;
        let mut seen = 0;
        let mut total = 0usize;
        for (slot, &id) in ids.iter().enumerate() {
            let stream = pdf.get_object(id)?.as_stream()?;
            if stream.dict.has(b"F") {
                return Err(UNSAFE.into());
            }
            let data = if stream.dict.has(b"Filter") {
                stream.decompressed_content().map_err(|_| UNSAFE)?
            } else {
                stream.content.clone()
            };
            total = total.saturating_add(data.len());
            if total > 64 * 1024 * 1024 {
                return Err(UNSAFE.into());
            }
            let draws = draw_ranges(&data)?;
            if (seen..seen + draws.len()).contains(&ordinal) {
                let range = &draws[ordinal - seen];
                let mut out = Vec::with_capacity(data.len() + 160);
                out.extend_from_slice(&data[..range.start]);
                out.extend_from_slice(format!("\nq {matrix} cm\n").as_bytes());
                out.extend_from_slice(&data[range.clone()]);
                out.extend_from_slice(b"\nQ\n");
                out.extend_from_slice(&data[range.end..]);
                let mut updated = stream.clone();
                updated.set_plain_content(out);
                updated.compress()?;
                found = Some((slot, updated));
            }
            seen += draws.len();
        }
        if seen != count {
            return Err(UNSAFE.into());
        }
        let (slot, updated) = found.ok_or(UNSAFE)?;
        let old_id = ids[slot];
        ids[slot] = pdf.add_object(updated);
        let contents = if ids.len() == 1 {
            Object::Reference(ids[0])
        } else {
            Object::Array(ids.into_iter().map(Object::Reference).collect())
        };
        pdf.get_dictionary_mut(page)?.set("Contents", contents);
        // Keep shared streams. Avoid accumulating a full copy per drag.
        if !pdf.traverse_objects(|_| {}).contains(&old_id) {
            pdf.objects.remove(&old_id);
        }
        let next = self.write_structured(pdf, pages)?;
        let next = self.carry_groups(bytes, next, sel.page, None)?;
        self.verify_transform_geometry(bytes, &next, sel, from, to)?;
        self.verify_image_appearance(bytes, &next, sel, from, to)?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_draw_operators_identify_photos() -> Result<()> {
        let raw = br"BT (nested (string) \( /Im Do) Tj ET % /Ignored Do
           /Do /Name BDC /Logo#20A % comment
           Do EMC /Im Do";
        let ranges = draw_ranges(raw)?;
        assert_eq!(ranges.len(), 2);
        assert_eq!(&raw[ranges[1].clone()], b"/Im Do");
        assert!(draw_ranges(b"BI /BPC 8 ID /Im Do EI").is_err());
        assert!(draw_ranges(b"(unclosed /Im Do").is_err());
        Ok(())
    }
}
