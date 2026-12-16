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
#[derive(Clone, Debug)]
pub struct Field {
    pub id: (u32, u16),
    pub name: String,
    pub value: String,
    pub rect: [f32; 4],
    pub check: bool,
    pub editable: bool,
    pub multiline: bool,
    pub max_len: Option<usize>,
    pub(crate) owner: lopdf::ObjectId,
    pub choices: Vec<String>,
    pub radio: Option<(lopdf::ObjectId, String)>,
}
#[derive(Clone, Debug)]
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
    fn font(self, doc: &mut PdfDocument<'_>, text: &str) -> Result<PdfFontToken> {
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
        let bytes = crate::font_resources::restore(bytes)?;
        let saved = self.open(&bytes)?;
        if saved.pages().len() != expected || expected < 1 {
            return Err("Numero di pagine inatteso.".into());
        }
        drop(saved);
        Ok(bytes.into())
    }
    pub fn page_count(&self, bytes: &[u8]) -> Result<i32> {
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
        let d = self.open(bytes)?;
        Self::render_open_page(&d, page, width)
    }

    /// Reuse a single PDFium document for one batch. The caller can stop
    /// after any page when the visible range or the current snapshot changes.
    pub fn thumbnails(
        &self,
        bytes: &[u8],
        pages: &[i32],
        mut deliver: impl FnMut(i32, Option<RgbaImage>) -> bool,
    ) -> Result<()> {
        let d = self.open(bytes)?;
        for &page in pages {
            let image = Self::render_open_page(&d, page, 174).ok();
            if !deliver(page, image) {
                break;
            }
        }
        Ok(())
    }

    fn render_open_page(d: &PdfDocument<'_>, page: i32, width: i32) -> Result<RgbaImage> {
        if !(0..d.pages().len()).contains(&page) || !(16..=5000).contains(&width) {
            return Err("Pagina o dimensioni non valide.".into());
        }
        let p = d.pages().get(page)?;
        let b = p.render_with_config(
            &PdfRenderConfig::new()
                .set_target_width(width)
                .set_maximum_height(width * 3)
                .render_form_data(true),
        )?;
        RgbaImage::from_raw(b.width() as u32, b.height() as u32, b.as_rgba_bytes())
            .ok_or_else(|| "Immagine non valida.".into())
    }
    pub fn find(&self, bytes: &[u8], query: &str) -> Result<Vec<Found>> {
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
            let p = d.pages().get(page)?;
            let rotated = p.rotation()? != PdfPageRenderRotation::None;
            let before = hits.len();
            let page_text = p.text()?;
            for obj in p.objects().iter() {
                if let Some(t) = obj.as_text_object() {
                    let text = page_text.for_object(t);
                    if text.to_lowercase().contains(&q) {
                        let r = obj.bounds()?.to_rect();
                        hits.push(Found {
                            page,
                            text,
                            rect: (!rotated).then_some([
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
        let mut d = self.editable(bytes)?;
        let font = style.font(&mut d, text)?;
        let mut p = d.pages().get(page)?;
        let n = p.objects().len();
        let mut t =
            p.objects_mut()
                .create_text_object(pp(xy[0]), pp(xy[1]), text, font, pp(style.size))?;
        let [r, g, b] = style.rgb;
        t.set_fill_color(PdfColor::new(r, g, b, 255))?;
        drop(t);
        p.regenerate_content()?;
        drop(p);
        let result = self.checked(d.save_to_bytes()?, d.pages().len())?;
        let check = self.open(&result)?;
        let saved = check.pages().get(page)?;
        let obj = saved.objects().get(n)?;
        if !obj.as_text_object().is_some_and(|t| t.text() == text) {
            return Err("Il nuovo testo non si rilegge correttamente.".into());
        }
        drop(obj);
        drop(saved);
        drop(check);
        Ok(result)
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
        let d = self.editable(bytes)?;
        let mut p = d.pages().get(page)?;
        let [l, b, r, t] = rect;
        p.objects_mut().create_image_object(
            pp(l),
            pp(b),
            image,
            Some(pp(r - l)),
            Some(pp(t - b)),
        )?;
        p.regenerate_content()?;
        drop(p);
        self.checked(d.save_to_bytes()?, d.pages().len())
    }
    pub fn images(&self, bytes: &[u8], page: i32) -> Result<Vec<DynamicImage>> {
        let d = self.open(bytes)?;
        if page < 0 || !d.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let p = d.pages().get(page)?;
        let mut out = vec![];
        for o in p.objects().iter() {
            if let Some(i) = o.as_image_object() {
                out.push(i.get_raw_image()?);
            }
        }
        Ok(out)
    }
    pub fn remove(&self, bytes: &[u8], sel: &Selection) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() {
            return Err("Selezione scaduta.".into());
        }
        let d = self.editable(bytes)?;
        let mut p = d.pages().get(sel.page)?;
        let lines = Lines::capture(&p, &sel.indices)?;
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        for &idx in sel.indices.iter().rev() {
            p.objects_mut().remove_object_at_index(idx)?;
        }
        p.regenerate_content()?;
        drop(p);
        let next = lines.removed(
            self,
            self.checked(d.save_to_bytes()?, d.pages().len())?,
            sel.page,
        )?;
        self.groups_after_removal(bytes, next, sel)
    }
    /// Trasformazione affine con centro nell'angolo inferiore sinistro del riquadro di partenza.
    pub fn transform(
        &self,
        bytes: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() || !inside(from) || !inside(to) {
            return Err("Trasformazione non valida.".into());
        }
        let d = self.editable(bytes)?;
        let mut p = d.pages().get(sel.page)?;
        let lines = Lines::capture(&p, &sel.indices)?;
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let sx = (to[2] - to[0]) / (from[2] - from[0]);
        let sy = (to[3] - to[1]) / (from[3] - from[1]);
        if !(0.01..=100.).contains(&sx) || !(0.01..=100.).contains(&sy) {
            return Err("Scala non valida.".into());
        }
        for &idx in &sel.indices {
            let mut o = p.objects().get(idx)?;
            o.transform(sx, 0., 0., sy, to[0] - sx * from[0], to[1] - sy * from[1])?;
        }
        p.regenerate_content()?;
        drop(p);
        let next = lines.follow(
            self,
            self.checked(d.save_to_bytes()?, d.pages().len())?,
            sel.page,
        )?;
        self.carry_groups(bytes, next, sel.page, None)
    }
}

impl Engine {
    pub fn style_at(&self, bytes: &[u8], page: i32, index: usize) -> Result<Style> {
        if page < 0 {
            return Err("Pagina assente.".into());
        }
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        let o = p.objects().get(index)?;
        let t = o.as_text_object().ok_or("Seleziona un testo.")?;
        let color = o.fill_color()?;
        let face = Typeface::from_name(&t.font().name());
        Ok(Style {
            face,
            size: t.scaled_font_size().value,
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
        if style == old {
            let original = self.open(bytes)?;
            if original
                .pages()
                .get(page)?
                .objects()
                .get(index)?
                .as_text_object()
                .is_some_and(|row| row.text() == text)
            {
                return Ok(bytes.into());
            }
        }
        let mut d = self.editable(bytes)?;
        let new_font = if old.face != style.face {
            Some(style.font(&mut d, text)?)
        } else {
            None
        };
        let mut p = d.pages().get(page)?;
        let count = p.objects().len();
        let lines = Lines::capture(&p, &[index])?;
        let mut o = p.objects().get(index)?;
        let t = o.as_text_object_mut().ok_or("Seleziona un testo.")?;
        let result_index = if let Some(token) = new_font {
            let matrix = t.matrix()?;
            let actual = t.unscaled_font_size().value * style.size / old.size.max(0.01);
            drop(o);
            p.objects_mut().remove_object_at_index(index)?;
            o = p
                .objects_mut()
                .create_text_object(pp(0.), pp(0.), text, token, pp(actual))?;
            o.apply_matrix(matrix)?;
            count - 1
        } else {
            let from = t.text();
            if text != from {
                if t.font().is_embedded()?
                    && text.chars().any(|c| !c.is_ascii() || !from.contains(c))
                {
                    return Err("Font incorporato incompleto. Scegli un altro carattere per cambiare la riga.".into());
                }
                t.set_text(text)?;
            }
            if style.size != old.size {
                t.set_unscaled_font_size(pp(
                    t.unscaled_font_size().value * style.size / old.size.max(0.01)
                ))?;
            }
            index
        };
        if style.rgb != old.rgb || old.face != style.face {
            let [r, g, b] = style.rgb;
            o.set_fill_color(PdfColor::new(r, g, b, 255))?;
        }
        drop(o);
        p.regenerate_content()?;
        drop(p);
        let result = self.checked(d.save_to_bytes()?, d.pages().len())?;
        let check = self.open(&result)?;
        let p = check.pages().get(page)?;
        if p.objects().len() != count
            || !p
                .objects()
                .get(result_index)?
                .as_text_object()
                .is_some_and(|t| t.text() == text)
        {
            return Err("La riga salvata è diversa. Il testo originale è intatto. Prova un altro carattere o riduci la dimensione.".into());
        }
        drop(p);
        drop(check);
        lines.edited(self, result, page, result_index)
    }
}

/// Coordinate in punti PDF. Una posizione per carattere, più il punto d'inserimento finale.
pub struct LineGeometry {
    pub marks: [bool; 3],
    pub bounds: [f32; 4],
    pub anchor: [f32; 2],
    pub stops: Vec<f32>,
}

impl LineGeometry {
    pub fn blank([x, y]: [f32; 2], size: f32) -> Self {
        Self {
            bounds: [x, y - size * 0.2, x, y + size * 0.8],
            anchor: [x, y],
            stops: vec![x],
            marks: [false; 3],
        }
    }
}

impl Engine {
    pub fn line_geometry(&self, bytes: &[u8], page: i32, index: usize) -> Result<LineGeometry> {
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        let object = p.objects().get(index)?;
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
        let length = row.text().chars().count();
        let mut stops = Vec::with_capacity(length + 1);
        let mut end = bounds[2];
        if let Ok(text) = p.text() {
            if let Ok(chars) = row.chars(&text) {
                for ch in chars.iter() {
                    if let Ok(origin) = ch.origin_x() {
                        stops.push(origin.value);
                    }
                    if stops.len() == length {
                        if let Ok(rect) = ch.loose_bounds() {
                            end = end.max(rect.right().value);
                        }
                    }
                }
            }
        }
        stops.push(end);
        // Alcuni font con legature o spazi sintetici non hanno una mappa uno a uno.
        if stops.len() != length + 1 || !stops.windows(2).all(|s| s[0].is_finite() && s[1] >= s[0])
        {
            stops = (0..=length)
                .map(|k| bounds[0] + (bounds[2] - bounds[0]) * k as f32 / length.max(1) as f32)
                .collect();
        }
        Ok(LineGeometry {
            marks: self.line_marks(bytes, page, &p, index)?,
            bounds,
            anchor,
            stops,
        })
    }
}
