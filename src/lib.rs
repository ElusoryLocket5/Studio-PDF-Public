//! Nucleo del prototipo. Tutte le modifiche sono eseguite su copie in memoria.
use pdfium_render::prelude::*;
mod arrange;
mod layers;
pub use layers::{LayerOrder, OrderedObjects};
mod font_resources;
pub mod fonts;
pub mod image_layout;
mod image_move;
mod office;
mod searchable;
pub use searchable::OcrLine;
mod operations;
pub mod pages;
pub mod photo;
pub mod review;
pub use arrange::Arrangement;
mod overlays;
pub use office::{OcrWorkbook, Office};
pub mod archive;
pub mod crypto;
pub mod esign;
pub mod measure;
pub mod security;
mod signatures;
mod structure;
pub use operations::*;
use std::{error::Error, fs, io::Write, path::Path, sync::Arc};
use structure::line_marks::Lines;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub type Snapshot = Arc<[u8]>;

pub struct Engine(
    Pdfium,
    std::cell::RefCell<std::collections::HashMap<[u8; 32], String>>,
);

/// Selezione di oggetti interi, in punti PDF con origine in basso a sinistra.
/// Gli indici appartengono solo alla versione immutabile che li ha prodotti.
/// Il contenuto completo resta privato al processo, mai negli appunti di sistema.
#[derive(Clone)]
pub struct Selection {
    snapshot: Snapshot,
    page: i32,
    indices: Vec<usize>,
    grouped: bool,
}

impl Selection {
    pub fn count(&self) -> usize {
        self.indices.len()
    }

    pub fn indices(&self) -> &[usize] {
        &self.indices
    }
}

#[derive(Debug)]
pub enum Kind {
    Text(String),
    Image,
    Path,
    Other,
}

pub struct Item {
    pub kind: Kind,
    pub bounds: [f32; 4],
    pub font: Option<(String, f32)>,
}

pub struct Preview {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
    pub points: [f32; 2],
    pub pages: i32,
    pub items: Vec<Item>,
    pub read_only: bool,
    pub pages_editable: bool,
    pub may_have_fields: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Offset {
    pub x: f32,
    pub y: f32,
}

impl Engine {
    pub fn load(library: &Path) -> Result<Self> {
        let path = library.canonicalize()?;
        let pdfium = match Pdfium::bind_to_library(path) {
            Ok(bindings) => Pdfium::new(bindings),
            Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => Pdfium::default(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self(pdfium, Default::default()))
    }

    fn open<'a>(&'a self, bytes: &'a [u8]) -> Result<PdfDocument<'a>> {
        use sha2::{Digest, Sha256};
        // The usual case is an empty password cache. Avoid hashing the entire
        // PDF for each preview, hit test, thumbnail and text measurement.
        let passwords = self.1.borrow();
        let password = if passwords.is_empty() {
            None
        } else {
            let key: [u8; 32] = Sha256::digest(bytes).into();
            passwords.get(&key).cloned()
        };
        Ok(self
            .0
            .load_pdf_from_byte_slice(bytes, password.as_deref())?)
    }

    pub fn authenticate(&self, bytes: &[u8], password: &str) -> Result<()> {
        use sha2::{Digest, Sha256};
        self.0.load_pdf_from_byte_slice(bytes, Some(password))?;
        self.1
            .borrow_mut()
            .insert(Sha256::digest(bytes).into(), password.into());
        Ok(())
    }

    pub fn forget_password(&self, bytes: &[u8]) {
        use sha2::{Digest, Sha256};
        let key: [u8; 32] = Sha256::digest(bytes).into();
        self.1.borrow_mut().remove(&key);
    }

    fn editable<'a>(&'a self, bytes: &'a [u8]) -> Result<PdfDocument<'a>> {
        let doc = self.open(bytes)?;
        if !doc.signatures().is_empty()
            || doc
                .permissions()
                .security_handler_revision()
                .map_or(true, |r| r != PdfSecurityHandlerRevision::Unprotected)
        {
            return Err("Documento firmato o protetto. Salvataggio non supportato.".into());
        }
        if let Some(prepared) = font_resources::prepare(bytes)? {
            drop(doc);
            Ok(self.0.load_pdf_from_byte_vec(prepared, None)?)
        } else {
            Ok(doc)
        }
    }

    pub fn allows_replacement(&self, bytes: &[u8]) -> Result<bool> {
        let doc = self.open(bytes)?;
        Ok(doc.signatures().is_empty()
            && doc
                .permissions()
                .security_handler_revision()
                .is_ok_and(|r| r == PdfSecurityHandlerRevision::Unprotected))
    }

    pub fn preview(&self, bytes: &[u8], page: i32) -> Result<Preview> {
        let doc = self.open(bytes)?;
        Self::preview_page(&doc, page)
    }

    /// Navigation can cross the end after a page deletion or Undo. Resolve
    /// the index and render against one opened PDF, without a second parse.
    pub fn navigation_preview(&self, bytes: &[u8], requested: i32) -> Result<(Preview, i32)> {
        let doc = self.open(bytes)?;
        let page = requested.min(doc.pages().len() - 1).max(0);
        Ok((Self::preview_page(&doc, page)?, page))
    }

    fn preview_page(doc: &PdfDocument<'_>, page: i32) -> Result<Preview> {
        let pages = doc.pages().len();
        if !(0..pages).contains(&page) {
            return Err("Pagina assente.".into());
        }
        let p = doc.pages().get(page)?;
        let points = [p.width().value, p.height().value];
        if !points.iter().all(|v| v.is_finite() && *v > 0.) {
            return Err("Dimensioni di pagina non valide.".into());
        }
        // Per ora la finestra gestisce interazioni solo con origine (0, 0) e assi normali.
        let simple_box = |b: PdfPageBoundaryBox| {
            b.bounds.left().value == 0.
                && b.bounds.bottom().value == 0.
                && b.bounds.right().value == points[0]
                && b.bounds.top().value == points[1]
        };
        let protected = !doc.signatures().is_empty()
            || doc
                .permissions()
                .security_handler_revision()
                .map_or(true, |r| r != PdfSecurityHandlerRevision::Unprotected);
        // Structural page operations do not use pointer coordinates.
        let read_only = protected
            || p.rotation()? != PdfPageRenderRotation::None
            || !p.boundaries().media().is_ok_and(simple_box)
            || p.boundaries().crop().is_ok_and(|b| !simple_box(b));
        let mut items = Vec::new();
        if !read_only {
            // PdfPageTextObject::text loads and closes an entire text page
            // for every object. Share one read-only text page until this loop
            // ends, and skip it altogether for image-only scans.
            let page_text = std::cell::OnceCell::new();
            for o in p.objects().iter() {
                let r = o.bounds()?.to_rect();
                let kind = match o.object_type() {
                    PdfPageObjectType::Image => Kind::Image,
                    PdfPageObjectType::Text => {
                        let text = o.as_text_object().unwrap();
                        // Invisible search layers are selectable via PDF text
                        // extraction, but must not be edited as painted text.
                        if text.is_visible() {
                            Kind::Text(
                                page_text
                                    .get_or_init(|| p.text().ok())
                                    .as_ref()
                                    .map(|page| page.for_object(text))
                                    .unwrap_or_default(),
                            )
                        } else {
                            Kind::Other
                        }
                    }
                    PdfPageObjectType::Path => Kind::Path,
                    _ => Kind::Other,
                };
                items.push(Item {
                    kind,
                    font: o
                        .as_text_object()
                        .map(|t| (t.font().name(), t.scaled_font_size().value)),
                    bounds: [
                        r.left().value,
                        r.bottom().value,
                        r.right().value,
                        r.top().value,
                    ],
                });
            }
        }
        // The form editor needs the raw dictionaries, but only Widget
        // annotations can be fields. Avoid parsing every byte of a many-page
        // PDF with lopdf just to discover that a page has none. If PDFium
        // cannot classify an annotation, fall back to the full parser.
        let annotations = p.annotations();
        let may_have_fields = !read_only
            && (!(0..=1024).contains(&annotations.len())
                || annotations.as_range().any(|i| {
                    annotations.get(i).map_or(true, |annotation| {
                        matches!(
                            annotation.annotation_type(),
                            PdfPageAnnotationType::Widget
                                | PdfPageAnnotationType::XfaWidget
                                | PdfPageAnnotationType::Unknown
                        )
                    })
                }));
        let (size, rgba) = Self::display_bitmap(&p)?;
        Ok(Preview {
            may_have_fields,
            size,
            rgba,
            points,
            pages,
            items,
            read_only,
            pages_editable: !protected,
        })
    }

    fn display_bitmap(p: &PdfPage<'_>) -> Result<([usize; 2], Vec<u8>)> {
        let bitmap = p.render_with_config(
            &PdfRenderConfig::new()
                .set_target_width(1654)
                .set_maximum_height(2048)
                .render_form_data(true),
        )?;
        Ok((
            [bitmap.width() as usize, bitmap.height() as usize],
            bitmap.as_rgba_bytes(),
        ))
    }

    /// La bozza usa lo stesso renderer e la stessa risoluzione della pagina definitiva.
    pub fn draft_bitmap(&self, bytes: &[u8], page: i32) -> Result<([usize; 2], Vec<u8>)> {
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        Self::display_bitmap(&p)
    }

    pub fn select_item(&self, snapshot: &Snapshot, page: i32, index: usize) -> Result<Selection> {
        if page < 0 {
            return Err("Pagina non valida.".into());
        }
        let doc = self.open(snapshot)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente la copia.".into());
        }
        let source = doc.pages().get(page)?;
        let object = source.objects().get(index)?;
        if !matches!(
            object.object_type(),
            PdfPageObjectType::Image | PdfPageObjectType::Text | PdfPageObjectType::Path
        ) {
            return Err("Tipo di oggetto non supportato.".into());
        }
        Ok(Selection {
            snapshot: snapshot.clone(),
            page,
            indices: vec![index],
            grouped: false,
        })
    }

    pub fn replace_text(&self, bytes: &[u8], page: i32, from: &str, to: &str) -> Result<Snapshot> {
        if page < 0 || from.is_empty() || to.is_empty() || to.contains(['\n', '\r', '\0']) {
            return Err("Pagina o testo non valido per la sostituzione su una riga.".into());
        }
        let doc = self.editable(bytes)?;
        let mut target = doc.pages().get(page)?;
        let mut matches = target
            .objects()
            .iter()
            .enumerate()
            .filter(|(_, o)| o.as_text_object().is_some_and(|text| text.text() == from));
        let (index, mut object) = matches
            .next()
            .ok_or("Testo non trovato come singolo oggetto.")?;
        if matches.next().is_some() {
            return Err("Esistono più oggetti con lo stesso testo.".into());
        }
        let lines = Lines::capture(&target, &[index])?;
        let text = object.as_text_object_mut().ok_or("Oggetto non testuale.")?;
        // T1: con un sottoinsieme Vera la rilettura tramite PDFium restituiva
        // gli accenti corretti, mentre Poppler mostrava due quadratini.
        // Finché non si controlla la mappa dei glifi, ammettiamo soltanto
        // caratteri ASCII già osservati nello stesso oggetto incorporato.
        if text.font().is_embedded()? && to.chars().any(|c| !c.is_ascii() || !from.contains(c)) {
            return Err(
                "Caratteri non verificabili nel font incorporato. Modifica scartata.".into(),
            );
        }
        let occurrences = |p: &PdfPage<'_>, s: &str| {
            p.objects()
                .iter()
                .filter(|o| o.as_text_object().is_some_and(|t| t.text() == s))
                .count()
        };
        let expected = occurrences(&target, to) + 1;
        text.set_text(to)?;
        drop(object);
        target.regenerate_content()?;
        let bytes = font_resources::restore(doc.save_to_bytes()?)?;
        // Un font incorporato parzialmente potrebbe perdere caratteri in scrittura.
        let check = self.open(&bytes)?;
        let saved = check.pages().get(page)?;
        if occurrences(&saved, to) != expected || occurrences(&saved, from) != 0 {
            return Err(
                "Il testo riletto è diverso da quello richiesto. Modifica scartata.".into(),
            );
        }
        lines.follow(self, Arc::from(bytes.as_slice()), page)
    }

    pub fn select(&self, snapshot: &Snapshot, page: i32, rect: [f32; 4]) -> Result<Selection> {
        let [left, bottom, right, top] = rect;
        if page < 0 || !rect.iter().all(|v| v.is_finite()) || left >= right || bottom >= top {
            return Err("Selezione non valida.".into());
        }
        let doc = self.open(snapshot)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente la copia.".into());
        }
        let source = doc.pages().get(page)?;
        let area = PdfRect::new_from_values(bottom, left, top, right);
        let mut indices = vec![];
        for (index, object) in source.objects().iter().enumerate() {
            if object.bounds()?.to_rect().does_overlap(&area) {
                match object.object_type() {
                    PdfPageObjectType::Image
                    | PdfPageObjectType::Text
                    | PdfPageObjectType::Path => indices.push(index),
                    _ => {
                        return Err("La selezione include un tipo di oggetto non supportato.".into())
                    }
                }
            }
        }
        if indices.is_empty() {
            return Err("Nessun oggetto nella selezione.".into());
        }
        Ok(Selection {
            snapshot: snapshot.clone(),
            page,
            indices,
            grouped: false,
        })
    }

    /// Importa la pagina in coda, trasferisce gli oggetti nello stesso documento
    /// e rimuove la pagina provvisoria. Evita un unico Form XObject per il gruppo.
    pub fn paste(
        &self,
        bytes: &[u8],
        page: i32,
        selection: &Selection,
        offset: Offset,
    ) -> Result<Snapshot> {
        let source = self.open(&selection.snapshot)?;
        if !source.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente la copia.".into());
        }
        let mut copy = lopdf::Document::load_mem(&selection.snapshot)?;
        let prepared = if copy.is_encrypted() {
            use sha2::{Digest, Sha256};
            let key: [u8; 32] = Sha256::digest(&selection.snapshot).into();
            let password = self.1.borrow().get(&key).cloned().unwrap_or_default();
            copy.decrypt(&password)?;
            let mut plain = Vec::new();
            copy.save_to(&mut plain)?;
            font_resources::prepare(&plain)?
        } else {
            font_resources::prepare(&selection.snapshot)?
        };
        let source = if let Some(prepared) = prepared {
            self.0.load_pdf_from_byte_vec(prepared, None)?
        } else {
            source
        };
        let mut doc = self.editable(bytes)?;
        let n = doc.pages().len();
        if !(0..n).contains(&page) || !offset.x.is_finite() || !offset.y.is_finite() {
            return Err("Destinazione non valida.".into());
        }
        doc.pages_mut()
            .copy_page_from_document(&source, selection.page, n)?;
        let mut temp = doc.pages().get(n)?;
        let mut dest = doc.pages().get(page)?;
        let count = dest.objects().len();
        temp.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        dest.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        // Conservare l'ordine di disegno anche quando si staccano più oggetti.
        let mut objects = selection
            .indices
            .iter()
            .map(|&i| temp.objects().get(i))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        for object in &mut objects {
            object.move_to_page(&mut dest)?;
            object.translate(PdfPoints::new(offset.x), PdfPoints::new(offset.y))?;
        }
        drop(objects);
        dest.regenerate_content()?;
        drop(dest);
        temp.delete()?;
        let result = font_resources::restore(doc.save_to_bytes()?)?;
        let check = self.open(&result)?;
        if check.pages().len() != n
            || check.pages().get(page)?.objects().len() != count + selection.count()
        {
            return Err(
                "Gli oggetti non sono stati mantenuti distinti dopo il salvataggio.".into(),
            );
        }
        let next = self.copy_line_marks(selection, Arc::from(result.as_slice()), page, count)?;
        self.groups_after_paste(bytes, next, page, count, selection)
    }

    pub fn move_image(
        &self,
        bytes: &[u8],
        page: i32,
        index: usize,
        delta: Offset,
    ) -> Result<Snapshot> {
        if page < 0 || !delta.x.is_finite() || !delta.y.is_finite() {
            return Err("Spostamento non valido.".into());
        }
        let doc = self.editable(bytes)?;
        let mut dest = doc.pages().get(page)?;
        let mut image = dest.objects().get(index)?;
        if image.object_type() != PdfPageObjectType::Image {
            return Err("L'oggetto richiesto non è un'immagine.".into());
        }
        image.translate(PdfPoints::new(delta.x), PdfPoints::new(delta.y))?;
        drop(image);
        dest.regenerate_content()?;
        self.checked(doc.save_to_bytes()?, doc.pages().len())
    }

    pub fn object_count(&self, bytes: &[u8], page: i32) -> Result<usize> {
        if page < 0 {
            return Err("Indice pagina negativo.".into());
        }
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        Ok(p.objects().len())
    }
}

/// Cronologia separata per documento. Una modifica fallita non crea una revisione.
pub struct History {
    current: Snapshot,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl History {
    pub fn new(current: Snapshot) -> Self {
        Self {
            current,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn current(&self) -> &Snapshot {
        &self.current
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn apply(&mut self, next: Snapshot) {
        if Arc::ptr_eq(&next, &self.current) {
            return;
        }
        self.undo.push(std::mem::replace(&mut self.current, next));
        self.redo.clear();
        self.trim(256 * 1024 * 1024, 64);
    }

    // Always retain one undo, even if a single PDF is larger than the budget.
    fn trim(&mut self, budget: usize, steps: usize) {
        let mut bytes = 0usize;
        let mut keep = 0;
        for version in self.undo.iter().rev().take(steps) {
            bytes = bytes.saturating_add(version.len());
            if keep > 0 && bytes > budget {
                break;
            }
            keep += 1;
        }
        self.undo.drain(..self.undo.len() - keep);
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.current, previous));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.current, next));
        true
    }

    pub fn save_copy(&self, path: &Path) -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        file.write_all(&self.current)?;
        file.sync_all()?;
        Ok(())
    }
}

#[test]
fn storico_limitato_per_byte_e_passaggi() {
    let mut h = History::new(Arc::from([0u8; 32]));
    for i in 1..=90 {
        h.apply(Arc::from([i; 32]));
    }
    assert_eq!(h.undo.len(), 64);
    h.trim(95, 64);
    assert_eq!(h.undo.len(), 2);
    assert!(h.undo() && h.undo() && !h.undo());
    assert_eq!(h.current()[0], 88);
    assert!(h.redo());
    h.apply(Arc::from([7; 48]));
    assert!(!h.can_redo());
    h.trim(1, 1);
    assert!(h.undo() && !h.undo());
}

impl Engine {
    /// Confronta solo copie temporanee, senza rigenerare o salvare i contenuti
    /// PDFium. I campi e le annotazioni devono rimanere visibili in entrambe
    /// le prove, anche dove l'immagine copre il foglio.
    fn verify_image_appearance(
        &self,
        before: &[u8],
        after: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<()> {
        let &[index] = sel.indices() else {
            return Err("Seleziona una sola immagine.".into());
        };
        if before != sel.snapshot.as_ref() || !operations::inside(from) || !operations::inside(to) {
            return Err("Selezione immagine o posizione non valida.".into());
        }
        let original = self.open(before)?;
        let candidate = self.open(after)?;
        let mut source = original.pages().get(sel.page)?;
        let mut result = candidate.pages().get(sel.page)?;
        if original.pages().len() != candidate.pages().len()
            || source.width() != result.width()
            || source.height() != result.height()
            || source.rotation()? != result.rotation()?
            || source.objects().len() != result.objects().len()
        {
            return Err("La struttura della pagina è cambiata. Spostamento annullato.".into());
        }
        source.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        result.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let mut photo = source.objects().get(index)?;
        let mut saved = result.objects().get(index)?;
        let dimensions = |object: &PdfPageObject<'_>| -> Result<_> {
            let image = object.as_image_object().ok_or("Immagine non trovata.")?;
            Ok((image.width()?, image.height()?))
        };
        if !photo.is_active()? || !saved.is_active()? || dimensions(&photo)? != dimensions(&saved)?
        {
            return Err("Immagine non riconoscibile. Spostamento annullato.".into());
        }

        // Stessa risoluzione della pagina nell'editor. Non mascherare i due
        // riquadri: anche una variazione sotto la foto deve bloccare la modifica.
        let render = |page: &PdfPage<'_>| -> Result<_> {
            let bitmap = page.render_with_config(
                &PdfRenderConfig::new()
                    .set_target_width(1654)
                    .set_maximum_height(2048)
                    .render_form_data(true)
                    .render_annotations(true),
            )?;
            Ok((bitmap.width(), bitmap.height(), bitmap.as_raw_bytes()))
        };
        photo.set_inactive()?;
        saved.set_inactive()?;
        if render(&source)? != render(&result)? {
            return Err(
                "Lo spostamento altererebbe la pagina o i campi del modulo. Modifica annullata."
                    .into(),
            );
        }

        // Trasforma solo la foto in memoria nella pagina originale. Verifica
        // prima la destinazione richiesta, poi allinea gli ultimi decimali alla
        // matrice serializzata. Un bordo a cavallo di un pixel può altrimenti
        // cambiare di un pixel intero per un arrotondamento inferiore a 0,01 pt.
        photo.set_active()?;
        saved.set_active()?;
        let sx = (to[2] - to[0]) / (from[2] - from[0]);
        let sy = (to[3] - to[1]) / (from[3] - from[1]);
        photo.transform(sx, 0., 0., sy, to[0] - sx * from[0], to[1] - sy * from[1])?;
        let components = |m: PdfMatrix| [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()];
        let expected = components(photo.matrix()?);
        let actual = saved.matrix()?;
        let values = components(actual);
        if !expected
            .iter()
            .zip(values)
            .all(|(a, b)| (a - b).abs() <= 0.01)
        {
            return Err(
                "La posizione o le dimensioni della foto non corrispondono. Modifica annullata."
                    .into(),
            );
        }
        if expected != values {
            photo.reset_matrix(actual)?;
        }
        let (w, h, reference) = render(&source)?;
        let (width, height, image) = render(&result)?;
        if (w, h, reference.len()) != (width, height, image.len())
            || (reference != image
                && reference
                    .iter()
                    .zip(&image)
                    .any(|(a, b)| a.abs_diff(*b) > 1))
        {
            return Err(
                "L’aspetto della foto spostata non corrisponde all’anteprima. Modifica annullata."
                    .into(),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod image_appearance_tests {
    use super::*;
    use image::{DynamicImage, Rgb, RgbImage};

    const FROM: [f32; 4] = [60., 100., 280., 210.];
    const TO: [f32; 4] = [104., 117., 280., 205.];

    fn engine() -> Result<Engine> {
        Engine::load(Path::new(
            &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
        ))
    }

    fn image() -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(160, 80, |x, y| {
            Rgb([x as u8, y as u8, 181])
        }))
    }

    fn with_field(e: &Engine) -> Result<Snapshot> {
        let data = e.annotate(
            &e.blank()?,
            0,
            Mark::TextField,
            [120., 132., 264., 157.],
            "Importo",
            &[],
        )?;
        let field = &e.fields(&data, 0)?[0];
        e.fill(&data, 0, field.id, "123,45")
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn save_and_reopen_moved_photo_keeps_form_and_undo() -> Result<()> {
        let engine = engine()?;
        let base = with_field(&engine)?;
        let original = engine.add_image(&base, 0, FROM, &image())?;
        let mut history = History::new(original.clone());
        let target = [300., 260., 520., 370.];
        let selection = engine.select_item(&original, 0, 0)?;
        history.apply(engine.transform(&original, &selection, FROM, target)?);
        let path = std::env::temp_dir().join(format!(
            "studio-photo-form-{}-{}.pdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        history.save_copy(&path)?;
        let read = fs::read(&path);
        fs::remove_file(path)?;
        let saved = read?;
        assert_eq!(engine.fields(&saved, 0)?[0].value, "123,45");
        let expected = engine.add_image(&base, 0, target, &image())?;
        assert!(engine.draft_bitmap(&saved, 0)? == engine.draft_bitmap(&expected, 0)?);
        assert!(history.undo());
        assert!(Arc::ptr_eq(&original, history.current()));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn accepts_correct_move_resize_and_subpixel_rounding_with_forms() -> Result<()> {
        let e = engine()?;
        let base = with_field(&e)?;
        let before = e.add_image(&base, 0, FROM, &image())?;
        let sel = e.select_item(&before, 0, 0)?;
        for dest in [TO, [300., 260., 520., 370.]] {
            let after = e.add_image(&base, 0, dest, &image())?;
            assert_eq!(e.fields(&after, 0)?[0].value, "123,45");
            e.verify_image_appearance(&before, &after, &sel, FROM, dest)?;
            let mut rounded = dest;
            rounded[0] += 0.0004;
            e.verify_image_appearance(&before, &after, &sel, FROM, rounded)?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn rejects_a_black_widget_even_when_its_value_did_not_change() -> Result<()> {
        let e = engine()?;
        let base = with_field(&e)?;
        let before = e.add_image(&base, 0, FROM, &image())?;
        let after = e.add_image(&base, 0, TO, &image())?;
        let sel = e.select_item(&before, 0, 0)?;
        let field = &e.fields(&after, 0)?[0];
        let mut d = lopdf::Document::load_mem(&after)?;
        let appearance = d
            .get_dictionary(field.id)?
            .get(b"AP")?
            .as_dict()?
            .get(b"N")?
            .as_reference()?;
        d.get_object_mut(appearance)?
            .as_stream_mut()?
            .set_plain_content(b"q 0 g 0 0 144 25 re f Q".to_vec());
        let black = e.write_structured(d, 1)?;
        assert_eq!(e.fields(&black, 0)?[0].value, field.value);
        let reason = e
            .verify_image_appearance(&before, &black, &sel, FROM, TO)
            .unwrap_err();
        assert!(reason.to_string().contains("campi del modulo"), "{reason}");
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn checks_under_the_photo_and_also_checks_the_visible_image() -> Result<()> {
        let e = engine()?;
        let page = |gray: u8, picture: &DynamicImage, rect| -> Result<Snapshot> {
            let mut d = lopdf::Document::load_mem(&e.blank()?)?;
            let id = structure::page_id(&d, 0)?;
            d.add_page_contents(
                id,
                format!("q {gray} g 140 142 30 22 re f Q\n").into_bytes(),
            )?;
            e.add_image(&e.write_structured(d, 1)?, 0, rect, picture)
        };
        let before = page(1, &image(), FROM)?;
        let after = page(1, &image(), TO)?;
        let hidden = page(0, &image(), TO)?;
        let sel = e.select_item(&before, 0, 1)?;
        assert_eq!(
            e.render_page(&after, 0, 620)?,
            e.render_page(&hidden, 0, 620)?
        );
        e.verify_image_appearance(&before, &after, &sel, FROM, TO)?;
        let err = e
            .verify_image_appearance(&before, &hidden, &sel, FROM, TO)
            .unwrap_err();
        assert!(err.to_string().contains("campi del modulo"), "{err}");
        let wrong = page(1, &DynamicImage::new_rgb8(160, 80), TO)?;
        let err = e
            .verify_image_appearance(&before, &wrong, &sel, FROM, TO)
            .unwrap_err();
        assert!(err.to_string().contains("aspetto della foto"), "{err}");
        assert!(e
            .verify_image_appearance(&before, &before, &sel, FROM, TO)
            .is_err());
        Ok(())
    }
}
