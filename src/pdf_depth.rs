//! Controllo dei limiti strutturali prima dei parser e del rendering.
//! I grafi di esecuzione non includono i rimandi inversi /Parent e /P.
use crate::Result;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::Read,
};

const UNSAFE: &str = "Impossibile controllare la struttura del PDF. Documento invariato.";
const LIMIT: &str = "La struttura del PDF supera i limiti di elaborazione. Documento invariato.";
const CYCLE: &str = "Il PDF contiene un riferimento ricorsivo non sicuro. Documento invariato.";
const DEPTH: usize = 48;
const MAX_OBJECTS: usize = 500_000;
const STREAM: usize = 64 * 1024 * 1024;

thread_local! {
    // Solo impronte. Non conservare né contenuti né esiti di autenticazione.
    static CHECKED:RefCell<VecDeque<[u8;32]>>=const{RefCell::new(VecDeque::new())};
}

fn key(bytes: &[u8]) -> Result<([u8; 32], bool)> {
    if bytes.len() > 256 * 1024 * 1024 {
        return Err(LIMIT.into());
    }
    let id = Sha256::digest(bytes).into();
    Ok((id, CHECKED.with(|cache| cache.borrow().contains(&id))))
}
fn remember(id: [u8; 32]) {
    CHECKED.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.truncate(15);
        cache.push_front(id);
    });
}

pub(crate) fn load(
    bytes: &[u8],
    parse: impl FnOnce(&[u8]) -> Result<Document>,
) -> Result<Document> {
    let (id, known) = key(bytes)?;
    if known {
        return parse(bytes);
    }
    let mut budget = Budget::new();
    syntax(bytes, true, &mut budget)?;
    let doc = parse(bytes)?;
    inspect(&doc, &mut budget)?;
    remember(id);
    Ok(doc)
}

pub(crate) fn before_pdfium(bytes: &[u8]) -> Result<()> {
    let (id, known) = key(bytes)?;
    if known {
        return Ok(());
    }
    let mut budget = Budget::new();
    syntax(bytes, true, &mut budget)?;
    let doc = crate::pdf_index::parse(bytes)?;
    inspect(&doc, &mut budget)?;
    remember(id);
    Ok(())
}

pub(crate) fn decrypted(doc: &Document) -> Result<()> {
    inspect(doc, &mut Budget::new())
}

struct Budget {
    remaining: usize,
    tokens: usize,
    objects: usize,
}
impl Budget {
    fn new() -> Self {
        Self {
            remaining: 256 * 1024 * 1024,
            tokens: 16_000_000,
            objects: MAX_OBJECTS,
        }
    }
    fn decoded(&mut self, bytes: &[u8], flate: bool) -> Result<Vec<u8>> {
        let limit = self.remaining.min(STREAM);
        let mut data = Vec::new();
        if flate {
            let z = flate2::read::ZlibDecoder::new(bytes);
            z.take(limit as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|_| UNSAFE)?;
        } else if bytes.len() <= limit {
            data.extend_from_slice(bytes);
        } else {
            return Err(LIMIT.into());
        }
        if data.len() > limit {
            return Err(LIMIT.into());
        }
        self.remaining -= data.len();
        Ok(data)
    }
}

fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delimiter(b: u8) -> bool {
    space(b) || b"()<>[]{}/%".contains(&b)
}
fn name(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'#' {
            if let Some(hex) = raw
                .get(i + 1..i + 3)
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| u8::from_str_radix(s, 16).ok())
            {
                out.push(hex);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

// Ignora delimitatori fra parentesi, stringhe esadecimali, commenti e
// dati binari. I flussi /ObjStm sono essi stessi oggetti per il parser.
fn syntax(bytes: &[u8], file: bool, budget: &mut Budget) -> Result<Vec<Vec<u8>>> {
    let mut i = 0;
    let mut depth = 0usize;
    let mut state = 0usize;
    let mut prev = &[][..];
    let mut length = None;
    let (mut object_stream, mut index, mut flate) = (false, false, false);
    let mut calls = Vec::new();
    while let Some(&b) = bytes.get(i) {
        let start = i;
        i += 1;
        if space(b) {
            continue;
        }
        if b == b'%' {
            while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r') {
                i += 1;
            }
            continue;
        }
        budget.tokens = budget.tokens.checked_sub(1).ok_or(LIMIT)?;
        match b {
            b'(' => {
                let mut level = 1;
                while level != 0 && i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 1,
                        b'(' => {
                            level += 1;
                            if level > 64 {
                                return Err(LIMIT.into());
                            }
                        }
                        b')' => level -= 1,
                        _ => (),
                    }
                    i += 1;
                }
                prev = &[];
                continue;
            }
            b'<' if bytes.get(i) != Some(&b'<') => {
                while i < bytes.len() && bytes[i] != b'>' {
                    i += 1;
                }
                i += 1;
                prev = &[];
                continue;
            }
            b'[' | b'<' => {
                depth += 1;
                if depth > DEPTH {
                    return Err(LIMIT.into());
                }
                if b == b'<' {
                    i += 1;
                }
            }
            b']' | b'>' => {
                depth = depth.saturating_sub(1);
                if b == b'>' && bytes.get(i) == Some(&b'>') {
                    i += 1;
                }
            }
            _ => {
                while i < bytes.len() && !delimiter(bytes[i]) {
                    i += 1;
                }
            }
        }
        let token = &bytes[start..i];
        if file {
            if prev == b"/Length" {
                length = std::str::from_utf8(token)
                    .ok()
                    .and_then(|s| s.parse::<usize>().ok());
            }
            match token {
                b"obj" => {
                    budget.objects = budget.objects.checked_sub(1).ok_or(LIMIT)?;
                    length = None;
                    object_stream = false;
                    index = false;
                    flate = false;
                }
                b"/ObjStm" => object_stream = true,
                b"/XRef" => index = true,
                b"/FlateDecode" | b"/Fl" => flate = true,
                b"stream" if depth == 0 => {
                    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b'\r') {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b'\n') {
                        i += 1;
                    }
                    let direct = length.and_then(|n| i.checked_add(n)).filter(|&j| {
                        bytes
                            .get(j..)
                            .is_some_and(|s| s.trim_ascii_start().starts_with(b"endstream"))
                    });
                    let end = direct.unwrap_or_else(|| {
                        bytes[i..]
                            .windows(9)
                            .position(|w| w == b"endstream")
                            .map_or(bytes.len(), |n| i + n)
                    });
                    if object_stream || index {
                        let payload = budget.decoded(&bytes[i..end], flate)?;
                        if object_stream {
                            syntax(&payload, false, budget)?;
                        }
                    }
                    i = end;
                }
                _ => (),
            }
        } else if depth == 0 {
            match token {
                b"q" => {
                    state += 1;
                    if state > 512 {
                        return Err(LIMIT.into());
                    }
                }
                b"Q" => state = state.saturating_sub(1),
                b"Do" if prev.starts_with(b"/") => {
                    if calls.len() >= 100_000 || prev.len() > 4096 {
                        return Err(LIMIT.into());
                    }
                    calls.push(name(&prev[1..]));
                }
                b"ID" => {
                    i += bytes[i..]
                        .windows(4)
                        .position(|s| space(s[0]) && &s[1..3] == b"EI" && delimiter(s[3]))
                        .map_or(bytes.len() - i, |n| n + 3);
                }
                _ => (),
            }
        }
        prev = token;
    }
    Ok(calls)
}

pub(crate) fn content(
    bytes: &[u8],
) -> Result<lopdf::content::Content<Vec<lopdf::content::Operation>>> {
    if bytes.len() > STREAM {
        return Err(LIMIT.into());
    }
    syntax(bytes, false, &mut Budget::new())?;
    Ok(lopdf::content::Content::decode(bytes)?)
}

type Graph = BTreeMap<ObjectId, Vec<ObjectId>>;

// DFS iterativa con memoizzazione. Il costo include le invocazioni ripetute:
// una catena breve può comunque moltiplicare il lavoro di rendering.
fn verify<T: Ord + Copy>(graph: &BTreeMap<T, Vec<T>>, limit: usize) -> Result<()> {
    let mut done = BTreeMap::new();
    let mut active = BTreeSet::new();
    for &root in graph.keys() {
        if done.contains_key(&root) {
            continue;
        }
        let mut stack = vec![(root, 0usize, 1usize, 1usize)];
        active.insert(root);
        while let Some((id, i, height, cost)) = stack.last_mut() {
            let Some(&child) = graph.get(id).and_then(|v| v.get(*i)) else {
                done.insert(*id, (*height, *cost));
                active.remove(id);
                stack.pop();
                continue;
            };
            if let Some(&(h, n)) = done.get(&child) {
                *height = (*height).max(h + 1);
                *cost = cost.checked_add(n).ok_or(LIMIT)?;
                if *height > limit || *cost > 1_000_000 {
                    return Err(LIMIT.into());
                }
                *i += 1;
            } else {
                if !active.insert(child) {
                    return Err(CYCLE.into());
                }
                if stack.len() >= limit {
                    return Err(LIMIT.into());
                }
                stack.push((child, 0, 1, 1));
            }
        }
    }
    Ok(())
}

fn dictionary<'a>(
    d: &'a Document,
    dict: &'a Dictionary,
    key: &[u8],
) -> Result<Option<&'a Dictionary>> {
    match dict.get_deref(key, d).and_then(Object::as_dict) {
        Ok(x) => Ok(Some(x)),
        Err(lopdf::Error::ReferenceLimit) => Err(CYCLE.into()),
        _ => Ok(None),
    }
}

fn commands(s: &Stream, budget: &mut Budget) -> Result<Vec<Vec<u8>>> {
    let filters = if s.dict.has(b"Filter") {
        s.filters().map_err(|_| UNSAFE)?
    } else {
        Vec::new()
    };
    if let Ok(params) = s.dict.get(b"DecodeParms") {
        let safe = |p: &Object| {
            matches!(p, Object::Null)
                || p.as_dict().is_ok_and(|d| {
                    d.get(b"Predictor").is_err()
                        || d.get(b"Predictor").and_then(Object::as_i64).ok() == Some(1)
                })
        };
        if !safe(params) && !params.as_array().is_ok_and(|arr| arr.iter().all(safe)) {
            return Err(UNSAFE.into());
        }
    }
    if filters.len() > 8 {
        return Err(LIMIT.into());
    }
    let mut data = budget.decoded(&s.content, false)?;
    for filter in filters {
        match filter {
            b"FlateDecode" | b"Fl" => data = budget.decoded(&data, true)?,
            b"ASCII85Decode" | b"A85" if data.len() <= STREAM / 4 => {
                let mut ascii = Stream::new(Dictionary::new(), data);
                ascii.dict.set("Filter", "ASCII85Decode");
                data = ascii.decompressed_content().map_err(|_| UNSAFE)?;
                budget.remaining = budget.remaining.checked_sub(data.len()).ok_or(LIMIT)?;
            }
            _ => return Err(UNSAFE.into()),
        }
    }
    syntax(&data, false, budget)
}

fn inspect(doc: &Document, budget: &mut Budget) -> Result<()> {
    if doc.objects.len() > MAX_OBJECTS {
        return Err(LIMIT.into());
    }
    let mut tree = Graph::new();
    let mut parents = Graph::new();
    let mut pages = Vec::new();
    let mut calls = BTreeMap::new();
    let mut tables = BTreeMap::new();
    let mut edges_left = 1_000_000usize;
    let encrypted = doc.is_encrypted() && doc.encryption_state.is_none();
    for (&id, obj) in &doc.objects {
        match obj {
            Object::Dictionary(d) => {
                let kind = d.get(b"Type").and_then(Object::as_name);
                if !matches!(kind, Ok(b"Page" | b"Pages")) {
                    continue;
                }
                if matches!(kind, Ok(b"Page")) {
                    pages.push(id);
                }
                if let Ok(p) = d.get(b"Parent").and_then(Object::as_reference) {
                    parents.insert(id, vec![p]);
                }
                if let Ok(kids) = d.get_deref(b"Kids", doc).and_then(Object::as_array) {
                    edges_left = edges_left.checked_sub(kids.len()).ok_or(LIMIT)?;
                    tree.insert(
                        id,
                        kids.iter().filter_map(|k| k.as_reference().ok()).collect(),
                    );
                }
            }
            Object::Stream(s)
                if !encrypted
                    && s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form") =>
            {
                calls.insert(id, commands(s, budget)?);
                if let Some(res) = dictionary(doc, &s.dict, b"Resources")? {
                    // Con un dizionario proprio, anche vuoto, non si eredita quello del chiamante.
                    tables.insert(id, dictionary(doc, res, b"XObject")?);
                }
            }
            _ => (),
        }
    }
    verify(&tree, 96)?;
    verify(&parents, 96)?;
    // I flussi cifrati non sono istruzioni leggibili. Mantieni intatta l'autenticazione.
    if encrypted {
        return Ok(());
    }
    let mut streams = BTreeSet::new();
    let mut todo = tables.keys().map(|&id| (id, id)).collect::<Vec<_>>();
    for page in pages {
        let mut current = page;
        for _ in 0..96 {
            let Ok(dict) = doc.get_dictionary(current) else {
                break;
            };
            if let Some(res) = dictionary(doc, dict, b"Resources")? {
                tables.insert(page, dictionary(doc, res, b"XObject")?);
                break;
            }
            let Ok(parent) = dict.get(b"Parent").and_then(Object::as_reference) else {
                break;
            };
            current = parent;
        }
        let contents = doc.get_page_contents(page);
        edges_left = edges_left.checked_sub(contents.len()).ok_or(LIMIT)?;
        for id in contents {
            if streams.insert(id) && !calls.contains_key(&id) {
                if let Ok(s) = doc.get_object(id).and_then(Object::as_stream) {
                    calls.insert(id, commands(s, budget)?);
                }
            }
            todo.push((id, page));
        }
    }
    // Le risorse possono essere ereditate. Visita ogni coppia (flusso, contesto)
    // una sola volta e segui solo gli operatori Do, mai tutte le voci del dizionario.
    let mut graph = BTreeMap::new();
    while let Some(node @ (id, owner)) = todo.pop() {
        if graph.contains_key(&node) {
            continue;
        }
        let (Some(Some(table)), Some(names)) = (tables.get(&owner), calls.get(&id)) else {
            continue;
        };
        edges_left = edges_left.checked_sub(names.len()).ok_or(LIMIT)?;
        let edges = graph.entry(node).or_insert_with(Vec::new);
        for name in names {
            let Ok(reference) = table.get(name) else {
                continue;
            };
            match doc.dereference(reference) {
                Ok((Some(child), Object::Stream(_))) if calls.contains_key(&child) => {
                    let target = (
                        child,
                        if tables.contains_key(&child) {
                            child
                        } else {
                            owner
                        },
                    );
                    edges.push(target);
                    todo.push(target);
                }
                Err(lopdf::Error::ReferenceLimit) => return Err(CYCLE.into()),
                _ => (),
            }
        }
    }
    // Una radice di pagina più al massimo 32 Form.
    verify(&graph, 33)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;
    use std::io::Write;

    fn pdf(body: &[u8], own: bool) -> Vec<u8> {
        let mut doc = Document::with_version("1.7");
        let parent = doc.new_object_id();
        let form = doc.new_object_id();
        let resources = doc.add_object(dictionary! {"XObject"=>dictionary!{"A"=>form}});
        let mut d = dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),8.into(),8.into()]};
        if own {
            d.set("Resources", resources);
        }
        doc.objects
            .insert(form, Object::Stream(Stream::new(d, body.to_vec())));
        let contents = doc.add_object(Stream::new(dictionary! {}, b"q /A Do Q q /A Do Q".to_vec()));
        let page =
            doc.add_object(dictionary! {"Type"=>"Page","Parent"=>parent,"Contents"=>contents});
        doc.objects.insert(
            parent,
            Object::Dictionary(dictionary! {
                "Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1,"Resources"=>resources,
                "MediaBox"=>vec![0.into(),0.into(),100.into(),100.into()]
            }),
        );
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
        doc.trailer.set("Root", catalog);
        let mut data = Vec::new();
        doc.save_to(&mut data).unwrap();
        data
    }

    #[test]
    fn shared_resources_parent_and_literal_text_are_not_cycles() {
        for own in [false, true] {
            let data = pdf(b"q (/A Do) Tj % /A Do\n 0 0 5 5 re f Q", own);
            before_pdfium(&data).unwrap();
            crate::pdf_index::load(&data).unwrap();
        }
    }
    #[test]
    fn recursive_calls_rejected_with_own_or_inherited_resources() {
        for own in [false, true] {
            let data = pdf(b"/#41 Do", own);
            assert_eq!(before_pdfium(&data).unwrap_err().to_string(), CYCLE);
            assert!(crate::pdf_index::load(&data).is_err());
        }
    }
    #[test]
    fn graph_depth_and_repeated_expansion_are_bounded() {
        let mut graph = (0..31)
            .map(|id| (id, vec![id + 1]))
            .collect::<BTreeMap<_, _>>();
        verify(&graph, 32).unwrap();
        graph.insert(31, vec![32]);
        assert!(verify(&graph, 32).is_err());
        graph
            .values_mut()
            .for_each(|children| children.push(children[0]));
        assert!(verify(&graph, 64).is_err());
    }
    #[test]
    fn depth_checks_skip_comments_and_binary_streams() {
        let mut data = b"1 0 obj << /Length 200 >> stream\n".to_vec();
        data.extend([b'['; 200]);
        data.extend_from_slice(b"\nendstream\nendobj\n");
        syntax(&data, true, &mut Budget::new()).unwrap();
        data.extend([b'['; DEPTH + 1]);
        assert!(syntax(&data, true, &mut Budget::new()).is_err());
        assert!(content(&b"q ".repeat(513)).is_err());
    }

    #[test]
    fn unverifiable_document_or_content_is_not_forwarded() {
        assert!(before_pdfium(b"%PDF-1.6\n%%EOF").is_err());
        let s = Stream::new(dictionary! {"Filter"=>"UnknownFilter"}, Vec::new());
        assert!(commands(&s, &mut Budget::new()).is_err());
        let bad = Stream::new(dictionary! {"Filter"=>"FlateDecode"}, vec![9; 256]);
        assert!(commands(&bad, &mut Budget::new()).is_err());
    }
    #[test]
    fn decoded_object_streams_obey_byte_and_depth_limits() {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&[b'['; 128]).unwrap();
        let bytes = encoder.finish().unwrap();
        let mut budget = Budget::new();
        budget.remaining = 127;
        assert!(budget.decoded(&bytes, true).is_err());
        let mut data = format!(
            "1 0 obj << /Type/ObjStm /Filter/FlateDecode /Length {} >> stream\n",
            bytes.len()
        )
        .into_bytes();
        data.extend(bytes);
        data.extend_from_slice(b"\nendstream\nendobj");
        assert!(syntax(&data, true, &mut Budget::new()).is_err());
    }
}
