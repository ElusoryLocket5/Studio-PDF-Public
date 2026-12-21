//! Risposte e stati di revisione come annotazioni PDF Text con /IRT.
//! Risposte e stati aggiungono eventi. Solo Modifica annotazione riscrive il singolo originale.
use super::tsv_cell;
use crate::{Engine, Result, Snapshot};
use lopdf::{decode_text_string, dictionary, text_string, Dictionary, Document, Object, ObjectId};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewState {
    #[default]
    Open,
    Accepted,
    Rejected,
    Completed,
    Cancelled,
}
impl ReviewState {
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::Accepted,
        Self::Rejected,
        Self::Completed,
        Self::Cancelled,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => crate::localization::tr("Da rivedere"),
            Self::Accepted => crate::localization::tr("Accettato"),
            Self::Rejected => crate::localization::tr("Rifiutato"),
            Self::Completed => crate::localization::tr("Completato"),
            Self::Cancelled => crate::localization::tr("Annullato"),
        }
    }
    fn pdf(self) -> &'static str {
        match self {
            Self::Open => "None",
            Self::Accepted => "Accepted",
            Self::Rejected => "Rejected",
            Self::Completed => "Completed",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Debug)]
pub struct ReviewEvent {
    pub author: String,
    pub message: String,
    pub state: Option<ReviewState>,
}

#[derive(Debug)]
pub struct Thread {
    pub id: ObjectId,
    pub page: i32,
    pub kind: &'static str,
    pub author: String,
    pub text: String,
    pub state: ReviewState,
    pub events: Vec<ReviewEvent>,
    pub editable: bool,
    /// Rect PDF [sinistra, basso, destra, alto] per note e testo libero modificabili.
    pub bounds: Option<[f32; 4]>,
}

fn annotation_type(dict: &Dictionary) -> Option<&'static str> {
    Some(match dict.get(b"Subtype").ok()?.as_name().ok()? {
        b"Text" => crate::localization::tr("Nota"),
        b"FreeText" => crate::localization::tr("Testo libero"),
        b"Highlight" => crate::localization::tr("Evidenziato"),
        b"Underline" => crate::localization::tr("Sottolineato"),
        b"StrikeOut" => crate::localization::tr("Barrato"),
        b"Squiggly" => crate::localization::tr("Ondulato"),
        b"Ink" => crate::localization::tr("Disegno"),
        b"Stamp" => crate::localization::tr("Timbro"),
        b"Circle" => crate::localization::tr("Ellisse"),
        b"Square" => crate::localization::tr("Rettangolo"),
        b"Line" => crate::localization::tr("Linea"),
        b"Polygon" => crate::localization::tr("Poligono"),
        b"PolyLine" => crate::localization::tr("Polilinea"),
        b"Caret" => crate::localization::tr("Inserimento"),
        _ => return None,
    })
}

fn flags(dict: &Dictionary) -> i64 {
    dict.get(b"F").and_then(Object::as_i64).unwrap_or(0)
}

fn text(doc: &Document, d: &Dictionary, key: &[u8]) -> String {
    let Some(value) = d
        .get(key)
        .ok()
        .and_then(|v| doc.dereference(v).ok().map(|(_, v)| v))
    else {
        return String::new();
    };
    match value {
        Object::Name(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        Object::String(s, _) if s.len() > 128 * 1024 => {
            crate::localization::tr("[… testo eccessivamente lungo …]").to_owned()
        }
        _ => decode_text_string(value).unwrap_or_default(),
    }
}

fn state(doc: &Document, dict: &Dictionary) -> Option<ReviewState> {
    let value = text(doc, dict, b"State");
    if text(doc, dict, b"StateModel") != "Review" {
        return None;
    }
    ReviewState::ALL.into_iter().find(|s| s.pdf() == value)
}

fn annotations(doc: &Document, page: ObjectId) -> Result<&Vec<Object>> {
    let annots = doc.get_dictionary(page)?.get(b"Annots")?;
    Ok(doc.dereference(annots)?.1.as_array()?)
}

fn parent_id(dict: &Dictionary) -> Option<ObjectId> {
    dict.get(b"IRT").ok()?.as_reference().ok()
}

fn threaded(doc: &Document, can_change: bool) -> Result<Vec<Thread>> {
    let mut result = Vec::new();
    let mut links = BTreeMap::new();
    let mut roots = BTreeMap::new();
    let mut events = Vec::new();
    let mut memory = 0;
    for (number, page) in doc.get_pages() {
        if !doc.get_dictionary(page)?.has(b"Annots") {
            continue;
        }
        for annotation in annotations(doc, page)? {
            let Ok(id) = annotation.as_reference() else {
                continue;
            };
            let Ok(dict) = doc.get_dictionary(id) else {
                continue;
            };
            let Some(kind) = annotation_type(dict) else {
                continue;
            };
            let review = state(doc, dict);
            let f = flags(dict);
            // Uno stato di revisione è normalmente invisibile. Non rivelare
            // invece il testo di annotazioni nascoste o contrassegnate NoView.
            let hidden = f & (1 | 2 | 32) != 0;
            if hidden && (review.is_none() || parent_id(dict).is_none()) {
                continue;
            }
            if result.len() + events.len() >= 10_000 {
                return Err("Troppi commenti per la revisione locale.".into());
            }
            let author = text(doc, dict, b"T");
            let body = if hidden {
                String::new()
            } else {
                text(doc, dict, b"Contents")
            };
            memory += author.len() + body.len();
            if memory > 8 * 1024 * 1024 {
                return Err("Testo dei commenti oltre il limite di 8 MiB.".into());
            }
            if let Some(parent) = parent_id(dict) {
                if dict
                    .get(b"RT")
                    .and_then(Object::as_name)
                    .is_ok_and(|t| t == b"Group")
                {
                    continue;
                }
                links.insert(id, parent);
                events.push((
                    parent,
                    ReviewEvent {
                        author,
                        message: body,
                        state: review,
                    },
                ));
            } else if let std::collections::btree_map::Entry::Vacant(slot) = roots.entry(id) {
                slot.insert(result.len());
                result.push(Thread {
                    id,
                    page: number as i32 - 1,
                    kind,
                    author,
                    text: body,
                    state: review.unwrap_or_default(),
                    events: Vec::new(),
                    bounds: if can_change && f & (64 | 128 | 512) == 0 {
                        editable_rect(doc, dict)
                    } else {
                        None
                    },
                    editable: can_change && f & (64 | 128 | 512) == 0 && dict.has(b"Rect"),
                });
            }
        }
    }
    for (mut parent, event) in events {
        for _ in 0..32 {
            if let Some(&index) = roots.get(&parent) {
                let thread = &mut result[index];
                if let Some(status) = event.state {
                    thread.state = status;
                }
                thread.events.push(event);
                break;
            }
            let Some(&next) = links.get(&parent) else {
                break;
            };
            parent = next;
        }
    }
    Ok(result)
}

impl Engine {
    pub fn review_threads(&self, bytes: &[u8]) -> Result<Vec<Thread>> {
        self.check_extraction(bytes)?;
        let doc = crate::pdf_index::load(bytes)?;
        if doc.is_encrypted() {
            return Err("Per la revisione serve una copia non cifrata.".into());
        }
        threaded(&doc, self.allows_replacement(bytes)?)
    }

    pub fn review_comment(
        &self,
        bytes: &[u8],
        id: ObjectId,
        author: &str,
        message: &str,
        status: ReviewState,
    ) -> Result<Snapshot> {
        self.check_extraction(bytes)?;
        let count = self.structural_source(bytes)?.pages().len();
        let mut doc = crate::pdf_index::load(bytes)?;
        let author = author.trim();
        let message = message.trim();
        if author.chars().count() > 80
            || author.chars().any(char::is_control)
            || message.chars().count() > 4000
            || message
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(
                "Usa un nome di massimo 80 caratteri e una risposta di massimo 4.000 caratteri."
                    .into(),
            );
        }
        let author = if author.is_empty() {
            "Revisore"
        } else {
            author
        };
        let root = threaded(&doc, true)?
            .into_iter()
            .find(|t| t.id == id && t.editable)
            .ok_or("Commento assente o bloccato.")?;
        if message.is_empty() && root.state == status {
            return Err("Scrivi una risposta o cambia lo stato.".into());
        }
        let page = *doc
            .get_pages()
            .get(&(root.page as u32 + 1))
            .ok_or("Pagina assente.")?;
        let mut list = annotations(&doc, page)?.clone();
        let rect = doc.get_dictionary(id)?.get(b"Rect")?;
        let rect = doc.dereference(rect)?.1.as_array()?;
        if rect.len() != 4 {
            return Err("Riquadro del commento non valido.".into());
        }
        let left = rect[0].as_float()?;
        let top = rect[3].as_float()?;
        if !left.is_finite() || !top.is_finite() {
            return Err("Riquadro del commento non valido.".into());
        }
        let bounds = [left, top - 18., left + 18., top]
            .map(Object::Real)
            .to_vec();
        let mut append = |body: &str, state: Option<ReviewState>| {
            let child = doc.new_object_id();
            let mut annotation = dictionary! {
                "Type"=>"Annot", "Subtype"=>"Text", "P"=>page, "Name"=>"Comment",
                "IRT"=>id,"RT"=>"R","Rect"=>bounds.clone(),"T"=>text_string(author),
                "NM"=>text_string(&format!("StudioPDF-{}-{}",child.0,child.1)),
                "Contents"=>text_string(body),"F"=>0
            };
            if let Some(value) = state {
                annotation.set("StateModel", text_string("Review"));
                annotation.set("State", text_string(value.pdf()));
                annotation.set("F", 2 | 32);
            }
            doc.objects.insert(child, Object::Dictionary(annotation));
            list.push(Object::Reference(child));
        };
        if !message.is_empty() {
            append(message, None);
        }
        if root.state != status {
            append("", Some(status));
        }
        doc.get_dictionary_mut(page)?.set("Annots", list);
        let saved = self.write_structured(doc, count)?;
        let after = self
            .review_threads(&saved)?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or("Commento non riletto.")?;
        if after.state != status
            || after.events.len()
                != root.events.len()
                    + usize::from(!message.is_empty())
                    + usize::from(root.state != status)
        {
            return Err("La risposta non è stata riletta correttamente.".into());
        }
        Ok(saved)
    }
}

pub fn review_tsv(threads: &[Thread]) -> String {
    let mut data = crate::localization::tr("Discussione\tPagina\tTipo\tAutore\tStato\tContenuto\n")
        .to_string();
    for (i, t) in threads.iter().enumerate() {
        let mut row = |kind: &str, author: &str, state: &str, text: &str| {
            data.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                i + 1,
                t.page + 1,
                kind,
                tsv_cell(author),
                state,
                tsv_cell(text)
            ));
        };
        row(t.kind, &t.author, t.state.label(), &t.text);
        for event in &t.events {
            row(
                if event.state.is_some() {
                    crate::localization::tr("Stato")
                } else {
                    crate::localization::tr("Risposta")
                },
                &event.author,
                event.state.map_or("", ReviewState::label),
                &event.message,
            );
        }
    }
    data
}

fn editable_rect(doc: &Document, d: &Dictionary) -> Option<[f32; 4]> {
    if !matches!(
        d.get(b"Subtype").ok()?.as_name().ok()?,
        b"Text" | b"FreeText"
    ) || d.has(b"CL")
    {
        return None;
    }
    let raw = doc
        .dereference(d.get(b"Rect").ok()?)
        .ok()?
        .1
        .as_array()
        .ok()?;
    let [l, b, r, t] = raw.as_slice() else {
        return None;
    };
    let rect = [
        l.as_float().ok()?,
        b.as_float().ok()?,
        r.as_float().ok()?,
        t.as_float().ok()?,
    ];
    crate::operations::inside(rect).then_some(rect)
}

fn note_appearance(doc: &mut Document, ann: &Dictionary, w: f32, h: f32) -> ObjectId {
    let rgb = ann
        .get(b"C")
        .and_then(Object::as_array)
        .ok()
        .and_then(|a| {
            let [r, g, b] = a.as_slice() else { return None };
            Some([r.as_float().ok()?, g.as_float().ok()?, b.as_float().ok()?])
        })
        .unwrap_or([1., 0.84, 0.12]);
    let [r, g, b] = rgb.map(|c| c.clamp(0., 1.));
    let body=format!("q {w} 0 0 {h} 0 0 cm {r} {g} {b} rg 0.18 G 0.04 w 0.05 0.05 m 0.95 0.05 l 0.95 0.69 l 0.69 0.95 l 0.05 0.95 l h B 1 g 0.69 0.95 m 0.69 0.69 l 0.95 0.69 l h B 0.20 0.56 m 0.80 0.56 l 0.20 0.4 m 0.80 0.4 l 0.20 0.24 m 0.62 0.24 l S Q");
    crate::structure::appearance(doc, w, h, body)
}

fn free_text_appearance(
    doc: &mut Document,
    ann: &mut Dictionary,
    w: f32,
    h: f32,
    body: &str,
) -> Result<ObjectId> {
    use crate::structure::form_fields::{hex, lines};
    // Keep size and ink from /DA, but never execute arbitrary PDF instructions from it.
    let mut desired = 12.;
    let mut ink = String::from("0 g");
    let da = text(doc, ann, b"DA");
    if let Ok(content) = crate::pdf_depth::content(da.as_bytes()) {
        for op in content.operations {
            match op.operator.as_str() {
                "Tf" if op.operands.len() == 2 => {
                    if let Some(n) = op.operands[1]
                        .as_float()
                        .ok()
                        .filter(|n| n.is_finite() && *n > 0.)
                    {
                        desired = n.clamp(4., 144.);
                    }
                }
                "g" | "rg" | "k" => {
                    let n = match op.operator.as_str() {
                        "rg" => 3,
                        "k" => 4,
                        _ => 1,
                    };
                    if let Some(col) = op
                        .operands
                        .iter()
                        .map(Object::as_float)
                        .collect::<std::result::Result<Vec<_>, _>>()
                        .ok()
                        .filter(|col| col.len() == n && col.iter().all(|n| (0.0..=1.0).contains(n)))
                    {
                        ink =
                            col.iter().map(|n| format!("{n} ")).collect::<String>() + &op.operator;
                    }
                }
                _ => {}
            }
        }
    }
    let body = body
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\t', "    ");
    let mut size = desired;
    while size >= 4. {
        let cols = ((w - 6.) / size).floor() as usize;
        if cols > 0 {
            let rows = lines(&body, cols);
            if rows.len() as f32 * size * 1.2 <= h - 4. {
                let mut stream = format!(
                    "q 0 0 {w} {h} re W n {ink} BT /Helv {size} Tf {} TL 3 {} Td ",
                    size * 1.2,
                    h - 2. - size
                );
                for line in rows {
                    stream.push_str(&format!("<{}> Tj T* ", hex(&line)?));
                }
                stream.push_str("ET Q");
                ann.set(
                    "DA",
                    Object::string_literal(format!("/Helv {size} Tf {ink}")),
                );
                return Ok(crate::structure::appearance(doc, w, h, stream));
            }
        }
        size -= 1.;
    }
    Err("Il testo non entra nell’annotazione. Aumenta la larghezza o l’altezza.".into())
}

impl Engine {
    /// Update the selected root, without touching shared appearance streams,
    /// page content, /Annots order, unrelated annotations or review events.
    pub fn edit_annotation(
        &self,
        bytes: &[u8],
        id: ObjectId,
        body: &str,
        rect: [f32; 4],
    ) -> Result<Snapshot> {
        self.check_extraction(bytes)?;
        let pdf = self.structural_source(bytes)?;
        let count = pdf.pages().len();
        let mut doc = crate::pdf_index::load(bytes)?;
        let root = threaded(&doc, true)?
            .into_iter()
            .find(|t| t.id == id && t.editable)
            .ok_or("Annotazione assente o bloccata.")?;
        let original = root
            .bounds
            .ok_or("Questo tipo di annotazione non è modificabile.")?;
        let [l, b, r, t] = rect;
        let bounds = pdf.pages().get(root.page)?.boundaries().bounding()?.bounds;
        if !crate::operations::inside(rect)
            || r - l < 1.
            || t - b < 1.
            || l < bounds.left().value - 0.01
            || b < bounds.bottom().value - 0.01
            || r > bounds.right().value + 0.01
            || t > bounds.top().value + 0.01
        {
            return Err(
                "Indica dimensioni positive e mantieni l’annotazione entro la pagina.".into(),
            );
        }
        drop(pdf);
        if body.chars().count() > 4000
            || body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err("Usa al massimo 4.000 caratteri e solo testo leggibile.".into());
        }
        let mut found = 0;
        for page in doc.get_pages().values() {
            if doc.get_dictionary(*page)?.has(b"Annots") {
                found += annotations(&doc, *page)?
                    .iter()
                    .filter(|a| a.as_reference().ok() == Some(id))
                    .count();
            }
        }
        if found != 1 {
            return Err("L’annotazione è condivisa tra più posizioni.".into());
        }
        let mut ann = doc.get_dictionary(id)?.clone();
        let changed = body != root.text;
        if !changed && original == rect {
            return Err("Nessuna modifica all’annotazione.".into());
        }
        if changed {
            ann.set("Contents", text_string(body));
            ann.remove(b"RC");
        }
        let free = ann.get(b"Subtype")?.as_name()? == b"FreeText";
        let has_ap = ann
            .get(b"AP")
            .ok()
            .and_then(|a| doc.dereference(a).ok()?.1.as_dict().ok())
            .is_some_and(|d| d.has(b"N"));
        if !has_ap || (free && changed) {
            let normal = if free {
                free_text_appearance(&mut doc, &mut ann, r - l, t - b, body)?
            } else {
                note_appearance(&mut doc, &ann, r - l, t - b)
            };
            ann.set("AP", dictionary! {"N"=>normal});
            ann.remove(b"AS");
        }
        ann.set("Rect", rect.map(Object::Real).to_vec());
        *doc.get_dictionary_mut(id)? = ann;
        let saved = self.write_structured(doc, count)?;
        let after = self
            .review_threads(&saved)?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or("Annotazione non riletta.")?;
        if after.text != body
            || after.page != root.page
            || after.state != root.state
            || after.events.len() != root.events.len()
            || !after
                .bounds
                .is_some_and(|r| r.iter().zip(rect).all(|(a, b)| (*a - b).abs() < 0.01))
        {
            return Err(
                "Verifica dell’annotazione non riuscita. Il documento è rimasto invariato.".into(),
            );
        }
        Ok(saved)
    }
}
