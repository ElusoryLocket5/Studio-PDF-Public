//! Controllo dei limiti strutturali prima dei parser e del rendering.
//! I grafi di esecuzione non includono i rimandi inversi /Parent e /P.
use crate::Result;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
pub(crate) mod append;
mod revision;
mod sync_xref;
pub(super) use revision::{cache_photos, photo_index, Checks};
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
const TOKENS: usize = 16_000_000;
const STREAM: usize = 64 * 1024 * 1024;

thread_local! {
    // Solo impronte. Non conservare né contenuti né esiti di autenticazione.
    static CHECKED:RefCell<VecDeque<[u8;32]>>=const{RefCell::new(VecDeque::new())};
}

// Repeated reads within one command can hash the same 200 MB snapshot
// many times. Keep the immutable allocation alive only for this command.
// Copies, subslices and newly edited bytes must always get their own digest.
struct Input {
    data: crate::Snapshot,
    digest: std::cell::OnceCell<[u8; 32]>,
    groups: std::cell::OnceCell<bool>,
    raw: std::cell::OnceCell<append::Cost>,
    verified: std::cell::Cell<bool>,
    appended: std::cell::Cell<bool>,
}
impl Input {
    fn new(snapshot: &crate::Snapshot) -> Self {
        Self {
            data: snapshot.clone(),
            digest: Default::default(),
            groups: Default::default(),
            raw: Default::default(),
            verified: Default::default(),
            appended: Default::default(),
        }
    }
}

struct Inputs {
    source: Input,
    output: Option<Input>,
}

impl Inputs {
    fn matching(&self, bytes: &[u8]) -> Option<&Input> {
        std::iter::once(&self.source)
            .chain(&self.output)
            .find(|v| std::ptr::eq(v.data.as_ref(), bytes))
    }
}
thread_local! {
    static INPUT: RefCell<Option<Inputs>> = const { RefCell::new(None) };
}

// The new bytes need their own full validation. Hold on to that allocation
// only within the command so subsequent checks need not hash it again.
pub(super) fn track_output(data: &crate::Snapshot) {
    if data.len() < 16 << 20 {
        return;
    }
    INPUT.with_borrow_mut(|slot| {
        if let Some(inputs) = slot {
            if inputs.matching(data).is_none() {
                inputs.output = Some(Input::new(data));
            }
        }
    });
}
pub fn with_snapshot<T>(snapshot: &crate::Snapshot, run: impl FnOnce() -> T) -> T {
    if snapshot.len() < 4 << 20
        || INPUT.with_borrow(|i| i.as_ref().and_then(|s| s.matching(snapshot)).is_some())
    {
        return run();
    }
    struct Restore(Option<Inputs>);
    impl Drop for Restore {
        fn drop(&mut self) {
            INPUT.set(self.0.take());
        }
    }
    let previous = INPUT.replace(Some(Inputs {
        source: Input::new(snapshot),
        output: None,
    }));
    let _reset = Restore(previous);
    run()
}
pub(super) fn group_hint(bytes: &[u8], scan: impl Fn() -> bool) -> bool {
    INPUT.with_borrow(
        |state| match state.as_ref().and_then(|s| s.matching(bytes)) {
            Some(s) => *s.groups.get_or_init(scan),
            None => scan(),
        },
    )
}

pub(crate) fn snapshot_digest(bytes: &[u8]) -> Result<[u8; 32]> {
    key(bytes).map(|(id, _)| id)
}

fn key(bytes: &[u8]) -> Result<([u8; 32], bool)> {
    if bytes.len() > 256 * 1024 * 1024 {
        return Err(LIMIT.into());
    }
    let digest = || revision::digest(bytes);
    let id = INPUT.with_borrow(
        |state| match state.as_ref().and_then(|s| s.matching(bytes)) {
            Some(s) => *s.digest.get_or_init(digest),
            None => digest(),
        },
    );
    Ok((
        id,
        CHECKED.with(|cache| cache.borrow().contains(&id)) || revision::checked(id),
    ))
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
    if append::known(bytes) {
        return parse(bytes);
    }
    let (id, known) = key(bytes)?;
    if known {
        return parse(bytes);
    }
    let mut budget = Budget::new();
    syntax(bytes, true, &mut budget)?;
    let doc = parse(bytes)?;
    inspect(&doc, &mut budget)?;
    if !budget.locked {
        remember(id);
        if !doc.is_encrypted() && doc.encryption_state.is_none() {
            revision::remember(id);
        }
    }
    Ok(doc)
}

// A savepoint may later be compared to disk on another thread, after the
// editable page index has advanced. Retain its exact digest, never its body.
pub(crate) fn remember_savepoint(bytes: &[u8]) -> Result<()> {
    if append::known(bytes) {
        revision::remember(key(bytes)?.0);
    }
    Ok(())
}

pub(crate) fn before_pdfium(bytes: &[u8]) -> Result<()> {
    before_open(bytes, None)
}

pub(crate) fn before_open(bytes: &[u8], password: Option<&str>) -> Result<()> {
    if password.is_none() && append::known(bytes) {
        return Ok(());
    }
    let (id, known) = key(bytes)?;
    if known {
        return Ok(());
    }
    inspect_snapshot(bytes, password, id).map(drop)
}

// Only the read-only, deferred index belongs to the immutable preview.
// Repaired, small and protected documents still follow the full reader.
pub(super) fn validated_index<'a>(
    bytes: &'a [u8],
    password: Option<&str>,
) -> Result<Option<(Document, &'a [u8])>> {
    // A cached validation can authorize opening, but it does not contain
    // an editable object table. Undo can revisit the same bytes after the
    // old table has advanced to another revision. Recreate it in that case.
    let (id, _) = key(bytes)?;
    inspect_snapshot(bytes, password, id)
}

fn inspect_snapshot<'a>(
    bytes: &'a [u8],
    password: Option<&str>,
    id: [u8; 32],
) -> Result<Option<(Document, &'a [u8])>> {
    let mut budget = Budget::new();
    budget.password = password;
    syntax(bytes, true, &mut budget)?;
    if budget.locked {
        return Err(crate::worker::Locked.into());
    }
    let cost = append::Cost::initial(&budget, bytes, id);
    let (doc, input) = crate::pdf_index::parse_structure(bytes)?;
    cost.inspect(&doc, input, bytes, &mut budget)?;
    remember(id);
    if password.is_none() && !doc.is_encrypted() && doc.encryption_state.is_none() {
        revision::remember(id);
        if input.is_some() {
            append::mark(bytes, cost);
        }
        return Ok(input.map(|data| (doc, data)));
    }
    Ok(None)
}

// Full rewrites (including destructive operations) must pass through
// syntax and graph validation independently of the original. For a clean
// file, keep its newly validated index for the next command as well.
// Repair, encryption and temporary aliases still require the full parser.
pub(crate) fn checked_output(data: &crate::Snapshot) -> Result<bool> {
    if data.len() < 16 << 20
        || !INPUT.with_borrow(|slot| slot.as_ref().and_then(|i| i.matching(data)).is_some())
    {
        return Ok(false);
    }
    let Some((mut doc, input)) = validated_index(data, None)? else {
        return Ok(false);
    };
    if !std::ptr::eq(input, data.as_ref())
        || crate::font_resources::clean_for_append(&mut doc).is_err()
    {
        return Ok(false);
    }
    if append::eligible(data, &doc) {
        append::keep(data, doc);
    }
    Ok(true)
}

pub(crate) fn decrypted(doc: &Document) -> Result<()> {
    inspect(doc, &mut Budget::new())
}

struct Budget<'a> {
    password: Option<&'a str>,
    locked: bool,
    remaining: usize,
    tokens: usize,
    objects: usize,
}
impl Budget<'_> {
    fn new() -> Self {
        Self {
            password: None,
            locked: false,
            remaining: 256 * 1024 * 1024,
            tokens: TOKENS,
            objects: MAX_OBJECTS,
        }
    }
    fn decoded(&mut self, bytes: &[u8], flate: bool) -> Result<Vec<u8>> {
        self.decode_stream(bytes, flate, None)
    }
    fn decode_stream(&mut self, bytes: &[u8], flate: bool, xref: Option<&[u8]>) -> Result<Vec<u8>> {
        let limit = self.remaining.min(STREAM);
        let mut data = Vec::new();
        if flate {
            let mut z = flate2::read::ZlibDecoder::new(bytes);
            if let Err(err) = (&mut z).take(limit as u64 + 1).read_to_end(&mut data) {
                if err.kind() != std::io::ErrorKind::UnexpectedEof
                    || data.len() > limit
                    || z.total_in() != bytes.len() as u64
                    || !xref.is_some_and(|header| sync_xref::complete(header, bytes, &data))
                {
                    return Err(UNSAFE.into());
                }
            }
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
pub(super) fn name(raw: &[u8]) -> Vec<u8> {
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

// Gli ObjStm sono compressi PRIMA della cifratura. Non tentare di
// interpretare il cifrato come zlib o come sintassi PDF. Prima di lasciare
// che il parser espanda gli oggetti, controllare i byte in chiaro con gli
// stessi limiti dei file normali. Gli indici XRef restano sempre in chiaro.
struct ObjectStream {
    id: Option<ObjectId>,
    marker: usize,
    payload: std::ops::Range<usize>,
    flate: bool,
}

fn object_streams(
    bytes: &[u8],
    streams: &[ObjectStream],
    encryption_hint: bool,
    budget: &mut Budget,
) -> Result<()> {
    if streams.is_empty() {
        return Ok(());
    }
    if encryption_hint {
        // Leggere solo le intestazioni di questi flussi nella copia di
        // controllo. Anche con una password di apertura vuota lopdf non
        // deve espandere un ObjStm prima del controllo della dimensione.
        let mut headers = bytes.to_vec();
        for stream in streams {
            headers[stream.marker..stream.marker + 6].copy_from_slice(b"endobj");
        }
        let mut doc = Document::load_mem(&headers)?;
        drop(headers);
        if doc.is_encrypted() {
            crate::crypto::normalize_legacy_length(&mut doc)?;
            let state = match doc.encryption_state.take() {
                Some(state) => state,
                None => {
                    let algorithm = lopdf::encryption::PasswordAlgorithm::try_from(&doc)?;
                    let pass = algorithm.sanitize_password(budget.password.unwrap_or_default())?;
                    if let Err(error) = doc.authenticate_raw_password(&pass) {
                        if !matches!(
                            error,
                            lopdf::Error::Decryption(
                                lopdf::encryption::DecryptionError::IncorrectPassword
                            )
                        ) {
                            return Err(error.into());
                        }
                        // La lettura del dizionario Encrypt è consentita. Il
                        // rendering resta bloccato e il controllo non va in cache.
                        budget.locked = true;
                        return Ok(());
                    }
                    lopdf::EncryptionState::decode(&doc, pass)?
                }
            };
            let header = bytes.windows(5).position(|w| w == b"%PDF-").ok_or(UNSAFE)?;
            let reader = lopdf::Reader {
                buffer: &bytes[header..],
                document: doc,
                encryption_state: None,
                raw_objects: Default::default(),
            };
            let mut seen = BTreeSet::new();
            for stream in streams {
                let id = stream.id.ok_or(UNSAFE)?;
                // In aggiornamenti incrementali vale l'ultima versione attiva.
                if !seen.insert(id) {
                    continue;
                }
                let mut object = reader.get_object(id, &mut Default::default())?;
                if !object.as_stream()?.dict.has_type(b"ObjStm") {
                    return Err(UNSAFE.into());
                }
                lopdf::encryption::decrypt_object(&state, id, &mut object)?;
                let clear = object.as_stream()?;
                let filters = if clear.dict.has(b"Filter") {
                    clear.filters()?
                } else {
                    Vec::new()
                };
                let flate = match filters.as_slice() {
                    [] => false,
                    [b"FlateDecode" | b"Fl"] => true,
                    _ => return Err(UNSAFE.into()),
                };
                let payload = budget.decoded(&clear.content, flate)?;
                syntax(&payload, false, budget)?;
            }
            return Ok(());
        }
    }
    for stream in streams {
        let payload = budget.decoded(&bytes[stream.payload.clone()], stream.flate)?;
        syntax(&payload, false, budget)?;
    }
    Ok(())
}

// Ignora delimitatori fra parentesi, stringhe esadecimali, commenti e
// dati binari. I flussi /ObjStm sono essi stessi oggetti per il parser.
fn syntax(bytes: &[u8], file: bool, budget: &mut Budget) -> Result<Vec<Vec<u8>>> {
    let mut i = 0;
    let mut depth = 0usize;
    let mut state = 0usize;
    let mut prev = &[][..];
    let mut prior = prev;
    let mut id = None;
    let mut body = 0;
    let mut streams = vec![];
    let mut encryption_hint = false;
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
        // Long, sparse structure arrays in tagged PDFs. Consume only whole
        // tokens inside a container, accounting for every entry as usual.
        if !file && depth > 0 && b == b'n' && bytes[start..].starts_with(b"null null ") {
            let count = bytes[start..]
                .as_chunks::<5>()
                .0
                .iter()
                .take_while(|s| *s == b"null ")
                .count();
            budget.tokens = budget.tokens.checked_sub(count).ok_or(LIMIT)?;
            i = start + count * 5;
            prior = b"null";
            prev = prior;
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
                b"/Encrypt" => encryption_hint = true,
                b"obj" => {
                    body = i;
                    id = std::str::from_utf8(prior)
                        .ok()
                        .and_then(|n| n.parse().ok())
                        .zip(std::str::from_utf8(prev).ok().and_then(|n| n.parse().ok()));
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
                    if index {
                        let header = direct.and_then(|_| bytes.get(body..start));
                        budget.decode_stream(&bytes[i..end], flate, header)?;
                    }
                    if object_stream {
                        streams.push(ObjectStream {
                            id,
                            marker: start,
                            payload: i..end,
                            flate,
                        });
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
        prior = prev;
        prev = token;
    }
    object_streams(bytes, &streams, encryption_hint, budget)?;
    Ok(calls)
}

pub(crate) fn content(
    bytes: &[u8],
) -> Result<lopdf::content::Content<Vec<lopdf::content::Operation>>> {
    validate_content(bytes)?;
    Ok(lopdf::content::Content::decode(bytes)?)
}

fn validate_content(bytes: &[u8]) -> Result<()> {
    if bytes.len() > STREAM {
        return Err(LIMIT.into());
    }
    syntax(bytes, false, &mut Budget::new())?;
    Ok(())
}

// The spacing check uses only font state and text operations. Retaining
// hundreds of thousands of path operands can exceed the reader's budget.
pub(crate) fn spacing_content(bytes: &[u8]) -> Result<lopdf::content::Content> {
    validate_content(bytes)?;
    Ok(lopdf::content::Content::decode_filtered(bytes, |op| {
        matches!(
            op.operator.as_str(),
            "q" | "Q" | "Tf" | "Tj" | "TJ" | "'" | "\""
        )
    })?)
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

fn commands(s: &Stream, payload: &[u8], budget: &mut Budget) -> Result<Vec<Vec<u8>>> {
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
    // L'input compresso è già limitato dal file. Addebita ciascuna uscita
    // decodificata una sola volta, comprese le fasi intermedie dei filtri.
    if payload.len() > STREAM {
        return Err(LIMIT.into());
    }
    revision::inspect(payload, &filters, budget, |budget| {
        if filters.is_empty() {
            budget.remaining = budget.remaining.checked_sub(payload.len()).ok_or(LIMIT)?;
            return syntax(payload, false, budget);
        }
        let mut data = std::borrow::Cow::Borrowed(payload);
        for &filter in &filters {
            let decoded = match filter {
                b"FlateDecode" | b"Fl" => budget.decoded(&data, true)?,
                b"ASCII85Decode" | b"A85" if data.len() <= STREAM / 4 => {
                    let mut ascii = Stream::new(Dictionary::new(), data.into_owned());
                    ascii.dict.set("Filter", "ASCII85Decode");
                    let out = ascii.decompressed_content().map_err(|_| UNSAFE)?;
                    budget.remaining = budget.remaining.checked_sub(out.len()).ok_or(LIMIT)?;
                    out
                }
                _ => return Err(UNSAFE.into()),
            };
            data = std::borrow::Cow::Owned(decoded);
        }
        syntax(&data, false, budget)
    })
}

fn inspect(doc: &Document, budget: &mut Budget) -> Result<()> {
    inspect_index(doc, None, budget)
}
fn inspect_index(doc: &Document, input: Option<&[u8]>, budget: &mut Budget) -> Result<()> {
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
                calls.insert(
                    id,
                    commands(s, crate::pdf_index::payload(doc, input, s)?, budget)?,
                );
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
    // I documenti lunghi possono avere molti flussi brevi. Mantieni il
    // tetto per foglio e un secondo tetto per il lavoro totale, senza
    // azzerare mai i limiti di byte, archi o oggetti fra una pagina e l'altra.
    let mut left = budget.tokens
        + pages
            .len()
            .saturating_sub(1)
            .saturating_mul(128_000)
            .min(3 * TOKENS);
    for page in pages {
        let available = left.min(TOKENS);
        budget.tokens = available;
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
                    calls.insert(
                        id,
                        commands(s, crate::pdf_index::payload(doc, input, s)?, budget)?,
                    );
                }
            }
            todo.push((id, page));
        }
        left -= available - budget.tokens;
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

    pub(super) fn pdf(body: &[u8], own: bool) -> Vec<u8> {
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
    fn spacing_pass_keeps_only_text_and_font_state_with_the_same_safety_checks() -> Result<()> {
        let mut data = b"q 0 0 1 1 re f Q ".to_vec();
        data.extend_from_slice(&b"0.1 0.3 m 55 31 l S ".repeat(2048));
        data.extend_from_slice(b"BT /F1 12 Tf (test  q Q) Tj [(two) 0 (  words)] TJ ET");
        let filtered = spacing_content(&data)?;
        let mut all = content(&data)?;
        all.operations.retain(|op| {
            !matches!(
                op.operator.as_str(),
                "re" | "f" | "m" | "l" | "S" | "BT" | "ET"
            )
        });
        assert_eq!(filtered.operations.len(), 5);
        assert_eq!(filtered.encode()?, all.encode()?);
        assert!(spacing_content(&b"q ".repeat(513)).is_err());
        Ok(())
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
    fn flate_is_charged_once_and_cannot_exceed_the_budget() {
        let data = b"q 0 0 1 1 re f Q ".repeat(512);
        let mut compressed = Stream::new(dictionary! {}, data.clone());
        compressed.compress().unwrap();
        assert!(compressed.dict.has(b"Filter"));
        let mut budget = Budget::new();
        budget.remaining = data.len();
        commands(&compressed, &compressed.content, &mut budget).unwrap();
        assert_eq!(budget.remaining, 0);
        budget.remaining = data.len() - 1;
        assert!(commands(&compressed, &compressed.content, &mut budget).is_err());
    }
    #[test]
    fn unverifiable_document_or_content_is_not_forwarded() {
        assert!(before_pdfium(b"%PDF-1.6\n%%EOF").is_err());
        let s = Stream::new(dictionary! {"Filter"=>"UnknownFilter"}, Vec::new());
        assert!(commands(&s, &s.content, &mut Budget::new()).is_err());
        let bad = Stream::new(dictionary! {"Filter"=>"FlateDecode"}, vec![9; 256]);
        assert!(commands(&bad, &bad.content, &mut Budget::new()).is_err());
    }
    #[test]
    fn encrypted_compressed_stream_requires_password_then_checks_depth() -> Result<()> {
        use crate::crypto::{protect, Protection};
        let make = |n: usize| -> Result<Vec<u8>> {
            let mut plain = Document::load_mem(include_bytes!("../output/pdf/B-destinazione.pdf"))?;
            // lopdf omette gli ObjStm ridondanti al salvataggio. Si assegna
            // il tipo definitivo dopo la serializzazione, a lunghezza invariata.
            let body = format!(
                "700 0 {}<</Note({})>>{}",
                "[".repeat(n),
                "testo".repeat(90),
                "]".repeat(n)
            );
            let mut stream = Stream::new(
                dictionary! {"Type"=>"TmpStm","First"=>6,"N"=>1},
                body.into_bytes(),
            );
            stream.compress()?;
            assert!(stream.dict.has(b"Filter"));
            plain.add_object(stream);
            let mut source = vec![];
            plain.save_to(&mut source)?;
            let mut out = protect(
                &source,
                &Protection {
                    opening_password: "esempio".into(),
                    owner_password: "autorizzazione".into(),
                    ..Default::default()
                },
            )?
            .to_vec();
            let index = out.windows(7).position(|s| s == b"/TmpStm").ok_or(UNSAFE)?;
            out[index..index + 7].copy_from_slice(b"/ObjStm");
            Ok(out)
        };
        for n in [1, DEPTH + 1] {
            let encrypted = make(n)?;
            assert!(crate::crypto::encrypted(&encrypted)?);
            assert!(before_open(&encrypted, None)
                .unwrap_err()
                .is::<crate::worker::Locked>());
            assert!(before_open(&encrypted, Some("errata"))
                .unwrap_err()
                .is::<crate::worker::Locked>());
            let result = before_open(&encrypted, Some("esempio"));
            if n == 1 {
                result?;
            } else {
                assert_eq!(result.unwrap_err().to_string(), LIMIT);
            }
        }
        Ok(())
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

#[test]
fn command_digest_only_matches_the_full_immutable_input() {
    let a: crate::Snapshot = vec![0; 4 << 20].into();
    let b: crate::Snapshot = vec![1; 4 << 20].into();
    with_snapshot(&a, || {
        let first = key(&a).unwrap().0;
        assert_ne!(first, key(&a[1..]).unwrap().0);
        assert_ne!(first, key(&b).unwrap().0);
        assert!(group_hint(&a, || true));
        assert!(group_hint(&a, || panic!("duplicate scan")));
        assert!(!group_hint(&b, || false));
        with_snapshot(&b, || assert!(!group_hint(&b, || false)));
        assert_eq!(key(&a).unwrap().0, first);
    });
    INPUT.with_borrow(|i| assert!(i.is_none()));
}

#[test]
fn command_separates_replaced_output_from_input_and_subslices() {
    let a: crate::Snapshot = vec![0; 4 << 20].into();
    let b: crate::Snapshot = vec![1; 16 << 20].into();
    let c: crate::Snapshot = vec![2; 16 << 20].into();
    with_snapshot(&a, || {
        assert!(group_hint(&a, || true));
        track_output(&b);
        let id = key(&b).unwrap().0;
        assert!(!group_hint(&b, || false));
        track_output(&b);
        assert!(!group_hint(&b, || panic!("duplicate scan")));
        assert!(group_hint(&b[..b.len() - 1], || true));
        assert!(group_hint(&a, || panic!("lost input")));
        track_output(&c);
        assert_ne!(id, key(&c).unwrap().0);
        assert!(group_hint(&b, || true));
        assert!(group_hint(&c, || true));
        assert_eq!(std::sync::Arc::strong_count(&b), 1);
    });
    INPUT.with_borrow(|i| assert!(i.is_none()));
    assert_eq!(std::sync::Arc::strong_count(&c), 1);
}
