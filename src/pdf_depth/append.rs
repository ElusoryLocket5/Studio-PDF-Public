//! Only locally generated, append-only photo patches may enter this path.
//! Bind the deferred object table and syntax costs to an immutable Arc.
//! A copied buffer, repaired xref, encrypted document or an unrelated edit
//! goes through the full reader. Never serialize the deferred table itself.
use super::*;
use crate::{image_move::cache::Page, Engine, Snapshot};
use std::sync::{Arc, Weak};

pub(crate) const MAX_PATCH: usize = 2 << 20;

#[derive(Clone, Copy)]
pub(crate) struct Cost {
    prefix: revision::Prefix,
    groups: bool,
    remaining: usize,
    tokens: usize,
    objects: usize,
}
impl Cost {
    pub(super) fn initial(b: &Budget<'_>, bytes: &[u8], id: [u8; 32]) -> Self {
        Self {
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

pub(super) fn keep(bytes: &Snapshot, doc: Document) {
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
    let cost = Cost {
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
    .read_delta(bytes.len(), doc.xref_start)?;
    crate::font_resources::clean_for_append(&mut part)?;
    if part.max_id <= doc.max_id
        || part.max_id > 2_000_000
        || part.trailer.get(b"Root")?.as_reference()? != doc.trailer.get(b"Root")?.as_reference()?
    {
        return Err(UNSAFE.into());
    }
    for (id, o) in part.objects {
        if id.0 <= doc.max_id {
            if !o.as_dict()?.has_type(b"Page") || !doc.get_dictionary(id)?.has_type(b"Page") {
                return Err(UNSAFE.into());
            }
        } else if !matches!(o, Object::Stream(_)) || o.as_stream()?.dict.has_type(b"ObjStm") {
            return Err(UNSAFE.into());
        }
        doc.set_object(id, o);
    }
    doc.max_id = part.max_id;
    doc.xref_start = part.xref_start;
    doc.trailer = part.trailer;
    doc.reference_table
        .entries
        .extend(part.reference_table.entries);
    doc.reference_table.size = part.reference_table.size;
    cost.inspect(doc, Some(next), next, &mut budget)?;
    Ok(Some(cost))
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
    pub(crate) fn append_photo(
        &self,
        bytes: &[u8],
        mut delta: Document,
        pages: i32,
    ) -> Result<Snapshot> {
        let next = Self::page_bytes(bytes, &mut delta)?;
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
