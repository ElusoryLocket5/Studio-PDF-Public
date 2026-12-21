//! Strutture PDF non appiattite. Modifichiamo copia e dizionari, poi riapriamo con PDFium.
use super::*;
pub(crate) mod form_fields;
mod signature_fields;
pub(super) mod smart;
pub(super) use signature_fields::only_blank_signatures;
pub(crate) mod line_marks;
use crate::operations::inside;
use form_fields::fields;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

fn array(r: [f32; 4]) -> Object {
    Object::Array(r.map(Object::Real).into())
}
pub(super) fn string(s: &str) -> Object {
    if s.is_ascii() {
        Object::string_literal(s)
    } else {
        let mut b = vec![254, 255];
        b.extend(s.encode_utf16().flat_map(u16::to_be_bytes));
        Object::String(b, lopdf::StringFormat::Hexadecimal)
    }
}
fn value(o: &Object) -> String {
    match o {
        Object::String(bytes, _) if bytes.starts_with(&[254, 255]) => String::from_utf16_lossy(
            &bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_be_bytes([p[0], p[1]]))
                .collect::<Vec<_>>(),
        ),
        Object::String(bytes, _) | Object::Name(bytes) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        _ => String::new(),
    }
}
fn read_list(d: &Document, dict: &Dictionary, key: &[u8]) -> Result<Vec<Object>> {
    if !dict.has(key) {
        return Ok(vec![]);
    }
    Ok(d.dereference(dict.get(key)?)?.1.as_array()?.clone())
}
pub(super) fn page_id(d: &Document, index: i32) -> Result<ObjectId> {
    d.get_pages()
        .get(&(u32::try_from(index)? + 1))
        .copied()
        .ok_or_else(|| "Pagina non valida.".into())
}
fn rectangle(dict: &Dictionary) -> Option<[f32; 4]> {
    let a = dict.get(b"Rect").ok()?.as_array().ok()?;
    if a.len() != 4 {
        return None;
    }
    Some([
        a[0].as_float().ok()?,
        a[1].as_float().ok()?,
        a[2].as_float().ok()?,
        a[3].as_float().ok()?,
    ])
}
pub(crate) fn appearance(d: &mut Document, w: f32, h: f32, content: String) -> ObjectId {
    let font=d.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
    d.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Form","BBox"=>array([0.,0.,w,h]),
            "Resources"=>dictionary!{"Font"=>dictionary!{"Helv"=>font}}
        },
        content.into_bytes(),
    ))
}
fn field_appearance(d: &mut Document, rect: [f32; 4], text: &str) -> Result<ObjectId> {
    Ok(appearance(
        d,
        rect[2] - rect[0],
        rect[3] - rect[1],
        field_body(rect, text)?,
    ))
}
fn field_body(rect: [f32; 4], text: &str) -> Result<String> {
    let w = rect[2] - rect[0];
    let h = rect[3] - rect[1];
    let hex = form_fields::hex(text)?;
    let size = (h * 0.56)
        .min(14.)
        .min((w - 6.) / (text.chars().count().max(1) as f32 * 0.58))
        .max(4.);
    Ok(format!("q 1 g 0 0 {w} {h} re f 0.4 0.5 0.65 RG 1 w 0 0 {w} {h} re S 0 g BT /Helv {size} Tf 3 {} Td <{hex}> Tj ET Q",(h-size)*0.5+1.))
}

pub(super) fn can_append(bytes: &[u8], doc: &Document) -> bool {
    // Reference only an original, unambiguous index. A displaced index
    // or hybrid trailer needs a normal, self-contained rewrite.
    let offset = memchr::memmem::rfind(bytes, b"startxref")
        .and_then(|i| bytes[i + 9..].split(|b| *b == b'%').next())
        .and_then(|s| std::str::from_utf8(s.trim_ascii()).ok())
        .and_then(|s| s.parse::<usize>().ok());
    bytes.starts_with(b"%PDF-")
        && offset == Some(doc.xref_start)
        && doc.xref_start != 0
        && !doc.trailer.has(b"XRefStm")
        && doc.max_id <= 2_000_000
}

impl Engine {
    pub(super) fn write_structured(&self, mut d: Document, count: i32) -> Result<Snapshot> {
        let mut data = vec![];
        d.save_to(&mut data)?;
        drop(d);
        self.checked(data, count)
    }
    /// Only for a non-destructive change to one page dictionary and optional
    /// new objects. Never use incremental output for deletion or redaction.
    pub(super) fn write_page_patch(
        &self,
        bytes: &[u8],
        mut doc: Document,
        page: ObjectId,
        count: i32,
        patch: impl FnOnce(&mut Document) -> Result<()>,
    ) -> Result<Snapshot> {
        if doc.page_iter().filter(|&kid| kid == page).count() != 1 {
            return Err(crate::localized!("La pagina è condivisa da più posizioni nel PDF." => "This page occurs more than once in the PDF.").into());
        }
        crate::font_resources::check_original(&mut doc)?;
        if !can_append(bytes, &doc) {
            patch(&mut doc)?;
            return self.write_structured(doc, count);
        }
        let mut delta = Document::new_from_prev(&doc);
        delta.set_object(page, doc.get_object(page)?.clone());
        drop(doc);
        patch(&mut delta)?;
        self.append_checked(bytes, delta, count)
    }

    /// Transform existing page instructions without changing the original
    /// content streams. Operations that delete or conceal content and edits
    /// inside forms must always keep their complete document path.
    pub(super) fn change_page(
        &self,
        bytes: &[u8],
        number: i32,
        count: i32,
        isolated: bool,
        change: impl FnOnce(&mut Document, ObjectId) -> Result<()>,
    ) -> Result<Snapshot> {
        if let Some((mut part, id)) = isolated
            .then(|| crate::pdf_depth::append::isolated(bytes, number))
            .flatten()
        {
            let last = part.max_id;
            change(&mut part, id)?;
            part.objects.retain(|&key, _| key == id || key.0 > last);
            return self.append_checked(bytes, part, count);
        }
        let mut doc = crate::pdf_index::load(bytes)?;
        let id = page_id(&doc, number)?;
        change(&mut doc, id)?;
        self.write_structured(doc, count)
    }

    pub(super) fn page_bytes(bytes: &[u8], delta: &mut Document) -> Result<Snapshot> {
        // The new cross-reference stream is written unfiltered.
        delta.trailer.remove(b"DecodeParms");
        let mut suffix = Vec::new();
        delta.write_delta(
            bytes,
            delta.reference_table.cross_reference_type,
            &mut suffix,
        )?;
        crate::image_move::snapshot::extend(bytes, &suffix)
    }

    /// I nomi dei campi sono condivisi fra tutte le pagine del documento.
    pub fn unused_field_name(&self, bytes: &[u8], base: &str) -> Result<String> {
        let doc = crate::pdf_index::load(bytes)?;
        let Ok(form) = doc.catalog()?.get(b"AcroForm") else {
            return Ok(base.to_owned());
        };
        let fields = read_list(&doc, doc.dereference(form)?.1.as_dict()?, b"Fields")?;
        let mut used = std::collections::HashSet::new();
        for field in &fields {
            if let Ok(name) = doc.dereference(field)?.1.as_dict()?.get(b"T") {
                used.insert(value(name));
            }
        }
        let mut name = base.to_owned();
        let mut n = 2;
        while used.contains(&name) {
            name = format!("{base} {n}");
            n += 1;
        }
        Ok(name)
    }

    pub fn fields(&self, bytes: &[u8], page: i32) -> Result<Vec<Field>> {
        let doc = crate::pdf_index::load(bytes)?;
        if doc.is_encrypted() {
            return Ok(vec![]);
        }
        fields(&doc, page)
    }
    pub fn page_op(&self, bytes: &[u8], page: i32, op: PageOp) -> Result<Snapshot> {
        // A dictionary-only rotation never regenerates PDFium font tables.
        let mut original = if matches!(op, PageOp::Rotate | PageOp::RotateLeft | PageOp::RotateHalf)
        {
            self.open_for_edit(bytes)?
        } else {
            self.editable(bytes)?
        };
        let n = original.pages().len();
        if !(0..n).contains(&page) {
            return Err("Pagina non valida.".into());
        }
        match op {
            PageOp::Blank => {
                original
                    .pages_mut()
                    .create_page_at_index(PdfPagePaperSize::a4(), page + 1)?;
                return self.checked(original.save_to_bytes()?, n + 1);
            }
            PageOp::Extract => return self.extract_range(bytes, page, page),
            PageOp::Delete => {
                if n < 2 {
                    return Err("Il documento deve conservare almeno una pagina.".into());
                }
                let f = self.fields(bytes, page)?;
                if !f.is_empty() {
                    return Err(
                        "La pagina contiene campi modulo. Eliminazione non supportata.".into(),
                    );
                }
                original.pages().get(page)?.delete()?;
                return self.checked(original.save_to_bytes()?, n - 1);
            }
            _ => {}
        }
        let p = original.pages().get(page)?;
        if matches!(op, PageOp::Rotate | PageOp::RotateLeft | PageOp::RotateHalf) {
            // PDFium resolves /Rotate inherited from a /Pages ancestor.
            // Override it on this leaf only. Never transform the contents,
            // annotation rectangles, shared resources or the parent tree.
            let (size, current) = Self::page_dimensions(&p)?;
            let step = match op {
                PageOp::RotateLeft => 3,
                PageOp::RotateHalf => 2,
                _ => 1,
            };
            let expected = (current + step) % 4;
            let degrees = i64::from(expected) * 90;
            drop(p);
            drop(original);
            let next =
                if let Some((mut delta, capture)) = crate::pdf_depth::append::page(bytes, page) {
                    delta.get_dictionary_mut(capture.id)?.set("Rotate", degrees);
                    self.append_checked(bytes, delta, n)?
                } else {
                    let d = crate::pdf_index::load(bytes)?;
                    let id = page_id(&d, page)?;
                    self.write_page_patch(bytes, d, id, n, |output| {
                        output.get_dictionary_mut(id)?.set("Rotate", degrees);
                        Ok(())
                    })?
                };
            let check = self.open(&next)?;
            let observed = Self::page_dimensions(&check.pages().get(page)?)?;
            let wanted = if step == 2 { size } else { [size[1], size[0]] };
            if observed.1 != expected
                || observed
                    .0
                    .into_iter()
                    .zip(wanted)
                    .any(|(a, b)| (a - b).abs() > 0.01)
            {
                return Err(crate::localized!("Rotazione non verificata. Documento invariato." => "Could not verify the rotation. The document is unchanged.").into());
            }
            drop(check);
            return Ok(next);
        }
        let mut d = crate::pdf_index::load(bytes)?;
        let id = page_id(&d, page)?;
        match op {
            PageOp::Move(_) | PageOp::Reverse => {
                let mut ids: Vec<_> = d.get_pages().values().copied().collect();
                let parent = d.get_dictionary(id)?.get(b"Parent")?.as_reference()?;
                if ids.iter().any(|&kid| {
                    d.get_dictionary(kid)
                        .and_then(|p| p.get(b"Parent"))
                        .and_then(Object::as_reference)
                        .ok()
                        != Some(parent)
                }) {
                    return Err(
                        "Riordino di strutture di pagine annidate non ancora supportato.".into(),
                    );
                }
                if let PageOp::Move(to) = op {
                    if !(0..n).contains(&to) {
                        return Err("Numero pagina fuori intervallo.".into());
                    }
                    ids.remove(page as usize);
                    ids.insert(to as usize, id);
                } else {
                    ids.reverse();
                }
                d.get_dictionary_mut(parent)?.set(
                    "Kids",
                    Object::Array(ids.into_iter().map(Object::Reference).collect()),
                );
            }
            PageOp::Size(w, h) => {
                if !inside([0., 0., w, h]) {
                    return Err("Dimensioni non valide.".into());
                }
                let pg = d.get_dictionary_mut(id)?;
                pg.set("MediaBox", array([0., 0., w, h]));
                pg.set("CropBox", array([0., 0., w, h]));
            }
            PageOp::Crop(rect) => {
                let [l, b, r, t] =
                    crate::visible_box(&p).ok_or("Limiti della pagina non riconosciuti.")?;
                if !inside(rect) || rect[0] < l || rect[1] < b || rect[2] > r || rect[3] > t {
                    return Err("Ritaglio esterno alla pagina.".into());
                }
                d.get_dictionary_mut(id)?.set("CropBox", array(rect));
            }
            PageOp::Restore => {
                let r = p.boundaries().media()?.bounds;
                d.get_dictionary_mut(id)?.set(
                    "CropBox",
                    array([
                        r.left().value,
                        r.bottom().value,
                        r.right().value,
                        r.top().value,
                    ]),
                );
            }
            PageOp::Background(rgb) => {
                let [r, g, b] = rgb.map(|c| c as f32 / 255.);
                let [x, y, right, top] =
                    crate::visible_box(&p).ok_or("Limiti della pagina non riconosciuti.")?;
                let content = format!(
                    "q {r} {g} {b} rg {x} {y} {} {} re f Q\n",
                    right - x,
                    top - y
                );
                let bg = d.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
                let mut refs = vec![Object::Reference(bg)];
                refs.extend(d.get_page_contents(id).into_iter().map(Object::Reference));
                d.get_dictionary_mut(id)?
                    .set("Contents", Object::Array(refs));
            }
            PageOp::Metadata => {
                crate::security::remove_metadata(&mut d)?;
            }
            PageOp::Compress => {
                share_images(&mut d);
                d.prune_objects();
                d.compress();
            }
            _ => unreachable!(),
        }
        self.write_structured(d, n)
    }

    pub fn annotate(
        &self,
        bytes: &[u8],
        page: i32,
        kind: Mark,
        rect: [f32; 4],
        text: &str,
        points: &[[f32; 2]],
    ) -> Result<Snapshot> {
        self.annotate_with_style(bytes, page, (kind, None), rect, text, points)
    }

    /// Evidenziazione libera della scheda Commento, indipendente dalle righe.
    pub fn highlight(
        &self,
        bytes: &[u8],
        page: i32,
        rect: [f32; 4],
        rgb: [u8; 3],
    ) -> Result<Snapshot> {
        self.annotate_with_style(bytes, page, (Mark::Highlight, Some(rgb)), rect, "", &[])
    }

    fn annotate_with_style(
        &self,
        bytes: &[u8],
        page: i32,
        (kind, highlight_rgb): (Mark, Option<[u8; 3]>),
        rect: [f32; 4],
        text: &str,
        points: &[[f32; 2]],
    ) -> Result<Snapshot> {
        let orig = self.structural_source(bytes)?;
        let local = matches!(
            kind,
            Mark::Note
                | Mark::Highlight
                | Mark::Strike
                | Mark::Underline
                | Mark::Line
                | Mark::Circle
                | Mark::Ink
                | Mark::FreeText
                | Mark::Stamp
        )
        .then(|| crate::pdf_depth::append::mark_page(bytes, page))
        .flatten();
        let incremental = local.is_some();
        let (mut d, id) = if let Some(local) = local {
            local
        } else {
            let d = crate::pdf_index::load(bytes)?;
            let id = page_id(&d, page)?;
            (d, id)
        };
        let [l, b, r, t] = rect;
        if !inside(rect) {
            return Err("Riquadro non valido.".into());
        }
        let (w, h) = (r - l, t - b);
        let mut item = dictionary! {"Type"=>"Annot","Rect"=>array(rect),"P"=>id,"F"=>4,"C"=>array_rgb([0.95,0.65,0.1])};
        let obj = d.new_object_id();
        if !text.is_empty() {
            item.set("Contents", string(text));
        }
        let subtype = match kind {
            Mark::Note => {
                item.set("Name", "Comment");
                "Text"
            }
            Mark::Highlight | Mark::Strike | Mark::Underline => {
                if highlight_rgb.is_some() {
                    item.set("StudioArea", true);
                }
                line_marks::format_mark(&mut item, kind, rect, highlight_rgb)
            }
            Mark::Line | Mark::Circle | Mark::Ink => {
                item.set("C", array_rgb([0.82, 0.07, 0.14]));
                item.set("BS", dictionary! {"W"=>2,"S"=>"S"});
                if kind == Mark::Circle {
                    "Circle"
                } else {
                    if points.len() < 2 || points.iter().flatten().any(|x| !x.is_finite()) {
                        return Err("Traccia un segmento sulla pagina.".into());
                    }
                    let a = points[0];
                    let z = points[points.len() - 1];
                    if kind == Mark::Line {
                        item.set("L", array([a[0], a[1], z[0], z[1]]));
                        "Line"
                    } else {
                        item.set(
                            "InkList",
                            Object::Array(vec![Object::Array(
                                points.iter().flatten().copied().map(Object::Real).collect(),
                            )]),
                        );
                        "Ink"
                    }
                }
            }
            Mark::Link => {
                let uri = crate::security::external_url(text)?;
                item.set(
                    "A",
                    dictionary! {"S"=>"URI","URI"=>Object::string_literal(uri)},
                );
                item.set("C", array_rgb([0.1, 0.34, 0.8]));
                item.set("Border", vec![0.into(), 0.into(), 1.into()]);
                "Link"
            }
            Mark::FreeText | Mark::Stamp => {
                let ap = field_appearance(&mut d, rect, text)?;
                item.set("AP", dictionary! {"N"=>ap});
                item.set("DA", Object::string_literal("/Helv 12 Tf 0 g"));
                if kind == Mark::Stamp {
                    item.set("Name", "Draft");
                    "Stamp"
                } else {
                    "FreeText"
                }
            }
            Mark::TextField
            | Mark::MultilineField
            | Mark::Check
            | Mark::Button
            | Mark::Combo
            | Mark::List
            | Mark::Radio
            | Mark::SignatureField => {
                let (text, extra) = text.split_once('\n').unwrap_or((text, ""));
                let choices: Vec<_> = extra
                    .split('|')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if matches!(kind, Mark::Combo | Mark::List | Mark::Radio)
                    && !(2..=20).contains(&choices.len())
                {
                    return Err("Indica da 2 a 20 voci separate da |.".into());
                }
                if text.trim().is_empty() {
                    return Err("Assegna un nome al campo.".into());
                }
                let mut form = if let Ok(o) = d.catalog()?.get(b"AcroForm") {
                    d.dereference(o)?.1.as_dict()?.clone()
                } else {
                    Dictionary::new()
                };
                if form.has(b"XFA") {
                    return Err("Modulo XFA non supportato.".into());
                }
                let mut list = read_list(&d, &form, b"Fields")?;
                for field in &list {
                    let f = d.dereference(field)?.1.as_dict()?;
                    if f.get(b"T").ok().map(value).as_deref() == Some(text) {
                        return Err("Nome di campo già usato.".into());
                    }
                }
                item.remove(b"Contents");
                item.set("T", string(text));
                if kind == Mark::SignatureField {
                    item.set("FT", "Sig");
                    item.set("AP", dictionary! {"N"=>field_appearance(&mut d,rect,text)?});
                    let flags = form.get(b"SigFlags").and_then(Object::as_i64).unwrap_or(0);
                    form.set("SigFlags", flags | 1);
                } else if kind == Mark::Button {
                    let uri = crate::security::external_url(extra)?;
                    item.set("FT", "Btn");
                    item.set("Ff", 1 << 16);
                    item.set("MK", dictionary! {"CA"=>string(text)});
                    item.set("AP", dictionary! {"N"=>field_appearance(&mut d,rect,text)?});
                    item.set(
                        "A",
                        dictionary! {"S"=>"URI","URI"=>Object::string_literal(uri)},
                    );
                } else if kind == Mark::Radio {
                    let rh = h / choices.len() as f32;
                    if rh < 10. || w < 48. {
                        return Err("Allarga il riquadro del gruppo di pulsanti.".into());
                    }
                    let mut annots = read_list(&d, d.get_dictionary(id)?, b"Annots")?;
                    let mut kids = Vec::new();
                    for (n, title) in choices.iter().enumerate() {
                        let bottom = t - (n + 1) as f32 * rh;
                        let key = format!("S{}", n + 1);
                        let rr = [l, bottom, r, bottom + rh];
                        let a = field_appearance(&mut d, rr, &format!("(   )  {title}"))?;
                        let z = field_appearance(&mut d, rr, &format!("( x )  {title}"))?;
                        let mut normal = dictionary! {"Off"=>a};
                        normal.set(key.as_bytes(), z);
                        let child=d.add_object(dictionary!{
                            "Type"=>"Annot","Subtype"=>"Widget","P"=>id,"Parent"=>obj,"Rect"=>array(rr),
                            "TU"=>string(title),"StudioOption"=>string(&key),"F"=>4,"AS"=>"Off","AP"=>dictionary!{"N"=>normal}
                        });
                        annots.push(Object::Reference(child));
                        kids.push(Object::Reference(child));
                    }
                    d.get_dictionary_mut(id)?.set("Annots", annots);
                    d.objects.insert(obj,Object::Dictionary(dictionary!{"FT"=>"Btn","T"=>string(text),"Ff"=>1<<15,"V"=>"Off","Kids"=>kids,"StudioRadio"=>true}));
                    list.push(Object::Reference(obj));
                    form.set("Fields", list);
                    let form_id = d.add_object(form);
                    d.catalog_mut()?.set("AcroForm", form_id);
                    return self.write_structured(d, orig.pages().len());
                } else if kind == Mark::Check {
                    item.set("FT", "Btn");
                    item.set("V", "Off");
                    item.set("AS", "Off");
                    let box_cmd = format!("0.25 G 1 w 0 0 {w} {h} re S");
                    let off = appearance(&mut d, w, h, box_cmd.clone());
                    let on = appearance(
                        &mut d,
                        w,
                        h,
                        format!(
                            "{box_cmd} 2 w 2 2 m {} {} l S 2 {} m {} 2 l S",
                            w - 2.,
                            h - 2.,
                            h - 2.,
                            w - 2.
                        ),
                    );
                    item.set("AP", dictionary! {"N"=>dictionary!{"Off"=>off,"Yes"=>on}});
                } else {
                    if kind == Mark::Combo || kind == Mark::List {
                        item.set("FT", "Ch");
                        item.set(
                            "Opt",
                            Object::Array(choices.iter().map(|s| string(s)).collect()),
                        );
                        if kind == Mark::Combo {
                            item.set("Ff", 1 << 17);
                        }
                    } else {
                        item.set("FT", "Tx");
                        if kind == Mark::MultilineField {
                            item.set("Ff", 1 << 12);
                        }
                    }
                    item.set("V", string(""));
                    let font=d.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
                    let get_dict = |dict: &Dictionary, key: &[u8]| -> Result<Dictionary> {
                        if !dict.has(key) {
                            return Ok(Dictionary::new());
                        }
                        Ok(d.dereference(dict.get(key)?)?.1.as_dict()?.clone())
                    };
                    let mut dr = get_dict(&form, b"DR")?;
                    let mut fonts = get_dict(&dr, b"Font")?;
                    fonts.set("StudioHelv", font);
                    dr.set("Font", fonts);
                    form.set("DR", dr);
                    item.set("DA", Object::string_literal("/StudioHelv 12 Tf 0 g"));
                    item.set("AP", dictionary! {"N"=>field_appearance(&mut d,rect,"")?});
                }
                list.push(Object::Reference(obj));
                form.set("Fields", list);
                let form_id = d.add_object(form);
                d.catalog_mut()?.set("AcroForm", form_id);
                "Widget"
            }
        };
        item.set("Subtype", subtype);
        d.objects.insert(obj, Object::Dictionary(item));
        let mut annots = read_list(&d, d.get_dictionary(id)?, b"Annots")?;
        annots.push(Object::Reference(obj));
        d.get_dictionary_mut(id)?.set("Annots", annots);
        if incremental {
            return self.append_checked(bytes, d, orig.pages().len());
        }
        self.write_structured(d, orig.pages().len())
    }
    pub fn fill(
        &self,
        bytes: &[u8],
        page: i32,
        field_id: ObjectId,
        input: &str,
    ) -> Result<Snapshot> {
        let original = self.structural_source(bytes)?;
        let mut d = crate::pdf_index::load(bytes)?;
        let f = fields(&d, page)?
            .into_iter()
            .find(|f| f.id == field_id && f.editable)
            .ok_or("Campo non modificabile.")?;
        form_fields::set_value(&mut d, &f, input)?;
        self.write_structured(d, original.pages().len())
    }
}
fn array_rgb(rgb: [f32; 3]) -> Object {
    Object::Array(rgb.map(Object::Real).into())
}

impl Engine {
    pub fn reset_fields(&self, bytes: &[u8], page: i32) -> Result<Snapshot> {
        let doc = crate::pdf_index::load(bytes)?;
        let mut result: Snapshot = bytes.into();
        let fs = fields(&doc, page)?;
        let mut reset = std::collections::BTreeSet::new();
        for f in fs.iter().filter(|f| f.editable) {
            if !reset.insert(f.owner) {
                continue;
            }
            let mut initial = form_fields::default_value(&doc, f.id)?;
            if f.check && initial == "Off" {
                initial.clear();
            }
            let target = if f.radio.is_some() {
                if initial == "Off" {
                    initial.clear();
                }
                fs.iter()
                    .find(|r| {
                        r.radio
                            .as_ref()
                            .is_some_and(|(owner, key)| *owner == f.owner && *key == initial)
                    })
                    .unwrap_or(f)
            } else {
                f
            };
            result = self.fill(&result, page, target.id, &initial)?;
        }
        Ok(result)
    }
    pub fn export_entries(&self, bytes: &[u8], form: bool) -> Result<String> {
        let original = self.open(bytes)?;
        if !original.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let doc = crate::pdf_index::load(bytes)?;
        let mut out = String::from(crate::localization::tr("Pagina\tNome\tValore\n"));
        let escape = |s: &str| {
            let v = s.replace(['\n', '\r', '\t'], " ");
            if v.trim_start().starts_with(['=', '+', '-', '@']) {
                format!("'{v}")
            } else {
                v
            }
        };
        for (page, id) in doc.get_pages() {
            if form {
                for f in fields(&doc, page as i32 - 1)? {
                    out.push_str(&format!(
                        "{page}\t{}\t{}\n",
                        escape(&f.name),
                        escape(&f.value)
                    ));
                }
            } else {
                for a in doc.get_page_annotations(id)? {
                    let t = a.get(b"Subtype").map(value).unwrap_or_default();
                    if t == "Widget" || t == "Link" {
                        continue;
                    }
                    let text = a.get(b"Contents").map(value).unwrap_or_default();
                    out.push_str(&format!("{page}\t{}\t{}\n", escape(&t), escape(&text)));
                }
            }
        }
        Ok(out)
    }
    pub fn cover(&self, bytes: &[u8], page: i32, r: [f32; 4]) -> Result<Snapshot> {
        let d = self.editable(bytes)?;
        if page < 0 || !inside(r) {
            return Err("Riquadro non valido.".into());
        }
        let mut p = d.pages().get(page)?;
        p.objects_mut().create_path_object_rect(
            PdfRect::new_from_values(r[1], r[0], r[3], r[2]),
            None,
            None,
            Some(PdfColor::new(255, 255, 255, 255)),
        )?;
        p.regenerate_content()?;
        drop(p);
        self.checked(d.save_to_bytes()?, d.pages().len())
    }
    pub fn attach(
        &self,
        bytes: &[u8],
        page: i32,
        name: &str,
        content: Vec<u8>,
    ) -> Result<Snapshot> {
        let orig = self.structural_source(bytes)?;
        let mut d = crate::pdf_index::load(bytes)?;
        let id = page_id(&d, page)?;
        let data = d.add_object(Stream::new(dictionary! {"Type"=>"EmbeddedFile"}, content));
        let file=d.add_object(dictionary!{"Type"=>"Filespec","F"=>Object::string_literal(name),"UF"=>string(name),"EF"=>dictionary!{"F"=>data}});
        let a=d.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"FileAttachment","Rect"=>array([24.,24.,48.,48.]),"P"=>id,"FS"=>file,"Name"=>"Paperclip","Contents"=>string(name)});
        let mut annots = read_list(&d, d.get_dictionary(id)?, b"Annots")?;
        annots.push(Object::Reference(a));
        d.get_dictionary_mut(id)?.set("Annots", annots);
        self.write_structured(d, orig.pages().len())
    }
}

// Riutilizza solo immagini identiche. Il digest limita i confronti, ma sia i
// byte sia tutti i parametri (maschere, spazio colore, filtri) devono coincidere.
// Nessuna ricodifica dei pixel o delle immagini JPEG.
fn share_images(d: &mut Document) {
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    let mut candidates = HashMap::<[u8; 32], ObjectId>::new();
    let mut redirects = HashMap::new();
    for (&id, object) in &d.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        let dict = &stream.dict;
        if !matches!(dict.get(b"Subtype").and_then(Object::as_name), Ok(b"Image"))
            || stream.content.is_empty()
            || dict.has(b"StructParent")
            || dict.has(b"StructParents")
            || dict.has(b"ID")
            || dict.has(b"F")
            || dict.has(b"OC")
        {
            continue;
        }
        let hash = Sha256::digest(&stream.content).into();
        let other = *candidates.entry(hash).or_insert(id);
        if other != id
            && d.objects
                .get(&other)
                .and_then(|o| o.as_stream().ok())
                .is_some_and(|s| s.dict == *dict && s.content == stream.content)
        {
            redirects.insert(id, other);
        }
    }
    if !redirects.is_empty() {
        d.traverse_objects(|object| {
            if let Object::Reference(id) = object {
                if let Some(first) = redirects.get(id) {
                    *id = *first;
                }
            }
        });
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn compressione_riutilizza_immagini_identiche_e_conserva_pixel() -> Result<()> {
    let path = std::env::var_os("PDFIUM_LIB").unwrap();
    let e = Engine::load(Path::new(&path))?;
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 110, |x, y| {
        image::Rgb([(x * y) as u8, x as u8, (y + x) as u8])
    }));
    let base = e.image_document(&image, [460., 360.])?;
    let twice = e.add_image(&base, 0, [55., 120., 215., 230.], &image)?;
    let reduced = e.page_op(&twice, 0, PageOp::Compress)?;
    let count = |bytes: &[u8]| -> Result<usize> {
        Ok(crate::pdf_index::load(bytes)?
            .objects
            .values()
            .filter(|o| {
                o.as_stream().is_ok_and(|s| {
                    matches!(
                        s.dict.get(b"Subtype").and_then(Object::as_name),
                        Ok(b"Image")
                    )
                })
            })
            .count())
    };
    assert!(count(&reduced)? < count(&twice)?);
    assert!(reduced.len() < twice.len());
    assert_eq!(e.images(&reduced, 0)?.len(), 2);
    assert!(e.render_page(&reduced, 0, 800)?.as_raw() == e.render_page(&twice, 0, 800)?.as_raw());
    Ok(())
}

#[test]
fn compressione_non_unisce_spazi_colore_o_identita_diversi() {
    let mut d = Document::new();
    let mut refs = vec![];
    for (name, tag) in [
        ("DeviceRGB", None),
        ("DeviceGray", None),
        ("DeviceRGB", Some(1)),
        ("DeviceRGB", Some(1)),
        ("DeviceRGB", None),
    ] {
        let mut dict = dictionary! {"Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>name};
        if let Some(tag) = tag {
            dict.set("StructParent", tag);
        }
        refs.push(Object::Reference(
            d.add_object(Stream::new(dict, vec![4, 7, 9])),
        ));
    }
    d.trailer.set("Images", Object::Array(refs));
    share_images(&mut d);
    d.prune_objects();
    assert_eq!(d.objects.len(), 4);
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn permanent_page_inherited_rotation_keeps_sibling_annotations_and_crop() -> Result<()> {
    let path = std::env::var_os("PDFIUM_LIB").unwrap();
    let engine = Engine::load(Path::new(&path))?;
    let two = engine.page_op(&engine.blank()?, 0, PageOp::Blank)?;
    let two = engine.insert_text(&two, 0, [80., 600.], "A4", Style::default())?;
    let two = engine.attach(&two, 0, "sample.txt", b"Example".to_vec())?;
    let mut doc = crate::pdf_index::load(&two)?;
    let a = page_id(&doc, 0)?;
    let b = page_id(&doc, 1)?;
    let parent = doc.get_dictionary(a)?.get(b"Parent")?.as_reference()?;
    assert_eq!(
        doc.get_dictionary(b)?.get(b"Parent")?.as_reference()?,
        parent
    );
    for id in [a, b] {
        doc.get_dictionary_mut(id)?.remove(b"Rotate");
    }
    doc.get_dictionary_mut(a)?
        .set("CropBox", array([12., 18., 550., 780.]));
    doc.get_dictionary_mut(parent)?.set("Rotate", 90);
    let source = engine.write_structured(doc, 2)?;
    assert_eq!(engine.page_rotations(&source)?, [1, 1]);
    let turned = engine.page_op(&source, 0, PageOp::RotateLeft)?;
    assert_eq!(engine.page_rotations(&turned)?, [0, 1]);
    assert!(turned.starts_with(&source));
    let before = crate::pdf_index::exact(&source)?;
    let after = crate::pdf_index::exact(&turned)?;
    let mut expected = before.get_dictionary(a)?.clone();
    expected.set("Rotate", 0);
    assert_eq!(after.get_dictionary(a)?, &expected);
    assert_eq!(before.get_dictionary(b)?, after.get_dictionary(b)?);
    assert_eq!(
        before.get_dictionary(parent)?,
        after.get_dictionary(parent)?
    );
    assert_eq!(before.get_page_content(a)?, after.get_page_content(a)?);
    let back = engine.page_op(&turned, 0, PageOp::Rotate)?;
    assert!(engine.render_page(&source, 0, 460)? == engine.render_page(&back, 0, 460)?);
    Ok(())
}
