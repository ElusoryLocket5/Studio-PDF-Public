//! Navigazione e composizione di documenti senza interpretare azioni esterne.
use super::*;
use lopdf::{dictionary, Document, Object};
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, PartialEq, Eq)]
pub struct Bookmark {
    pub title: String,
    pub page: Option<i32>,
    pub depth: usize,
}

#[derive(Clone, Copy)]
pub enum Split<'a> {
    After(&'a str),
    Every(i32),
    Bookmarks,
}

/// Accetta numeri e intervalli inclusivi, preservando l'ordine richiesto.
/// Le ripetizioni esplicite sono segnalate senza produrre pagine inattese.
pub fn page_numbers(spec: &str, count: i32) -> Result<Vec<i32>> {
    let number = |s: &str| -> Result<i32> {
        let n = s
            .trim()
            .parse::<i32>()
            .map_err(|_| "Indica numeri di pagina separati da virgole, ad esempio 1, 3-5, 8.")?;
        if !(1..=count).contains(&n) {
            return Err(format!("La pagina {n} non è compresa fra 1 e {count}.").into());
        }
        Ok(n - 1)
    };
    let mut seen = BTreeSet::new();
    let mut pages = Vec::new();
    for span in spec.split([',', ';']) {
        let (start, end) = if let Some((a, b)) = span.split_once(['-', '–']) {
            (number(a)?, number(b)?)
        } else {
            let n = number(span)?;
            (n, n)
        };
        if end < start {
            return Err("Indica gli intervalli in ordine crescente.".into());
        }
        for page in start..=end {
            if !seen.insert(page) {
                return Err(format!("La pagina {} compare più volte.", page + 1).into());
            }
            pages.push(page);
        }
    }
    Ok(pages)
}

impl Engine {
    pub fn bookmarks(&self, bytes: &[u8]) -> Result<Vec<Bookmark>> {
        let doc = self.open(bytes)?;
        let pages = doc.pages().len();
        let mut rows = Vec::new();
        let mut levels = HashMap::new();
        for bookmark in doc.bookmarks().iter() {
            if rows.len() >= 16_384 {
                return Err("Troppi segnalibri per il pannello.".into());
            }
            let page = bookmark
                .destination()
                .and_then(|d| d.page_index().ok())
                .or_else(|| {
                    let action = bookmark.action()?;
                    action
                        .as_local_destination_action()?
                        .destination()
                        .ok()?
                        .page_index()
                        .ok()
                })
                .filter(|p| (0..pages).contains(p));
            let depth = bookmark
                .parent()
                .and_then(|b| levels.get(&b).copied())
                .map_or(0, |d: usize| d + 1);
            rows.push(Bookmark {
                title: bookmark
                    .title()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Senza titolo".into()),
                page,
                depth,
            });
            levels.insert(bookmark, depth);
        }
        Ok(rows)
    }

    /// Append to the existing top-level linked list. Do not rebuild nested
    /// outlines or execute their actions; retain flags, styles and destinations.
    pub fn add_bookmark(&self, bytes: &[u8], page: i32, title: &str) -> Result<Snapshot> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 256 || title.chars().any(char::is_control) {
            return Err("Inserisci un titolo da 1 a 256 caratteri su una riga.".into());
        }
        let count = self.editable(bytes)?.pages().len();
        if !(0..count).contains(&page) {
            return Err("Pagina non valida.".into());
        }
        let previous = self.bookmarks(bytes)?;
        let mut doc = Document::load_mem(bytes)?;
        let page_id = structure::page_id(&doc, page)?;
        let root = match doc.catalog()?.get(b"Outlines") {
            Ok(obj) => obj.as_reference()?,
            Err(_) => {
                let root = doc.add_object(dictionary! {"Type"=>"Outlines"});
                doc.catalog_mut()?.set("Outlines", root);
                root
            }
        };
        let outline = doc.get_dictionary(root)?;
        let last = outline
            .get(b"Last")
            .ok()
            .map(Object::as_reference)
            .transpose()?;
        if outline.has(b"First") != last.is_some() {
            return Err("Struttura dei segnalibri incompleta. Documento invariato.".into());
        }
        let visible = outline
            .get(b"Count")
            .and_then(Object::as_i64)
            .unwrap_or(previous.len() as i64)
            .checked_add(1)
            .ok_or("Numero di segnalibri non valido.")?;
        let mut entry = dictionary! {"Title"=>structure::string(title),"Parent"=>root,
        "Dest"=>vec![Object::Reference(page_id), Object::Name(b"Fit".to_vec())]};
        if let Some(last) = last {
            if doc.get_dictionary(last)?.has(b"Next") {
                return Err("Ultimo segnalibro non valido.".into());
            }
            entry.set("Prev", last);
        }
        let added = doc.add_object(entry);
        if let Some(last) = last {
            doc.get_dictionary_mut(last)?.set("Next", added);
        } else {
            doc.get_dictionary_mut(root)?.set("First", added);
        }
        let outline = doc.get_dictionary_mut(root)?;
        outline.set("Last", added);
        outline.set("Count", visible);
        let saved = self.write_structured(doc, count)?;
        let restored = self.bookmarks(&saved)?;
        if restored.len() != previous.len() + 1
            || !restored.starts_with(&previous)
            || restored
                .last()
                .is_none_or(|b| b.page != Some(page) || b.title != title)
        {
            return Err("Impossibile verificare il segnalibro. Documento invariato.".into());
        }
        Ok(saved)
    }

    pub fn extract_pages(&self, bytes: &[u8], spec: &str) -> Result<Snapshot> {
        let source = self.editable(bytes)?;
        let pages = page_numbers(spec, source.pages().len())?;
        let mut dest = self.0.create_new_pdf()?;
        let mut i = 0;
        while i < pages.len() {
            let first = i;
            while i + 1 < pages.len() && pages[i + 1] == pages[i] + 1 {
                i += 1;
            }
            dest.pages_mut().copy_page_range_from_document(
                &source,
                pages[first]..=pages[i],
                first as i32,
            )?;
            i += 1;
        }
        self.checked(dest.save_to_bytes()?, pages.len() as i32)
    }

    pub fn split_pages(&self, bytes: &[u8], split: Split<'_>) -> Result<Vec<Snapshot>> {
        let source = self.editable(bytes)?;
        let count = source.pages().len();
        let mut cuts: Vec<i32> = match split {
            Split::After(spec) => page_numbers(spec, count - 1)?
                .into_iter()
                .map(|p| p + 1)
                .collect(),
            Split::Every(step) if step > 0 => {
                (step..count).step_by(step as usize).take(32).collect()
            }
            Split::Every(_) => return Err("Indica un numero positivo di pagine per parte.".into()),
            Split::Bookmarks => self
                .bookmarks(bytes)?
                .into_iter()
                .filter(|b| b.depth == 0)
                .filter_map(|b| b.page)
                .filter(|p| *p > 0)
                .collect(),
        };
        cuts.sort_unstable();
        cuts.dedup();
        if cuts.is_empty() {
            return Err(
                "Nessuna divisione possibile. Scegli un punto interno al documento.".into(),
            );
        }
        if cuts.len() >= 32 {
            return Err("Puoi aprire al massimo 32 parti per volta.".into());
        }
        cuts.push(count);
        let mut parts = Vec::new();
        let mut start = 0;
        let mut total = 0usize;
        for end in cuts {
            let mut dest = self.0.create_new_pdf()?;
            dest.pages_mut()
                .copy_page_range_from_document(&source, start..=end - 1, 0)?;
            let bytes = dest.save_to_bytes()?;
            total = total.saturating_add(bytes.len());
            if total > 512 * 1024 * 1024 {
                return Err("Le parti superano 512 MB. Estrai un intervallo più piccolo.".into());
            }
            parts.push(self.checked(bytes, end - start)?);
            start = end;
        }
        Ok(parts)
    }
}
