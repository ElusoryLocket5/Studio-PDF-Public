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
#[derive(Serialize, Deserialize)]
struct Groups {
    content: [u8; 32],
    sets: Vec<Vec<usize>>,
}

// Group membership references the exact ordered content streams. Ignore it
// after an unrelated external rewrite rather than selecting the wrong objects.
fn fingerprint(doc: &Document, page: ObjectId) -> Result<[u8; 32]> {
    let mut sha = Sha256::new();
    for stream in doc.get_page_contents(page) {
        let bytes = &doc.get_object(stream)?.as_stream()?.content;
        sha.update((bytes.len() as u64).to_le_bytes());
        sha.update(bytes);
    }
    Ok(sha.finalize().into())
}

fn groups(bytes: &[u8], page: i32) -> Result<Vec<Vec<usize>>> {
    if !bytes.split(|b| *b == b'/').any(|s| s.starts_with(KEY)) {
        return Ok(vec![]);
    }
    let doc = Document::load_mem(bytes)?;
    let id = structure::page_id(&doc, page)?;
    let Ok(data) = doc.get_dictionary(id)?.get(KEY) else {
        return Ok(vec![]);
    };
    let raw = data.as_str()?;
    if raw.len() > 256 * 1024 {
        return Err("Dati dei gruppi troppo grandi.".into());
    }
    let saved: Groups = serde_json::from_slice(raw)?;
    if saved.content != fingerprint(&doc, id)? {
        return Ok(vec![]);
    }
    let mut seen = BTreeSet::new();
    if saved.sets.iter().any(|g| {
        g.len() < 2 || !g.windows(2).all(|p| p[0] < p[1]) || g.iter().any(|i| !seen.insert(*i))
    }) {
        return Err("Indici dei gruppi incoerenti.".into());
    }
    Ok(saved.sets)
}

impl Selection {
    pub fn is_group(&self) -> bool {
        self.grouped
    }
}

impl Engine {
    fn save_groups(&self, bytes: &[u8], page: i32, sets: Vec<Vec<usize>>) -> Result<Snapshot> {
        let mut doc = Document::load_mem(bytes)?;
        let id = structure::page_id(&doc, page)?;
        let count = self.page_count(bytes)?;
        if sets.is_empty() {
            doc.get_dictionary_mut(id)?.remove(KEY);
        } else {
            let data = Groups {
                content: fingerprint(&doc, id)?,
                sets,
            };
            let encoded = serde_json::to_vec(&data)?;
            if encoded.len() > 256 * 1024 {
                return Err("Troppi gruppi nella pagina.".into());
            }
            doc.get_dictionary_mut(id)?.set(
                KEY,
                Object::String(encoded, lopdf::StringFormat::Hexadecimal),
            );
        }
        self.write_structured(doc, count)
    }

    pub fn expand_groups(&self, mut selection: Selection) -> Result<Selection> {
        let sets = groups(&selection.snapshot, selection.page)?;
        if sets.is_empty() {
            return Ok(selection);
        }
        let mut all: BTreeSet<_> = selection.indices.iter().copied().collect();
        for group in &sets {
            if group.iter().any(|n| all.contains(n)) {
                all.extend(group);
            }
        }
        let doc = self.open(&selection.snapshot)?;
        let page = doc.pages().get(selection.page)?;
        for &idx in &all {
            let object = page.objects().get(idx)?;
            let selectable = matches!(
                object.object_type(),
                PdfPageObjectType::Image | PdfPageObjectType::Text | PdfPageObjectType::Path
            ) || (all.len() == 1 && photo_form(&object));
            if !selectable || object.as_text_object().is_some_and(|t| !t.is_visible()) {
                return Err("Un oggetto del gruppo non è disponibile.".into());
            }
        }
        drop(page);
        drop(doc);
        selection.indices = all.into_iter().collect();
        selection.grouped = sets.contains(&selection.indices);
        Ok(selection)
    }

    pub fn group_objects(&self, bytes: &[u8], sel: &Selection, join: bool) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() || sel.count() < 2 {
            return Err("Seleziona almeno due oggetti nella pagina.".into());
        }
        let doc = self.editable(bytes)?;
        let page = doc.pages().get(sel.page)?;
        for &i in &sel.indices {
            if page
                .objects()
                .get(i)?
                .as_text_object()
                .is_some_and(|t| !t.is_visible())
            {
                return Err("Il gruppo comprende un livello di testo invisibile.".into());
            }
        }
        let mut sets = groups(bytes, sel.page)?;
        if join {
            if sets.contains(&sel.indices) {
                return Err("Gli oggetti sono già raggruppati.".into());
            }
            if sets.iter().any(|g| {
                g.iter().any(|n| sel.indices.contains(n))
                    && !g.iter().all(|n| sel.indices.contains(n))
            }) {
                return Err("Seleziona il gruppo completo.".into());
            }
            sets.retain(|g| !g.iter().any(|n| sel.indices.contains(n)));
            sets.push(sel.indices.clone());
        } else {
            let index = sets
                .iter()
                .position(|g| *g == sel.indices)
                .ok_or("Seleziona un gruppo intero.")?;
            sets.remove(index);
        }
        let result = self.save_groups(bytes, sel.page, sets.clone())?;
        if groups(&result, sel.page)? != sets {
            return Err("Il gruppo non è stato conservato.".into());
        }
        Ok(result)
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
            for group in &mut sets {
                for n in group.iter_mut() {
                    *n = *map.get(*n).ok_or("Gruppo non valido.")?;
                }
                group.sort_unstable();
            }
        }
        self.save_groups(&after, page, sets)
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
            sets.push((start..start + sel.count()).collect());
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
        sets.retain_mut(|group| {
            group.retain(|i| sel.indices.binary_search(i).is_err());
            for n in group.iter_mut() {
                *n -= sel.indices.partition_point(|i| i < n);
            }
            group.len() > 1
        });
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
        // A page may contain several separate streams, each with a fixed
        // draw position. Reordering objects across streams requires one shared
        // stream first. Keep resources, annotations and page geometry intact.
        self.editable(bytes)?;
        let mut pdf = Document::load_mem(bytes)?;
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
        };
        Ok(OrderedObjects {
            snapshot,
            selection,
            positions,
        })
    }
}
