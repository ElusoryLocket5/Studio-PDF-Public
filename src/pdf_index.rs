//! Recover a displaced startxref, never infer missing objects or discard a revision.
//! Only the structural reader sees the temporary pointer. The original snapshot
//! stays intact for display, signatures, comparison, and Undo.
use lopdf::{xref::XrefEntry, Document};

pub(crate) fn load(bytes: &[u8]) -> crate::Result<Document> {
    crate::pdf_depth::load(bytes, parse)
}

// Only used for inspection, never passed to a writer. Read each stream
// directly from the validated snapshot. Keep the full parser for encrypted
// documents, small inputs and files that require index recovery.
pub(super) fn parse_structure(bytes: &[u8]) -> crate::Result<(Document, Option<&[u8]>)> {
    if bytes.len() < 16 * 1024 * 1024 {
        return Ok((parse(bytes)?, None));
    }
    index(bytes)
}

fn index(bytes: &[u8]) -> crate::Result<(Document, Option<&[u8]>)> {
    let reader = lopdf::Reader {
        buffer: bytes,
        document: Document::new(),
        encryption_state: None,
        raw_objects: Default::default(),
    };
    match reader.read_index() {
        Ok(doc) if doc.is_encrypted() || doc.encryption_state.is_some() => Ok((doc, None)),
        Ok(doc) => {
            let at = bytes
                .windows(5)
                .position(|w| w == b"%PDF-")
                .ok_or("PDF non valido.")?;
            Ok((doc, Some(&bytes[at..])))
        }
        Err(lopdf::Error::Parse(_) | lopdf::Error::Xref(_)) => Ok((parse(bytes)?, None)),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn payload<'a>(
    doc: &Document,
    input: Option<&'a [u8]>,
    stream: &'a lopdf::Stream,
) -> crate::Result<&'a [u8]> {
    let (Some(bytes), Some(start)) = (input, stream.start_position) else {
        return Ok(&stream.content);
    };
    let len = usize::try_from(stream.dict.get_deref(b"Length", doc)?.as_i64()?)?;
    bytes
        .get(start..)
        .and_then(|b| b.get(..len))
        .ok_or_else(|| "PDF non valido.".into())
}

// Tied to a single immutable slice for its entire lifetime. Only the
// deferred index can be reused. A full, repaired or encrypted document
// never stays here after the callback, nor do the streams of past pages.
pub(super) struct Inspection<'a> {
    bytes: &'a [u8],
    deferred: std::cell::Cell<Option<(Document, &'a [u8])>>,
}

impl<'a> Inspection<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            deferred: Default::default(),
        }
    }

    pub(super) fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub(crate) fn has_deferred(&self) -> bool {
        let doc = self.deferred.take();
        let ready = doc.is_some();
        self.deferred.set(doc);
        ready
    }

    pub(crate) fn take_deferred(&self) -> Option<Document> {
        self.deferred
            .take()
            .and_then(|(doc, input)| std::ptr::eq(self.bytes, input).then_some(doc))
    }
    pub(crate) fn resume(&self, doc: Document) {
        self.deferred.set(Some((doc, self.bytes)));
    }

    pub(super) fn prepare(&self) -> crate::Result<()> {
        if self.bytes.len() >= 16 << 20 && !self.has_deferred() {
            if let Some(index) = crate::pdf_depth::validated_index(self.bytes, None)? {
                self.deferred.set(Some(index));
            }
        }
        Ok(())
    }

    pub(super) fn with_document<T>(
        &self,
        page: Option<i32>,
        read: impl FnOnce(&Document) -> crate::Result<T>,
    ) -> crate::Result<T> {
        let (mut doc, input) = match self.deferred.take() {
            Some(snapshot) => snapshot,
            None => {
                crate::pdf_depth::before_pdfium(self.bytes)?;
                let (doc, input) = match crate::pdf_depth::append::inspection(self.bytes) {
                    Some(doc) => (doc, Some(self.bytes)),
                    None => parse_structure(self.bytes)?,
                };
                let Some(input) = input else {
                    return read(&doc);
                };
                (doc, input)
            }
        };
        // Any error during materialization or use drops the whole index.
        let loaded = match page {
            Some(page) => read_text_resources(&mut doc, input, page)?,
            None => vec![],
        };
        let value = read(&doc)?;
        for (id, offset, previous) in loaded {
            let stream = doc.get_object_mut(id)?.as_stream_mut()?;
            stream.content = previous;
            stream.start_position = Some(offset);
        }
        self.deferred.set(Some((doc, input)));
        Ok(value)
    }
}

type LoadedStream = (lopdf::ObjectId, usize, Vec<u8>);

// Text spacing requires only this page's operators and character maps.
// Do not load other pages, photos, attachment data or font programs.
fn read_text_resources(
    doc: &mut Document,
    input: &[u8],
    page: i32,
) -> crate::Result<Vec<LoadedStream>> {
    let id = crate::structure::page_id(doc, page)?;
    let mut ids = std::collections::BTreeSet::new();
    for stream in crate::overlays::streams(doc, id)? {
        if let (Some(id), _) = doc.dereference(&stream)? {
            ids.insert(id);
        }
    }
    for font in doc.get_page_fonts(id)?.values() {
        for name in [b"ToUnicode".as_slice(), b"Encoding"] {
            if let Ok(value) = font.get(name) {
                if let (Some(id), lopdf::Object::Stream(_)) = doc.dereference(value)? {
                    ids.insert(id);
                }
            }
        }
    }
    let mut left = 64usize << 20;
    let mut loaded = Vec::new();
    for id in ids {
        let stream = doc.get_object(id)?.as_stream()?;
        let Some(offset) = stream.start_position else {
            continue;
        };
        let data = payload(doc, Some(input), stream)?;
        left = left.checked_sub(data.len()).ok_or("PDF non valido.")?;
        let data = data.to_vec();
        let stream = doc.get_object_mut(id)?.as_stream_mut()?;
        loaded.push((id, offset, std::mem::replace(&mut stream.content, data)));
        stream.start_position = None;
    }
    Ok(loaded)
}

pub(crate) fn exact(bytes: &[u8]) -> crate::Result<Document> {
    crate::pdf_depth::load(bytes, |b| Ok(Document::load_mem(b)?))
}

pub(crate) fn parse(bytes: &[u8]) -> crate::Result<Document> {
    match Document::load_mem(bytes) {
        Ok(doc) => Ok(doc),
        Err(lopdf::Error::Parse(_) | lopdf::Error::Xref(_)) => recover(bytes).ok_or_else(|| {
            "L’indice del PDF è danneggiato o ambiguo. Nessuna modifica applicata.".into()
        }),
        Err(error) => Err(error.into()),
    }
}

fn single(data: &[u8], token: &[u8]) -> Option<usize> {
    let mut positions = data
        .windows(token.len())
        .enumerate()
        .filter(|(_, s)| *s == token);
    let at = positions.next()?.0;
    positions.next().is_none().then_some(at)
}

fn recover(bytes: &[u8]) -> Option<Document> {
    let header = bytes
        .get(..bytes.len().min(1024))?
        .windows(5)
        .position(|s| s == b"%PDF-")?;
    let data = &bytes[header..];
    let marker = single(data, b"startxref")?;
    let end = single(data, b"%%EOF")?;
    let value = data.get(marker + 9..end)?.trim_ascii();
    if value.is_empty()
        || value.len() > 10
        || !value.iter().all(u8::is_ascii_digit)
        || data.len() - end > 512
        || data.windows(10).any(|s| s == b"/ByteRange")
    {
        return None;
    }
    let old: usize = std::str::from_utf8(value).ok()?.parse().ok()?;
    // Only a conventional cross-reference table with one contiguous section.
    let index = single(data, b"\nxref")? + 1;
    if index >= marker {
        return None;
    }
    if index.abs_diff(old) > 1024 || index == old {
        return None;
    }
    let trailer = single(&data[index..marker], b"trailer")? + index;
    let tail = &data[trailer..marker];
    if [b"/Encrypt".as_slice(), b"/Prev", b"/XRefStm"]
        .iter()
        .any(|k| tail.windows(k.len()).any(|s| s == *k))
    {
        return None;
    }
    let mut items = std::str::from_utf8(&data[index..trailer])
        .ok()?
        .split_ascii_whitespace();
    if items.next()? != "xref" || items.next()? != "0" {
        return None;
    }
    let size = items.next()?.parse::<u32>().ok()?;
    if size < 2 || size as usize > (trailer - index) / 16 {
        return None;
    }
    let mut live = 0;
    for id in 0..size {
        let offset = items.next()?.parse::<usize>().ok()?;
        let generation = items.next()?.parse::<u16>().ok()?;
        match items.next()? {
            "f" => continue,
            "n" if id > 0 && offset < index => {
                let name = format!("{id} {generation} obj");
                let rest = data.get(offset..index)?.strip_prefix(name.as_bytes())?;
                if !rest.first()?.is_ascii_whitespace() {
                    return None;
                }
                live += 1;
            }
            _ => return None,
        }
    }
    if items.next().is_some() || live == 0 {
        return None;
    }
    let mut candidate = data[..marker].to_vec();
    candidate.extend_from_slice(format!("startxref\n{index}\n").as_bytes());
    candidate.extend_from_slice(&data[end..]);
    let doc = Document::load_mem(&candidate).ok()?;
    if doc.is_encrypted()
        || doc.trailer.get(b"Size").ok()?.as_i64().ok()? != i64::from(size)
        || doc.objects.len() != live
        || doc
            .reference_table
            .entries
            .iter()
            .any(|(&id, entry)| match entry {
                XrefEntry::Normal { generation, .. } => {
                    !doc.objects.contains_key(&(id, *generation))
                }
                XrefEntry::Compressed { .. } => true,
                _ => false,
            })
    {
        return None;
    }
    let root = doc.catalog().ok()?;
    let pages = doc
        .dereference(root.get(b"Pages").ok()?)
        .ok()?
        .1
        .as_dict()
        .ok()?;
    let count = pages.get(b"Count").ok()?.as_i64().ok()?;
    if count <= 0 || doc.page_iter().count() as i64 != count {
        return None;
    }
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_sparse_parent_tree_round_trips_without_reindexing() -> crate::Result<()> {
        use lopdf::{dictionary, Object};
        // Every null in a tagged PDF takes one enum slot. Prevent an inline
        // stream or dictionary from multiplying the resident cost again.
        let bytes = std::mem::size_of::<Object>();
        assert!(bytes <= 40, "{bytes} bytes per object");
        let mut doc = Document::load_mem(include_bytes!("../output/pdf/B-destinazione.pdf"))?;
        let root = doc.trailer.get(b"Root")?.as_reference()?;
        let page = doc.get_pages()[&1];
        doc.get_object_mut(page)?
            .as_dict_mut()?
            .set("StructParents", 0);
        let tree = doc.new_object_id();
        let tag = doc.add_object(dictionary! {"Type"=>"StructElem","S"=>"TD","P"=>tree,"Pg"=>page});
        let mut values = vec![Object::Null; 70_003];
        for i in [3, 65_539, 70_002] {
            values[i] = tag.into();
        }
        let sparse = doc.add_object(Object::Array(values));
        let parents = doc.add_object(dictionary! {"Nums"=>vec![0.into(),sparse.into()]});
        doc.set_object(
            tree,
            dictionary! {"Type"=>"StructTreeRoot","ParentTree"=>parents,"K"=>tag},
        );
        doc.get_object_mut(root)?
            .as_dict_mut()?
            .set("StructTreeRoot", tree);
        for _ in 0..2 {
            let mut raw = Vec::new();
            doc.save_to(&mut raw)?;
            doc = load(&raw)?;
            let array = doc.get_object(sparse)?.as_array()?;
            assert_eq!(array.len(), 70_003);
            assert!(array.iter().enumerate().all(|(i, value)| {
                if matches!(i, 3 | 65_539 | 70_002) {
                    value.as_reference().ok() == Some(tag)
                } else {
                    matches!(value, Object::Null)
                }
            }));
            assert_eq!(
                doc.get_object(root)?
                    .as_dict()?
                    .get(b"StructTreeRoot")?
                    .as_reference()?,
                tree
            );
        }
        Ok(())
    }
    fn fixture() -> Vec<u8> {
        use lopdf::dictionary;
        let mut d = Document::with_version("1.5");
        let parent = d.new_object_id();
        let page=d.add_object(dictionary!{"Type"=>"Page","Parent"=>parent,"MediaBox"=>vec![0.into(),0.into(),600.into(),850.into()]});
        d.objects.insert(
            parent,
            dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![page.into()]}.into(),
        );
        let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
        d.trailer.set("Root", root);
        let mut out = vec![];
        d.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
        d.save_to(&mut out).unwrap();
        let at = single(&out, b"startxref").unwrap();
        let offset = single(&out, b"\nxref").unwrap() + 1;
        out.truncate(at);
        out.extend_from_slice(format!("startxref\n{}\n%%EOF\n% comment\n", offset + 9).as_bytes());
        [b"% prefix\n".as_slice(), &out].concat()
    }
    #[test]
    fn inspection_borrows_the_correct_stream_and_only_materializes_the_requested_page(
    ) -> crate::Result<()> {
        use lopdf::{dictionary, Object, Stream};
        let mut doc = Document::load_mem(include_bytes!("../output/pdf/B-destinazione.pdf"))?;
        let first = doc.get_pages()[&1];
        let content = b"q 0.1 0.2 0.3 rg 2 3 4 5 re f Q\n".repeat(12);
        let mut stream = Stream::new(dictionary! {}, content.clone());
        stream.compress()?;
        let data = doc.add_object(stream);
        doc.get_dictionary_mut(first)?.set("Contents", data);
        let image = doc.add_object(Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image"},
            vec![121; 4096],
        ));
        doc.get_dictionary_mut(first)?.set("Probe", image);
        for kind in [
            lopdf::xref::XrefType::CrossReferenceTable,
            lopdf::xref::XrefType::CrossReferenceStream,
        ] {
            doc.reference_table.cross_reference_type = kind;
            let mut raw = vec![];
            doc.save_to(&mut raw)?;
            let bytes = [b"% prefix\n".as_slice(), &raw].concat();
            let (mut indexed, input) = index(&bytes)?;
            let input = input.ok_or("index")?;
            let s = indexed.get_object(data)?.as_stream()?;
            assert!(s.content.is_empty());
            assert_eq!(
                payload(&indexed, Some(input), s)?,
                doc.get_object(data)?.as_stream()?.content
            );
            assert!(payload(&indexed, Some(&input[..10]), s).is_err());
            read_text_resources(&mut indexed, input, 0)?;
            assert_eq!(
                indexed
                    .get_object(data)?
                    .as_stream()?
                    .decompressed_content()?,
                content
            );
            assert!(indexed.get_object(image)?.as_stream()?.content.is_empty());
            assert!(
                matches!(parse(&bytes)?.get_object(image)?,Object::Stream(s) if s.content.len()==4096)
            );
        }
        Ok(())
    }

    #[test]
    fn shared_index_releases_text_streams_and_discards_failed_reads() -> crate::Result<()> {
        use lopdf::{dictionary, Stream};
        let mut doc = Document::load_mem(include_bytes!("../output/pdf/B-destinazione.pdf"))?;
        let first = doc.get_pages()[&1];
        let content = b"q 0.1 0.2 0.3 rg 2 3 4 5 re f Q";
        let data = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
        doc.get_dictionary_mut(first)?.set("Contents", data);
        let mut bytes = vec![];
        doc.save_to(&mut bytes)?;
        // Use the deferred representation of a large PDF without a large fixture.
        let (indexed, input) = index(&bytes)?;
        let cache = Inspection::new(&bytes);
        cache.deferred.set(Some((indexed, input.ok_or("index")?)));
        for _ in 0..2 {
            cache.with_document(Some(0), |d| {
                assert_eq!(d.get_object(data)?.as_stream()?.content, content);
                Ok(())
            })?;
            cache.with_document(None, |d| {
                let stream = d.get_object(data)?.as_stream()?;
                assert!(stream.content.is_empty());
                assert!(stream.start_position.is_some());
                Ok(())
            })?;
        }
        let failure = cache.with_document(Some(0), |_| Err::<(), _>("test".into()));
        assert!(failure.is_err());
        assert!(cache.deferred.take().is_none());
        Ok(())
    }

    #[test]
    fn preview_reuses_only_an_index_for_the_validated_input() -> crate::Result<()> {
        use lopdf::{dictionary, Stream};
        let mut d = Document::load_mem(include_bytes!("../output/pdf/B-destinazione.pdf"))?;
        let data = d.add_object(Stream::new(dictionary! {}, vec![17; 16 << 20]));
        let mut bytes = vec![];
        d.save_to(&mut bytes)?;
        let cache = Inspection::new(&bytes);
        cache.prepare()?;
        let (doc, input) = cache.deferred.take().ok_or("missing checked index")?;
        assert!(std::ptr::eq(input, bytes.as_slice()));
        let index = doc.get_object(data)? as *const _;
        cache.deferred.set(Some((doc, input)));
        // A live index survives prepare, whereas a restored copy gets its own
        // deferred streams even when the file digest was already checked.
        cache.prepare()?;
        let restored = bytes.clone();
        let other = Inspection::new(&restored);
        other.prepare()?;
        let (second, backing) = other.deferred.take().ok_or("missing restored index")?;
        assert!(std::ptr::eq(backing, restored.as_slice()));
        assert!(!std::ptr::eq(index, second.get_object(data)?));
        cache.with_document(Some(0), |d| {
            assert!(std::ptr::eq(index, d.get_object(data)?));
            assert!(d.get_object(data)?.as_stream()?.content.is_empty());
            Ok(())
        })?;
        let bad = vec![b'['; 16 << 20];
        let invalid = Inspection::new(&bad);
        assert!(invalid.prepare().is_err());
        assert!(invalid.deferred.take().is_none());
        Ok(())
    }

    #[test]
    fn sparse_arrays_keep_comments_numbers_and_nested_entries() -> crate::Result<()> {
        use lopdf::Object;
        let ops = crate::pdf_depth::content(
            b"[null null % keep slots\n 25 null null [null null null] (null null )] TJ",
        )?;
        let values = ops.operations[0].operands[0].as_array()?;
        assert_eq!(values.len(), 7);
        assert!(matches!(values[0], Object::Null));
        assert!(matches!(values[1], Object::Null));
        assert_eq!(values[2].as_i64()?, 25);
        assert_eq!(values[5].as_array()?.len(), 3);
        assert_eq!(values[6].as_str()?, b"null null ");
        Ok(())
    }

    #[test]
    fn displaced_pointer_requires_a_complete_single_revision() {
        let bytes = fixture();
        assert!(Document::load_mem(&bytes).is_err());
        assert_eq!(load(&bytes).unwrap().get_pages().len(), 1);
        for extra in [
            b"\nstartxref\n11\n%%EOF".as_slice(),
            b"\n/ByteRange",
            b"\nxref\n",
        ] {
            assert!(load(&[&bytes[..], extra].concat()).is_err());
        }
        let mut missing = bytes;
        let pos = single(&missing, b"1 0 obj").unwrap();
        missing[pos] = b'9';
        assert!(load(&missing).is_err());
    }
}
