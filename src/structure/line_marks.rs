//! Le decorazioni restano annotazioni PDF standard anche quando si sposta la riga.
//! Un indice è un suggerimento locale alla pagina: le coordinate devono concordare
//! anche dopo una riscrittura del PDF che rinumera gli oggetti.
use super::{array, array_rgb, page_id, read_list, rectangle};
use crate::{Engine, InlineStyle, Mark, Result, Snapshot, HIGHLIGHT_RGB};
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

fn highlight_color(item: &Dictionary) -> Option<[u8; 3]> {
    let channels = item.get(b"C").ok()?.as_array().ok()?;
    let [r, g, b] = channels.as_slice() else {
        return None;
    };
    let channel = |v: &Object| {
        let value = v.as_float().ok()?;
        (0.0..=1.0)
            .contains(&value)
            .then(|| (value * 255.).round() as u8)
    };
    Some([channel(r)?, channel(g)?, channel(b)?])
}

fn tint_highlight(item: &mut Dictionary, rgb: [u8; 3]) {
    let color = if rgb == HIGHLIGHT_RGB {
        COLORS[0]
    } else {
        rgb.map(|channel| f32::from(channel) / 255.)
    };
    item.set("C", array_rgb(color));
    item.set("CA", 0.48f32);
    // Un aspetto generato da un lettore PDF può ancora contenere la tinta precedente.
    item.remove(b"AP");
}

pub(super) fn format_mark(
    item: &mut Dictionary,
    kind: Mark,
    rect: Bounds,
    highlight_rgb: Option<[u8; 3]>,
) -> &'static str {
    position(item, rect);
    let i = KINDS
        .iter()
        .position(|k| *k == kind)
        .expect("Tipo di segno");
    if i == 0 {
        tint_highlight(item, highlight_rgb.unwrap_or(HIGHLIGHT_RGB));
    } else {
        item.set("C", array_rgb(COLORS[i]));
    }
    TYPES[i]
}

pub(crate) fn has_marks(page: &PdfPage<'_>) -> bool {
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
    quad: [f32; 8],
}
impl Row {
    fn read(p: &PdfPage<'_>, index: usize) -> Result<Option<Self>> {
        let obj = p.objects().get(index)?;
        if obj.as_text_object().is_none() && crate::form_text::block(p, &obj).is_none() {
            return Ok(None);
        }
        let q = obj.bounds()?;
        let r = q.to_rect();
        // PDFium gives the glyph box in counter-clockwise order from its
        // lower-left corner. Text markup uses top-left, top-right, bottom-left,
        // bottom-right in the local orientation of the text.
        let points = [
            q.x4(),
            q.y4(),
            q.x3(),
            q.y3(),
            q.x1(),
            q.y1(),
            q.x2(),
            q.y2(),
        ];
        Ok(Some(Self {
            index,
            quad: points.map(|p| p.value),
            bounds: [
                r.left().value,
                r.bottom().value,
                r.right().value,
                r.top().value,
            ],
        }))
    }
    fn orient(self, item: &mut Dictionary) {
        item.set(
            "QuadPoints",
            Object::Array(self.quad.map(Object::Real).into()),
        );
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
    let same_quad = |expected: [f32; 8]| {
        pts.len() == 8
            && pts
                .iter()
                .zip(expected)
                .all(|(v, n)| v.as_float().is_ok_and(|x| (x - n).abs() <= EPS))
    };
    let axis_aligned = same_quad(quad(rect));
    let hint = item
        .get(ROW)
        .and_then(Object::as_i64)
        .ok()
        .and_then(|i| usize::try_from(i).ok());
    if hint.is_none() {
        if !axis_aligned {
            return None;
        }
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
        if item.has(b"StudioArea")
            || item.has(b"T")
            || item.has(b"IRT")
            || item.has(b"Popup")
            || item.has(b"Contents")
            || item.get(b"F").and_then(Object::as_i64).ok() != Some(4)
        {
            return None;
        }
    }
    let mut matching = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.close(rect) && (axis_aligned || same_quad(r.quad)));
    if let Some(i) = hint {
        if let Some((pos, _)) = matching.clone().find(|(_, r)| r.index == i) {
            return Some((pos, kind));
        }
    }
    let (pos, _) = matching.next()?;
    matching.next().is_none().then_some((pos, kind))
}

#[derive(Clone, Copy, Default)]
struct LineMarks {
    flags: [bool; 3],
    // None conserva la tinta già presente quando si cambiano solo i segni.
    highlight_rgb: Option<[u8; 3]>,
}

fn read_marks(d: &Document, page: i32, rows: &[Row]) -> Result<Vec<LineMarks>> {
    let mut marks = vec![LineMarks::default(); rows.len()];
    let pg = d.get_dictionary(page_id(d, page)?)?;
    for a in read_list(d, pg, b"Annots")? {
        let Ok(dict) = d.dereference(&a).and_then(|(_, v)| v.as_dict()) else {
            continue;
        };
        if let Some((pos, k)) = owner(dict, rows) {
            marks[pos].flags[k] = true;
            if k == 0 {
                marks[pos].highlight_rgb = highlight_color(dict);
            }
        }
    }
    Ok(marks)
}

fn add_mark(
    d: &mut Document,
    pg: ObjectId,
    row: Row,
    kind: usize,
    highlight_rgb: Option<[u8; 3]>,
) -> Object {
    let mut item = dictionary! {"Type"=>"Annot","P"=>pg,"F"=>4,"StudioTextRow"=>row.index as i64};
    let name = format_mark(&mut item, KINDS[kind], row.bounds, highlight_rgb);
    row.orient(&mut item);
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
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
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

    pub(crate) fn same_decoration(&self, bytes: &[u8], page: i32) -> Result<bool> {
        if self.selected == 0 {
            return Ok(true);
        }
        let marks = read_marks(&crate::pdf_index::load(bytes)?, page, &self.rows)?;
        Ok(marks[..self.selected].windows(2).all(|pair| {
            pair[0].flags == pair[1].flags && pair[0].highlight_rgb == pair[1].highlight_rgb
        }))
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
        wanted: Option<LineMarks>,
    ) -> Result<Snapshot> {
        if self.rows.is_empty()
            || (wanted.is_none() && crate::pdf_depth::append::no_annots(&data, page))
        {
            return Ok(data);
        }
        if let Some(marks) = wanted {
            if crate::pdf_depth::append::no_annots(&data, page) {
                if let Some((mut part, pg)) = crate::pdf_depth::append::mark_page(&data, page) {
                    let doc = engine.structural_source(&data)?;
                    let mut annotations = Vec::new();
                    for (k, needed) in marks.flags.into_iter().enumerate() {
                        if needed {
                            annotations.push(add_mark(
                                &mut part,
                                pg,
                                self.rows[0],
                                k,
                                marks.highlight_rgb,
                            ));
                        }
                    }
                    if annotations.is_empty() {
                        return Ok(data.clone());
                    }
                    part.get_dictionary_mut(pg)?.set("Annots", annotations);
                    return engine.append_checked(&data, part, doc.pages().len());
                }
            }
        }
        let mut d = Document::load_mem(&data)?;
        let pg = page_id(&d, page)?;
        let entries = read_list(&d, d.get_dictionary(pg)?, b"Annots")?;
        let mut keep = Vec::with_capacity(entries.len());
        let doc = engine.structural_source(&data)?;
        let p = doc.pages().get(page)?;
        let mut changed = false;
        let mut remove = false;
        let LineMarks {
            flags: mut add,
            highlight_rgb,
        } = wanted.unwrap_or_default();
        let other_marks = std::cell::OnceCell::new();
        for mut entry in entries {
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
                // Some generators reuse an annotation object or an entire
                // /Annots array across pages. Detach just this page's copy.
                let used_elsewhere = other_marks.get_or_init(|| {
                    let mut shared = std::collections::BTreeSet::new();
                    for other in d.get_pages().into_values().filter(|&other| other != pg) {
                        if let Ok(annots) = d
                            .get_dictionary(other)
                            .and_then(|dict| dict.get_deref(b"Annots", &d))
                            .and_then(Object::as_array)
                        {
                            shared.extend(annots.iter().filter_map(|a| a.as_reference().ok()));
                        }
                    }
                    shared
                });
                let target = if used_elsewhere.contains(&id) {
                    let mut copy = d.get_dictionary(id)?.clone();
                    copy.set("P", pg);
                    let private = d.add_object(copy);
                    entry = Object::Reference(private);
                    private
                } else {
                    id
                };
                let item = d.get_dictionary_mut(target)?;
                position(item, new.bounds);
                new.orient(item);
                if old.quad != new.quad {
                    // An appearance baked into an earlier orientation no longer
                    // describes these text quads. Let readers redraw the mark.
                    item.remove(b"AP");
                }
                item.set(ROW, index as i64);
                if kind == 0 {
                    if let Some(rgb) =
                        highlight_rgb.filter(|rgb| Some(*rgb) != highlight_color(item))
                    {
                        tint_highlight(item, rgb);
                    }
                }
                add[kind] = false;
            }
            keep.push(entry);
        }
        for (k, needed) in add.into_iter().enumerate() {
            if needed {
                keep.push(add_mark(&mut d, pg, self.rows[0], k, highlight_rgb));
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
    ) -> Result<([bool; 3], [u8; 3])> {
        let lines = Lines::capture(p, &[index])?;
        if lines.selected == 0 || crate::pdf_depth::append::no_annots(bytes, page) {
            return Ok(([false; 3], HIGHLIGHT_RGB));
        }
        let d = crate::pdf_index::load(bytes)?;
        let marks = read_marks(&d, page, &lines.rows)?[0];
        Ok((marks.flags, marks.highlight_rgb.unwrap_or(HIGHLIGHT_RGB)))
    }

    pub fn set_line_marks(
        &self,
        data: Snapshot,
        page: i32,
        index: usize,
        flags: [bool; 3],
    ) -> Result<Snapshot> {
        self.update_line_marks(
            data,
            page,
            index,
            LineMarks {
                flags,
                highlight_rgb: None,
            },
        )
    }

    pub fn set_colored_line_marks(
        &self,
        data: Snapshot,
        page: i32,
        index: usize,
        flags: [bool; 3],
        rgb: [u8; 3],
    ) -> Result<Snapshot> {
        self.update_line_marks(
            data,
            page,
            index,
            LineMarks {
                flags,
                highlight_rgb: Some(rgb),
            },
        )
    }

    fn update_line_marks(
        &self,
        data: Snapshot,
        page: i32,
        index: usize,
        marks: LineMarks,
    ) -> Result<Snapshot> {
        let lines = {
            let doc = self.structural_source(&data)?;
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
        lines.reconcile(self, data, page, Some, Some(marks))
    }

    // Una sola riscrittura per tutte le decorazioni delle nuove righe.
    pub(crate) fn mark_paragraph(
        &self,
        data: Snapshot,
        page: i32,
        marks: &[(usize, InlineStyle)],
    ) -> Result<Snapshot> {
        let doc = self.structural_source(&data)?;
        let p = doc.pages().get(page)?;
        let mut d = Document::load_mem(&data)?;
        let pg = page_id(&d, page)?;
        let mut entries = read_list(&d, d.get_dictionary(pg)?, b"Annots")?;
        for &(index, paint) in marks {
            let row = Row::read(&p, index)?.ok_or("Riga da decorare non trovata.")?;
            for (k, flag) in paint.marks.into_iter().enumerate() {
                if flag {
                    entries.push(add_mark(&mut d, pg, row, k, Some(paint.highlight_rgb)));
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
        let marks = read_marks(
            &crate::pdf_index::load(&sel.snapshot)?,
            sel.page,
            &lines.rows,
        )?;
        if !marks[..lines.selected]
            .iter()
            .any(|m| m.flags.contains(&true))
        {
            return Ok(data);
        }
        let dest = self.structural_source(&data)?;
        let target = dest.pages().get(page)?;
        let mut d = Document::load_mem(&data)?;
        let pg = page_id(&d, page)?;
        let mut entries = read_list(&d, d.get_dictionary(pg)?, b"Annots")?;
        for (row, styles) in lines.rows[..lines.selected].iter().zip(marks) {
            if !styles.flags.contains(&true) {
                continue;
            }
            let n = sel
                .indices
                .iter()
                .position(|&i| i == row.index)
                .ok_or("Riga assente nella selezione.")?;
            let new = Row::read(&target, start + n)?
                .ok_or("La riga incollata non è più identificabile.")?;
            for (k, set) in styles.flags.into_iter().enumerate() {
                if set {
                    entries.push(add_mark(&mut d, pg, new, k, styles.highlight_rgb));
                }
            }
        }
        d.get_dictionary_mut(pg)?.set("Annots", entries);
        self.write_structured(d, dest.pages().len())
    }
}
