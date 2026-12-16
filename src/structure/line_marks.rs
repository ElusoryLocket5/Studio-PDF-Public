//! Le decorazioni restano annotazioni PDF standard anche quando si sposta la riga.
//! Un indice è un suggerimento locale alla pagina: le coordinate devono concordare
//! anche dopo una riscrittura del PDF che rinumera gli oggetti.
use super::{array, array_rgb, page_id, read_list, rectangle};
use crate::{Engine, Mark, Result, Snapshot};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use pdfium_render::prelude::*;

const KINDS: [Mark; 3] = [Mark::Highlight, Mark::Strike, Mark::Underline];
const TYPES: [&str; 3] = ["Highlight", "StrikeOut", "Underline"];
const COLORS: [[f32; 3]; 3] = [[1., 0.89, 0.07], [0.85, 0.1, 0.12], [0.1, 0.3, 0.9]];
const ROW: &[u8] = b"StudioTextRow";
const EPS: f32 = 0.25;
type Bounds = [f32; 4];

fn quad([l, b, r, t]: Bounds) -> [f32; 8] {
    [l, t, r, t, l, b, r, b]
}

fn position(item: &mut Dictionary, rect: Bounds) {
    item.set("Rect", array(rect));
    item.set(
        "QuadPoints",
        Object::Array(quad(rect).map(Object::Real).into()),
    );
}

pub(super) fn format_mark(item: &mut Dictionary, kind: Mark, rect: Bounds) -> &'static str {
    position(item, rect);
    let i = KINDS
        .iter()
        .position(|k| *k == kind)
        .expect("Tipo di segno");
    item.set("C", array_rgb(COLORS[i]));
    if i == 0 {
        item.set("CA", 0.48f32);
    }
    TYPES[i]
}

fn has_marks(page: &PdfPage<'_>) -> bool {
    page.annotations().iter().any(|a| {
        matches!(
            a.annotation_type(),
            PdfPageAnnotationType::Highlight
                | PdfPageAnnotationType::Strikeout
                | PdfPageAnnotationType::Underline
        )
    })
}

#[derive(Clone, Copy)]
struct Row {
    index: usize,
    bounds: Bounds,
}
impl Row {
    fn read(p: &PdfPage<'_>, index: usize) -> Result<Option<Self>> {
        let obj = p.objects().get(index)?;
        if obj.as_text_object().is_none() {
            return Ok(None);
        }
        let r = obj.bounds()?.to_rect();
        Ok(Some(Self {
            index,
            bounds: [
                r.left().value,
                r.bottom().value,
                r.right().value,
                r.top().value,
            ],
        }))
    }
    fn close(self, rect: Bounds) -> bool {
        self.bounds
            .iter()
            .zip(rect)
            .all(|(a, b)| (a - b).abs() <= EPS)
    }
}

/// Solo i segni di una singola riga. Le versioni fino alla 0.2.1 scrivevano
/// Rect e QuadPoints uguali ai limiti del testo, ma nessun indice della riga.
fn owner(item: &Dictionary, rows: &[Row]) -> Option<(usize, usize)> {
    let subtype = item.get(b"Subtype").ok()?.as_name().ok()?;
    let kind = TYPES.iter().position(|name| name.as_bytes() == subtype)?;
    let rect = rectangle(item)?;
    let pts = item.get(b"QuadPoints").ok()?.as_array().ok()?;
    if pts.len() != 8
        || !pts
            .iter()
            .zip(quad(rect))
            .all(|(v, n)| v.as_float().is_ok_and(|x| (x - n).abs() <= EPS))
    {
        return None;
    }
    let hint = item
        .get(ROW)
        .and_then(Object::as_i64)
        .ok()
        .and_then(|i| usize::try_from(i).ok());
    if hint.is_none() {
        // Anche la tavolozza identifica le annotazioni della 0.2.1.
        let color = item.get(b"C").ok()?.as_array().ok()?;
        if color.len() != 3
            || !color
                .iter()
                .zip(COLORS[kind])
                .all(|(c, v)| c.as_float().is_ok_and(|x| (x - v).abs() < 0.001))
        {
            return None;
        }
        if item.has(b"T")
            || item.has(b"IRT")
            || item.has(b"Popup")
            || item.has(b"Contents")
            || item.get(b"F").and_then(Object::as_i64).ok() != Some(4)
        {
            return None;
        }
    }
    let mut matching = rows.iter().enumerate().filter(|(_, r)| r.close(rect));
    if let Some(i) = hint {
        if let Some((pos, _)) = matching.clone().find(|(_, r)| r.index == i) {
            return Some((pos, kind));
        }
    }
    let (pos, _) = matching.next()?;
    matching.next().is_none().then_some((pos, kind))
}

fn read_flags(d: &Document, page: i32, rows: &[Row]) -> Result<Vec<[bool; 3]>> {
    let mut flags = vec![[false; 3]; rows.len()];
    let pg = d.get_dictionary(page_id(d, page)?)?;
    for a in read_list(d, pg, b"Annots")? {
        let Ok(dict) = d.dereference(&a).and_then(|(_, v)| v.as_dict()) else {
            continue;
        };
        if let Some((pos, k)) = owner(dict, rows) {
            flags[pos][k] = true;
        }
    }
    Ok(flags)
}

fn add_mark(d: &mut Document, pg: ObjectId, row: Row, kind: usize) -> Object {
    let mut item = dictionary! {"Type"=>"Annot","P"=>pg,"F"=>4,"StudioTextRow"=>row.index as i64};
    let name = format_mark(&mut item, KINDS[kind], row.bounds);
    item.set("Subtype", name);
    Object::Reference(d.add_object(item))
}

/// Fotografa i riquadri di partenza prima che PDFium trasformi il contenuto.
/// Non si associano annotazioni a immagini, tracciati o note sulla stessa area.
#[derive(Default)]
pub(crate) struct Lines {
    // All'inizio della lista ci sono le righe selezionate. Le altre servono
    // esclusivamente per distinguere righe sovrapposte con gli stessi limiti.
    rows: Vec<Row>,
    selected: usize,
}

impl Lines {
    pub(crate) fn capture(p: &PdfPage<'_>, indices: &[usize]) -> Result<Self> {
        if !has_marks(p) {
            return Ok(Self::default());
        }
        let mut rows = vec![];
        for &index in indices {
            if let Some(row) = Row::read(p, index)? {
                rows.push(row);
            }
        }
        let selected = rows.len();
        if selected > 0 {
            for i in 0..p.objects().len() {
                if indices.binary_search(&i).is_err() {
                    if let Some(other) = Row::read(p, i)? {
                        rows.push(other);
                    }
                }
            }
        }
        Ok(Self { rows, selected })
    }

    /// Rilegge le posizioni effettivamente salvate: anche i cambi di font possono
    /// far cambiare sia la larghezza della riga sia il suo indice fra gli oggetti.
    pub(crate) fn follow(&self, engine: &Engine, data: Snapshot, page: i32) -> Result<Snapshot> {
        self.reconcile(engine, data, page, Some, None)
    }

    pub(crate) fn reordered(
        &self,
        engine: &Engine,
        data: Snapshot,
        page: i32,
        map: &[usize],
    ) -> Result<Snapshot> {
        self.reconcile(engine, data, page, |i| map.get(i).copied(), None)
    }

    pub(crate) fn edited(
        &self,
        engine: &Engine,
        data: Snapshot,
        page: i32,
        index: usize,
    ) -> Result<Snapshot> {
        self.reconcile(engine, data, page, |_| Some(index), None)
    }

    pub(crate) fn removed(&self, engine: &Engine, data: Snapshot, page: i32) -> Result<Snapshot> {
        self.reconcile(engine, data, page, |_| None, None)
    }

    fn reconcile(
        &self,
        engine: &Engine,
        data: Snapshot,
        page: i32,
        dest: impl Fn(usize) -> Option<usize>,
        wanted: Option<[bool; 3]>,
    ) -> Result<Snapshot> {
        if self.rows.is_empty() {
            return Ok(data);
        }
        let mut d = Document::load_mem(&data)?;
        let pg = page_id(&d, page)?;
        let entries = read_list(&d, d.get_dictionary(pg)?, b"Annots")?;
        let mut keep = Vec::with_capacity(entries.len());
        let doc = engine.editable(&data)?;
        let p = doc.pages().get(page)?;
        let mut changed = false;
        let mut remove = false;
        let mut add = wanted.unwrap_or_default();
        for entry in entries {
            let linked = entry.as_reference().ok().and_then(|id| {
                let dict = d.get_dictionary(id).ok()?;
                owner(dict, &self.rows)
                    .filter(|(pos, _)| *pos < self.selected)
                    .map(|(pos, k)| (id, self.rows[pos], k))
            });
            if let Some((id, old, kind)) = linked {
                changed = true;
                let Some(index) = dest(old.index).filter(|_| wanted.is_none() || add[kind]) else {
                    remove = true;
                    continue;
                };
                let new =
                    Row::read(&p, index)?.ok_or("La riga trasformata non è più identificabile.")?;
                let item = d.get_dictionary_mut(id)?;
                position(item, new.bounds);
                item.set(ROW, index as i64);
                add[kind] = false;
            }
            keep.push(entry);
        }
        for (k, needed) in add.into_iter().enumerate() {
            if needed {
                keep.push(add_mark(&mut d, pg, self.rows[0], k));
                changed = true;
            }
        }
        if !changed {
            return Ok(data.clone());
        }
        d.get_dictionary_mut(pg)?.set("Annots", keep);
        if remove {
            d.prune_objects();
        }
        engine.write_structured(d, doc.pages().len())
    }
}

impl Engine {
    pub(crate) fn line_marks(
        &self,
        bytes: &[u8],
        page: i32,
        p: &PdfPage<'_>,
        index: usize,
    ) -> Result<[bool; 3]> {
        let lines = Lines::capture(p, &[index])?;
        if lines.selected == 0 {
            return Ok([false; 3]);
        }
        let d = Document::load_mem(bytes)?;
        Ok(read_flags(&d, page, &lines.rows)?[0])
    }

    pub fn set_line_marks(
        &self,
        data: Snapshot,
        page: i32,
        index: usize,
        flags: [bool; 3],
    ) -> Result<Snapshot> {
        let lines = {
            let doc = self.editable(&data)?;
            let p = doc.pages().get(page)?;
            let row = Row::read(&p, index)?.ok_or("Seleziona un testo.")?;
            let found = Lines::capture(&p, &[index])?;
            if found.selected == 0 {
                Lines {
                    rows: vec![row],
                    selected: 1,
                }
            } else {
                found
            }
        };
        lines.reconcile(self, data, page, Some, Some(flags))
    }

    // Una sola riscrittura per tutte le decorazioni delle nuove righe.
    pub(crate) fn mark_paragraph(
        &self,
        data: Snapshot,
        page: i32,
        marks: &[(usize, [bool; 3])],
    ) -> Result<Snapshot> {
        let doc = self.editable(&data)?;
        let p = doc.pages().get(page)?;
        let mut d = Document::load_mem(&data)?;
        let pg = page_id(&d, page)?;
        let mut entries = read_list(&d, d.get_dictionary(pg)?, b"Annots")?;
        for &(index, flags) in marks {
            let row = Row::read(&p, index)?.ok_or("Riga da decorare non trovata.")?;
            for (k, flag) in flags.into_iter().enumerate() {
                if flag {
                    entries.push(add_mark(&mut d, pg, row, k));
                }
            }
        }
        d.get_dictionary_mut(pg)?.set("Annots", entries);
        self.write_structured(d, doc.pages().len())
    }

    pub(crate) fn copy_line_marks(
        &self,
        sel: &crate::Selection,
        data: Snapshot,
        page: i32,
        start: usize,
    ) -> Result<Snapshot> {
        let source = self.open(&sel.snapshot)?;
        let p = source.pages().get(sel.page)?;
        let lines = Lines::capture(&p, &sel.indices)?;
        if lines.rows.is_empty() {
            return Ok(data);
        }
        let flags = read_flags(&Document::load_mem(&sel.snapshot)?, sel.page, &lines.rows)?;
        if !flags[..lines.selected].iter().flatten().any(|&v| v) {
            return Ok(data);
        }
        let dest = self.editable(&data)?;
        let target = dest.pages().get(page)?;
        let mut d = Document::load_mem(&data)?;
        let pg = page_id(&d, page)?;
        let mut entries = read_list(&d, d.get_dictionary(pg)?, b"Annots")?;
        for (row, styles) in lines.rows[..lines.selected].iter().zip(flags) {
            if !styles.contains(&true) {
                continue;
            }
            let n = sel
                .indices
                .iter()
                .position(|&i| i == row.index)
                .ok_or("Riga assente nella selezione.")?;
            let new = Row::read(&target, start + n)?
                .ok_or("La riga incollata non è più identificabile.")?;
            for (k, set) in styles.into_iter().enumerate() {
                if set {
                    entries.push(add_mark(&mut d, pg, new, k));
                }
            }
        }
        d.get_dictionary_mut(pg)?.set("Annots", entries);
        self.write_structured(d, dest.pages().len())
    }
}
