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
            return Err(crate::localized!("La pagina {n} non è compresa fra 1 e {count}." => "Page {n} is outside the range 1 to {count}.").into());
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
                return Err(crate::localized!("La pagina {} compare più volte." => "Page {} appears more than once.", page + 1).into());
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
                    .unwrap_or_else(|| crate::localization::tr("Senza titolo").into()),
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
        let count = self.structural_source(bytes)?.pages().len();
        if !(0..count).contains(&page) {
            return Err("Pagina non valida.".into());
        }
        let previous = self.bookmarks(bytes)?;
        let mut doc = crate::pdf_index::load(bytes)?;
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

/// Navigation only. Names supplied by a PDF are never treated as paths or URLs.
pub const ATTACHMENT_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
enum Step {
    Key(&'static str),
    Index(usize),
}
use Step::{Index, Key};

#[derive(Debug)]
pub struct Attachment {
    pub name: String,
    owner: lopdf::ObjectId,
    steps: Vec<Step>,
    stream: lopdf::ObjectId,
}

fn safe_name(value: &str) -> String {
    let base = value.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let value: String = base
        .chars()
        .take(100)
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let value = value.trim_matches([' ', '.']);
    if value.is_empty() {
        "Allegato.bin".into()
    } else {
        value.into()
    }
}

fn spec(
    doc: &Document,
    raw: &Object,
    owner: lopdf::ObjectId,
    steps: Vec<Step>,
    found: &mut Vec<Attachment>,
) -> Result<()> {
    let f = doc.dereference(raw)?.1.as_dict()?;
    let Ok(ef) = f.get(b"EF") else { return Ok(()) };
    let ef = doc.dereference(ef)?.1.as_dict()?;
    let file = ef.get(b"UF").or_else(|_| ef.get(b"F"))?;
    let (id, stream) = doc.dereference(file)?;
    stream.as_stream()?;
    let name = f
        .get(b"UF")
        .or_else(|_| f.get(b"F"))
        .ok()
        .and_then(|v| lopdf::decode_text_string(doc.dereference(v).ok()?.1).ok())
        .unwrap_or_default();
    if found.len() >= 4096 {
        return Err("Troppi allegati nel documento.".into());
    }
    found.push(Attachment {
        name: safe_name(&name),
        owner,
        steps,
        stream: id.ok_or("Flusso allegato non valido.")?,
    });
    Ok(())
}

fn attachments(doc: &Document) -> Result<Vec<Attachment>> {
    let mut found = Vec::new();
    let root = doc.trailer.get(b"Root")?.as_reference()?;
    if let Ok(names) = doc.catalog()?.get(b"Names") {
        let names = doc.dereference(names)?.1.as_dict()?;
        if let Ok(tree) = names.get(b"EmbeddedFiles") {
            let mut queue = vec![(tree, vec![Key("Names"), Key("EmbeddedFiles")])];
            let mut visited = BTreeSet::new();
            while let Some((raw, steps)) = queue.pop() {
                let (id, obj) = doc.dereference(raw)?;
                if steps.len() > 70
                    || id.is_some_and(|id| !visited.insert(id))
                    || visited.len() > 8192
                {
                    return Err("Albero degli allegati non valido.".into());
                }
                let node = obj.as_dict()?;
                if let Ok(list) = node.get(b"Names") {
                    let entries = doc.dereference(list)?.1.as_array()?;
                    for i in (1..entries.len()).step_by(2) {
                        let mut path = steps.clone();
                        path.extend([Key("Names"), Index(i)]);
                        spec(doc, &entries[i], root, path, &mut found)?;
                    }
                }
                if let Ok(kids) = node.get(b"Kids") {
                    let children = doc.dereference(kids)?.1.as_array()?;
                    if children.len() + queue.len() > 8192 {
                        return Err("Troppi rami negli allegati.".into());
                    }
                    for (i, kid) in children.iter().enumerate().rev() {
                        let mut path = steps.clone();
                        path.extend([Key("Kids"), Index(i)]);
                        queue.push((kid, path));
                    }
                }
            }
        }
    }
    for page in doc.get_pages().into_values() {
        let Ok(raw) = doc.get_dictionary(page)?.get(b"Annots") else {
            continue;
        };
        for (i, a) in doc.dereference(raw)?.1.as_array()?.iter().enumerate() {
            let Ok(a) = doc.dereference(a)?.1.as_dict() else {
                continue;
            };
            if a.get(b"Subtype")
                .and_then(Object::as_name)
                .is_ok_and(|s| s == b"FileAttachment")
            {
                spec(
                    doc,
                    a.get(b"FS")?,
                    page,
                    vec![Key("Annots"), Index(i), Key("FS")],
                    &mut found,
                )?;
            }
        }
    }
    Ok(found)
}

fn embedded_data(doc: &Document, file: &Attachment) -> Result<Vec<u8>> {
    use std::io::Read;
    let s = doc.get_object(file.stream)?.as_stream()?;
    if s.content.len() > ATTACHMENT_LIMIT {
        return Err("Allegato oltre il limite di 32 MiB.".into());
    }
    if !s.dict.has(b"Filter") {
        return Ok(s.content.clone());
    }
    let filters = s.filters()?;
    if !matches!(filters.as_slice(),[f] if *f==b"FlateDecode" || *f==b"Fl")
        || s.dict.has(b"DecodeParms")
    {
        return Err("Compressione dell’allegato non supportata.".into());
    }
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(s.content.as_slice())
        .take(ATTACHMENT_LIMIT as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > ATTACHMENT_LIMIT {
        return Err("Allegato oltre il limite di 32 MiB.".into());
    }
    Ok(data)
}

// Copy only the selected branch. A shared file stream can also be used by a
// second attachment or page: never overwrite the referenced stream in place.
fn replace_branch(
    doc: &mut Document,
    raw: &mut Object,
    steps: &[Step],
    old: lopdf::ObjectId,
    new: lopdf::ObjectId,
    detached: &mut Vec<lopdf::ObjectId>,
) -> Result<()> {
    if let Ok(id) = raw.as_reference() {
        let mut copy = doc.get_object(id)?.clone();
        replace_branch(doc, &mut copy, steps, old, new, detached)?;
        detached.push(id);
        *raw = Object::Reference(doc.add_object(copy));
    } else if let Some((step, tail)) = steps.split_first() {
        let slot = match step {
            Key(key) => raw.as_dict_mut()?.get_mut(key.as_bytes())?,
            Index(i) => raw
                .as_array_mut()?
                .get_mut(*i)
                .ok_or("Indice allegato assente.")?,
        };
        replace_branch(doc, slot, tail, old, new, detached)?;
    } else {
        let d = raw.as_dict_mut()?;
        let ef = d.get(b"EF")?;
        let mut dict = doc.dereference(ef)?.1.as_dict()?.clone();
        if let Ok(id) = ef.as_reference() {
            detached.push(id);
        }
        for (_, v) in dict.iter_mut() {
            if v.as_reference().ok() == Some(old) {
                *v = Object::Reference(new);
            }
        }
        d.set("EF", dict);
    }
    Ok(())
}

impl Engine {
    fn attachment_doc(&self, bytes: &[u8]) -> Result<Document> {
        self.check_extraction(bytes)?;
        let doc = crate::pdf_index::load(bytes)?;
        if doc.is_encrypted() {
            return Err("Gli allegati richiedono una copia non cifrata.".into());
        }
        Ok(doc)
    }

    pub fn attachments(&self, bytes: &[u8]) -> Result<Vec<Attachment>> {
        attachments(&self.attachment_doc(bytes)?)
    }

    pub fn attachment_data(&self, bytes: &[u8], index: usize) -> Result<Vec<u8>> {
        let doc = self.attachment_doc(bytes)?;
        let files = attachments(&doc)?;
        embedded_data(&doc, files.get(index).ok_or("Seleziona un allegato.")?)
    }

    pub fn replace_attachment(
        &self,
        bytes: &[u8],
        index: usize,
        data: Vec<u8>,
    ) -> Result<Snapshot> {
        if data.len() > ATTACHMENT_LIMIT {
            return Err("Allegato oltre il limite di 32 MiB.".into());
        }
        let n = self.structural_source(bytes)?.pages().len();
        let mut doc = self.attachment_doc(bytes)?;
        let files = attachments(&doc)?;
        let file = files.get(index).ok_or("Seleziona un allegato.")?;
        let mut owner = doc.get_object(file.owner)?.clone();
        let new = doc.add_object(lopdf::Stream::new(
            dictionary! {"Type"=>"EmbeddedFile","Params"=>dictionary!{"Size"=>data.len() as i64}},
            data.clone(),
        ));
        let mut detached = vec![file.stream];
        replace_branch(
            &mut doc,
            &mut owner,
            &file.steps,
            file.stream,
            new,
            &mut detached,
        )?;
        doc.objects.insert(file.owner, owner);
        let reachable = doc.traverse_objects(|_| {});
        for id in detached {
            if !reachable.contains(&id) {
                doc.objects.remove(&id);
            }
        }
        let out = self.write_structured(doc, n)?;
        let saved = Document::load_mem(&out)?;
        let after = attachments(&saved)?;
        if after.len() != files.len()
            || files
                .iter()
                .zip(&after)
                .enumerate()
                .any(|(i, (a, b))| a.name != b.name || (i != index && a.stream != b.stream))
            || embedded_data(&saved, &after[index])? != data
        {
            return Err("Verifica dell’allegato non riuscita.".into());
        }
        Ok(out)
    }

    pub fn rename_bookmark(&self, bytes: &[u8], index: usize, title: &str) -> Result<Snapshot> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 256 || title.chars().any(char::is_control) {
            return Err("Inserisci un titolo da 1 a 256 caratteri su una riga.".into());
        }
        let count = self.structural_source(bytes)?.pages().len();
        let mut expected = self.bookmarks(bytes)?;
        expected.get_mut(index).ok_or("Segnalibro assente.")?.title = title.into();
        let mut doc = crate::pdf_index::load(bytes)?;
        let root = doc
            .dereference(doc.catalog()?.get(b"Outlines")?)?
            .1
            .as_dict()?;
        let mut stack = vec![root.get(b"First")?.as_reference()?];
        let mut visited = BTreeSet::new();
        let mut order = Vec::new();
        while let Some(id) = stack.pop() {
            if !visited.insert(id) || visited.len() > 16384 {
                return Err("Segnalibri non validi.".into());
            }
            order.push(id);
            let d = doc.get_dictionary(id)?;
            for k in [b"Next".as_slice(), b"First"] {
                if let Ok(value) = d.get(k) {
                    stack.push(value.as_reference()?);
                }
            }
        }
        if order.len() != expected.len() {
            return Err("Gerarchia dei segnalibri ambigua.".into());
        }
        doc.get_dictionary_mut(order[index])?
            .set("Title", structure::string(title));
        let out = self.write_structured(doc, count)?;
        if self.bookmarks(&out)? != expected {
            return Err("Verifica del segnalibro non riuscita.".into());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::*;
    #[test]
    fn embedded_names_are_labels_only_and_shared_flate_streams_are_isolated() -> Result<()> {
        use std::io::Write;
        let mut d = Document::new();
        let data = b"Contenuto iniziale";
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(data)?;
        let stream = d.add_object(lopdf::Stream::new(
            dictionary! {"Filter"=>"FlateDecode"},
            encoder.finish()?,
        ));
        let ef = d.add_object(dictionary! {"F"=>stream,"UF"=>stream});
        let file = d.add_object(
            dictionary! {"F"=>Object::string_literal("../../cartella/file.txt"),"EF"=>ef},
        );
        let files = vec![
            Object::string_literal("A"),
            file.into(),
            Object::string_literal("B"),
            file.into(),
        ];
        let kid = d.add_object(dictionary! {"Names"=>files});
        let root=d.add_object(dictionary!{"Type"=>"Catalog","Names"=>dictionary!{"EmbeddedFiles"=>dictionary!{"Kids"=>vec![Object::Reference(kid)]}}});
        d.trailer.set("Root", root);
        let before = attachments(&d)?;
        assert_eq!(before.len(), 2);
        assert_eq!(before[0].name, "file.txt");
        assert_eq!(embedded_data(&d, &before[0])?, data);
        let changed = d.add_object(lopdf::Stream::new(dictionary! {}, vec![42]));
        let mut owner = d.get_object(root)?.clone();
        replace_branch(
            &mut d,
            &mut owner,
            &before[0].steps,
            stream,
            changed,
            &mut Vec::new(),
        )?;
        d.objects.insert(root, owner);
        let after = attachments(&d)?;
        assert_eq!(embedded_data(&d, &after[0])?, vec![42]);
        assert_eq!(embedded_data(&d, &after[1])?, data);
        assert_eq!(safe_name("C:\\dir\\..\\name.txt"), "name.txt");
        assert_eq!(safe_name(".."), "Allegato.bin");
        Ok(())
    }
}
