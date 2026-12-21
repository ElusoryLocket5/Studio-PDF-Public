//! I contrassegni di Studio PDF usano flussi separati. Rimuoviamo solo copie integre
//! del nostro flusso, senza cercare corrispondenze nel testo scritto dall'utente.
use super::{Engine, Result, Snapshot};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use pdfium_render::prelude::*;

pub(super) fn resources(d: &Document, id: ObjectId) -> Result<Dictionary> {
    let mut node = d.get_dictionary(id)?;
    for _ in 0..128 {
        if let Ok(r) = node.get(b"Resources") {
            return Ok(d.dereference(r)?.1.as_dict()?.clone());
        }
        let Ok(parent) = node.get(b"Parent") else {
            return Ok(Dictionary::new());
        };
        node = d.dereference(parent)?.1.as_dict()?;
    }
    Err("Albero delle pagine non valido.".into())
}
pub(super) fn resource(
    d: &Document,
    resources: &mut Dictionary,
    category: &str,
    object: ObjectId,
) -> Result<String> {
    let mut table = if let Ok(r) = resources.get(category.as_bytes()) {
        d.dereference(r)?.1.as_dict()?.clone()
    } else {
        Dictionary::new()
    };
    let mut name = format!("Studio{}", object.0);
    while table.has(name.as_bytes()) {
        name.push('x');
    }
    table.set(name.as_bytes(), object);
    resources.set(category.as_bytes(), table);
    Ok(name)
}
pub(super) fn streams(d: &Document, page: ObjectId) -> Result<Vec<Object>> {
    let Ok(value) = d.get_dictionary(page)?.get(b"Contents") else {
        return Ok(vec![]);
    };
    let (id, object) = d.dereference(value)?;
    match object {
        Object::Array(arr) => Ok(arr.clone()),
        Object::Stream(_) => Ok(vec![Object::Reference(
            id.ok_or("Flusso di pagina diretto non supportato.")?,
        )]),
        Object::Null => Ok(vec![]),
        _ => Err("Contenuto della pagina non riconosciuto.".into()),
    }
}
const TYPES: [&str; 3] = ["Footer", "Header", "Watermark"];
impl Engine {
    pub fn decorate(&self, bytes: &[u8], template: &str, position: usize) -> Result<Snapshot> {
        let kind = *TYPES.get(position).ok_or("Contrassegno sconosciuto.")?;
        if template.is_empty() || template.chars().any(|c| c.is_control() || c as u32 > 255) {
            return Err("Usa una riga di testo latino per il contrassegno.".into());
        }
        let original = self.structural_source(bytes)?;
        let pages = original.pages().len();
        let mut d = crate::pdf_index::load(bytes)?;
        let font=d.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
        let opacity =
            (position == 2).then(|| d.add_object(dictionary! {"Type"=>"ExtGState","ca"=>0.35_f32}));
        for (number, id) in d.get_pages() {
            let p = original.pages().get(number as i32 - 1)?;
            let text = template
                .replace("{pagina}", &number.to_string())
                .replace("{totale}", &pages.to_string())
                .replace("{bates}", &format!("{number:06}"));
            let hex: String = text.chars().map(|c| format!("{:02X}", c as u32)).collect();
            let (w, h) = (p.width().value, p.height().value);
            let area = p
                .boundaries()
                .crop()
                .or_else(|_| p.boundaries().media())?
                .bounds;
            let (l, b, r, t) = (
                area.left().value,
                area.bottom().value,
                area.right().value,
                area.top().value,
            );
            let matrix = match p.rotation()? {
                PdfPageRenderRotation::None => format!("1 0 0 1 {l} {b}"),
                PdfPageRenderRotation::Degrees90 => format!("0 1 -1 0 {r} {b}"),
                PdfPageRenderRotation::Degrees180 => format!("-1 0 0 -1 {r} {t}"),
                PdfPageRenderRotation::Degrees270 => format!("0 -1 1 0 {l} {t}"),
            };
            let (x, y, size) = match position {
                1 => (30., h - 32., 12),
                2 => (w * 0.2, h * 0.5, 36),
                _ => (30., 22., 11),
            };
            let mut res = resources(&d, id)?;
            let name = resource(&d, &mut res, "Font", font)?;
            let color = if let Some(op) = opacity {
                format!(
                    "/{} gs 0.43 0.48 0.53 rg",
                    resource(&d, &mut res, "ExtGState", op)?
                )
            } else {
                "0 g".to_string()
            };
            let content = format!(
                "\nq {matrix} cm {color} BT /{name} {size} Tf {x} {y} Td <{hex}> Tj ET Q\n"
            )
            .into_bytes();
            let dict = dictionary! {"StudioMark"=>kind,"StudioOriginal"=>Object::string_literal(content.clone())};
            let mut entries = streams(&d, id)?;
            let mark = d.add_object(Stream::new(dict, content));
            entries.push(Object::Reference(mark));
            let page = d.get_dictionary_mut(id)?;
            page.set("Contents", entries);
            page.set("Resources", res);
        }
        self.write_structured(d, pages)
    }

    pub fn remove_marks(&self, bytes: &[u8], category: Option<usize>) -> Result<Snapshot> {
        let original = self.structural_source(bytes)?;
        let mut d = crate::pdf_index::load(bytes)?;
        let mut count = 0;
        for id in d.get_pages().into_values() {
            let mut entries = streams(&d, id)?;
            let before = entries.len();
            entries.retain(|entry| {
                let Ok((_, Object::Stream(s))) = d.dereference(entry) else {
                    return true;
                };
                let Ok(tag) = s.dict.get(b"StudioMark").and_then(Object::as_name) else {
                    return true;
                };
                if !TYPES
                    .iter()
                    .enumerate()
                    .any(|(i, k)| category.is_none_or(|n| i == n) && k.as_bytes() == tag)
                {
                    return true;
                }
                let Ok(expected) = s.dict.get(b"StudioOriginal").and_then(Object::as_str) else {
                    return true;
                };
                s.content != expected
                    && !s
                        .decompressed_content()
                        .is_ok_and(|content| content == expected)
            });
            if before != entries.len() {
                count += before - entries.len();
                d.get_dictionary_mut(id)?.set("Contents", entries);
            }
        }
        if count == 0 {
            return Err(
                "Nessun contrassegno di Studio PDF riconoscibile per questa categoria.".into(),
            );
        }
        d.prune_objects();
        self.write_structured(d, original.pages().len())
    }
}
