//! Strutture PDF non appiattite. Modifichiamo copia e dizionari, poi riapriamo con PDFium.
use super::*;
pub(crate) mod line_marks;
use crate::operations::inside;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

fn array(r: [f32; 4]) -> Object {
    Object::Array(r.map(Object::Real).into())
}
fn string(s: &str) -> Object {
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
fn page_id(d: &Document, index: i32) -> Result<ObjectId> {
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
fn appearance(d: &mut Document, w: f32, h: f32, content: String) -> ObjectId {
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
    let w = rect[2] - rect[0];
    let h = rect[3] - rect[1];
    if text.chars().any(|c| c as u32 > 255 || c.is_control()) {
        return Err("Il campo accetta una riga di testo latino.".into());
    }
    let hex: String = text.chars().map(|c| format!("{:02x}", c as u32)).collect();
    let size = (h * 0.56)
        .min(14.)
        .min((w - 6.) / (text.chars().count().max(1) as f32 * 0.58))
        .max(4.);
    Ok(appearance(d,w,h,format!("q 1 g 0 0 {w} {h} re f 0.4 0.5 0.65 RG 1 w 0 0 {w} {h} re S 0 g BT /Helv {size} Tf 3 {} Td <{hex}> Tj ET Q",(h-size)*0.5+1.)))
}
fn fields(d: &Document, page: i32) -> Result<Vec<Field>> {
    let mut list = vec![];
    let page = d.get_dictionary(page_id(d, page)?)?;
    for a in read_list(d, page, b"Annots")? {
        let Ok(id) = a.as_reference() else { continue };
        let dict = d.get_dictionary(id)?;
        if dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Widget") {
            continue;
        }
        let Some(rect) = rectangle(dict) else {
            continue;
        };
        let parent = dict
            .get(b"Parent")
            .ok()
            .and_then(|o| d.dereference(o).ok()?.1.as_dict().ok())
            .unwrap_or(dict);
        let property = |key: &[u8]| dict.get(key).or_else(|_| parent.get(key)).ok();
        let kind = property(b"FT").map(value).unwrap_or_default();
        let flags = property(b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
        let check = kind == "Btn" && flags & (1 << 15 | 1 << 16) == 0;

        let choices = if kind == "Ch" {
            read_list(d, dict, b"Opt")?
                .iter()
                .map(value)
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            vec![]
        };
        let radio = if kind == "Btn" && flags & (1 << 15) != 0 && parent.has(b"StudioRadio") {
            Some((
                dict.get(b"Parent")?.as_reference()?,
                value(dict.get(b"StudioOption")?),
            ))
        } else {
            None
        };
        let editable = ((!dict.has(b"Parent") && (kind == "Tx" || check || !choices.is_empty()))
            || radio.is_some())
            && flags & (1 | 1 << 12 | 1 << 13 | 1 << 24) == 0;
        let raw = property(b"V").map(value).unwrap_or_default();
        let mut name = property(b"T").map(value).unwrap_or_default();
        let val = if let Some((_, key)) = &radio {
            let label = dict.get(b"TU").map(value).unwrap_or_default();
            name = format!("{name} / {label}");
            if key == &raw {
                label
            } else {
                String::new()
            }
        } else if check && raw == "Off" {
            String::new()
        } else {
            raw
        };
        list.push(Field {
            id,
            rect,
            check,
            editable,
            choices,
            radio,
            name,
            value: val,
        });
    }
    Ok(list)
}

impl Engine {
    pub(super) fn write_structured(&self, mut d: Document, count: i32) -> Result<Snapshot> {
        let mut data = vec![];
        d.save_to(&mut data)?;
        self.checked(data, count)
    }
    pub fn fields(&self, bytes: &[u8], page: i32) -> Result<Vec<Field>> {
        let doc = Document::load_mem(bytes)?;
        if doc.is_encrypted() {
            return Ok(vec![]);
        }
        fields(&doc, page)
    }
    pub fn page_op(&self, bytes: &[u8], page: i32, op: PageOp) -> Result<Snapshot> {
        let mut original = self.editable(bytes)?;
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
        let mut d = Document::load_mem(bytes)?;
        let id = page_id(&d, page)?;
        let p = original.pages().get(page)?;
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
            PageOp::Rotate => {
                let rot = match p.rotation()? {
                    PdfPageRenderRotation::None => 90,
                    PdfPageRenderRotation::Degrees90 => 180,
                    PdfPageRenderRotation::Degrees180 => 270,
                    _ => 0,
                };
                d.get_dictionary_mut(id)?.set("Rotate", rot);
            }
            PageOp::Crop(rect) => {
                if !inside(rect)
                    || rect[0] < 0.
                    || rect[1] < 0.
                    || rect[2] > p.width().value
                    || rect[3] > p.height().value
                {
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
                let content = format!(
                    "q {r} {g} {b} rg 0 0 {} {} re f Q\n",
                    p.width().value,
                    p.height().value
                );
                let bg = d.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
                let mut refs = vec![Object::Reference(bg)];
                refs.extend(d.get_page_contents(id).into_iter().map(Object::Reference));
                d.get_dictionary_mut(id)?
                    .set("Contents", Object::Array(refs));
            }
            PageOp::Metadata => {
                d.trailer.remove(b"Info");
                d.catalog_mut()?.remove(b"Metadata");
                d.prune_objects();
            }
            PageOp::Compress => {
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
        let orig = self.editable(bytes)?;
        let mut d = Document::load_mem(bytes)?;
        let id = page_id(&d, page)?;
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
                line_marks::format_mark(&mut item, kind, rect)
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
                if !(text.starts_with("https://") || text.starts_with("http://"))
                    || text.chars().any(char::is_whitespace)
                {
                    return Err("Inserisci un indirizzo http o https completo.".into());
                }
                item.set(
                    "A",
                    dictionary! {"S"=>"URI","URI"=>Object::string_literal(text)},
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
                    item.set(
                        "AP",
                        dictionary! {"N"=>field_appearance(&mut d,rect,"Firma")?},
                    );
                    let flags = form.get(b"SigFlags").and_then(Object::as_i64).unwrap_or(0);
                    form.set("SigFlags", flags | 1);
                } else if kind == Mark::Button {
                    if !extra
                        .strip_prefix("https://")
                        .is_some_and(|s| !s.is_empty() && !s.starts_with('/'))
                        || extra.chars().any(char::is_whitespace)
                    {
                        return Err("Per il pulsante indica un indirizzo HTTPS valido.".into());
                    }
                    item.set("FT", "Btn");
                    item.set("Ff", 1 << 16);
                    item.set("MK", dictionary! {"CA"=>string(text)});
                    item.set("AP", dictionary! {"N"=>field_appearance(&mut d,rect,text)?});
                    item.set(
                        "A",
                        dictionary! {"S"=>"URI","URI"=>Object::string_literal(extra)},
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
        self.write_structured(d, orig.pages().len())
    }
    pub fn fill(
        &self,
        bytes: &[u8],
        page: i32,
        field_id: ObjectId,
        input: &str,
    ) -> Result<Snapshot> {
        let original = self.editable(bytes)?;
        let mut d = Document::load_mem(bytes)?;
        let f = fields(&d, page)?
            .into_iter()
            .find(|f| f.id == field_id && f.editable)
            .ok_or("Campo non modificabile.")?;
        if let Some((parent, key)) = &f.radio {
            let kids = read_list(&d, d.get_dictionary(*parent)?, b"Kids")?;
            for kid in kids {
                let id = kid.as_reference()?;
                let state = if f.id == id && !input.is_empty() {
                    key.as_str()
                } else {
                    "Off"
                };
                d.get_dictionary_mut(id)?.set("AS", state);
            }
            d.get_dictionary_mut(*parent)?.set(
                "V",
                if input.is_empty() {
                    "Off"
                } else {
                    key.as_str()
                },
            );
        } else if f.check {
            let yes = {
                let ap = d.get_dictionary(f.id)?.get(b"AP")?;
                let normal = d.dereference(ap)?.1.as_dict()?.get(b"N")?;
                let names = d.dereference(normal)?.1.as_dict()?;
                names
                    .iter()
                    .find(|(k, _)| k.as_slice() != b"Off")
                    .map(|(k, _)| k.clone())
                    .ok_or("Stato della casella assente.")?
            };
            let state = if input.is_empty() {
                b"Off".to_vec()
            } else {
                yes
            };
            let dict = d.get_dictionary_mut(f.id)?;
            dict.set("AS", Object::Name(state.clone()));
            dict.set("V", Object::Name(state));
        } else {
            if !f.choices.is_empty() {
                let dict = d.get_dictionary_mut(f.id)?;
                if input.is_empty() {
                    dict.remove(b"I");
                } else {
                    let pos = f
                        .choices
                        .iter()
                        .position(|v| v == input)
                        .ok_or("Valore non presente fra le opzioni.")?;
                    dict.set("I", Object::Array(vec![Object::Integer(pos as i64)]));
                }
            }
            let ap = field_appearance(&mut d, f.rect, input)?;
            let dict = d.get_dictionary_mut(f.id)?;
            dict.set("V", string(input));
            dict.set("AP", dictionary! {"N"=>ap});
        }
        self.write_structured(d, original.pages().len())
    }
}
fn array_rgb(rgb: [f32; 3]) -> Object {
    Object::Array(rgb.map(Object::Real).into())
}

impl Engine {
    pub fn reset_fields(&self, bytes: &[u8], page: i32) -> Result<Snapshot> {
        let doc = Document::load_mem(bytes)?;
        let mut result: Snapshot = bytes.into();
        let fs = fields(&doc, page)?;
        for f in fs.into_iter().filter(|f| f.editable) {
            let mut initial = doc
                .get_dictionary(f.id)?
                .get(b"DV")
                .map(value)
                .unwrap_or_default();
            if f.check && initial == "Off" {
                initial.clear();
            }
            result = self.fill(&result, page, f.id, &initial)?;
        }
        Ok(result)
    }
    pub fn export_entries(&self, bytes: &[u8], form: bool) -> Result<String> {
        let original = self.open(bytes)?;
        if !original.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let doc = Document::load_mem(bytes)?;
        let mut out = String::from("Pagina\tNome\tValore\n");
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
        let orig = self.editable(bytes)?;
        let mut d = Document::load_mem(bytes)?;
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
