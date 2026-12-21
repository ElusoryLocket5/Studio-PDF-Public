//! Comandi che operano su una revisione immutabile. Il chiamante adotta solo il risultato verificato.
use super::*;
#[path = "paragraph.rs"]
mod paragraph;
use image::{DynamicImage, RgbaImage};
pub use paragraph::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PageOp {
    Blank,
    Reverse,
    Move(i32),
    Rotate,
    RotateLeft,
    RotateHalf,
    Delete,
    Extract,
    Crop([f32; 4]),
    Restore,
    Size(f32, f32),
    Background([u8; 3]),
    Compress,
    Metadata,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mark {
    Note,
    Highlight,
    Strike,
    Underline,
    Line,
    Circle,
    Ink,
    Link,
    TextField,
    MultilineField,
    Check,
    FreeText,
    Stamp,
    SignatureField,
    Combo,
    List,
    Radio,
    Button,
}
pub enum SignatureFieldEdit<'a> {
    Rename(&'a str),
    Place([f32; 4]),
    Remove,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Field {
    pub id: (u32, u16),
    pub name: String,
    pub value: String,
    pub rect: [f32; 4],
    pub check: bool,
    pub editable: bool,
    /// Campo firma vuoto modificabile come widget, mai come valore testuale.
    pub empty_signature: bool,
    /// Tratto grafico autonomo. Non è un widget PDF né una firma digitale.
    pub ink_signature: bool,
    pub multiline: bool,
    pub max_len: Option<usize>,
    pub(crate) owner: lopdf::ObjectId,
    pub choices: Vec<String>,
    pub radio: Option<(lopdf::ObjectId, String)>,
}
impl Field {
    pub fn movable_signature(&self) -> bool {
        self.empty_signature || self.ink_signature
    }
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Found {
    pub page: i32,
    pub text: String,
    pub rect: Option<[f32; 4]>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Typeface {
    #[default]
    Regular,
    Bold,
    Italic,
    BoldItalic,
    Times,
    TimesBold,
    TimesItalic,
    TimesBoldItalic,
    Courier,
    CourierBold,
    CourierItalic,
    CourierBoldItalic,
    System(u32),
    Document(u32),
    Original(u32),
}
#[derive(Clone, Copy, PartialEq)]
pub struct Style {
    pub face: Typeface,
    pub size: f32,
    pub rgb: [u8; 3],
}
impl Default for Style {
    fn default() -> Self {
        Self {
            face: Typeface::Regular,
            size: 16.,
            rgb: [23, 45, 65],
        }
    }
}
impl Style {
    pub(super) fn font(self, doc: &mut PdfDocument<'_>, text: &str) -> Result<PdfFontToken> {
        let f = doc.fonts_mut();
        Ok(match self.face {
            Typeface::Regular => f.helvetica(),
            Typeface::Bold => f.helvetica_bold(),
            Typeface::Italic => f.helvetica_oblique(),
            Typeface::BoldItalic => f.helvetica_bold_oblique(),
            Typeface::Times => f.times_roman(),
            Typeface::TimesBold => f.times_bold(),
            Typeface::TimesItalic => f.times_italic(),
            Typeface::TimesBoldItalic => f.times_bold_italic(),
            Typeface::Courier => f.courier(),
            Typeface::CourierBold => f.courier_bold(),
            Typeface::CourierItalic => f.courier_oblique(),
            Typeface::CourierBoldItalic => f.courier_bold_oblique(),
            Typeface::System(id) | Typeface::Document(id) => {
                let bytes = crate::fonts::font_bytes(id, text)?;
                f.load_true_type_from_bytes(&bytes, true)?
            }
            Typeface::Original(_) => {
                return Err("Scegli un font disponibile per inserire questa riga.".into())
            }
        })
    }
}

pub(super) fn inside(rect: [f32; 4]) -> bool {
    rect.iter().all(|n| n.is_finite() && n.abs() < 100_000.)
        && rect[0] < rect[2]
        && rect[1] < rect[3]
}
fn pp(n: f32) -> PdfPoints {
    PdfPoints::new(n)
}

// PDF treats the entries of /Contents as a single instruction sequence.
// In particular q, cm and Q may be in different streams. Regenerating just
// the stream containing the image can leave the next one with a different
// graphics state. Never replace an existing stream or array shared by pages.
#[cfg(test)]
pub(super) fn joined_transform_streams(bytes: &[u8], page: i32) -> Result<Option<Vec<u8>>> {
    use lopdf::{Dictionary, Object, Stream};
    use std::borrow::Cow;

    let mut pdf = crate::pdf_index::load(bytes)?;
    let id = structure::page_id(&pdf, page)?;
    let entries = match pdf.get_dictionary(id)?.get_deref(b"Contents", &pdf)? {
        Object::Stream(_) => return Ok(None),
        Object::Array(entries) if !entries.is_empty() => entries,
        _ => return Err("Contenuto della pagina non valido. Documento invariato.".into()),
    };
    if entries.len() == 1 {
        pdf.dereference(&entries[0])?.1.as_stream()?;
        return Ok(None);
    }
    let mut content = Vec::new();
    for entry in entries {
        let stream = pdf.dereference(entry)?.1.as_stream()?;
        if stream.dict.has(b"F") {
            return Err("La pagina usa un flusso esterno. Documento invariato.".into());
        }
        let data = if stream.dict.has(b"Filter") {
            Cow::Owned(
                stream
                    .decompressed_content()
                    .map_err(|_| "Impossibile decodificare la pagina. Documento invariato.")?,
            )
        } else {
            Cow::Borrowed(stream.content.as_slice())
        };
        if content.len().saturating_add(data.len()) >= 64 * 1024 * 1024 {
            return Err("Contenuto della pagina troppo grande. Documento invariato.".into());
        }
        content.extend_from_slice(&data);
        content.push(b'\n');
    }
    let stream = pdf.add_object(Stream::new(Dictionary::new(), content));
    pdf.get_dictionary_mut(id)?.set("Contents", stream);
    let mut prepared = Vec::new();
    pdf.save_to(&mut prepared)?;
    Ok(Some(prepared))
}

pub(super) fn transform_matrix(from: [f32; 4], to: [f32; 4]) -> Result<PdfMatrix> {
    if !inside(from) || !inside(to) {
        return Err("Trasformazione non valida.".into());
    }
    let sx = (to[2] - to[0]) / (from[2] - from[0]);
    let sy = (to[3] - to[1]) / (from[3] - from[1]);
    if !(0.01..=100.).contains(&sx) || !(0.01..=100.).contains(&sy) {
        return Err("Scala non valida.".into());
    }
    Ok(PdfMatrix::new(
        sx,
        0.,
        0.,
        sy,
        to[0] - sx * from[0],
        to[1] - sy * from[1],
    ))
}

// PDFium espone coordinate non scalate. UserUnit si applica al foglio
// fisico e alle misure, mai alle coordinate salvate nei contenuti PDF.
pub(crate) fn page_unit(doc: &lopdf::Document, id: lopdf::ObjectId) -> f32 {
    doc.get_dictionary(id)
        .and_then(|d| d.get(b"UserUnit"))
        .and_then(|v| doc.dereference(v))
        .and_then(|(_, v)| v.as_float())
        .ok()
        .filter(|v| v.is_finite() && *v > 0. && *v <= 75000.)
        .unwrap_or(1.)
}

fn units(bytes: &[u8]) -> Vec<f32> {
    inspected_units(&crate::pdf_index::Inspection::new(bytes))
}

pub(super) fn inspected_units(source: &crate::pdf_index::Inspection<'_>) -> Vec<f32> {
    if !source.has_deferred()
        && memchr::memmem::find(source.bytes(), b"/UserUnit").is_none()
        && memchr::memmem::find(source.bytes(), b"/ObjStm").is_none()
    {
        return vec![];
    }
    source
        .with_document(None, |doc| {
            Ok(doc.page_iter().map(|id| page_unit(doc, id)).collect())
        })
        .unwrap_or_default()
}

impl Engine {
    pub fn check_extraction(&self, bytes: &[u8]) -> Result<()> {
        if !self
            .open(bytes)?
            .permissions()
            .can_extract_text_and_graphics()?
        {
            return Err("Esportazione non consentita dal documento.".into());
        }
        Ok(())
    }
    pub(super) fn checked(&self, bytes: Vec<u8>, expected: i32) -> Result<Snapshot> {
        self.checked_snapshot(bytes.into(), expected)
    }

    pub(super) fn checked_snapshot(&self, mut bytes: Snapshot, expected: i32) -> Result<Snapshot> {
        crate::pdf_depth::track_output(&bytes);
        worker::stage(self, &bytes)?;
        if !crate::pdf_depth::checked_output(&bytes)? {
            if let Some(restored) = crate::font_resources::restored(&bytes)? {
                bytes = restored.into();
                crate::pdf_depth::track_output(&bytes);
                crate::pdf_depth::checked_output(&bytes)?;
            }
        }
        let saved = self.open(&bytes)?;
        if saved.pages().len() != expected || expected < 1 {
            return Err("Numero di pagine inatteso.".into());
        }
        drop(saved);
        Ok(bytes)
    }
    pub fn user_unit(&self, bytes: &[u8], page: i32) -> f32 {
        units(bytes).get(page as usize).copied().unwrap_or(1.)
    }

    /// Physical page sizes in points for the scroll layout, without rasterization.
    pub fn page_sizes(&self, bytes: &[u8]) -> Result<Vec<[f32; 2]>> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return worker.sizes();
        }
        Self::open_page_sizes(&self.open(bytes)?, &units(bytes))
    }

    pub(super) fn open_page_sizes(doc: &PdfDocument<'_>, units: &[f32]) -> Result<Vec<[f32; 2]>> {
        Ok(doc
            .pages()
            .page_sizes()?
            .into_iter()
            .enumerate()
            .map(|(i, p)| {
                let u = units.get(i).copied().unwrap_or(1.);
                [p.width().value * u, p.height().value * u]
            })
            .collect())
    }

    pub fn page_rotations(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return worker.rotations();
        }
        let doc = self.open(bytes)?;
        let mut turns = Vec::new();
        for index in 0..doc.pages().len() {
            turns.push(match doc.pages().get(index)?.rotation()? {
                PdfPageRenderRotation::None => 0,
                PdfPageRenderRotation::Degrees90 => 1,
                PdfPageRenderRotation::Degrees180 => 2,
                PdfPageRenderRotation::Degrees270 => 3,
            })
        }
        Ok(turns)
    }

    pub fn page_count(&self, bytes: &[u8]) -> Result<i32> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return worker.count();
        }
        Ok(self.open(bytes)?.pages().len())
    }

    pub fn blank(&self) -> Result<Snapshot> {
        let mut doc = self.0.create_new_pdf()?;
        doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
        self.checked(doc.save_to_bytes()?, 1)
    }
    pub fn import_pages(
        &self,
        bytes: &[u8],
        source: &[u8],
        at: i32,
        replace: bool,
    ) -> Result<Snapshot> {
        let mut dest = self.editable(bytes)?;
        let src = self.editable(source)?;
        let n = dest.pages().len();
        let k = src.pages().len();
        if at < 0 || at > n || k < 1 || (replace && at == n) {
            return Err("Posizione di inserimento non valida.".into());
        }
        for i in 0..k {
            dest.pages_mut().copy_page_from_document(&src, i, at + i)?;
        }
        if replace {
            dest.pages().get(at + k)?.delete()?;
        }
        self.checked(dest.save_to_bytes()?, n + k - i32::from(replace))
    }
    pub fn extract_range(&self, bytes: &[u8], first: i32, last: i32) -> Result<Snapshot> {
        let src = self.editable(bytes)?;
        if first < 0 || first > last || last >= src.pages().len() {
            return Err("Intervallo di pagine non valido.".into());
        }
        let mut dest = self.0.create_new_pdf()?;
        for i in first..=last {
            dest.pages_mut()
                .copy_page_from_document(&src, i, i - first)?;
        }
        self.checked(dest.save_to_bytes()?, last - first + 1)
    }
    pub fn render_page(&self, bytes: &[u8], page: i32, width: i32) -> Result<RgbaImage> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return worker.render(page, width);
        }
        let d = self.open(bytes)?;
        Self::render_open_page(&d, page, width)
    }

    /// Reuse a single PDFium document for one batch. The caller can stop
    /// after any page when the visible range or the current snapshot changes.
    pub fn thumbnails(
        &self,
        bytes: &[u8],
        pages: &[i32],
        deliver: impl FnMut(i32, Option<RgbaImage>) -> bool,
    ) -> Result<()> {
        self.render_strip(bytes, pages.iter().map(|&page| (page, 174)), deliver)
    }

    /// One parser session per viewport. Send each sheet as soon as it is
    /// available and stop when the reader moves on to a different revision.
    pub fn render_strip(
        &self,
        bytes: &[u8],
        pages: impl IntoIterator<Item = (i32, i32)>,
        deliver: impl FnMut(i32, Option<RgbaImage>) -> bool,
    ) -> Result<()> {
        let mut worker = worker::Session::start(self, bytes, None)?;
        self.render_strip_with(
            worker.as_mut(),
            bytes,
            &mut pages.into_iter().peekable(),
            deliver,
        )
    }

    pub(super) fn render_strip_with(
        &self,
        worker: Option<&mut worker::Session<'_>>,
        bytes: &[u8],
        pages: &mut std::iter::Peekable<impl Iterator<Item = (i32, i32)>>,
        mut deliver: impl FnMut(i32, Option<RgbaImage>) -> bool,
    ) -> Result<()> {
        if let Some(worker) = worker {
            // Advance only after a complete frame. A clean reader can resume
            // the interrupted page without emitting previous sheets twice.
            while let Some(&(page, width)) = pages.peek() {
                let image = worker.render(page, width)?;
                pages.next();
                if !deliver(page, Some(image)) {
                    break;
                }
            }
            return Ok(());
        }
        let d = self.open(bytes)?;
        for (page, width) in pages {
            let image = Self::render_open_page(&d, page, width).ok();
            if !deliver(page, image) {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn render_open_page(
        d: &PdfDocument<'_>,
        page: i32,
        width: i32,
    ) -> Result<RgbaImage> {
        if !(0..d.pages().len()).contains(&page) || !(16..=crate::pdf_pixels::SIDE).contains(&width)
        {
            return Err("Pagina o dimensioni non valide.".into());
        }
        let p = d.pages().get(page)?;
        crate::pdf_pixels::render(&p, width, width * 3, true)
    }
    pub fn find(&self, bytes: &[u8], query: &str) -> Result<Vec<Found>> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return worker.find(query);
        }
        let d = self.open(bytes)?;
        if !d.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let q = query.trim().to_lowercase();
        let mut hits = vec![];
        if q.is_empty() {
            return Ok(hits);
        }
        for page in 0..d.pages().len() {
            worker::page_checkpoint()?;
            let p = d.pages().get(page)?;
            let before = hits.len();
            let page_text = p.text()?;
            let spacing = text_stream::Spacing::default();
            let exact = q.contains("  ");
            for (index, obj) in p.objects().iter().enumerate() {
                if let Some(t) = obj.as_text_object() {
                    let mut text = page_text.for_object(t);
                    if exact {
                        text = spacing.restore(bytes, page, &p, index, text);
                    }
                    if text.to_lowercase().contains(&q) {
                        let r = obj.bounds()?.to_rect();
                        hits.push(Found {
                            page,
                            text,
                            rect: Some([
                                r.left().value,
                                r.bottom().value,
                                r.right().value,
                                r.top().value,
                            ]),
                        });
                        if hits.len() >= 500 {
                            return Ok(hits);
                        }
                    }
                }
            }
            if before == hits.len() {
                let all = page_text.all();
                if all.to_lowercase().contains(&q) {
                    hits.push(Found {
                        page,
                        text: query.into(),
                        rect: None,
                    });
                }
            }
        }
        Ok(hits)
    }
    pub fn text_at(&self, bytes: &[u8], page: i32, rect: [f32; 4]) -> Result<String> {
        let d = self.open(bytes)?;
        if !d.permissions().can_extract_text_and_graphics()? || page < 0 || !inside(rect) {
            return Err("Testo non selezionabile.".into());
        }
        let p = d.pages().get(page)?;
        let t = p.text()?;
        Ok(t.inside_rect(PdfRect::new_from_values(rect[1], rect[0], rect[3], rect[2])))
    }
    pub fn insert_text(
        &self,
        bytes: &[u8],
        page: i32,
        xy: [f32; 2],
        text: &str,
        style: Style,
    ) -> Result<Snapshot> {
        if page < 0
            || text.trim().is_empty()
            || text.chars().any(|c| {
                c.is_control()
                    || (!matches!(style.face, Typeface::System(_) | Typeface::Document(_))
                        && (c as u32) > 255)
            })
            || !(4.0..=180.).contains(&style.size)
            || !xy.iter().all(|n| n.is_finite())
        {
            return Err("Inserisci una riga da 4 a 180 punti. Per lettere e simboli aggiuntivi scegli un font installato.".into());
        }
        let add = |d: &mut PdfDocument<'_>, page: i32| -> Result<()> {
            let font = style.font(d, text)?;
            let mut p = d.pages().get(page)?;

            p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            let mut t = p.objects_mut().create_text_object(
                pp(xy[0]),
                pp(xy[1]),
                text,
                font,
                pp(style.size),
            )?;
            let [r, g, b] = style.rgb;
            t.set_fill_color(PdfColor::new(r, g, b, 255))?;
            drop(t);
            p.regenerate_content()?;
            Ok(())
        };
        let (result, n) = self.insert_object(bytes, page, add)?;
        let check = self.open(&result)?;
        let saved = check.pages().get(page)?;
        let obj = saved.objects().get(n)?;
        if !obj.as_text_object().is_some_and(|t| {
            let observed = t.text();
            observed == text
                || ((text.contains("  ") || observed.ends_with(' '))
                    && text_stream::Spacing::default().restore(&result, page, &saved, n, observed)
                        == text)
        }) {
            return Err("Il nuovo testo non si rilegge correttamente.".into());
        }
        drop(obj);
        drop(saved);
        drop(check);
        self.verify_text_edit(bytes, &result, page, &[], n..n + 1)?;
        if !crate::layers::may_have_groups(bytes) {
            return Ok(result);
        }
        self.groups_after_removal(
            bytes,
            result,
            &Selection {
                snapshot: bytes.into(),
                page,
                indices: vec![],
                grouped: false,
                original_pixels: None,
            },
        )
    }
    fn insert_object(
        &self,
        bytes: &[u8],
        page: i32,
        add: impl Fn(&mut PdfDocument<'_>, i32) -> Result<()>,
    ) -> Result<(Snapshot, usize)> {
        if bytes.len() >= 16 << 20 {
            let original = self.open_for_edit(bytes)?;
            if pdf_depth::append::indexed(bytes) {
                let pages = original.pages().len();
                let count = original.pages().get(page)?.objects().len();
                let mut scratch = self.0.create_new_pdf()?;
                scratch
                    .pages_mut()
                    .create_page_at_index(PdfPagePaperSize::a4(), 0)?;
                add(&mut scratch, 0)?;
                if let Some(result) = transfer::insert_layer(self, bytes, page, pages, &scratch)? {
                    return Ok((result, count));
                }
            }
        }
        let mut d = self.editable(bytes)?;
        let count = d.pages().get(page)?.objects().len();
        add(&mut d, page)?;
        Ok((self.checked(d.save_to_bytes()?, d.pages().len())?, count))
    }

    pub fn add_image(
        &self,
        bytes: &[u8],
        page: i32,
        rect: [f32; 4],
        image: &DynamicImage,
    ) -> Result<Snapshot> {
        if page < 0 || !inside(rect) {
            return Err("Dimensioni non valide.".into());
        }
        let (result, count) = self.insert_object(bytes, page, |d, page| {
            let mut p = d.pages().get(page)?;
            let [l, b, r, t] = rect;
            crate::pdf_pixels::input(image.width(), image.height())?;
            p.objects_mut().create_image_object(
                pp(l),
                pp(b),
                image,
                Some(pp(r - l)),
                Some(pp(t - b)),
            )?;
            p.regenerate_content()?;
            Ok(())
        })?;
        let doc = self.open(&result)?;
        let saved = doc.pages().get(page)?;
        if saved.objects().len() != count + 1
            || saved.objects().get(count)?.as_image_object().is_none()
        {
            return Err("Immagine non conservata.".into());
        }
        drop(saved);
        drop(doc);
        Ok(result)
    }
    pub fn images(&self, bytes: &[u8], page: i32) -> Result<Vec<DynamicImage>> {
        let d = self.open(bytes)?;
        if page < 0 || !d.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let p = d.pages().get(page)?;
        let mut out = vec![];
        let mut budget = 256usize * 1024 * 1024;
        for o in p.objects().iter() {
            if let Some(i) = o.as_image_object() {
                budget = budget
                    .checked_sub(crate::pdf_pixels::checked(i.width()?, i.height()?)?)
                    .ok_or("Troppe immagini da estrarre contemporaneamente.")?;
                out.push(crate::pdf_pixels::raw(i)?);
            }
        }
        Ok(out)
    }
    pub fn remove(&self, bytes: &[u8], sel: &Selection) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() {
            return Err("Selezione scaduta.".into());
        }
        let d = self.structural_source(bytes)?;
        let mut p = d.pages().get(sel.page)?;
        let lines = Lines::capture(&p, &sel.indices)?;
        let kinds = text_stream::kinds(&p);
        if !sel.indices.is_empty() && sel.indices.iter().all(|&i| kinds.get(i) == Some(&b't')) {
            let removed = self.patch_text(bytes, sel.page, &kinds, &sel.indices, None)?;
            self.verify_text_edit(bytes, &removed, sel.page, &sel.indices, 0..0)?;
            let next = lines.removed(self, removed, sel.page)?;
            return self.groups_after_removal(bytes, next, sel);
        }
        let mut pdf = crate::pdf_index::load(bytes)?;
        let id = structure::page_id(&pdf, sel.page)?;
        let removed_form = match sel.indices[..] {
            [i] if form_text::block(&p, &p.objects().get(i)?).is_some() => {
                let (n, count) = image_move::draw_index(&p, i);
                Some(form_text::resource_name(&image_move::PageDraw::locate(
                    &pdf, id, n, count,
                )?)?)
            }
            _ => None,
        };
        graphics::edit_streams(&mut pdf, id, |data| {
            graphic_stream::patch(data, &kinds, &sel.indices, None, &[])
        })?;
        if let Some(name) = removed_form {
            form_text::drop_unused(&mut pdf, id, &name)?;
        }
        let saved = self.write_structured(pdf, d.pages().len())?;
        self.verify_selection_backdrop(&mut p, &saved, sel, true)?;
        let next = lines.removed(self, saved, sel.page)?;
        self.groups_after_removal(bytes, next, sel)
    }

    // Confronta il rendering effettivamente serializzato prima di aggiornare
    // le annotazioni di testo. Nessun rettangolo è escluso dal confronto.
    pub(super) fn verify_selection_backdrop(
        &self,
        before: &mut PdfPage<'_>,
        saved: &[u8],
        sel: &Selection,
        removed: bool,
    ) -> Result<()> {
        let doc = self.open(saved)?;
        let mut after = doc.pages().get(sel.page)?;
        Self::verify_loaded_backdrop(before, &mut after, sel, removed, None)
    }
    pub(super) fn verify_loaded_backdrop(
        before: &mut PdfPage<'_>,
        after: &mut PdfPage<'_>,
        sel: &Selection,
        removed: bool,
        warm: Option<image::RgbaImage>,
    ) -> Result<()> {
        const ERROR: &str =
            "La modifica altererebbe altri elementi. Il documento è rimasto invariato.";
        let removed_count = if removed { sel.count() } else { 0 };
        if before.objects().len() != after.objects().len() + removed_count {
            return Err(ERROR.into());
        }
        before.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        after.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        for &idx in &sel.indices {
            let mut old = before.objects().get(idx)?;
            if !old.is_active()? {
                return Err(ERROR.into());
            }
            if !removed {
                let mut new = after.objects().get(idx)?;
                if !new.is_active()? || old.object_type() != new.object_type() {
                    return Err(ERROR.into());
                }
                if let (Some(a), Some(b)) = (old.as_path_object(), new.as_path_object()) {
                    let rgba = |c: PdfColor| [c.red(), c.green(), c.blue(), c.alpha()];
                    if a.fill_mode()? != b.fill_mode()?
                        || a.is_stroked()? != b.is_stroked()?
                        || (a.fill_mode()? != PdfPathFillMode::None
                            && rgba(old.fill_color()?) != rgba(new.fill_color()?))
                        || (a.is_stroked()?
                            && rgba(old.stroke_color()?) != rgba(new.stroke_color()?))
                    {
                        return Err(ERROR.into());
                    }
                }
                new.set_inactive()?;
            }
            old.set_inactive()?;
        }
        let background = match warm {
            Some(image) => (
                [image.width() as usize, image.height() as usize],
                image.into_raw(),
            ),
            None => Self::display_bitmap(before)?,
        };
        if background != Self::display_bitmap(after)? {
            return Err(ERROR.into());
        }
        Ok(())
    }

    /// Trasformazione affine con centro nell'angolo inferiore sinistro del riquadro di partenza.
    pub fn transform(
        &self,
        bytes: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<Snapshot> {
        if (!std::ptr::eq(bytes, sel.snapshot.as_ref()) && bytes != sel.snapshot.as_ref())
            || sel.indices.is_empty()
        {
            return Err("Trasformazione non valida.".into());
        }
        let matrix = transform_matrix(from, to)?;
        let d = self.open_for_edit(bytes)?;
        let mut p = d.pages().get(sel.page)?;
        for &idx in &sel.indices {
            let o = p.objects().get(idx)?;
            if o.as_image_object().is_none() && !photo_form(&o) {
                continue;
            }
            if sel.count() == 1 {
                drop(o);
                return self.transform_image(bytes, sel, from, to, &mut p, (d.pages().len(), None));
            }
            if photo_form(&o) || o.get_clip_path().is_some_and(|clip| !clip.is_empty()) {
                return Err(
                    "Il ritaglio di questa immagine resterebbe fermo. Documento invariato.".into(),
                );
            }
        }
        let lines = Lines::capture(&p, &sel.indices)?;
        if let [index] = sel.indices[..] {
            let obj = p.objects().get(index)?;
            if let Some(t) = obj.as_text_object() {
                let m = t.matrix()?;
                let sx = matrix.a();
                let sy = matrix.d();
                let tm = [
                    sx * m.a(),
                    sy * m.b(),
                    sx * m.c(),
                    sy * m.d(),
                    sx * m.e() + matrix.e(),
                    sy * m.f() + matrix.f(),
                ];
                let next = self.restyle_text(bytes, sel.page, index, tm, None, None)?;
                self.verify_text_edit(bytes, &next, sel.page, &[index], index..index + 1)?;
                let next = lines.follow(self, next, sel.page)?;
                let next = self.carry_groups(bytes, next, sel.page, None)?;
                self.verify_transform_geometry(bytes, &next, sel, from, to)?;
                return Ok(next);
            }
        }
        // Percorso condiviso dai tracciati grezzi e dai gruppi. La rigenerazione
        // PDFium dell'intera pagina può perdere colori CMYK e maschere altrui.
        let kinds = text_stream::kinds(&p);
        let saved = self.change_page(bytes, sel.page, d.pages().len(), true, |pdf, id| {
            graphics::edit_streams(pdf, id, |data| {
                graphic_stream::transform(data, &kinds, &sel.indices, from, to)
            })
        })?;
        self.verify_selection_backdrop(&mut p, &saved, sel, false)?;
        let next = lines.follow(self, saved, sel.page)?;
        let next = self.carry_groups(bytes, next, sel.page, None)?;
        self.verify_transform_geometry(bytes, &next, sel, from, to)?;
        Ok(next)
    }

    /// Validate the serialized result, including groups and text marks, before
    /// returning a snapshot to the caller. Reading the in-memory page before
    /// saving misses changes caused by PDFium's stream regeneration.
    pub(super) fn verify_transform_geometry(
        &self,
        before: &[u8],
        after: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<()> {
        let original = self.open(before)?;
        let saved = self.open(after)?;
        let a = original.pages().get(sel.page)?;
        let b = saved.pages().get(sel.page)?;
        if original.pages().len() != saved.pages().len() {
            return Err("Numero di pagine inatteso.".into());
        }
        Self::verify_page_geometry(&a, &b, sel, from, to)
    }

    pub(super) fn verify_page_geometry(
        a: &PdfPage<'_>,
        b: &PdfPage<'_>,
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<()> {
        const ERROR: &str = "La trasformazione altererebbe la pagina. Documento invariato.";
        let matrix = transform_matrix(from, to)?;
        let geometry = || {
            let code = if matches!(sel.indices.as_slice(), [index] if a.objects().get(*index).is_ok_and(|o| o.as_text_object().is_some()))
            {
                Incident::TextGeometry
            } else {
                Incident::GraphicGeometry
            };
            code.classify(ERROR)
        };
        let count = a.objects().len();
        if a.width() != b.width()
            || a.height() != b.height()
            || a.rotation()? != b.rotation()?
            || count != b.objects().len()
            || sel.indices.is_empty()
            || sel.indices.iter().any(|&i| i >= count)
        {
            return Err(geometry());
        }
        let corners = |q: PdfQuadPoints| {
            [
                q.x1(),
                q.y1(),
                q.x2(),
                q.y2(),
                q.x3(),
                q.y3(),
                q.x4(),
                q.y4(),
            ]
        };
        for i in 0..count {
            let old = a.objects().get(i)?;
            let new = b.objects().get(i)?;
            if old.object_type() != new.object_type() {
                return Err(geometry());
            }
            let mut expected = old.bounds()?;
            if sel.indices.binary_search(&i).is_ok() {
                // Stroke widths and font metrics can change when scaling a
                // group. For images the exact target quadrilateral is known.
                if old.as_image_object().is_none() && !photo_form(&old) {
                    continue;
                }
                expected = expected.transform(matrix);
            }
            if !corners(expected)
                .into_iter()
                .zip(corners(new.bounds()?))
                .all(|(x, y)| (x.value - y.value).abs() <= 0.05)
            {
                return Err(geometry());
            }
        }
        if sel.count() > 1 {
            Self::verify_group_appearance(a, b, sel)?;
        }
        Ok(())
    }

    // Text marks may follow a grouped line. Mask each original and final
    // object separately, not the space between the members of the group.
    fn verify_group_appearance(a: &PdfPage<'_>, b: &PdfPage<'_>, sel: &Selection) -> Result<()> {
        const ERROR: &str =
            "Lo spostamento del gruppo altererebbe altri elementi. Documento invariato.";
        let ([width, height], mut before) = Self::display_bitmap(a)?;
        let (size, mut after) = Self::display_bitmap(b)?;
        if size != [width, height] {
            return Err(ERROR.into());
        }
        let config = PdfRenderConfig::new()
            .set_target_width(width as i32)
            .set_target_height(height as i32);
        let span = |u: i32, v: i32, extent: usize| {
            let start = u.min(v).saturating_sub(2).clamp(0, extent as i32);
            let end = u.max(v).saturating_add(2).clamp(0, extent as i32);
            start as usize..end as usize
        };
        for &idx in &sel.indices {
            for page in [a, b] {
                let r = page.objects().get(idx)?.bounds()?.to_rect();
                let (x0, y0) = page.points_to_pixels(r.left(), r.bottom(), &config)?;
                let (x1, y1) = page.points_to_pixels(r.right(), r.top(), &config)?;
                let x = span(x0, x1, width);
                for y in span(y0, y1, height) {
                    let row = 4 * (width * y + x.start)..4 * (width * y + x.end);
                    before[row.clone()].fill(0);
                    after[row].fill(0);
                }
            }
        }
        if before != after {
            return Err(Incident::GraphicBackdrop.classify(ERROR));
        }
        Ok(())
    }
}

// Il coefficiente d da solo è la proiezione dell'asse verticale del testo
// sull'asse Y della pagina. A 90° si azzera, ma il corpo resta invariato.
pub(super) fn effective_font_size(text: &PdfPageTextObject<'_>) -> f32 {
    let nominal = text.unscaled_font_size().value.abs();
    text.matrix()
        .map(|m| nominal * m.c().hypot(m.d()))
        .unwrap_or(nominal)
}

// PDFium può dedurre uno spazio dalla distanza fra due frammenti. Solo
// quando si riutilizzano font e glifi originali questa distanza può variare
// senza che sia stato riscritto alcun carattere, nemmeno uno spazio reale.
fn same_saved_line(expected: &str, observed: &str, reused_glyphs: bool) -> bool {
    expected == observed
        || (reused_glyphs
            && (observed.strip_suffix(' ') == Some(expected)
                || expected.strip_suffix(' ') == Some(observed)))
}

impl Engine {
    pub fn style_at(&self, bytes: &[u8], page: i32, index: usize) -> Result<Style> {
        if page < 0 {
            return Err("Pagina assente.".into());
        }
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        let o = p.objects().get(index)?;
        if let Some(b) = form_text::block(&p, &o) {
            return Ok(b.style());
        }
        let t = o.as_text_object().ok_or("Seleziona un testo.")?;
        let color = o.fill_color()?;
        let face = Typeface::from_name(&t.font().name());
        Ok(Style {
            face,
            size: effective_font_size(t),
            rgb: [color.red(), color.green(), color.blue()],
        })
    }
    /// La scelta per indice distingue righe identiche. Il carattere originale viene mantenuto
    /// a meno che l'utente ne selezioni esplicitamente un altro.
    pub fn edit_line(
        &self,
        bytes: &[u8],
        page: i32,
        index: usize,
        text: &str,
        style: Style,
    ) -> Result<Snapshot> {
        if page >= 0
            && self
                .open(bytes)?
                .pages()
                .get(page)?
                .objects()
                .get(index)?
                .as_x_object_form_object()
                .is_some()
        {
            return self.edit_text_form(bytes, page, index, text, style);
        }
        if page < 0
            || !(4.0..=180.).contains(&style.size)
            || text.is_empty()
            || text.chars().any(|c| {
                c.is_control()
                    || (!matches!(style.face, Typeface::System(_) | Typeface::Document(_))
                        && c as u32 > 255)
            })
        {
            return Err("Inserisci una riga da 4 a 180 punti. Per lettere e simboli aggiuntivi scegli un font installato.".into());
        }
        let old = self.style_at(bytes, page, index)?;
        if fonts::has_private_symbols(text) && (old.face != style.face || old.size != style.size) {
            return Err(fonts::PRIVATE_SYMBOL_MESSAGE.into());
        }
        let from = {
            let original = self.open(bytes)?;
            let p = original.pages().get(page)?;
            let object = p.objects().get(index)?;
            let row = object.as_text_object().ok_or("Seleziona un testo.")?;
            let source = p.text()?;
            let observed = source.for_object(row);
            if observed.ends_with(' ')
                || observed.contains(' ') && text_stream::Spacing::possible(&row.chars(&source)?)
            {
                text_stream::Spacing::default().restore(bytes, page, &p, index, observed)
            } else {
                observed
            }
        };
        let same_text = from == text;
        if same_text && style == old {
            return Ok(bytes.into());
        }
        let mut d = if same_text && old.face == style.face && pdf_depth::append::indexed(bytes) {
            self.open_for_edit(bytes)?
        } else {
            self.editable(bytes)?
        };
        let new_font = if old.face != style.face {
            Some(style.font(&mut d, text)?)
        } else {
            None
        };
        let mut p = d.pages().get(page)?;
        let count = p.objects().len();
        let kinds = text_stream::kinds(&p);
        let lines = Lines::capture(&p, &[index])?;
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let mut o = p.objects().get(index)?;
        let t = o.as_text_object_mut().ok_or("Seleziona un testo.")?;
        if !same_text && fonts::has_private_symbols(&from) && old.face != style.face {
            return Err(fonts::PRIVATE_SYMBOL_MESSAGE.into());
        }
        let (result, result_index, reused_glyphs) = if let Some(token) = new_font {
            let matrix = t.matrix()?;
            let actual = t.unscaled_font_size().value * style.size / old.size.max(0.01);
            let opacity = t.fill_color()?.alpha();
            drop(o);
            // Il testo originale resta in posizione durante la generazione
            // del nuovo flusso. Il suo singolo Tj/TJ verrà tolto dopo.
            o = p
                .objects_mut()
                .create_text_object(pp(0.), pp(0.), text, token, pp(actual))?;
            o.apply_matrix(matrix)?;
            let [r, g, b] = style.rgb;
            o.set_fill_color(PdfColor::new(r, g, b, opacity))?;
            drop(o);
            p.regenerate_content()?;
            drop(p);
            let added = self.checked(d.save_to_bytes()?, d.pages().len())?;
            (
                self.patch_text(bytes, page, &kinds, &[index], Some(&added))?,
                count - 1,
                false,
            )
        } else {
            let m = t.matrix()?;
            let s = style.size / old.size.max(0.01);
            let tm = [m.a() * s, m.b() * s, m.c() * s, m.d() * s, m.e(), m.f()];
            let encoded = if same_text {
                None
            } else {
                if t.font().is_embedded()?
                    && text.chars().any(|c| !c.is_ascii() || !from.contains(c))
                {
                    return Err("Font incorporato incompleto. Scegli un altro carattere per cambiare la riga.".into());
                }
                t.set_text(text)?;
                drop(o);
                p.regenerate_content()?;
                drop(p);
                Some(text_stream::encoded_text(
                    &d.save_to_bytes()?,
                    page,
                    &kinds,
                    index,
                )?)
            };
            (
                self.restyle_text(
                    bytes,
                    page,
                    index,
                    tm,
                    (style.rgb != old.rgb).then_some(style.rgb),
                    encoded.as_deref(),
                )?,
                index,
                encoded.is_none(),
            )
        };
        self.verify_text_edit(
            bytes,
            &result,
            page,
            &[index],
            result_index..result_index + 1,
        )?;
        let check = self.open(&result)?;
        let p = check.pages().get(page)?;
        if p.objects().len() != count
            || !p
                .objects()
                .get(result_index)?
                .as_text_object()
                .is_some_and(|t| {
                    let observed = t.text();
                    if observed == text {
                        return true;
                    }
                    let actual = text_stream::Spacing::default().restore(
                        &result,
                        page,
                        &p,
                        result_index,
                        observed,
                    );
                    same_saved_line(text, &actual, reused_glyphs)
                })
        {
            return Err("La riga salvata è diversa. Il testo originale è intatto. Prova un altro carattere o riduci la dimensione.".into());
        }
        drop(p);
        drop(check);
        let result = lines.edited(self, result, page, result_index)?;
        let map = (index != result_index).then(|| {
            (0..count)
                .map(|i| {
                    if i == index {
                        result_index
                    } else {
                        i - usize::from(i > index)
                    }
                })
                .collect::<Vec<_>>()
        });
        self.carry_groups(bytes, result, page, map.as_deref())
    }
}

/// Coordinate in punti PDF. Una posizione per carattere, più il punto d'inserimento finale.
#[derive(Clone)]
pub struct LineGeometry {
    pub marks: [bool; 3],
    pub highlight_rgb: [u8; 3],
    pub bounds: [f32; 4],
    pub anchor: [f32; 2],
    pub stops: Vec<f32>,
}

/// Reuse the exact same glyph advances for eagerly prepared and on-demand selections.
pub(crate) fn cursor_stops(
    value: &str,
    bounds: [f32; 4],
    chars: Option<&PdfPageTextChars<'_>>,
) -> Vec<f32> {
    let length = value.chars().count();
    let mut stops = Vec::with_capacity(length + 1);
    let mut end = bounds[2];
    if let Some(chars) = chars {
        let mut letters = value.chars().peekable();
        for ch in chars.iter() {
            if let Ok(origin) = ch.origin_x() {
                stops.push(origin.value);
                // La pagina di testo di PDFium espone un solo glifo
                // per una serie di spazi. Usa il suo avanzamento
                // reale anche per il cursore negli spazi finali.
                if letters.next() == Some(' ') && letters.peek() == Some(&' ') {
                    if let Ok(rect) = ch.loose_bounds() {
                        let step = rect.width().value;
                        let mut x = origin.value;
                        while letters.next_if_eq(&' ').is_some() {
                            x += step;
                            stops.push(x);
                        }
                        if stops.len() == length {
                            end = end.max(x + step);
                        }
                    }
                }
            }
            if stops.len() == length {
                if let Ok(rect) = ch.loose_bounds() {
                    end = end.max(rect.right().value);
                }
            }
        }
    }
    stops.push(end);
    // Alcuni font con legature o spazi sintetici non hanno una mappa uno a uno.
    if stops.len() != length + 1 || !stops.windows(2).all(|s| s[0].is_finite() && s[1] >= s[0]) {
        stops = (0..=length)
            .map(|k| bounds[0] + (bounds[2] - bounds[0]) * k as f32 / length.max(1) as f32)
            .collect();
    }
    stops
}

impl LineGeometry {
    pub fn blank([x, y]: [f32; 2], size: f32) -> Self {
        Self {
            bounds: [x, y - size * 0.2, x, y + size * 0.8],
            anchor: [x, y],
            stops: vec![x],
            marks: [false; 3],
            highlight_rgb: HIGHLIGHT_RGB,
        }
    }
}

impl Engine {
    pub fn fragment_lines(
        &self,
        bytes: &[u8],
        page: i32,
        items: &[Item],
    ) -> Result<Vec<text_fragments::FragmentLine>> {
        self.fragment_lines_in(bytes, page, items, None)
    }

    pub(super) fn fragment_lines_in<'a>(
        &'a self,
        bytes: &'a [u8],
        page: i32,
        items: &[Item],
        opened: Option<&PdfDocument<'a>>,
    ) -> Result<Vec<text_fragments::FragmentLine>> {
        let mut lines = text_fragments::lines(items);
        if lines.is_empty() {
            return Ok(lines);
        }
        let local;
        let doc = if let Some(doc) = opened {
            doc
        } else {
            local = self.open(bytes)?;
            &local
        };
        let p = doc.pages().get(page)?;
        if p.objects().len() != items.len() {
            return Ok(vec![]);
        }
        // Verifica anche le proprietà che non si possono dedurre dai riquadri.
        let validate = |line: &text_fragments::FragmentLine| -> Result<bool> {
            let mut reference = None;
            for &i in &line.indices {
                let object = p.objects().get(i)?;
                let Some(t) = object.as_text_object() else {
                    return Ok(false);
                };
                let m = t.matrix()?;
                if !t.is_visible()
                    || m.a() <= 0.
                    || m.d() <= 0.
                    || m.b().abs() > 0.001
                    || m.c().abs() > 0.001
                {
                    return Ok(false);
                }
                let color = object.fill_color()?;
                let rgba = [color.red(), color.green(), color.blue(), color.alpha()];
                let (y, first) = *reference.get_or_insert((m.f(), rgba));
                if first != rgba || rgba[3] != 255 || (y - m.f()).abs() > 0.4 {
                    return Ok(false);
                }
            }
            let mut indices = line.indices.clone();
            indices.sort_unstable();
            Lines::capture(&p, &indices)?.same_decoration(bytes, page)
        };
        lines.retain(|line| validate(line).unwrap_or(false));
        Ok(lines)
    }

    pub fn line_geometry(&self, bytes: &[u8], page: i32, index: usize) -> Result<LineGeometry> {
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        let object = p.objects().get(index)?;
        if let Some(b) = form_text::block(&p, &object) {
            let mut l = b.layout();
            (l.marks, l.highlight_rgb) = self.line_marks(bytes, page, &p, index)?;
            return Ok(l);
        }
        let row = object.as_text_object().ok_or("Seleziona un testo.")?;
        let matrix = row.matrix()?;
        let r = object.bounds()?.to_rect();
        let bounds = [
            r.left().value,
            r.bottom().value,
            r.right().value,
            r.top().value,
        ];
        let anchor = [matrix.e(), matrix.f()];
        let mut value = row.text();
        let text = p.text().ok();
        let chars = text.as_ref().and_then(|text| row.chars(text).ok());
        if let Some(chars) = &chars {
            if value.ends_with(' ') || value.contains(' ') && text_stream::Spacing::possible(chars)
            {
                value = text_stream::Spacing::default().restore(bytes, page, &p, index, value);
            }
        }
        let stops = cursor_stops(&value, bounds, chars.as_ref());
        let (marks, highlight_rgb) = self.line_marks(bytes, page, &p, index)?;
        Ok(LineGeometry {
            marks,
            highlight_rgb,
            bounds,
            anchor,
            stops,
        })
    }
}

#[cfg(test)]
mod transform_tests {
    use super::*;
    use lopdf::{dictionary, Document, Object, Stream};

    #[test]
    fn only_a_single_inferred_trailing_space_can_differ_when_reusing_glyphs() {
        assert!(same_saved_line("One", "One ", true));
        assert!(same_saved_line("One ", "One", true));
        assert!(!same_saved_line("One", "One ", false));
        assert!(!same_saved_line("One ", "One", false));
        for changed in [" One", "One  ", "On e", "Two", "One\u{a0}"] {
            assert!(!same_saved_line("One", changed, true));
        }
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn repeated_spaces_survive_insert_reopen_edit_and_resize() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let blank = engine.blank()?;
        let mut faces = vec![Typeface::Regular, Typeface::Times, Typeface::Courier];
        if let Some(font) = fonts::installed()
            .iter()
            .find(|f| f.unavailable.is_none() && f.family == "Arial")
        {
            faces.push(Typeface::System(font.id));
        }
        let base = engine.insert_text(&blank, 0, [30., 680.], "Invariato", Style::default())?;
        for face in faces {
            let style = Style {
                face,
                ..Style::default()
            };
            let mut saved = engine.insert_text(&base, 0, [30., 720.], "13  2", style)?;
            for value in [
                "13  2",
                "13  2  ",
                "13     2",
                "  13   2  ",
                "13 2",
                "13  2",
            ] {
                let style = engine.style_at(&saved, 0, 1)?;
                saved = engine.edit_line(&saved, 0, 1, value, style)?;
                let view = engine.preview(&saved, 0)?;
                assert!(matches!(&view.items[0].kind,Kind::Text(s) if s=="Invariato"));
                assert!(
                    matches!(&view.items[1].kind,Kind::Text(s) if s==value),
                    "{face:?} {value:?} {:?}",
                    view.items[1].kind
                );
                let layout = engine.line_geometry(&saved, 0, 1)?;
                assert_eq!(layout.stops.len(), value.chars().count() + 1);
                assert!(
                    layout.stops.windows(2).all(|s| s[1] > s[0]),
                    "{face:?} {value:?} {:?}",
                    layout.stops
                );
            }
            assert_eq!(engine.find(&saved, "13  2")?.len(), 1);
            let mut style = engine.style_at(&saved, 0, 1)?;
            style.size += 2.;
            let larger = engine.edit_line(&saved, 0, 1, "13  2", style)?;
            assert!(
                matches!(&engine.preview(&larger,0)?.items[1].kind,Kind::Text(s) if s=="13  2")
            );
        }
        let options = Paragraph::new(330.);
        let (saved, _) = engine.edit_paragraph(
            &base,
            0,
            ParagraphEdit {
                options: &options,
                original: Some((0, "Invariato")),
                anchor: [30., 680.],
                text: "Città  di    Forlì",
                style: Style::default(),
                marks: [false; 3],
                highlight_rgb: HIGHLIGHT_RGB,
            },
        )?;
        let shorter = engine.replace_text(&saved, 0, "Città  di    Forlì", "Città di Forlì")?;
        assert!(
            matches!(&engine.preview(&shorter,0)?.items[0].kind,Kind::Text(s) if s=="Città di Forlì")
        );
        Ok(())
    }

    const FROM: [f32; 4] = [10., 15., 40., 40.];
    const TO: [f32; 4] = [30., 25., 60., 50.];
    const FIRST: &[u8] = b"q 30 0 0 25 10 15 cm /Im Do ";
    const MOVED: &[u8] = b"q 30 0 0 25 30 25 cm /Im Do ";
    const REST: &[u8] = b"Q q 40 0 0 25 150 140 cm /Im Do Q BT /F1 12 Tf 25 220 Td (STOP) Tj ET 120 230 20 15 re f q 1 0 0 1 180 230 cm /Fm Do Q";

    // Both pages share their resources and streams. A graphics state opened
    // in the first stream is restored at the beginning of the second.
    fn sample(first: &[u8], rest: &[u8]) -> Result<Snapshot> {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let image = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "ColorSpace" => "DeviceRGB",
                "Width" => 1, "Height" => 1, "BitsPerComponent" => 8,
            },
            vec![255, 0, 0],
        ));
        let form = doc.add_object(Stream::new(dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            "Resources" => dictionary! {},
        }, b"0 0 10 10 re f".to_vec()));
        let font = doc.add_object(
            dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"},
        );
        let resources = doc.add_object(dictionary! {
            "XObject" => dictionary! {"Im" => image, "Fm" => form},
            "Font" => dictionary! {"F1" => font},
        });
        let a = doc.add_object(Stream::new(dictionary! {}, first.to_vec()));
        let b = doc.add_object(Stream::new(dictionary! {}, rest.to_vec()));
        let contents = doc.add_object(Object::Array(vec![a.into(), b.into()]));
        let page = dictionary! {
            "Type" => "Page", "Parent" => pages, "Resources" => resources, "Contents" => contents,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 300.into()],
        };
        let kids = vec![
            doc.add_object(page.clone()).into(),
            doc.add_object(page).into(),
        ];
        doc.objects.insert(
            pages,
            dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => 2}.into(),
        );
        let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
        doc.trailer.set("Root", catalog);
        let mut data = vec![];
        doc.save_to(&mut data)?;
        Ok(data.into())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn moving_one_image_isolates_shared_graphics_state() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let before = sample(FIRST, REST)?;
        let expected = sample(MOVED, REST)?;
        let selection = engine.select_item(&before, 0, 0)?;
        let moved = engine.transform(&before, &selection, FROM, TO)?;
        for (page, reference) in [(0, &expected), (1, &before)] {
            let actual = engine.render_page(&moved, page, 300)?;
            let wanted = engine.render_page(reference, page, 300)?;
            let changed = actual
                .pixels()
                .zip(wanted.pixels())
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(changed, 0, "pixel inattesi nella pagina {}", page + 1);
        }
        Ok(())
    }

    #[test]
    fn join_only_the_target_page_and_reject_bad_streams() -> Result<()> {
        let before = sample(FIRST, REST)?;
        let joined = joined_transform_streams(&before, 0)?.unwrap();
        assert!(joined_transform_streams(&joined, 0)?.is_none());
        let mut doc = Document::load_mem(&joined)?;
        let page1 = structure::page_id(&doc, 0)?;
        let page2 = structure::page_id(&doc, 1)?;
        assert_eq!(
            doc.get_page_content(page1)?,
            [FIRST, b"\n", REST, b"\n"].concat()
        );
        assert_eq!(doc.get_page_contents(page2).len(), 2);
        assert_eq!(doc.get_page_content(page2)?, [FIRST, REST].concat());
        let id = doc.get_page_contents(page2)[1];
        doc.get_object_mut(id)?
            .as_stream_mut()?
            .dict
            .set("Filter", "Unsupported");
        let mut invalid = Vec::new();
        doc.save_to(&mut invalid)?;
        assert!(joined_transform_streams(&invalid, 1).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn grouped_images_keep_their_group_and_do_not_change_the_next_objects() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let before = sample(FIRST, REST)?;
        let mut selection = engine.select_item(&before, 0, 0)?;
        selection.indices.push(1);
        let grouped = engine.group_objects(&before, &selection, true)?;
        let group = engine.expand_groups(engine.select_item(&grouped, 0, 1)?)?;
        let moved = engine.transform(
            &grouped,
            &group,
            [10., 15., 190., 165.],
            [30., 25., 210., 175.],
        )?;
        let restored = engine.expand_groups(engine.select_item(&moved, 0, 0)?)?;
        assert!(restored.is_group());
        assert_eq!(restored.indices(), &[0, 1]);
        let rest = String::from_utf8_lossy(REST).replace("150 140", "170 150");
        let expected = sample(MOVED, rest.as_bytes())?;
        assert!(engine.render_page(&moved, 0, 300)? == engine.render_page(&expected, 0, 300)?);
        assert!(engine.render_page(&moved, 1, 300)? == engine.render_page(&before, 1, 300)?);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn repeated_move_of_a_rotated_photo_is_local_to_one_draw() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let before = sample(b"q 0 25 -30 0 40 15 cm /Im Do ", REST)?;
        let expected = sample(b"q 0 25 -30 0 60 25 cm /Im Do ", REST)?;
        let mut current = before.clone();
        for (from, to) in [(FROM, TO), (TO, FROM), (FROM, TO)] {
            let selection = engine.select_item(&current, 0, 0)?;
            current = engine.transform(&current, &selection, from, to)?;
            let wanted = if to == TO { &expected } else { &before };
            assert!(engine.render_page(&current, 0, 300)? == engine.render_page(wanted, 0, 300)?);
            assert!(engine.render_page(&current, 1, 300)? == engine.render_page(&before, 1, 300)?);
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn image_move_preserves_white_fields_in_rgb_and_cmyk() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        // The rectangle inherits white from the first stream. Regenerating
        // that stream alone used to turn all 14,000 pixels of the field black.
        let field = b"120 150 140 100 re f";
        for color in [b"1 1 1 rg ".as_slice(), b"0 0 0 0 k "] {
            let before = sample(&[color, FIRST, b"Q "].concat(), field)?;
            let selection = engine.select_item(&before, 0, 0)?;
            let moved = engine.transform(&before, &selection, FROM, TO)?;
            let actual = engine.render_page(&moved, 0, 300)?;
            let expected = sample(&[color, MOVED, b"Q "].concat(), field)?;
            assert_eq!(actual.get_pixel(200, 100).0, [255, 255, 255, 255]);
            assert!(actual == engine.render_page(&expected, 0, 300)?);
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn reject_darkened_field_in_the_gap_between_group_members() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let before = sample(
            FIRST,
            b"Q q 40 0 0 25 150 140 cm /Im Do Q 1 g 80 70 40 40 re f",
        )?;
        let blackened = sample(
            MOVED,
            b"Q q 40 0 0 25 170 150 cm /Im Do Q 0 g 80 70 40 40 re f",
        )?;
        let mut selection = engine.select_item(&before, 0, 0)?;
        selection.indices.push(1);
        let err = engine
            .verify_transform_geometry(
                &before,
                &blackened,
                &selection,
                [10., 15., 190., 165.],
                [30., 25., 210., 175.],
            )
            .unwrap_err();
        assert!(err.to_string().contains("gruppo"));
        assert_eq!(
            Incident::from_error(err.as_ref()),
            Some(Incident::GraphicBackdrop)
        );
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn reject_collateral_changes_and_refuse_to_lose_a_crop() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let before = sample(FIRST, REST)?;
        let selection = engine.select_item(&before, 0, 0)?;
        let rest = String::from_utf8_lossy(REST);
        for altered in [
            rest.replace("150 140", "151 140"),
            rest.replace("25 220 Td", "25 225 Td"),
            rest.replace("/Fm Do", "0 0 10 10 re f"),
            rest.replace("/Fm Do", ""),
        ] {
            let after = sample(MOVED, altered.as_bytes())?;
            assert!(engine
                .verify_transform_geometry(&before, &after, &selection, FROM, TO)
                .is_err());
        }
        let cropped = sample(b"q 10 15 15 25 re W n 30 0 0 25 10 15 cm /Im Do ", REST)?;
        let selection = engine.select_item(&cropped, 0, 0)?;
        assert!(engine.transform(&cropped, &selection, FROM, TO).is_err());
        let whole = sample(b"q 0 0 300 300 re W n 30 0 0 25 10 15 cm /Im Do ", REST)?;
        let selection = engine.select_item(&whole, 0, 0)?;
        let moved = engine.transform(&whole, &selection, FROM, TO)?;
        assert!(
            engine.render_page(&moved, 0, 300)?
                == engine.render_page(&sample(MOVED, REST)?, 0, 300)?
        );
        Ok(())
    }
}
