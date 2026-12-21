//! Tratti grafici di Studio PDF. Non sono campi AcroForm né firme digitali.
//! La selezione e la modifica ricontrollano la stessa identità nel documento.
use super::*;
use lopdf::ObjectId;
use std::collections::HashMap;

const NAME: &str = "Firma grafica";
const UNSAFE_INK: &str = "Firma non isolabile. Il documento è rimasto invariato.";

// Conta i riferimenti raggiungibili dal catalogo una sola volta, comprese
// risposte ai commenti, liste indirette e riferimenti da un'altra pagina.
fn references(doc: &Document) -> HashMap<ObjectId, usize> {
    let mut counts = HashMap::new();
    let mut stack: Vec<_> = doc.trailer.iter().map(|(_, v)| v).collect();
    while let Some(obj) = stack.pop() {
        match obj {
            Object::Reference(id) => {
                let n = counts.entry(*id).or_insert(0);
                *n += 1;
                if *n == 1 {
                    stack.extend(doc.objects.get(id));
                }
            }
            Object::Dictionary(d) => stack.extend(d.iter().map(|(_, v)| v)),
            Object::Stream(s) => stack.extend(s.dict.iter().map(|(_, v)| v)),
            // Sparse /ParentTree arrays can contain millions of empty slots.
            Object::Array(a) => stack.extend(a.iter().filter(|o| !matches!(o, Object::Null))),
            _ => {}
        }
    }
    counts
}

fn numbers<const N: usize>(obj: &Object) -> Option<[f32; N]> {
    let values = obj.as_array().ok()?;
    if values.len() != N {
        return None;
    }
    let mut result = [0.; N];
    for (n, obj) in result.iter_mut().zip(values) {
        *n = obj.as_float().ok()?;
        if !n.is_finite() {
            return None;
        }
    }
    Some(result)
}

struct Ink {
    rect: [f32; 4],
    pen: f32,
    color: [f32; 3],
    lines: Vec<Vec<[f32; 2]>>,
    appearance: Option<ObjectId>,
}

impl Ink {
    // I vecchi simboli rapidi erano salvati con lo stesso nome delle firme.
    // Confronta la sagoma normalizzata, non un nome scelto dall'utente.
    fn legacy_symbol(&self) -> bool {
        let [l, b, r, t] = self.rect;
        let width = r - l;
        if (width - (t - b)).abs() > 0.01 {
            return false;
        }
        let pad = if self.appearance.is_some() {
            self.pen / 2.
        } else {
            0.
        };
        let same = |line: &[[f32; 2]], expected: &[[f32; 2]]| {
            line.len() == expected.len()
                && line.iter().zip(expected).all(|([x, y], [u, v])| {
                    (x - (l + pad + u * (width - 2. * pad))).abs() < 0.005
                        && (y - (b + pad + v * (width - 2. * pad))).abs() < 0.005
                })
        };
        match self.lines.as_slice() {
            [check] => same(check, &[[0.08, 0.46], [0.39, 0.15], [0.93, 0.89]]),
            [a, b] => same(a, &[[0.1, 0.1], [0.9, 0.9]]) && same(b, &[[0.1, 0.9], [0.9, 0.1]]),
            _ => false,
        }
    }

    fn read(doc: &Document, page: ObjectId, id: ObjectId) -> Option<Self> {
        let a = doc.objects.get(&id)?.as_dict().ok()?;
        if a.get(b"Subtype").ok()?.as_name().ok()? != b"Ink"
            || a.get(b"Type").ok()?.as_name().ok()? != b"Annot"
            || a.get(b"P").ok()?.as_reference().ok()? != page
            || a.get(b"F").ok()?.as_i64().ok()? != 4
            || a.get(b"Contents").ok()?.as_str().ok()? != NAME.as_bytes()
            || a.iter().any(|(key, _)| {
                !matches!(
                    key.as_slice(),
                    b"Type"
                        | b"Subtype"
                        | b"P"
                        | b"F"
                        | b"Contents"
                        | b"Rect"
                        | b"InkList"
                        | b"BS"
                        | b"AP"
                        | b"C"
                        | b"StudioPDFSignature"
                )
            })
        {
            return None;
        }
        let marked = match a.get(b"StudioPDFSignature") {
            Ok(Object::Boolean(true)) => true,
            Ok(_) => return None,
            Err(_) => false,
        };
        let rect = numbers(a.get(b"Rect").ok()?)?;
        if !operations::inside(rect) {
            return None;
        }
        let [l, b, r, t] = rect;
        let color = numbers::<3>(a.get(b"C").ok()?)?;
        if !color
            .iter()
            .all(|c| (0.0..=1.0).contains(c) && (255. * c - (255. * c).round()).abs() < 0.001)
        {
            return None;
        }
        let border = a.get(b"BS").ok()?.as_dict().ok()?;
        let pen = border.get(b"W").ok()?.as_float().ok()?;
        if border.len() != 2
            || border.get(b"S").ok()?.as_name().ok()? != b"S"
            || !pen.is_finite()
            || pen <= 0.
            || pen > 100_000.
        {
            return None;
        }
        let appearance = if let Ok(ap) = a.get(b"AP") {
            let ap = ap.as_dict().ok()?;
            if ap.len() != 1 {
                return None;
            }
            let n = ap.get(b"N").ok()?.as_reference().ok()?;
            let s = doc.objects.get(&n)?.as_stream().ok()?;
            let bbox = numbers::<4>(s.dict.get(b"BBox").ok()?)?;
            if s.dict.get(b"Subtype").ok()?.as_name().ok()? != b"Form"
                || s.dict.get(b"Type").ok()?.as_name().ok()? != b"XObject"
                || !s.dict.get(b"Resources").ok()?.as_dict().ok()?.is_empty()
                || s.dict.has(b"Matrix")
                || s.dict.has(b"F")
                || !operations::inside(bbox)
                || bbox[0] != 0.
                || bbox[1] != 0.
                || (!marked
                    && ((bbox[2] - (r - l)).abs() > 0.01 || (bbox[3] - (t - b)).abs() > 0.01))
            {
                return None;
            }
            Some(n)
        } else {
            // Le versioni fino alla 2.0.13 scrivevano il solo InkList.
            if marked || pen != 2. {
                return None;
            }
            None
        };
        let mut lines = vec![];
        let mut count = 0usize;
        for stroke in a.get(b"InkList").ok()?.as_array().ok()? {
            let raw = stroke.as_array().ok()?;
            count += raw.len();
            if raw.len() < 4 || raw.len() % 2 != 0 || count > 40_000 {
                return None;
            }
            let mut line = Vec::with_capacity(raw.len() / 2);
            for pair in raw.as_chunks::<2>().0 {
                let x = pair[0].as_float().ok()?;
                let y = pair[1].as_float().ok()?;
                if !(l - 0.01..=r + 0.01).contains(&x) || !(b - 0.01..=t + 0.01).contains(&y) {
                    return None;
                }
                line.push([x, y]);
            }
            if !line.windows(2).any(|p| p[0] != p[1]) {
                return None;
            }
            lines.push(line);
        }
        let ink = Self {
            rect,
            pen,
            color,
            lines,
            appearance,
        };
        (!ink.lines.is_empty() && (marked || !ink.legacy_symbol())).then_some(ink)
    }

    fn place(self, doc: &mut Document, id: ObjectId, rect: [f32; 4]) -> Result<()> {
        let [l, b, r, t] = self.rect;
        let [x, y, right, top] = fitted(rect, (r - l) / (t - b));
        let scale = (right - x) / (r - l);
        let pen = self.pen * scale;
        if !operations::inside([x, y, right, top]) || !pen.is_finite() || pen <= 0. {
            return Err(UNSAFE_INK.into());
        }
        let [red, green, blue] = self.color;
        let mut body = format!("q {pen} w 1 J 1 j {red} {green} {blue} RG\n");
        let mut list = vec![];
        for line in self.lines {
            let mut stroke = Vec::with_capacity(line.len() * 2);
            for (i, [u, v]) in line.into_iter().enumerate() {
                let px = x + (u - l) * scale;
                let py = y + (v - b) * scale;
                stroke.extend([Object::Real(px), Object::Real(py)]);
                if self.appearance.is_none() {
                    let op = if i == 0 { "m" } else { "l" };
                    writeln!(body, "{} {} {op}", px - x, py - y)?;
                }
            }
            body.push_str("S\n");
            list.push(Object::Array(stroke));
        }
        // L'AP resta identico, anche se riutilizzato da altre annotazioni.
        // In PDF il lettore mappa il suo BBox sul nuovo Rect. Per le vecchie
        // firme prive di AP si crea un Form locale nello stesso stile.
        let ap = if let Some(n) = self.appearance {
            n
        } else {
            body.push_str("Q\n");
            let mut s = Stream::new(
                dictionary! {
                    "Type"=>"XObject","Subtype"=>"Form",
                    "BBox"=>[0.,0.,right-x,top-y].map(Object::Real).to_vec(),
                    "Resources"=>Dictionary::new()
                },
                body.into_bytes(),
            );
            s.compress()?;
            doc.add_object(s)
        };
        let a = doc.get_dictionary_mut(id)?;
        a.set("Rect", [x, y, right, top].map(Object::Real).to_vec());
        a.set("InkList", list);
        a.set("BS", dictionary! {"S"=>"S","W"=>pen});
        a.set("AP", dictionary! {"N"=>ap});
        a.set("StudioPDFSignature", true);
        Ok(())
    }
}

fn annotations(
    doc: &Document,
    page: ObjectId,
    refs: &HashMap<ObjectId, usize>,
) -> Result<Vec<Object>> {
    let Ok(a) = doc.get_dictionary(page)?.get(b"Annots") else {
        return Ok(vec![]);
    };
    let arr = if let Object::Reference(id) = a {
        if refs.get(id) != Some(&1) {
            return Ok(vec![]);
        }
        doc.objects.get(id).ok_or(UNSAFE_INK)?
    } else {
        a
    };
    Ok(arr.as_array()?.clone())
}

impl Engine {
    pub fn ink_signatures(&self, bytes: &[u8], page: i32) -> Result<Vec<Field>> {
        Self::inspected_ink(&crate::pdf_index::exact(bytes)?, page)
    }

    // Only annotation and appearance dictionaries are needed for inspection.
    // The edit path still validates the original, fully loaded document.
    pub(crate) fn inspected_ink(doc: &Document, page: i32) -> Result<Vec<Field>> {
        crypto::check_unsigned(doc)?;
        let p = structure::page_id(doc, page)?;
        if doc
            .get_dictionary(p)?
            .get_deref(b"Annots", doc)
            .and_then(Object::as_array)
            .is_ok_and(|list| {
                !list.iter().any(|a| {
                    a.as_reference()
                        .and_then(|id| doc.get_dictionary(id))
                        .and_then(|d| d.get(b"Subtype"))
                        .and_then(Object::as_name)
                        .is_ok_and(|name| name == b"Ink")
                })
            })
        {
            return Ok(vec![]);
        }
        let refs = references(doc);
        let mut fields = vec![];
        for item in annotations(doc, p, &refs)? {
            let Ok(id) = item.as_reference() else {
                continue;
            };
            if refs.get(&id) != Some(&1) {
                continue;
            }
            if let Some(ink) = Ink::read(doc, p, id) {
                fields.push(Field {
                    id,
                    owner: id,
                    name: NAME.into(),
                    value: NAME.into(),
                    rect: ink.rect,
                    check: false,
                    editable: false,
                    empty_signature: false,
                    ink_signature: true,
                    multiline: false,
                    max_len: None,
                    choices: vec![],
                    radio: None,
                });
            }
        }
        Ok(fields)
    }

    pub fn edit_ink_signature(
        &self,
        bytes: &[u8],
        page: i32,
        id: ObjectId,
        edit: SignatureFieldEdit<'_>,
    ) -> Result<Snapshot> {
        let before = self.preview(bytes, page)?;
        if before.read_only {
            return Err(UNSAFE_INK.into());
        }
        let mut doc = crypto::unsigned_document(bytes)?;
        let p = structure::page_id(&doc, page)?;
        let refs = references(&doc);
        let mut list = annotations(&doc, p, &refs)?;
        if refs.get(&id) != Some(&1) || doc.get_pages().values().filter(|&&v| v == p).count() != 1 {
            return Err(UNSAFE_INK.into());
        }
        let index = list
            .iter()
            .position(|v| v.as_reference().ok() == Some(id))
            .ok_or(UNSAFE_INK)?;
        let ink = Ink::read(&doc, p, id).ok_or(UNSAFE_INK)?;
        let placed = matches!(edit, SignatureFieldEdit::Place(_));
        match edit {
            SignatureFieldEdit::Rename(_) => {
                return Err("Una firma grafica non ha un campo da rinominare.".into())
            }
            SignatureFieldEdit::Place(rect) => {
                if !operations::inside(rect)
                    || rect[0] < 0.
                    || rect[1] < 0.
                    || rect[2] > before.points[0]
                    || rect[3] > before.points[1]
                {
                    return Err("Mantieni la firma dentro la pagina.".into());
                }
                ink.place(&mut doc, id, rect)?;
            }
            SignatureFieldEdit::Remove => {
                list.remove(index);
                if let Ok(array) = doc.get_dictionary(p)?.get(b"Annots")?.as_reference() {
                    doc.objects.insert(array, Object::Array(list));
                } else {
                    doc.get_dictionary_mut(p)?.set("Annots", list);
                }
                doc.objects.remove(&id);
                if let Some(n) = ink.appearance.filter(|n| refs.get(n) == Some(&1)) {
                    doc.objects.remove(&n);
                }
            }
        }
        let saved = self.write_structured(doc, before.pages)?;
        let checked = Document::load_mem(&saved)?;
        if Ink::read(&checked, p, id).is_some() != placed {
            return Err(UNSAFE_INK.into());
        }
        Ok(saved)
    }
}
