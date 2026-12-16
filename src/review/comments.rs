//! Risposte e stati di revisione come annotazioni PDF Text con /IRT.
//! Gli aggiornamenti aggiungono eventi e non riscrivono i commenti originali.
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
            Self::Open => "Da rivedere",
            Self::Accepted => "Accettato",
            Self::Rejected => "Rifiutato",
            Self::Completed => "Completato",
            Self::Cancelled => "Annullato",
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
}

fn annotation_type(dict: &Dictionary) -> Option<&'static str> {
    Some(match dict.get(b"Subtype").ok()?.as_name().ok()? {
        b"Text" => "Nota",
        b"FreeText" => "Testo libero",
        b"Highlight" => "Evidenziato",
        b"Underline" => "Sottolineato",
        b"StrikeOut" => "Barrato",
        b"Squiggly" => "Ondulato",
        b"Ink" => "Disegno",
        b"Stamp" => "Timbro",
        b"Circle" => "Ellisse",
        b"Square" => "Rettangolo",
        b"Line" => "Linea",
        b"Polygon" => "Poligono",
        b"PolyLine" => "Polilinea",
        b"Caret" => "Inserimento",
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
            "[… testo eccessivamente lungo …]".to_owned()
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
        let doc = Document::load_mem(bytes)?;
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
        let count = self.editable(bytes)?.pages().len();
        let mut doc = Document::load_mem(bytes)?;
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
    let mut data = "Discussione\tPagina\tTipo\tAutore\tStato\tContenuto\n".to_string();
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
                    "Stato"
                } else {
                    "Risposta"
                },
                &event.author,
                event.state.map_or("", ReviewState::label),
                &event.message,
            );
        }
    }
    data
}
