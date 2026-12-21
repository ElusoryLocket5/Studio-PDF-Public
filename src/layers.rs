//! Ordine di disegno PDF e gruppi di selezione persistenti di Studio PDF.
use super::*;
use lopdf::{Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LayerOrder {
    Front,
    Forward,
    Backward,
    Back,
}

pub struct OrderedObjects {
    pub snapshot: Snapshot,
    pub selection: Selection,
    pub positions: Vec<usize>,
}

const KEY: &[u8] = b"StudioObjectGroups";
const MAX_GROUP_BYTES: usize = 256 * 1024;
const INVALID: &str = "Indici dei gruppi incoerenti.";
const MISSING: &str = "Un elemento del gruppo non è disponibile.";
const PARTIAL: &str = "Seleziona il gruppo completo.";

type Sets = Vec<Vec<Element>>;

#[derive(Serialize, Deserialize)]
struct Groups {
    content: [u8; 32],
    // Keep the 2.0.6 representation for item-only groups.
    sets: Vec<Vec<usize>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mixed: Sets,
}

fn ordered<T: Ord>(members: &[T]) -> bool {
    members.windows(2).all(|pair| pair[0] < pair[1])
}

fn indices(element: &Element) -> &[usize] {
    match element {
        Element::Item(i) => std::slice::from_ref(i),
        Element::Graphic { indices, .. } => indices,
    }
}

// Two logos may have the same parent Form. A child can be claimed only once,
// and no group may also contain its parent or part of another selected mark.
fn check_members<'a>(sets: impl IntoIterator<Item = &'a [Element]>) -> Result<()> {
    let mut objects = BTreeSet::new();
    let mut children = BTreeSet::new();
    for group in sets {
        if group.len() < 2 || !ordered(group) {
            return Err(INVALID.into());
        }
        for element in group {
            let ids = indices(element);
            if ids.is_empty() || !ordered(ids) {
                return Err(INVALID.into());
            }
            if let Element::Graphic {
                children: parts, ..
            } = element
            {
                if !parts.is_empty() {
                    if ids.len() != 1
                        || !ordered(parts)
                        || parts.iter().any(|&c| !children.insert((ids[0], c)))
                    {
                        return Err(INVALID.into());
                    }
                    continue;
                }
            }
            if ids.iter().any(|&i| !objects.insert(i)) {
                return Err(INVALID.into());
            }
        }
    }
    if children.iter().any(|(i, _)| objects.contains(i)) {
        return Err(INVALID.into());
    }
    Ok(())
}

// Compare the logical members first. Then test disjointness with every
// untouched group to catch aliases such as an individual path of a badge.
pub(super) fn validate_complete_groups(
    groups: &[Vec<Element>],
    elements: &[Element],
) -> Result<()> {
    let mut selected = elements.to_vec();
    selected.sort_unstable();
    let mut untouched = vec![selected.as_slice()];
    for group in groups {
        let hits = group
            .iter()
            .filter(|e| selected.binary_search(e).is_ok())
            .count();
        if hits == 0 {
            untouched.push(group.as_slice());
        } else if hits != group.len() {
            return Err(PARTIAL.into());
        }
    }
    check_members(untouched)
}

// The page stream can stay unchanged when another editor rewrites just the
// children of a Form. Include its named streams for these groups only.
fn fingerprint(doc: &Document, page: ObjectId, mixed: &[Vec<Element>]) -> Result<[u8; 32]> {
    let mut sha = Sha256::new();
    for stream in doc.get_page_contents(page) {
        let bytes = &doc.get_object(stream)?.as_stream()?.content;
        sha.update((bytes.len() as u64).to_le_bytes());
        sha.update(bytes);
    }
    if mixed
        .iter()
        .flatten()
        .any(|member| matches!(member, Element::Graphic { children,.. } if !children.is_empty()))
    {
        let resources = overlays::resources(doc, page)?;
        let table = doc.dereference(resources.get(b"XObject")?)?.1.as_dict()?;
        let mut forms = std::collections::BTreeMap::new();
        for (name, value) in table.iter() {
            let stream = doc.dereference(value)?.1.as_stream()?;
            if stream.dict.get(b"Subtype")?.as_name()? == b"Form" {
                forms.insert(name, &stream.content);
            }
        }
        for (name, bytes) in forms {
            sha.update((name.len() as u64).to_le_bytes());
            sha.update(name);
            sha.update((bytes.len() as u64).to_le_bytes());
            sha.update(bytes);
        }
    }
    Ok(sha.finalize().into())
}

pub(super) fn may_have_groups(bytes: &[u8]) -> bool {
    crate::pdf_depth::group_hint(bytes, || {
        memchr::memmem::find(bytes, b"/StudioObjectGroups").is_some()
    })
}

fn groups(bytes: &[u8], page: i32) -> Result<Sets> {
    if !may_have_groups(bytes) {
        return Ok(vec![]);
    }
    read_groups(bytes, page)
}

pub(super) fn read_groups(bytes: &[u8], page: i32) -> Result<Sets> {
    if let Some((doc, id)) = crate::pdf_depth::append::isolated(bytes, page) {
        if let Ok(sets) = page_groups(&doc, id, true) {
            return Ok(sets);
        }
    }
    let doc = crate::pdf_index::load(bytes)?;
    if doc.is_encrypted() {
        return Ok(vec![]);
    }
    let id = structure::page_id(&doc, page)?;
    page_groups(&doc, id, false)
}
pub(super) fn nested_forms(sets: &Sets) -> bool {
    sets.iter()
        .flatten()
        .any(|e| matches!(e, Element::Graphic{children,..} if !children.is_empty()))
}
pub(super) fn page_groups(doc: &Document, id: ObjectId, partial: bool) -> Result<Sets> {
    let Ok(data) = doc.get_dictionary(id)?.get(KEY) else {
        return Ok(vec![]);
    };
    let raw = data.as_str()?;
    if raw.len() > MAX_GROUP_BYTES {
        return Err("Dati dei gruppi troppo grandi.".into());
    }
    let saved: Groups = serde_json::from_slice(raw)?;
    if partial && nested_forms(&saved.mixed) {
        return Err(INVALID.into());
    }
    if saved.content != fingerprint(doc, id, &saved.mixed)? {
        return Ok(vec![]);
    }
    let mut result = saved.mixed;
    result.extend(
        saved
            .sets
            .into_iter()
            .map(|g| g.into_iter().map(Element::Item).collect()),
    );
    check_members(result.iter().map(Vec::as_slice))?;
    result.sort_unstable();
    Ok(result)
}

fn remap(sets: &mut Sets, map: impl Fn(usize) -> Result<usize>) -> Result<()> {
    for group in sets {
        for element in group.iter_mut() {
            match element {
                Element::Item(i) => *i = map(*i)?,
                Element::Graphic { indices, .. } => {
                    for i in indices.iter_mut() {
                        *i = map(*i)?;
                    }
                    indices.sort_unstable();
                }
            }
        }
        group.sort_unstable();
    }
    Ok(())
}

impl Selection {
    pub fn is_group(&self) -> bool {
        self.grouped
    }
}

// A transform keeps both object order and group membership. Commit the
// fingerprint and the changed stream in the same revision, so neither the
// reader nor Undo sees geometry with stale group metadata.
pub(super) fn write_groups(doc: &mut Document, id: ObjectId, sets: &[Vec<Element>]) -> Result<()> {
    check_members(sets.iter().map(Vec::as_slice))?;
    if sets.is_empty() {
        doc.get_dictionary_mut(id)?.remove(KEY);
    } else {
        let mut plain = Vec::new();
        let mut mixed = Vec::new();
        for group in sets {
            if group.iter().all(|e| matches!(e, Element::Item(_))) {
                plain.push(group.iter().map(|e| indices(e)[0]).collect());
            } else {
                mixed.push(group.clone());
            }
        }
        let data = Groups {
            content: fingerprint(doc, id, &mixed)?,
            sets: plain,
            mixed,
        };
        let encoded = serde_json::to_vec(&data)?;
        if encoded.len() > MAX_GROUP_BYTES {
            return Err("Troppi gruppi nella pagina.".into());
        }
        doc.get_dictionary_mut(id)?.set(
            KEY,
            Object::String(encoded, lopdf::StringFormat::Hexadecimal),
        );
    }
    Ok(())
}

impl Engine {
    fn save_groups(&self, bytes: &[u8], page: i32, mut sets: Sets) -> Result<Snapshot> {
        check_members(sets.iter().map(Vec::as_slice))?;
        sets.sort_unstable();
        // Exact large revisions have already been admitted by the reader.
        // Count on that checked buffer without sending the entire PDF again.
        let count = if crate::pdf_depth::append::indexed(bytes) {
            self.open(bytes)?.pages().len()
        } else {
            self.page_count(bytes)?
        };
        let result = self.change_page(bytes, page, count, !nested_forms(&sets), |doc, id| {
            write_groups(doc, id, &sets)
        })?;
        if groups(&result, page)? != sets {
            return Err("Il gruppo non è stato conservato.".into());
        }
        Ok(result)
    }

    /// The caller can match the returned members against a current preview
    /// without rendering the page a second time.
    pub fn element_groups(&self, bytes: &[u8], page: i32) -> Result<Vec<Vec<Element>>> {
        groups(bytes, page)
    }

    pub fn group_elements(
        &self,
        bytes: &[u8],
        page: i32,
        selection: &[Element],
        join: bool,
    ) -> Result<Snapshot> {
        if selection.len() < 2 {
            return Err("Seleziona almeno due elementi nella pagina.".into());
        }
        let mut target = selection.to_vec();
        target.sort_unstable();
        let mut sets = groups(bytes, page)?;
        validate_complete_groups(&sets, &target)?;
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente la copia.".into());
        }
        let preview = Self::preview_page(&doc, bytes, page)?;
        if preview.read_only {
            return Err("Questa pagina non consente modifiche.".into());
        }
        let graphics: BTreeSet<_> = preview.graphics.iter().map(Graphic::element).collect();
        let source = doc.pages().get(page)?;
        for element in target.iter().chain(sets.iter().flatten()) {
            let exists = match element {
                Element::Item(i) => {
                    preview
                        .items
                        .get(*i)
                        .is_some_and(|item| !matches!(item.kind, Kind::Other))
                        && source.objects().get(*i)?.is_active()?
                }
                Element::Graphic { .. } => graphics.contains(element),
            };
            if !exists {
                return Err(MISSING.into());
            }
        }
        drop(source);
        drop(doc);
        drop(preview);
        if join {
            if sets.contains(&target) {
                return Err("Gli elementi sono già raggruppati.".into());
            }
            sets.retain(|group| target.binary_search(&group[0]).is_err());
            sets.push(target);
        } else {
            let index = sets
                .iter()
                .position(|g| *g == target)
                .ok_or("Seleziona un gruppo intero.")?;
            sets.remove(index);
        }
        self.save_groups(bytes, page, sets)
    }

    pub fn group_objects(&self, bytes: &[u8], sel: &Selection, join: bool) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() {
            return Err("Selezione scaduta.".into());
        }
        let elements: Vec<_> = sel.indices.iter().copied().map(Element::Item).collect();
        self.group_elements(bytes, sel.page, &elements, join)
    }

    pub fn select_items(
        &self,
        snapshot: &Snapshot,
        page: i32,
        indices: &[usize],
    ) -> Result<Selection> {
        if indices.is_empty() || !ordered(indices) || page < 0 {
            return Err("Selezione non valida.".into());
        }
        let selection = Selection {
            snapshot: snapshot.clone(),
            page,
            indices: indices.to_vec(),
            grouped: false,
            original_pixels: None,
        };
        let expanded = self.expand_groups(selection)?;
        if expanded.indices != indices {
            return Err(PARTIAL.into());
        }
        Ok(expanded)
    }

    pub fn expand_groups(&self, mut selection: Selection) -> Result<Selection> {
        let sets = groups(&selection.snapshot, selection.page)?;
        let mut all: BTreeSet<_> = selection.indices.iter().copied().collect();
        let mut matched = None;
        for group in &sets {
            if !group.iter().flat_map(indices).any(|i| all.contains(i)) {
                continue;
            }
            if group.iter().any(|e| matches!(e, Element::Graphic { .. })) {
                return Err("Seleziona il gruppo misto completo prima di modificarlo.".into());
            }
            all.extend(group.iter().flat_map(indices));
            matched = Some(group.len());
        }
        let doc = self.open(&selection.snapshot)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente la copia.".into());
        }
        let page = doc.pages().get(selection.page)?;
        for &idx in &all {
            if idx >= page.objects().len() {
                return Err(MISSING.into());
            }
            let object = page.objects().get(idx)?;
            let selectable = matches!(
                object.object_type(),
                PdfPageObjectType::Image | PdfPageObjectType::Text | PdfPageObjectType::Path
            ) || photo_form(&object)
                || form_text::block(&page, &object).is_some();
            if !selectable
                || !object.is_active()?
                || object.as_text_object().is_some_and(|t| !t.is_visible())
            {
                return Err(MISSING.into());
            }
        }
        drop(page);
        drop(doc);
        if all.len() != 1 {
            selection.original_pixels = None;
        }
        selection.indices = all.into_iter().collect();
        selection.grouped = matched == Some(selection.indices.len());
        Ok(selection)
    }

    pub(super) fn carry_groups(
        &self,
        before: &[u8],
        after: Snapshot,
        page: i32,
        map: Option<&[usize]>,
    ) -> Result<Snapshot> {
        let mut sets = groups(before, page)?;
        if sets.is_empty() {
            return Ok(after);
        }
        if self.object_count(before, page)? != self.object_count(&after, page)? {
            return Err("Il numero di oggetti è cambiato. Modifica annullata.".into());
        }
        if let Some(map) = map {
            remap(&mut sets, |i| {
                map.get(i).copied().ok_or_else(|| INVALID.into())
            })?;
        }
        self.save_groups(&after, page, sets)
    }

    /// The two pages must change together, including indices of groups left
    /// behind. Only move complete groups, retaining separate group identities.
    pub(super) fn transfer_groups(
        &self,
        sel: &Selection,
        after: Snapshot,
        page: i32,
        start: usize,
        elements: &[Element],
        partial: &std::collections::BTreeMap<usize, Graphic>,
    ) -> Result<(Snapshot, Vec<Element>)> {
        let old = groups(&sel.snapshot, sel.page)?;
        let mut dest = groups(&sel.snapshot, page)?;
        let mut moved = vec![elements.to_vec()];
        let map = |i| {
            sel.indices
                .binary_search(&i)
                .map(|pos| start + pos)
                .map_err(|_| -> Box<dyn std::error::Error> { INVALID.into() })
        };
        let map_parts = |sets: &mut Sets, moving: bool| -> Result<()> {
            for e in sets.iter_mut().flatten() {
                if let Element::Graphic { indices, children } = e {
                    if let Some(g) = indices.first().and_then(|i| partial.get(i)) {
                        for i in children {
                            let which = g.children.binary_search(i);
                            *i = if moving {
                                which.ok().ok_or(PARTIAL)?
                            } else {
                                *i - which.err().ok_or(PARTIAL)?
                            };
                        }
                    }
                }
            }
            Ok(())
        };
        map_parts(&mut moved, true)?;
        remap(&mut moved, map)?;
        let mut out = after;
        if !old.is_empty() {
            let (mut incoming, mut left): (Sets, Sets) = old
                .into_iter()
                .partition(|g| g.iter().all(|e| elements.contains(e)));
            map_parts(&mut incoming, true)?;
            map_parts(&mut left, false)?;
            remap(&mut incoming, map)?;
            dest.extend(incoming);
            let removed: Vec<_> = sel
                .indices
                .iter()
                .filter(|i| !partial.contains_key(i))
                .copied()
                .collect();
            remap(&mut left, |i| {
                let pos = removed.binary_search(&i).err().ok_or(PARTIAL)?;
                Ok(i - pos)
            })?;
            out = self.save_groups(&out, sel.page, left)?;
        }
        if !dest.is_empty() {
            out = self.save_groups(&out, page, dest)?;
        }
        Ok((out, moved.remove(0)))
    }

    pub(super) fn groups_after_paste(
        &self,
        before: &[u8],
        after: Snapshot,
        page: i32,
        start: usize,
        sel: &Selection,
    ) -> Result<Snapshot> {
        let mut sets = groups(before, page)?;
        if sel.is_group() {
            sets.push((start..start + sel.count()).map(Element::Item).collect());
        }
        if sets.is_empty() {
            return Ok(after);
        }
        self.save_groups(&after, page, sets)
    }

    pub(super) fn groups_after_removal(
        &self,
        before: &[u8],
        after: Snapshot,
        sel: &Selection,
    ) -> Result<Snapshot> {
        let mut sets = groups(before, sel.page)?;
        if sets.is_empty() {
            return Ok(after);
        }
        for group in &mut sets {
            let touches = |i: &usize| sel.indices.binary_search(i).is_ok();
            if group.iter().flat_map(indices).any(touches) {
                if !group
                    .iter()
                    .all(|e| matches!(e,Element::Item(i) if touches(i)))
                {
                    return Err(PARTIAL.into());
                }
                group.clear();
            }
        }
        sets.retain(|group| !group.is_empty());
        remap(&mut sets, |n| {
            n.checked_sub(sel.indices.partition_point(|&i| i < n))
                .ok_or_else(|| INVALID.into())
        })?;
        self.save_groups(&after, sel.page, sets)
    }

    pub fn order_objects(
        &self,
        bytes: &[u8],
        sel: &Selection,
        order: LayerOrder,
    ) -> Result<OrderedObjects> {
        if bytes != sel.snapshot.as_ref() {
            return Err("Selezione scaduta.".into());
        }
        if self.expand_groups(sel.clone())?.indices != sel.indices {
            return Err(PARTIAL.into());
        }
        // A page may contain several separate streams, each with a fixed
        // draw position. Reordering objects across streams requires one shared
        // stream first. Keep resources, annotations and page geometry intact.
        self.editable(bytes)?;
        let mut pdf = crate::pdf_index::load(bytes)?;
        let page = structure::page_id(&pdf, sel.page)?;
        let mut content = Vec::new();
        for id in pdf.get_page_contents(page) {
            let stream = pdf.get_object(id)?.as_stream()?.get_plain_content()?;
            if content.len().saturating_add(stream.len()) > 64 * 1024 * 1024 {
                return Err("Il contenuto della pagina è troppo grande per il riordino.".into());
            }
            content.extend_from_slice(&stream);
            content.push(b'\n');
        }
        let stream = pdf.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), content));
        pdf.get_dictionary_mut(page)?.set("Contents", stream);
        let mut prepared = Vec::new();
        pdf.save_to(&mut prepared)?;
        let doc = self.editable(&prepared)?;
        let mut p = doc.pages().get(sel.page)?;
        let count = p.objects().len();
        if count != self.object_count(bytes, sel.page)? {
            return Err("Impossibile ricostruire gli oggetti della pagina.".into());
        }
        if count > 4096 {
            return Err("Troppi oggetti per verificare il riordino della pagina.".into());
        }
        let mut ids: Vec<_> = (0..count).collect();
        let selected = |i: usize| sel.indices.binary_search(&i).is_ok();
        let mut desired = ids.clone();
        match order {
            LayerOrder::Front => desired.sort_by_key(|i| selected(*i)),
            LayerOrder::Back => desired.sort_by_key(|i| !selected(*i)),
            LayerOrder::Forward => {
                for i in (1..count).rev() {
                    if selected(desired[i - 1]) && !selected(desired[i]) {
                        desired.swap(i - 1, i);
                    }
                }
            }
            LayerOrder::Backward => {
                for i in 1..count {
                    if selected(desired[i]) && !selected(desired[i - 1]) {
                        desired.swap(i - 1, i);
                    }
                }
            }
        }
        if desired == ids {
            return Err("La selezione ha già raggiunto il limite dell’ordine.".into());
        }
        let lines = Lines::capture(&p, &ids)?;
        let mut positions = vec![0; count];
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        for (next, &old) in desired.iter().enumerate() {
            positions[old] = next;
            if old == ids[next] {
                continue;
            }
            let current = ids
                .iter()
                .position(|id| *id == old)
                .ok_or("Oggetto non trovato.")?;
            let object = p.objects_mut().remove_object_at_index(current)?;
            p.objects_mut().insert_object_at_index(next, object)?;
            ids.remove(current);
            ids.insert(next, old);
        }
        p.regenerate_content()?;
        drop(p);
        let result = self.checked(doc.save_to_bytes()?, doc.pages().len())?;
        let original = self.open(bytes)?;
        let before = original.pages().get(sel.page)?;
        let saved = self.open(&result)?;
        let after = saved.pages().get(sel.page)?;
        if after.objects().len() != count {
            return Err("Il riordino ha modificato il numero di oggetti.".into());
        }
        for (i, &j) in positions.iter().enumerate() {
            let a = before.objects().get(i)?;
            let b = after.objects().get(j)?;
            let (r, s) = (a.bounds()?.to_rect(), b.bounds()?.to_rect());
            if a.object_type() != b.object_type()
                || a.as_text_object().map(|t| t.text()) != b.as_text_object().map(|t| t.text())
                || [
                    (r.left(), s.left()),
                    (r.right(), s.right()),
                    (r.top(), s.top()),
                    (r.bottom(), s.bottom()),
                ]
                .iter()
                .any(|(x, y)| (x.value - y.value).abs() > 0.05)
            {
                return Err(
                    "Il PDF non conserva correttamente l’ordine. Documento invariato.".into(),
                );
            }
        }
        let result = lines.reordered(self, result.clone(), sel.page, &positions)?;
        let snapshot = self.carry_groups(bytes, result, sel.page, Some(&positions))?;
        let mut indices: Vec<_> = sel.indices.iter().map(|&i| positions[i]).collect();
        indices.sort_unstable();
        let selection = Selection {
            snapshot: snapshot.clone(),
            page: sel.page,
            indices,
            grouped: sel.grouped,
            original_pixels: None,
        };
        Ok(OrderedObjects {
            snapshot,
            selection,
            positions,
        })
    }
}
