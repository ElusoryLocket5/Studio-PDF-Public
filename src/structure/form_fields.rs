//! AcroForm: gli attributi possono risiedere sui genitori, l'aspetto sul widget.
//! Aggiorniamo tutti i widget diretti di un campo insieme, anche su pagine diverse.
use super::*;

struct Family<'a> {
    nodes: Vec<(ObjectId, &'a Dictionary)>,
}
impl<'a> Family<'a> {
    fn walk(d: &'a Document, mut id: ObjectId) -> Result<Self> {
        let mut nodes = Vec::new();
        loop {
            if nodes.len() >= 32 || nodes.iter().any(|(seen, _)| *seen == id) {
                return Err("Gerarchia del campo non valida.".into());
            }
            let node = d.get_dictionary(id)?;
            nodes.push((id, node));
            let Ok(parent) = node.get(b"Parent") else {
                break;
            };
            id = parent.as_reference()?;
        }
        Ok(Self { nodes })
    }
    fn get(&self, key: &[u8]) -> Option<&'a Object> {
        self.nodes.iter().find_map(|(_, node)| node.get(key).ok())
    }
    fn owner(&self) -> ObjectId {
        let (id, widget) = self.nodes[0];
        if !widget.has(b"T") && self.nodes.len() > 1 {
            self.nodes[1].0
        } else {
            id
        }
    }
}

pub(super) fn default_value(d: &Document, id: ObjectId) -> Result<String> {
    Ok(Family::walk(d, id)?
        .get(b"DV")
        .map(value)
        .unwrap_or_default())
}

fn active_key(d: &Document, widget: &Dictionary) -> Option<Vec<u8>> {
    let ap = d
        .dereference(widget.get(b"AP").ok()?)
        .ok()?
        .1
        .as_dict()
        .ok()?;
    let normal = d.dereference(ap.get(b"N").ok()?).ok()?.1.as_dict().ok()?;
    let mut keys = normal.iter().filter(|(k, _)| k.as_slice() != b"Off");
    let key = keys.next()?.0;
    (normal.has(b"Off") && keys.next().is_none()).then(|| key.clone())
}

pub(crate) fn fields(d: &Document, page: i32) -> Result<Vec<Field>> {
    let mut list = Vec::new();
    let page = d.get_dictionary(page_id(d, page)?)?;
    let xfa = d
        .catalog()?
        .get(b"AcroForm")
        .ok()
        .and_then(|v| d.dereference(v).ok()?.1.as_dict().ok())
        .is_some_and(|a| a.has(b"XFA"));
    for annotation in read_list(d, page, b"Annots")? {
        let Ok(id) = annotation.as_reference() else {
            continue;
        };
        let Ok(family) = Family::walk(d, id) else {
            continue;
        };
        let widget = family.nodes[0].1;
        if widget.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Widget") {
            continue;
        }
        let Some(rect) = rectangle(widget) else {
            continue;
        };
        let owner = family.owner();
        let kind = family.get(b"FT").map(value).unwrap_or_default();
        let flags = family.get(b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
        let max_len = family
            .get(b"MaxLen")
            .and_then(|o| usize::try_from(o.as_i64().ok()?).ok())
            .filter(|n| *n > 0);
        let multiline = kind == "Tx" && flags & (1 << 12) != 0;
        let check = kind == "Btn" && flags & (1 << 15 | 1 << 16) == 0;
        let choices = if kind == "Ch" {
            let options = family
                .get(b"Opt")
                .and_then(|o| d.dereference(o).ok()?.1.as_array().ok());
            options
                .filter(|a| a.iter().all(|o| o.as_str().is_ok()))
                .map(|a| a.iter().map(value).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let radio = if kind == "Btn" && flags & (1 << 15) != 0 && owner != id {
            active_key(d, widget)
                .and_then(|key| String::from_utf8(key).ok())
                .map(|key| (owner, key))
        } else {
            None
        };
        let enabled = match kind.as_str() {
            "Tx" => flags & (1 << 13 | 1 << 20 | 1 << 24 | 1 << 25) == 0,
            "Ch" => !choices.is_empty() && flags & (1 << 21) == 0,
            "Btn" => check || radio.is_some(),
            _ => false,
        };
        let editable = enabled && flags & 1 == 0 && !xfa && inside(rect);
        let mut name = family.get(b"T").map(value).unwrap_or_default();
        let raw = family.get(b"V").map(value).unwrap_or_default();
        let val = if let Some((_, key)) = &radio {
            let label = widget.get(b"TU").map(value).unwrap_or_else(|_| key.clone());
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
            owner,
            rect,
            check,
            editable,
            ink_signature: false,
            empty_signature: kind == "Sig"
                && flags & 1 == 0
                && inside(rect)
                && !xfa
                && super::signature_fields::independent_blank(widget),
            multiline,
            max_len,
            choices,
            radio,
            name,
            value: val,
        });
    }
    Ok(list)
}

fn widgets(d: &Document, f: &Field) -> Result<Vec<ObjectId>> {
    if f.owner == f.id {
        return Ok(vec![f.id]);
    }
    let kids = read_list(d, d.get_dictionary(f.owner)?, b"Kids")?;
    if kids.is_empty() {
        return Ok(vec![f.id]);
    }
    if kids.len() > 512 {
        return Err("Troppi widget collegati al campo.".into());
    }
    let mut widgets = Vec::new();
    for kid in kids {
        let id = kid.as_reference()?;
        let node = d.get_dictionary(id)?;
        if node.get(b"Subtype")?.as_name()? != b"Widget"
            || node.get(b"Parent")?.as_reference()? != f.owner
            || node.has(b"T")
            || node
                .get(b"Ff")
                .and_then(Object::as_i64)
                .is_ok_and(|flags| flags & 1 != 0)
        {
            return Err("Campo condiviso complesso o di sola lettura.".into());
        }
        widgets.push(id);
    }
    if !widgets.contains(&f.id) {
        return Err("Widget non associato al campo.".into());
    }
    Ok(widgets)
}

pub(super) fn set_value(d: &mut Document, f: &Field, input: &str) -> Result<()> {
    let ids = widgets(d, f)?;
    if f.radio.is_some() || f.check {
        let selected =
            active_key(d, d.get_dictionary(f.id)?).ok_or("Stato della casella assente.")?;
        for id in ids {
            let key = active_key(d, d.get_dictionary(id)?).ok_or("Stato della casella assente.")?;
            let active = if f.radio.is_some() {
                id == f.id
            } else {
                key == selected
            };
            let widget = d.get_dictionary_mut(id)?;
            widget.set(
                "AS",
                Object::Name(if active && !input.is_empty() {
                    key
                } else {
                    b"Off".to_vec()
                }),
            );
            if f.owner != id {
                widget.remove(b"V");
            }
        }
        d.get_dictionary_mut(f.owner)?.set(
            "V",
            Object::Name(if input.is_empty() {
                b"Off".to_vec()
            } else {
                selected
            }),
        );
        return Ok(());
    }
    let input = input.replace("\r\n", "\n").replace('\r', "\n");
    if input.len() > 65536 || f.max_len.is_some_and(|n| input.chars().count() > n) {
        return Err("Testo oltre il limite di lunghezza del campo.".into());
    }
    if !f.choices.is_empty() {
        let dict = d.get_dictionary_mut(f.owner)?;
        dict.remove(b"I");
        if !input.is_empty() {
            let at = f
                .choices
                .iter()
                .position(|v| v == &input)
                .ok_or("Valore non presente fra le opzioni.")?;
            dict.set("I", Object::Array(vec![Object::Integer(at as i64)]));
        }
    }
    for id in ids {
        let rect = rectangle(d.get_dictionary(id)?)
            .filter(|r| inside(*r))
            .ok_or("Dimensione del campo non valida.")?;
        let (w, h) = (rect[2] - rect[0], rect[3] - rect[1]);
        let body = if f.multiline {
            multiline_body(rect, &input)?
        } else {
            field_body(rect, &input)?
        };
        let mut ap = d
            .get_dictionary(id)?
            .get_deref(b"AP", d)
            .and_then(Object::as_dict)
            .cloned()
            .unwrap_or_default();
        let normal = match styled_appearance(d, &ap, w, h, &body) {
            Some(stream) => d.add_object(stream),
            None => appearance(d, w, h, body),
        };
        ap.set("N", normal);
        let widget = d.get_dictionary_mut(id)?;
        if f.owner != id {
            widget.remove(b"V");
            widget.remove(b"I");
        }
        widget.set("AP", ap);
    }
    d.get_dictionary_mut(f.owner)?.set("V", string(&input));
    Ok(())
}

// WinAnsi della risorsa Helvetica già incorporata negli aspetti dei moduli.
fn winansi(ch: char) -> Result<u8> {
    match ch {
        ' '..='~' | '\u{a0}'..='ÿ' => Ok(ch as u8),
        '€' => Ok(128),
        '‘' => Ok(145),
        '’' => Ok(146),
        '“' => Ok(147),
        '”' => Ok(148),
        '–' => Ok(150),
        '—' => Ok(151),
        '…' => Ok(133),
        _ => Err("Il campo supporta testo latino occidentale.".into()),
    }
}

pub(crate) fn hex(text: &str) -> Result<String> {
    use std::fmt::Write;
    let mut encoded = String::new();
    for c in text.chars() {
        write!(encoded, "{:02x}", winansi(c)?)?;
    }
    Ok(encoded)
}

pub(crate) fn lines(text: &str, width: usize) -> Vec<String> {
    let mut output = Vec::new();
    for row in text.split('\n') {
        let mut row = row.chars().collect::<Vec<_>>();
        let mut start = 0;
        while row.len() - start > width {
            let end = start + width;
            let split = row[start..end]
                .iter()
                .rposition(|c| c.is_whitespace())
                .map_or(end, |n| start + n + 1);
            output.push(row[start..split].iter().collect());
            start = split;
        }
        output.push(row.drain(start..).collect());
    }
    output
}

fn multiline_body(rect: [f32; 4], text: &str) -> Result<String> {
    let (w, h) = (rect[2] - rect[0], rect[3] - rect[1]);
    for size in (4..=13).rev() {
        let size = size as f32;
        let columns = ((w - 6.) / size).floor() as usize;
        if columns == 0 {
            continue;
        }
        let wrapped = lines(text, columns);
        if wrapped.len() as f32 * size * 1.2 > h - 4. {
            continue;
        }
        let mut body = format!(
            "q 0 0 {w} {h} re W n 0 g BT /Helv {size} Tf {} TL 3 {} Td ",
            size * 1.2,
            h - 2. - size
        );
        for line in wrapped {
            body.push_str(&format!("<{}> Tj T* ", hex(&line)?));
        }
        body.push_str("ET Q");
        return Ok(body);
    }
    Err("Il testo non entra nel campo. Riduci il testo o allarga il riquadro.".into())
}

// Un aspetto AcroForm può contenere cornice, sfondo e grafica del modulo.
// Se il valore è isolato in /Tx, sostituiamo soltanto il suo blocco di testo.
// L'aspetto e le risorse possono essere condivisi con widget di altri campi.
fn styled_appearance(d: &Document, ap: &Dictionary, w: f32, h: f32, body: &str) -> Option<Stream> {
    let original = ap.get_deref(b"N", d).ok()?.as_stream().ok()?;
    let bounds = original.dict.get_deref(b"BBox", d).ok()?.as_array().ok()?;
    if bounds.len() != 4
        || bounds
            .iter()
            .zip([0., 0., w, h])
            .any(|(x, v)| !x.as_float().is_ok_and(|n| (n - v).abs() < 0.05))
    {
        return None;
    }
    let bytes = crate::image_move::content(original).ok()?;
    let mut existing = crate::pdf_depth::content(&bytes).ok()?;
    let ops = &mut existing.operations;
    let tx = ops.iter().position(|o| {
        o.operator == "BMC" && o.operands.first().and_then(|v| v.as_name().ok()) == Some(b"Tx")
    })?;
    let end = tx + 1 + ops[tx + 1..].iter().position(|o| o.operator == "EMC")?;
    let marked = &ops[tx + 1..end];
    if ops.iter().filter(|o| o.operator == "BT").count() != 1
        || marked
            .iter()
            .any(|o| matches!(o.operator.as_str(), "BMC" | "BDC" | "cm"))
    {
        return None;
    }
    let bt = marked.iter().position(|o| o.operator == "BT")?;
    let et = marked.iter().position(|o| o.operator == "ET")?;
    if et <= bt {
        return None;
    }
    let mut replacement = crate::pdf_depth::content(body.as_bytes()).ok()?.operations;
    let start = replacement.iter().position(|o| o.operator == "BT")?;
    let stop = replacement.iter().position(|o| o.operator == "ET")?;
    let text = replacement.get_mut(start + 1..stop)?;
    let mut resources = original
        .dict
        .get_deref(b"Resources", d)
        .ok()?
        .as_dict()
        .ok()?
        .clone();
    let mut fonts = resources
        .get_deref(b"Font", d)
        .ok()?
        .as_dict()
        .ok()?
        .clone();
    let helvetica = Object::Dictionary(dictionary! {
        "Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"
    });
    let matching = fonts
        .iter()
        .find(|(_, value)| **value == helvetica)
        .map(|(key, _)| key.clone());
    let key = if let Some(key) = matching {
        key
    } else {
        let name = (0..=fonts.len())
            .map(|n| format!("StudioField{n}").into_bytes())
            .find(|key| !fonts.has(key))?;
        fonts.set(name.clone(), helvetica);
        name
    };
    *text
        .iter_mut()
        .find(|o| o.operator == "Tf")?
        .operands
        .first_mut()? = Object::Name(key);
    resources.set("Font", fonts);
    let color = marked[bt + 1..et]
        .iter()
        .find(|o| matches!(o.operator.as_str(), "g" | "rg" | "k"))
        .cloned();
    ops.splice(
        tx + 2 + bt..tx + 1 + et,
        color.into_iter().chain(text.iter().cloned()),
    );
    let mut stream = original.clone();
    stream.dict.set("Resources", resources);
    stream.set_plain_content(existing.encode().ok()?);
    Some(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn styled_widget_keeps_decoration_and_does_not_change_a_shared_appearance() -> Result<()> {
        let mut d = Document::new();
        let body="0.5 0.6 0.7 rg 0 0 210 22 re f 0 G 1 w 0.5 0.5 209 21 re S /Tx BMC q 2 2 206 18 re W n BT /Helv 11 Tf 0 0 1 rg 4 5 Td (Prima) Tj ET Q EMC";
        let normal = appearance(&mut d, 210., 22., body.to_owned());
        let shared = d.add_object(dictionary! {"N"=>normal,"R"=>normal});
        let mut widgets = vec![];
        for (i, y) in [200., 150.].into_iter().enumerate() {
            let id = d.add_object(dictionary! {
                "Type"=>"Annot","Subtype"=>"Widget","FT"=>"Tx","Rect"=>array([30.,y,240.,y+22.]),
                "T"=>string(&format!("Campo {i}")),"V"=>string("Prima"),"AP"=>shared
            });
            widgets.push(Object::Reference(id));
        }
        let pages = d.new_object_id();
        let page =
            d.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Annots"=>widgets.clone()});
        d.objects.insert(
            pages,
            Object::Dictionary(
                dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
            ),
        );
        let root=d.add_object(dictionary!{"Type"=>"Catalog","Pages"=>pages,"AcroForm"=>dictionary!{"Fields"=>widgets}});
        d.trailer.set("Root", root);
        let field = fields(&d, 0)?.remove(0);
        let mut resource_count = None;
        for text in ["Seconda", "Città di prova"] {
            set_value(&mut d, &field, text)?;
            let found = fields(&d, 0)?;
            assert_eq!(found[0].value, text);
            assert_eq!(found[1].value, "Prima");
            assert_eq!(
                d.get_dictionary(found[1].id)?.get(b"AP")?.as_reference()?,
                shared
            );
            assert_eq!(
                d.get_object(normal)?.as_stream()?.get_plain_content()?,
                body.as_bytes()
            );
            let ap = d.get_dictionary(field.id)?.get(b"AP")?.as_dict()?;
            assert_eq!(ap.get(b"R")?.as_reference()?, normal);
            let updated = ap.get_deref(b"N", &d)?.as_stream()?;
            let ops = crate::pdf_depth::content(&updated.get_plain_content()?)?.operations;
            let source = crate::pdf_depth::content(body.as_bytes())?.operations;
            for (a, b) in ops
                .iter()
                .zip(source.iter())
                .take_while(|(_, b)| b.operator != "BT")
            {
                assert_eq!(a.operator, b.operator);
                assert_eq!(a.operands, b.operands);
            }
            assert!(
                ops.iter()
                    .any(|op| op.operator == "rg"
                        && op.operands == vec![0.into(), 0.into(), 1.into()])
            );
            let tj = ops.iter().find(|op| op.operator == "Tj").unwrap();
            assert_eq!(
                tj.operands[0].as_str()?,
                text.chars().map(winansi).collect::<Result<Vec<_>>>()?
            );
            let fonts = updated
                .dict
                .get(b"Resources")?
                .as_dict()?
                .get(b"Font")?
                .as_dict()?;
            let first = *resource_count.get_or_insert(fonts.len());
            assert_eq!(fonts.len(), first);
        }
        Ok(())
    }

    #[test]
    fn inherited_text_updates_owner_and_sibling_appearances_and_honours_flags() -> Result<()> {
        let e = Engine::load(&std::path::PathBuf::from(
            std::env::var_os("PDFIUM_LIB").ok_or("Serve PDFIUM_LIB")?,
        ))?;
        let mut doc = crate::pdf_index::exact(&e.blank()?)?;
        let page = page_id(&doc, 0)?;
        let root = doc.new_object_id();
        let owner = doc.new_object_id();
        let mut kids = Vec::new();
        for y in [160., 300.] {
            let id=doc.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Widget","Rect"=>array([20.,y,370.,y+70.]),"P"=>page,"Parent"=>owner});
            kids.push(Object::Reference(id));
        }
        doc.objects.insert(root,Object::Dictionary(dictionary!{"FT"=>"Tx","MaxLen"=>32,"T"=>string("Anagrafica"),"Ff"=>1<<12,"Kids"=>vec![Object::Reference(owner)]}));
        doc.objects.insert(owner,Object::Dictionary(dictionary!{"T"=>string("Indirizzo"),"Parent"=>root,"V"=>string("Via"),"DV"=>string("Casa"),"Kids"=>kids.clone()}));
        doc.get_dictionary_mut(page)?.set("Annots", kids);
        doc.catalog_mut()?.set(
            "AcroForm",
            dictionary! {"Fields"=>vec![Object::Reference(root)]},
        );
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes)?;
        let f = e.fields(&bytes, 0)?.remove(0);
        assert!(f.multiline && f.editable);
        assert_eq!(f.name, "Indirizzo");
        assert!(e.fill(&bytes, 0, f.id, &"x".repeat(33)).is_err());
        let out = e.fill(&bytes, 0, f.id, "Prima\r\nSeconda")?;
        let result = crate::pdf_index::exact(&out)?;
        let read = e.fields(&out, 0)?;
        assert_eq!(read.len(), 2);
        for widget in read {
            assert_eq!(widget.value, "Prima\nSeconda");
            let dict = result.get_dictionary(widget.id)?;
            assert!(!dict.has(b"V") && dict.has(b"AP"));
        }
        assert_eq!(e.fields(&e.reset_fields(&out, 0)?, 0)?[1].value, "Casa");
        doc.get_dictionary_mut(root)?.set("Ff", 1);
        assert!(fields(&doc, 0)?.iter().all(|f| !f.editable));
        doc.get_dictionary_mut(root)?.set("Parent", owner);
        assert!(fields(&doc, 0)?.is_empty());
        Ok(())
    }
}
