//! A small, snapshot-specific index for isolated photo translations and
//! resizes. Keep only the page dictionaries and their drawing instructions.
//! It cannot stand in for the source document in a full rewrite.
use super::*;
use lopdf::Dictionary;
use std::collections::BTreeSet;

pub(crate) struct Index {
    delta: Document,
    pages: Vec<Option<Page>>,
}

pub(crate) struct Page {
    pub(crate) id: ObjectId,
    pub(crate) object: Object,
    pub(crate) streams: Vec<(ObjectId, Stream)>,
}

// Bound copies *before* cloning nested metadata. Very large resources,
// aliased pages and unusual streams use the ordinary checked path.
pub(crate) fn charge(dict: &Dictionary, left: &mut usize) -> Option<()> {
    fn item(o: &Object, left: &mut usize) -> Option<()> {
        *left = left.checked_sub(128)?;
        match o {
            Object::Dictionary(d) => charge(d, left)?,
            Object::Array(a) => {
                for v in a {
                    item(v, left)?;
                }
            }
            Object::String(v, _) | Object::Name(v) => *left = left.checked_sub(v.len())?,
            Object::Stream(_) => return None,
            _ => {}
        }
        Some(())
    }
    *left = left.checked_sub(256)?;
    for (key, value) in dict.iter() {
        *left = left.checked_sub(key.len() + 128)?;
        item(value, left)?;
    }
    Some(())
}

impl Page {
    pub(crate) fn capture(
        doc: &Document,
        input: Option<&[u8]>,
        id: ObjectId,
        left: &mut usize,
    ) -> Option<Self> {
        let obj = doc.objects.get(&id)?;
        let dict = obj.as_dict().ok()?;
        charge(dict, left)?;
        match dict.get_deref(b"Contents", doc).ok()? {
            Object::Array(ids) if ids.len() <= 128 => {}
            Object::Stream(_) => {}
            _ => return None,
        }
        let ids = doc.get_page_contents(id);
        if ids.is_empty() || ids.len() > 128 {
            return None;
        }
        let mut streams = Vec::new();
        for key in ids {
            let stream = doc.objects.get(&key)?.as_stream().ok()?;
            if stream.dict.has(b"F")
                || stream.dict.has_type(b"ObjStm")
                || stream.dict.has_type(b"XRef")
            {
                return None;
            }
            charge(&stream.dict, left)?;
            let payload = crate::pdf_index::payload(doc, input, stream).ok()?;
            *left = left.checked_sub(payload.len())?;
            let mut s = stream.clone();
            if input.is_some() && s.start_position.is_some() {
                s.content = payload.to_vec();
                s.start_position = None;
            }
            streams.push((key, s));
        }
        Some(Self {
            id,
            object: obj.clone(),
            streams,
        })
    }
}

type Source<'a> = (Document, ObjectId, &'a [(ObjectId, Stream)]);
impl Index {
    pub(crate) fn capture(bytes: &[u8], doc: &Document, input: Option<&[u8]>) -> Option<Self> {
        if doc.is_encrypted()
            || doc.encryption_state.is_some()
            || !structure::can_append(bytes, doc)
        {
            return None;
        }
        let mut left = 8usize << 20;
        charge(&doc.trailer, &mut left)?;
        let mut pages = Vec::new();
        let mut seen = BTreeSet::new();
        for id in doc.page_iter() {
            if pages.len() >= 2048 || !seen.insert(id) {
                return None;
            }
            let mut budget = left.min(512 << 10);
            let before = budget;
            let page = Page::capture(doc, input, id, &mut budget);
            left -= before - budget;
            pages.push(page);
        }
        Some(Self {
            delta: Document::new_from_prev(doc),
            pages,
        })
    }

    pub(super) fn page(&self, n: i32) -> Option<Source<'_>> {
        let p = self.pages.get(usize::try_from(n).ok()?)?.as_ref()?;
        let mut delta = self.delta.clone();
        delta.set_object(p.id, p.object.clone());
        Some((delta, p.id, &p.streams))
    }
}
