//! Only locally generated, non-destructive page patches may enter this path.
//! Bind the deferred object table and syntax costs to an immutable Arc.
//! A copied buffer, repaired xref, encrypted document or an unrelated edit
//! goes through the full reader. Never serialize the deferred table itself.
use super::*;
use crate::{image_move::cache::Page, Engine, Snapshot};
use std::sync::{Arc, Weak};

pub(crate) const MAX_PATCH: usize = 2 << 20;

#[derive(Clone, Copy)]
pub(crate) struct Cost {
    stamp: u64,
    prefix: revision::Prefix,
    groups: bool,
    remaining: usize,
    tokens: usize,
    objects: usize,
}
fn stamp() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
impl Cost {
    pub(super) fn initial(b: &Budget<'_>, bytes: &[u8], id: [u8; 32]) -> Self {
        Self {
            stamp: stamp(),
            prefix: revision::Prefix::new(bytes, id),
            groups: crate::layers::may_have_groups(bytes),
            remaining: b.remaining,
            tokens: b.tokens,
            objects: b.objects,
        }
    }
    pub(super) fn inspect(
        &self,
        doc: &Document,
        input: Option<&[u8]>,
        bytes: &[u8],
        budget: &mut Budget,
    ) -> Result<()> {
        self.prefix
            .inspect(bytes, || inspect_index(doc, input, budget))
    }
}

pub(super) struct Base {
    source: Weak<[u8]>,
    cost: Cost,
    doc: Document,
}
impl Base {
    fn matches(&self, bytes: &[u8]) -> bool {
        self.source.strong_count() > 0 && std::ptr::eq(self.source.as_ptr(), bytes)
    }
}

pub(crate) fn mark(bytes: &[u8], cost: Cost) {
    INPUT.with_borrow(|slot| {
        if let Some(i) = slot.as_ref().and_then(|s| s.matching(bytes)) {
            i.verified.set(true);
            let _ = i.raw.set(cost);
            let _ = i.groups.set(cost.groups);
        }
    });
}

pub(crate) fn known(bytes: &[u8]) -> bool {
    if bytes.len() < 16 << 20 {
        return false;
    }
    INPUT.with_borrow(|slot| {
        let Some(i) = slot.as_ref().and_then(|s| s.matching(bytes)) else {
            return false;
        };
        if !i.verified.get() {
            let cost =
                revision::with_base(|s| s.as_ref().filter(|v| v.matches(bytes)).map(|v| v.cost))
                    .flatten();
            if let Some(cost) = cost {
                i.verified.set(true);
                let _ = i.raw.set(cost);
                let _ = i.groups.set(cost.groups);
            }
        }
        i.verified.get()
    })
}

pub(super) fn eligible(bytes: &[u8], doc: &Document) -> bool {
    (16 << 20..=crate::worker::MAX_INPUT).contains(&bytes.len())
        && !doc.is_encrypted()
        && doc.encryption_state.is_none()
        && crate::structure::can_append(bytes, doc)
        && doc.objects.len() <= 150_000
}

pub(crate) fn keep(bytes: &Snapshot, doc: Document) {
    if let Some(cost) = INPUT.with_borrow(|s| {
        s.as_ref()
            .and_then(|s| s.matching(bytes))
            .and_then(|i| i.raw.get().copied())
    }) {
        revision::with_base(|s| {
            *s = Some(Base {
                source: Arc::downgrade(bytes),
                cost,
                doc,
            })
        });
    }
}

// Never pass this deferred table to a writer. Read-only inspection may
// borrow the same offsets only while the identical base is still alive.
pub(crate) fn indexed(bytes: &[u8]) -> bool {
    known(bytes)
        && revision::with_base(|v| v.as_ref().is_some_and(|b| b.matches(bytes))).unwrap_or(false)
}

pub(crate) fn inspection(bytes: &[u8]) -> Option<Document> {
    if !known(bytes) {
        return None;
    }
    revision::with_base(|slot| Some(slot.as_ref().filter(|v| v.matches(bytes))?.doc.clone()))
        .flatten()
}

// Sparse edits are limited to the selected page and *new* streams.
// Shared content is read by id and never overwritten. Indirect arrays,
// missing streams or duplicate references use the ordinary writer.
pub(crate) fn isolated(bytes: &[u8], number: i32) -> Option<(Document, ObjectId)> {
    let (mut delta, page) = page(bytes, number)?;
    let id = page.id;
    let mut ids = Vec::with_capacity(page.streams.len());
    for (key, stream) in page.streams {
        if delta.objects.contains_key(&key) {
            return None;
        }
        delta.set_object(key, stream);
        ids.push(Object::Reference(key));
    }
    if crate::overlays::streams(&delta, id).ok()? != ids {
        return None;
    }
    Some((delta, id))
}

// Appending a new mark never mutates an old annotation or a shared array.
// Keep indirect arrays, widgets and interactive actions on the full path.
pub(crate) fn mark_page(bytes: &[u8], number: i32) -> Option<(Document, ObjectId)> {
    if !indexed(bytes) {
        return None;
    }
    let (part, page) = page(bytes, number)?;
    let id = page.id;
    let dict = part.get_dictionary(id).ok()?;
    if let Ok(array) = dict.get(b"Annots") {
        let entries = array.as_array().ok()?;
        if entries.len() >= 4096 || entries.iter().any(|e| e.as_reference().is_err()) {
            return None;
        }
    }
    Some((part, id))
}

pub(crate) fn no_annots(bytes: &[u8], number: i32) -> bool {
    if !known(bytes) {
        return false;
    }
    revision::with_base(|slot| {
        let doc = &slot.as_ref().filter(|v| v.matches(bytes))?.doc;
        let id = crate::structure::page_id(doc, number).ok()?;
        Some(!doc.get_dictionary(id).ok()?.has(b"Annots"))
    })
    .flatten()
    .unwrap_or(false)
}

pub(crate) fn page(bytes: &[u8], page: i32) -> Option<(Document, Page)> {
    revision::with_base(|slot| {
        let doc = &slot.as_ref().filter(|b| b.matches(bytes))?.doc;
        let id = crate::structure::page_id(doc, page).ok()?;
        if doc.page_iter().filter(|&p| p == id).count() != 1 {
            return None;
        }
        let data = Page::capture(doc, Some(bytes), id, &mut (2 << 20))?;
        let mut delta = Document::new_from_prev(doc);
        delta.set_object(id, data.object.clone());
        Some((delta, data))
    })
    .flatten()
}

// Only borrow the destination page. Resolve resource *tables*, never
// duplicate their referenced images or font programs. The original arrays
// and inherited dictionaries remain untouched even on a shared page tree.
pub(crate) fn destination(bytes: &[u8], number: i32) -> Option<(Document, ObjectId)> {
    if !known(bytes) {
        return None;
    }
    revision::with_base(|slot| {
        let doc = &slot.as_ref().filter(|v| v.matches(bytes))?.doc;
        let id = crate::structure::page_id(doc, number).ok()?;
        if doc.page_iter().filter(|&p| p == id).count() != 1 {
            return None;
        }
        let mut left = MAX_PATCH;
        let page = doc.get_dictionary(id).ok()?;
        crate::image_move::cache::charge(page, &mut left)?;
        let mut page = page.clone();
        let mut resources = crate::overlays::resources(doc, id).ok()?;
        crate::image_move::cache::charge(&resources, &mut left)?;
        for key in [
            "Font",
            "XObject",
            "ExtGState",
            "ColorSpace",
            "Pattern",
            "Shading",
            "Properties",
        ] {
            if let Ok(Object::Reference(k)) = resources.get(key.as_bytes()) {
                let table = doc.objects.get(k)?.as_dict().ok()?;
                crate::image_move::cache::charge(table, &mut left)?;
                resources.set(key, table.clone());
            }
        }
        let entries = crate::overlays::streams(doc, id).ok()?;
        if entries.len() > 128
            || entries.iter().any(|o| {
                o.as_reference()
                    .ok()
                    .and_then(|k| doc.objects.get(&k))
                    .is_none_or(|o| o.as_stream().is_err())
            })
        {
            return None;
        }
        page.set("Resources", resources);
        page.set("Contents", entries);
        let mut delta = Document::new_from_prev(doc);
        delta.set_object(id, page);
        Some((delta, id))
    })
    .flatten()
}

// Supply just the dictionaries and page streams needed by the ordinary
// transfer algorithm. All borrowed resource tables and original contents
// are removed from the write set before serializing the patch.
pub(crate) fn spread(bytes: &[u8], from: i32, to: i32) -> Option<(Document, ObjectId, ObjectId)> {
    revision::with_base(|slot| {
        let doc = &slot.as_ref().filter(|b| b.matches(bytes))?.doc;
        let pages = doc.get_pages();
        let a = *pages.get(&(u32::try_from(from).ok()? + 1))?;
        let b = *pages.get(&(u32::try_from(to).ok()? + 1))?;
        if a == b || pages.values().filter(|&&id| id == a || id == b).count() != 2 {
            return None;
        }
        let mut delta = Document::new_from_prev(doc);
        let mut left = 4 << 20;
        for id in [a, b] {
            // Empty destination pages have no stream to decode or copy.
            let page = if id == b && crate::overlays::streams(doc, id).ok()?.is_empty() {
                let object = doc.objects.get(&id)?;
                crate::image_move::cache::charge(object.as_dict().ok()?, &mut left)?;
                Page {
                    id,
                    object: object.clone(),
                    streams: vec![],
                }
            } else {
                Page::capture(doc, Some(bytes), id, &mut left)?
            };
            delta.set_object(id, page.object);
            let mut ids = Vec::new();
            for (key, s) in page.streams {
                delta.set_object(key, s);
                ids.push(Object::Reference(key));
            }
            // Only use a complete, unambiguous contents list.
            if crate::overlays::streams(doc, id).ok()? != ids {
                return None;
            }
            delta.get_dictionary_mut(id).ok()?.set("Contents", ids);
            let resources = crate::overlays::resources(doc, id).ok()?;
            crate::image_move::cache::charge(&resources, &mut left)?;
            for category in [
                "Font",
                "XObject",
                "ExtGState",
                "ColorSpace",
                "Pattern",
                "Shading",
                "Properties",
            ] {
                if let Ok(Object::Reference(k)) = resources.get(category.as_bytes()) {
                    let table = doc.objects.get(k)?.as_dict().ok()?;
                    crate::image_move::cache::charge(table, &mut left)?;
                    delta.set_object(*k, table.clone());
                }
            }
            if id == b {
                delta
                    .get_dictionary_mut(id)
                    .ok()?
                    .set("Resources", resources);
            } else {
                // Inherited resources must not be added to the source page.
                if !delta.get_dictionary(id).ok()?.has(b"Resources") {
                    return None;
                }
                if let Ok(Object::Reference(k)) = doc.get_dictionary(id).ok()?.get(b"Resources") {
                    delta.set_object(*k, resources);
                }
            }
        }
        Some((delta, a, b))
    })
    .flatten()
}

// New font and graphics-state dictionaries are produced by PDFium on
// a scratch page. They can never redefine an existing resource.
pub(crate) fn new_resource(o: &Object) -> bool {
    match o {
        Object::Stream(s) => !s.dict.has_type(b"ObjStm") && !s.dict.has(b"F"),
        Object::Dictionary(d) => {
            [b"Font".as_slice(),b"FontDescriptor",b"ExtGState"].iter().any(|t|d.has_type(t))
            // PDFium omits the optional Type on its default graphics state.
            || (d.len()==3 && d.get(b"BM").and_then(Object::as_name).is_ok_and(|v|v==b"Normal")
                && [b"CA",b"ca"].iter().all(|&key|d.get(key).and_then(Object::as_float).is_ok_and(|v|(0.0..=1.0).contains(&v))))
        }
        _ => false,
    }
}

// Re-read the emitted bytes, charge all new syntax against the cumulative
// file budget, and resolve the complete graph against the updated resources.
// A failed check drops the temporary index, never the source snapshot.
pub(crate) fn advance(doc: &mut Document, bytes: &[u8], next: &Snapshot) -> Result<Option<Cost>> {
    let Some(cost) = INPUT.with_borrow(|s| {
        s.as_ref()
            .and_then(|s| s.matching(bytes))
            .and_then(|i| i.raw.get().copied())
    }) else {
        return Ok(None);
    };
    let suffix = next.get(bytes.len()..).ok_or(UNSAFE)?;
    if !(1..=MAX_PATCH).contains(&suffix.len())
        || !eligible(bytes, doc)
        || next.len() > crate::worker::MAX_INPUT
    {
        return Ok(None);
    }
    let mut budget = Budget {
        remaining: cost.remaining,
        tokens: cost.tokens,
        objects: cost.objects,
        ..Budget::new()
    };
    syntax(suffix, true, &mut budget)?;
    if budget.locked {
        return Err(UNSAFE.into());
    }
    let previous = cost;
    let cost = Cost {
        stamp: stamp(),
        groups: cost.groups
            || crate::layers::may_have_groups(&next[bytes.len().saturating_sub(20)..]),
        prefix: cost.prefix,
        remaining: budget.remaining,
        tokens: budget.tokens,
        objects: budget.objects,
    };
    let mut part = lopdf::Reader {
        buffer: next,
        document: Document::new(),
        encryption_state: None,
        raw_objects: Default::default(),
    }
    .read_delta(bytes.len(), doc.xref_start, doc.max_id)?;
    crate::font_resources::clean_for_append(&mut part)?;
    if part.max_id < doc.max_id
        || part.objects.is_empty()
        || part.max_id > 2_000_000
        || part.trailer.get(b"Root")?.as_reference()? != doc.trailer.get(b"Root")?.as_reference()?
    {
        return Err(UNSAFE.into());
    }
    let back = Checkpoint::capture(doc, &part, previous, cost.stamp, bytes.len(), suffix);
    let mut pages = 0;
    let mut marks = std::collections::BTreeSet::new();
    for (&id, object) in &part.objects {
        if id.0 <= doc.max_id || new_resource(object) {
            continue;
        }
        // Only passive marks generated by Studio PDF. Cross-check both
        // directions of the page reference, including its generation.
        let mark = object.as_dict()?;
        let parent = mark.get(b"P")?.as_reference()?;
        if !mark.has_type(b"Annot")
            || mark.has(b"A")
            || mark.has(b"AA")
            || mark.has(b"JS")
            || !matches!(
                mark.get(b"Subtype")?.as_name()?,
                b"Text"
                    | b"Line"
                    | b"Circle"
                    | b"Ink"
                    | b"Highlight"
                    | b"StrikeOut"
                    | b"Underline"
                    | b"FreeText"
                    | b"Stamp"
            )
            || parent.0 > doc.max_id
            || !part
                .get_dictionary(parent)?
                .get(b"Annots")?
                .as_array()?
                .contains(&Object::Reference(id))
        {
            return Err(UNSAFE.into());
        }
        marks.insert(id);
    }
    for (id, o) in part.objects {
        if id.0 <= doc.max_id {
            pages += 1;
            if pages > 2
                || !o.as_dict()?.has_type(b"Page")
                || !doc.get_dictionary(id)?.has_type(b"Page")
            {
                return Err(UNSAFE.into());
            }
        } else if !new_resource(&o) && !marks.contains(&id) {
            return Err(UNSAFE.into());
        }
        doc.set_object(id, o);
    }
    if pages == 0 {
        return Err(UNSAFE.into());
    }
    doc.max_id = part.max_id;
    doc.xref_start = part.xref_start;
    doc.trailer = part.trailer;
    doc.reference_table
        .entries
        .extend(part.reference_table.entries);
    doc.reference_table.size = part.reference_table.size;
    cost.inspect(doc, Some(next), next, &mut budget)?;
    if let Some(record) = back {
        revision::checkpoints(|q| {
            while q.len() >= 8 || q.iter().map(|p| p.size).sum::<usize>() + record.size > 4 << 20 {
                q.pop_front();
            }
            q.push_back(record);
        });
    }
    Ok(Some(cost))
}

// An immutable, verified revision owns a unique process-local stamp.
// Keep only displaced page dictionaries and xref entries. Never retain
// previous file buffers, decoded streams, document handles or pixels here.
#[derive(Clone)]
pub(super) struct Checkpoint {
    stamp: u64,
    previous: Cost,
    len: usize,
    suffix: [u8; 32],
    size: usize,
    old: Document,
}
impl Checkpoint {
    fn capture(
        doc: &Document,
        part: &Document,
        previous: Cost,
        stamp: u64,
        len: usize,
        suffix: &[u8],
    ) -> Option<Self> {
        let mut left = MAX_PATCH;
        crate::image_move::cache::charge(&doc.trailer, &mut left)?;
        let mut old = Document::new_from_prev(doc);
        old.trailer = doc.trailer.clone();
        old.xref_start = doc.xref_start;
        old.reference_table.size = doc.reference_table.size;
        for &id in part.objects.keys().filter(|id| id.0 <= doc.max_id) {
            let obj = doc.objects.get(&id)?;
            crate::image_move::cache::charge(obj.as_dict().ok()?, &mut left)?;
            old.set_object(id, obj.clone());
        }
        for &id in part
            .reference_table
            .entries
            .keys()
            .filter(|&&id| id <= doc.max_id)
        {
            if let Some(entry) = doc.reference_table.entries.get(&id) {
                old.reference_table.entries.insert(id, entry.clone());
            } else if id != 0 {
                return None;
            }
        }
        Some(Self {
            stamp,
            previous,
            len,
            suffix: revision::digest(suffix),
            size: MAX_PATCH - left + 4096,
            old,
        })
    }
}

// Both the host and the isolated reader roll back their own table, never
// one supplied over IPC. The caller has proved that next is an exact prefix.
pub(crate) fn rewind(doc: &mut Document, bytes: &[u8], next: &Snapshot) -> Result<Option<Cost>> {
    let Some(current) = INPUT.with_borrow(|slot| {
        slot.as_ref()
            .and_then(|s| s.matching(bytes))
            .and_then(|i| i.raw.get().copied())
    }) else {
        return Ok(None);
    };
    let Some(record) = revision::checkpoints(|q| {
        q.iter()
            .find(|r| r.stamp == current.stamp && r.len == next.len())
            .cloned()
    })
    .flatten() else {
        return Ok(None);
    };
    let old = record.old;
    drop(doc.objects.split_off(&(old.max_id + 1, 0)));
    doc.objects.extend(old.objects);
    doc.max_id = old.max_id;
    doc.xref_start = old.xref_start;
    doc.trailer = old.trailer;
    drop(doc.reference_table.entries.split_off(&(doc.max_id + 1)));
    doc.reference_table.entries.remove(&0);
    doc.reference_table
        .entries
        .extend(old.reference_table.entries);
    doc.reference_table.size = old.reference_table.size;
    let c = record.previous;
    let mut budget = Budget {
        remaining: c.remaining,
        tokens: c.tokens,
        objects: c.objects,
        ..Budget::new()
    };
    c.inspect(doc, Some(next), next, &mut budget)?;
    Ok(Some(c))
}

// The byte comparison is essential. The ancestry of reconstructed undo
// steps is not implied by an offset, object id, page count or file length.
pub(crate) fn revisit(bytes: &Snapshot, next: &Snapshot) -> Result<bool> {
    let delta = bytes.len().abs_diff(next.len());
    if !(1..=MAX_PATCH).contains(&delta) || !known(bytes) {
        return Ok(false);
    }
    let back = bytes.len() > next.len();
    if (back && !bytes.starts_with(next)) || (!back && !next.starts_with(bytes)) {
        return Ok(false);
    }
    let Some(mut base) = revision::with_base(|s| {
        s.as_ref()
            .is_some_and(|v| v.matches(bytes))
            .then(|| s.take())
            .flatten()
    })
    .flatten() else {
        return Ok(false);
    };
    let cost = if back {
        rewind(&mut base.doc, bytes, next)?
    } else {
        let hash = revision::digest(&next[bytes.len()..]);
        if !revision::checkpoints(|q| {
            q.iter().any(|r| {
                r.previous.stamp == base.cost.stamp && r.len == bytes.len() && r.suffix == hash
            })
        })
        .unwrap_or(false)
        {
            return Ok(false);
        }
        advance(&mut base.doc, bytes, next)?
    };
    if let Some(cost) = cost {
        track_output(next);
        mark(next, cost);
        keep(next, base.doc);
        return Ok(true);
    }
    Ok(false)
}

// A typing preview has its own disposable index. Retain only the identity
// of its source and a digest of a single, fully checked appended section.
pub(crate) struct PreviewKey(u64, [u8; 32]);
pub(crate) fn preview_key() -> Option<PreviewKey> {
    INPUT.with_borrow(|slot| {
        let s = slot.as_ref()?;
        let out = s.output.as_ref()?;
        if !out.appended.get() || !out.verified.get() {
            return None;
        }
        Some(PreviewKey(
            s.source.raw.get()?.stamp,
            revision::digest(out.data.get(s.source.data.len()..)?),
        ))
    })
}

impl PreviewKey {
    pub(crate) fn confirm(self, engine: &Engine, before: &Snapshot, next: &Snapshot) -> Result<()> {
        if next.len() <= before.len()
            || next.len() - before.len() > MAX_PATCH
            || !indexed(before)
            || revision::digest(&next[before.len()..]) != self.1
            || !next.starts_with(before)
        {
            return Ok(());
        }
        let Some(mut base) = revision::with_base(|slot| {
            slot.as_ref()
                .is_some_and(|b| b.matches(before) && b.cost.stamp == self.0)
                .then(|| slot.take())
                .flatten()
        })
        .flatten() else {
            return Ok(());
        };
        // Re-run the final checks in the live history and the isolated reader.
        // A stale or discarded preview cannot authorize a different change.
        track_output(next);
        crate::worker::stage_append(engine, before, next)?;
        if let Some(cost) = advance(&mut base.doc, before, next)? {
            mark(next, cost);
            keep(next, base.doc);
        }
        Ok(())
    }
}

// Scoped provenance for compact Undo. No equality inference from the
// length, page index, checksums or names of two arbitrary snapshots.
pub(crate) fn extension(previous: &[u8], current: &[u8]) -> bool {
    INPUT.with_borrow(|slot| {
        slot.as_ref().is_some_and(|s| {
            std::ptr::eq(s.source.data.as_ref(), previous)
                && s.output
                    .as_ref()
                    .is_some_and(|o| o.appended.get() && std::ptr::eq(o.data.as_ref(), current))
        })
    })
}

impl Engine {
    pub(crate) fn append_checked(
        &self,
        bytes: &[u8],
        mut delta: Document,
        pages: i32,
    ) -> Result<Snapshot> {
        let bounded = delta.objects.len() <= 510;
        let next = Self::page_bytes(bytes, &mut delta)?;
        if !bounded || next.len().saturating_sub(bytes.len()) > MAX_PATCH {
            return self.checked_snapshot(next, pages);
        }
        let base = revision::with_base(|s| {
            if s.as_ref().is_some_and(|b| b.matches(bytes)) {
                s.take()
            } else {
                None
            }
        })
        .flatten();
        if let Some(mut base) = base {
            track_output(&next);
            crate::worker::stage_append(self, bytes, &next)?;
            if let Some(cost) = advance(&mut base.doc, bytes, &next)? {
                mark(&next, cost);
                INPUT.with_borrow(|slot| {
                    if let Some(s) = slot
                        .as_ref()
                        .filter(|s| std::ptr::eq(s.source.data.as_ref(), bytes))
                    {
                        if let Some(o) = s.output.as_ref().filter(|o| Arc::ptr_eq(&o.data, &next)) {
                            o.appended.set(true);
                        }
                    }
                });
                keep(&next, base.doc);
                // Keep the PDFium page-count check for every new page patch.
                if pages < 1 || self.open(&next)?.pages().len() != pages {
                    return Err("Numero di pagine inatteso.".into());
                }
                return Ok(next);
            }
        }
        self.checked_snapshot(next, pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn undo_can_rebuild_an_evicted_edit_index_without_reusing_a_sibling() -> Result<()> {
        let mut original = Document::load_mem(&super::super::tests::pdf(b"q Q", true))?;
        let pad = original
            .add_object(Stream::new(dictionary! {}, vec![8; 16 << 20]).with_compression(false));
        original.catalog_mut()?.set("Padding", pad);
        let mut data = Vec::new();
        original.save_to(&mut data)?;
        let bytes: Snapshot = data.into();
        let restored: Snapshot = bytes.as_ref().into();
        let checks = Checks::default();
        checks.prepare(&bytes);
        let indexed = |snapshot: &Snapshot| {
            checks.scope(|| super::super::with_snapshot(snapshot, || known(snapshot)))
        };
        assert!(indexed(&bytes));
        assert!(!indexed(&restored));
        checks.prepare(&restored);
        assert!(indexed(&restored));
        assert!(!indexed(&bytes));
        Ok(())
    }

    #[test]
    #[ignore = "requires PDFIUM_LIB"]
    fn staged_marks_are_private_until_confirmed() -> Result<()> {
        let engine = Engine::load(std::path::Path::new(
            &std::env::var_os("PDFIUM_LIB").unwrap(),
        ))?;
        let mut original = Document::load_mem(&super::super::tests::pdf(b"q Q", true))?;
        let pad = original
            .add_object(Stream::new(dictionary! {}, vec![7; 16 << 20]).with_compression(false));
        original.catalog_mut()?.set("Padding", pad);
        let mut content = Vec::new();
        original.save_to(&mut content)?;
        let bytes: Snapshot = content.into();
        let checks = Checks::default();
        checks.prepare(&bytes);
        let (draft, ticket) = checks.scope(|| {
            super::super::with_snapshot(&bytes, || -> Result<_> {
                let index = inspection(&bytes).unwrap();
                Checks::default().scope(|| -> Result<_> {
                    keep(&bytes, index);
                    let next = engine.highlight(&bytes, 0, [4., 4., 14., 14.], [20, 90, 120])?;
                    assert!(extension(&bytes, &next));
                    Ok((next, preview_key().unwrap()))
                })
            })
        })?;
        checks.scope(|| super::super::with_snapshot(&bytes,||->Result<()>{
            assert!(indexed(&bytes));
            let (mut part,id)=mark_page(&bytes,0).unwrap();
            let bad=part.add_object(dictionary!{"Type"=>"Annot","Subtype"=>"Text","P"=>id,"A"=>dictionary!{"S"=>"GoTo"}});
            part.get_dictionary_mut(id)?.set("Annots",vec![Object::Reference(bad)]);
            let other=Engine::page_bytes(&bytes,&mut part)?;
            assert!(advance(&mut inspection(&bytes).unwrap(), &bytes,&other).is_err());
            ticket.confirm(&engine,&bytes,&draft)?;
            assert!(indexed(&draft));
            Ok(())
        }))?;
        let final_pdf = checks.scope(|| {
            super::super::with_snapshot(&draft, || {
                engine.annotate(&draft, 0, crate::Mark::Note, [31., 31., 54., 54.], "A", &[])
            })
        })?;
        assert!(final_pdf.starts_with(&draft));
        let parsed = Document::load_mem(&final_pdf)?;
        let page = crate::structure::page_id(&parsed, 0)?;
        let annotations = parsed.get_page_annotations(page)?;
        assert_eq!(annotations.len(), 2);
        assert_eq!(annotations[0].get(b"Subtype")?.as_name()?, b"Highlight");
        assert_eq!(annotations[1].get(b"Subtype")?.as_name()?, b"Text");
        assert!(!original.get_dictionary(page)?.has(b"Annots"));
        assert_eq!(
            original.get_page_content(page)?,
            parsed.get_page_content(page)?
        );
        Ok(())
    }

    #[test]
    fn revisiting_a_checked_rotation_checks_the_prefix_and_the_suffix() -> Result<()> {
        let mut original = Document::load_mem(&super::super::tests::pdf(b"q Q", true))?;
        let pad = original
            .add_object(Stream::new(dictionary! {}, vec![1; 16 << 20]).with_compression(false));
        original.catalog_mut()?.set("Padding", pad);
        let mut data = Vec::new();
        original.save_to(&mut data)?;
        let bytes: Snapshot = data.into();
        let checks = Checks::default();
        checks.prepare(&bytes);
        checks.scope(|| -> Result<()> {
            let good = super::super::with_snapshot(&bytes, || -> Result<Snapshot> {
                let (mut part, id) = isolated(&bytes, 0).unwrap();
                part.get_dictionary_mut(id)?.set("Rotate", 90i64);
                part.objects.retain(|&key, _| key == id);
                let next = Engine::page_bytes(&bytes, &mut part)?;
                let mut doc = inspection(&bytes).unwrap();
                let cost = advance(&mut doc, &bytes, &next)?.unwrap();
                track_output(&next);
                mark(&next, cost);
                keep(&next, doc);
                Ok(next)
            })?;
            super::super::with_snapshot(&good, || -> Result<()> {
                let mut wrong = bytes.to_vec();
                wrong[1000] ^= 1;
                assert!(!revisit(&good, &wrong.into())?);
                assert!(revisit(&good, &bytes)?);
                let (part, id) = isolated(&bytes, 0).unwrap();
                assert!(part.get_dictionary(id)?.get(b"Rotate").is_err());
                Ok(())
            })?;
            super::super::with_snapshot(&bytes, || -> Result<()> {
                assert!(revisit(&bytes, &good)?);
                let (part, id) = isolated(&good, 0).unwrap();
                assert_eq!(part.get_dictionary(id)?.get(b"Rotate")?.as_i64()?, 90);
                Ok(())
            })?;
            super::super::with_snapshot(&good, || -> Result<()> {
                assert!(revisit(&good, &bytes)?);
                Ok(())
            })?;
            super::super::with_snapshot(&bytes, || -> Result<()> {
                let mut sibling = good.to_vec();
                sibling[bytes.len() + 3] ^= 1;
                assert!(!revisit(&bytes, &sibling.into())?);
                Ok(())
            })
        })
    }

    #[test]
    fn only_a_checked_delta_for_the_current_index_is_accepted() -> Result<()> {
        let mut original = Document::load_mem(&super::super::tests::pdf(b"q Q", true))?;
        let pad = original
            .add_object(Stream::new(dictionary! {}, vec![0; 16 << 20]).with_compression(false));
        original.catalog_mut()?.set("Padding", pad);
        let mut out = vec![];
        original.save_to(&mut out)?;
        let bytes: Snapshot = out.into();
        let checks = Checks::default();
        checks.scope(|| {
            super::super::with_snapshot(&bytes, || -> Result<()> {
                let (mut doc, _) = super::super::validated_index(&bytes, None)?.unwrap();
                let id = crate::structure::page_id(&doc, 0)?;
                let patch = |prev: usize, alias: bool| -> Result<Snapshot> {
                    let mut part = Document::new_from_prev(&doc);
                    part.trailer.set("Prev", prev as i64);
                    let mut page = doc.get_dictionary(id)?.clone();
                    if alias {
                        page.set("StudioPDFOriginalBaseFont", "unexpected");
                    }
                    let content =
                        part.add_object(Stream::new(dictionary! {}, b"q /A Do Q".to_vec()));
                    page.set("Contents", content);
                    part.set_object(id, page);
                    Engine::page_bytes(&bytes, &mut part)
                };
                let bad = patch(doc.xref_start + 1, false)?;
                let alias = patch(doc.xref_start, true)?;
                let good = patch(doc.xref_start, false)?;
                assert!(advance(&mut doc, &bytes, &bad).is_err());
                assert!(advance(&mut doc, &bytes, &alias).is_err());
                assert!(advance(&mut doc, &bytes, &good)?.is_some());
                let full = Document::load_mem(&good)?;
                assert_eq!(full.get_dictionary(id)?, doc.get_dictionary(id)?);
                assert_eq!(full.xref_start, doc.xref_start);
                Ok(())
            })
        })
    }
}
