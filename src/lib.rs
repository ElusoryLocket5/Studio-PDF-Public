//! Nucleo del prototipo. Tutte le modifiche sono eseguite su copie in memoria.
use pdfium_render::prelude::*;
mod arrange;
mod prepared;
pub use prepared::Prepared;
mod layers;
pub mod localization;
mod pdf_depth;
pub use pdf_depth::with_snapshot;
mod pdf_index;
mod pdf_pixels;
pub mod worker;
pub use layers::{LayerOrder, OrderedObjects};
mod font_resources;
mod history_step;
use history_step::Step as HistoryStep;
mod drag_layers;
pub mod fonts;
mod form_text;
mod graphic_detect;
mod graphic_render;
pub use drag_layers::DragLayers;
mod graphic_stream;
mod graphics;
pub mod image_layout;
mod image_move;
mod incident;
mod rotation;
mod transfer;
pub use incident::Incident;
mod office;
mod photo_object;
pub mod text_fragments;
mod text_selection;
mod text_stream;
pub use graphics::GraphicEdit;
pub use text_selection::TextSelection;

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
pub use structure::smart::SmartField;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub type Snapshot = Arc<[u8]>;

/// Giallo delle evidenziazioni dei documenti precedenti, in sRGB a 8 bit.
pub const HIGHLIGHT_RGB: [u8; 3] = [255, 227, 18];

pub struct Engine(
    Pdfium,
    std::cell::RefCell<std::collections::HashMap<[u8; 32], String>>,
);

/// Credenziale opaca, esclusivamente in memoria e legata a un solo snapshot.
/// Non implementa né Debug né Serialize. Non trasferire l'intera cache a un
/// processo o a un thread che deve leggere un'unica pagina.
#[derive(Clone)]
pub struct ReadAccess([u8; 32], String);

impl ReadAccess {
    pub fn attach(self, engine: &Engine) {
        engine.1.borrow_mut().insert(self.0, self.1);
    }
}

/// Selezione di oggetti interi, in punti PDF con origine in basso a sinistra.
/// Gli indici appartengono solo alla versione immutabile che li ha prodotti.
/// Il contenuto completo resta privato al processo, mai negli appunti di sistema.
#[derive(Clone)]
pub struct Selection {
    snapshot: Snapshot,
    page: i32,
    indices: Vec<usize>,
    grouped: bool,
    // Only Prepared::selection can supply these, after verifying the exact
    // immutable snapshot, page and object. Never carry them to a new revision.
    original_pixels: Option<[u32; 2]>,
}

impl Selection {
    pub fn count(&self) -> usize {
        self.indices.len()
    }

    pub fn indices(&self) -> &[usize] {
        &self.indices
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Text(String),
    Image,
    Path,
    Other,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Item {
    pub kind: Kind,
    /// Una foto incapsulata in un Form con una sola immagine interna.
    pub photo_form: bool,
    /// Un ritaglio esistente va conservato anche con il comando rapido.
    pub photo_clipped: bool,
    pub bounds: [f32; 4],
    pub font: Option<(String, f32)>,
}

fn photo_child<'a>(obj: &'a PdfPageObject<'a>) -> Result<PdfPageObject<'a>> {
    let form = obj
        .as_x_object_form_object()
        .filter(|f| f.len() == 1)
        .ok_or("Il gruppo non contiene una sola immagine.")?;
    let child = form.get(0)?;
    if child.as_image_object().is_none() {
        return Err("Il gruppo non è una foto.".into());
    }
    Ok(child)
}

pub(crate) fn photo_form(obj: &PdfPageObject<'_>) -> bool {
    obj.as_x_object_form_object().is_some() && photo_child(obj).is_ok()
}

pub(crate) fn photo_size(obj: &PdfPageObject<'_>) -> Result<[u32; 2]> {
    let child;
    let image = if let Some(image) = obj.as_image_object() {
        image
    } else {
        child = photo_child(obj)?;
        child.as_image_object().ok_or("Immagine non trovata.")?
    };
    Ok([image.width()?.try_into()?, image.height()?.try_into()?])
}

#[derive(Clone, Copy)]
struct ClipPoint {
    kind: PdfPathSegmentType,
    close: bool,
    x: f32,
    y: f32,
}

type ClipPaths = Vec<Vec<ClipPoint>>;

// PDFium fornisce i tracciati nello spazio del contenitore, non nello spazio
// dei pixel. Solo i tracciati della foto interna richiedono la matrice del Form.
fn clip_paths(obj: &PdfPageObject<'_>, parent: PdfMatrix) -> Result<ClipPaths> {
    let mut paths = Vec::new();
    let Some(clip) = obj.get_clip_path() else {
        return Ok(paths);
    };
    let mut remaining = 65_536u32;
    for i in clip.as_range() {
        let path = clip.get(i)?;
        if path.is_empty() || path.len() > remaining {
            return Err("Ritaglio non verificabile.".into());
        }
        remaining -= path.len();
        let mut points = Vec::with_capacity(path.len() as usize);
        for j in path.as_range() {
            let segment = path.get(j)?;
            let (x, y) = segment.point();
            let (x, y) = parent.apply_to_points(x, y);
            let kind = segment.segment_type();
            if kind == PdfPathSegmentType::Unknown || !x.value.is_finite() || !y.value.is_finite() {
                return Err("Segmento di ritaglio non valido.".into());
            }
            points.push(ClipPoint {
                kind,
                close: segment.is_close(),
                x: x.value,
                y: y.value,
            });
        }
        paths.push(points);
    }
    Ok(paths)
}

fn clip_matches(before: &ClipPaths, after: &ClipPaths, transform: PdfMatrix) -> bool {
    before.len() == after.len()
        && before.iter().zip(after).all(|(a, b)| {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    let (x, y) =
                        transform.apply_to_points(PdfPoints::new(a.x), PdfPoints::new(a.y));
                    a.kind == b.kind
                        && a.close == b.close
                        && (x.value - b.x).abs() <= 0.01
                        && (y.value - b.y).abs() <= 0.01
                })
        })
}

pub(crate) fn photo_bounds(obj: &PdfPageObject<'_>) -> Result<[f32; 4]> {
    let r = obj.bounds()?.to_rect();
    let mut rect = [
        r.left().value,
        r.bottom().value,
        r.right().value,
        r.top().value,
    ];
    let mut paths = clip_paths(obj, PdfMatrix::IDENTITY)?;
    if obj.as_image_object().is_none() {
        let child = photo_child(obj)?;
        paths.extend(clip_paths(&child, obj.matrix()?)?);
    }
    for path in paths {
        let mut extent = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        for point in path {
            extent[0] = extent[0].min(point.x);
            extent[1] = extent[1].min(point.y);
            extent[2] = extent[2].max(point.x);
            extent[3] = extent[3].max(point.y);
        }
        rect[0] = rect[0].max(extent[0]);
        rect[1] = rect[1].max(extent[1]);
        rect[2] = rect[2].min(extent[2]);
        rect[3] = rect[3].min(extent[3]);
    }
    if !operations::inside(rect) {
        return Err("L’immagine non ha una parte visibile selezionabile.".into());
    }
    Ok(rect)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum GraphicKind {
    Logo,
    Badge,
    Background,
    Shape,
}

/// A page object or a set of drawing operations that make up a single
/// visible element. Form children distinguish marks sharing the same parent.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize)]
pub enum Element {
    Item(usize),
    Graphic {
        indices: Vec<usize>,
        children: Vec<usize>,
    },
}

impl Graphic {
    pub fn element(&self) -> Element {
        Element::Graphic {
            indices: self.indices.clone(),
            children: self.children.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Graphic {
    pub kind: GraphicKind,
    pub bounds: [f32; 4],
    pub indices: Vec<usize>,
    pub children: Vec<usize>,
    hit: Option<graphic_detect::Hit>,
}

/// Il rettangolo assiale di una filigrana obliqua può coprire metà pagina.
/// Conserviamo i quattro vertici reali soltanto per i testi inclinati.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct TextQuad([[f32; 2]; 4]);

impl TextQuad {
    pub fn corners(&self) -> [[f32; 2]; 4] {
        self.0
    }
    fn rotated(q: &PdfQuadPoints) -> Option<Self> {
        let p = [
            [q.x1().value, q.y1().value],
            [q.x2().value, q.y2().value],
            [q.x3().value, q.y3().value],
            [q.x4().value, q.y4().value],
        ];
        (0..4)
            .any(|i| {
                let a = p[i];
                let b = p[(i + 1) % 4];
                (a[0] - b[0]).abs() > 0.001 && (a[1] - b[1]).abs() > 0.001
            })
            .then_some(Self(p))
    }

    /// Test sugli assi separatori del quadrilatero dopo il controllo
    /// dei limiti orizzontali e verticali fatto dal chiamante.
    pub fn intersects(&self, [l, b, r, t]: [f32; 4]) -> bool {
        (0..4).all(|i| {
            let [x, y] = self.0[i];
            let [u, v] = self.0[(i + 1) % 4];
            let side = |a, b| (a - x) * (v - y) - (b - y) * (u - x);
            let [a, h] = self.0[(i + 2) % 4];
            let sign = side(a, h).signum();
            side(l, b) * sign >= 0.
                || side(l, t) * sign >= 0.
                || side(r, b) * sign >= 0.
                || side(r, t) * sign >= 0.
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Preview {
    #[serde(default)]
    pub drag_layers: Option<DragLayers>,
    #[serde(default)]
    pub prepared: Prepared,
    #[serde(default)]
    pub photo_frames: std::collections::BTreeMap<usize, TextQuad>,
    pub rotated_text: std::collections::BTreeMap<usize, TextQuad>,
    /// Angolo inferiore sinistro dell'area visibile, in coordinate PDF assolute.
    pub origin: [f32; 2],
    pub graphics: Vec<Graphic>,
    pub size: [usize; 2],
    #[serde(skip)]
    pub rgba: Vec<u8>,
    pub inspection: Option<worker::Inspection>,
    pub points: [f32; 2],
    /// Rotazione nativa della pagina in quarti di giro orari.
    pub rotation: u8,
    pub pages: i32,
    pub items: Vec<Item>,
    pub read_only: bool,
    pub pages_editable: bool,
    pub encrypted: bool,
    pub may_have_fields: bool,
}

impl Preview {
    fn visible_bounds(&self) -> [f32; 4] {
        let [x, y] = self.origin;
        let side = usize::from(self.rotation % 2);
        [x, y, x + self.points[side], y + self.points[1 - side]]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Offset {
    pub x: f32,
    pub y: f32,
}

// Il PDF conserva le coordinate assolute, anche con CropBox e Rotate.
// Abilita la modifica solo se l'area interna coincide con i limiti di PDFium.
fn visible_box(p: &PdfPage<'_>) -> Option<[f32; 4]> {
    let media = p.boundaries().media().ok()?.bounds;
    let crop = p.boundaries().crop().map_or(media, |b| b.bounds);
    let bounds = [
        crop.left().value,
        crop.bottom().value,
        crop.right().value,
        crop.top().value,
    ];
    let [x, y, r, t] = bounds;
    let (w, h) = match p.rotation().ok()? {
        PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270 => {
            (p.height().value, p.width().value)
        }
        _ => (p.width().value, p.height().value),
    };
    (media.left().value == 0.
        && media.bottom().value == 0.
        && operations::inside(bounds)
        && x >= 0.
        && y >= 0.
        && r <= media.right().value
        && t <= media.top().value
        && (r - x - w).abs() < 0.001
        && (t - y - h).abs() < 0.001)
        .then_some(bounds)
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

    fn open_with_password<'a>(
        &'a self,
        bytes: &'a [u8],
        password: Option<&str>,
    ) -> Result<PdfDocument<'a>> {
        pdf_depth::before_open(bytes, password).map_err(worker::opening_error)?;
        self.0
            .load_pdf_from_byte_slice(bytes, password)
            .map_err(|error| worker::opening_error(error.into()))
    }

    fn open<'a>(&'a self, bytes: &'a [u8]) -> Result<PdfDocument<'a>> {
        use sha2::{Digest, Sha256};
        let passwords = self.1.borrow();
        let password = if passwords.is_empty() {
            None
        } else {
            let key: [u8; 32] = Sha256::digest(bytes).into();
            passwords.get(&key).map(String::as_str)
        };
        self.open_with_password(bytes, password)
    }

    pub fn authenticate(&self, bytes: &[u8], password: &str) -> Result<()> {
        use sha2::{Digest, Sha256};
        if password.contains('\0') || password.len() > 4096 {
            return Err("Password non valida.".into());
        }
        if let Some(mut worker) = worker::Session::with_password(self, bytes, None, Some(password))?
        {
            worker.count()?;
        } else {
            self.open_with_password(bytes, Some(password))?;
        }
        self.1
            .borrow_mut()
            .insert(Sha256::digest(bytes).into(), password.into());
        Ok(())
    }

    pub fn read_access(&self, bytes: &[u8]) -> Option<ReadAccess> {
        use sha2::{Digest, Sha256};
        let cache = self.1.borrow();
        if cache.is_empty() {
            return None;
        }
        let key = Sha256::digest(bytes).into();
        cache.get(&key).map(|p| ReadAccess(key, p.clone()))
    }

    pub fn forget_password(&self, bytes: &[u8]) {
        use sha2::{Digest, Sha256};
        if self.1.borrow().is_empty() {
            return;
        }
        let key: [u8; 32] = Sha256::digest(bytes).into();
        self.1.borrow_mut().remove(&key);
    }

    fn unprotected(doc: &PdfDocument<'_>, bytes: &[u8]) -> bool {
        if !doc
            .permissions()
            .security_handler_revision()
            .is_ok_and(|r| r == PdfSecurityHandlerRevision::Unprotected)
        {
            return false;
        }
        // PDFium conta anche i campi firma ancora vuoti. Per distinguerli
        // controlliamo l’albero originale, senza fidarci del solo aspetto.
        let signatures = doc.signatures();
        signatures.is_empty()
            || (structure::only_blank_signatures(bytes, usize::from(signatures.len()))
                .unwrap_or(false)
                && signatures
                    .as_range()
                    .all(|i| signatures.get(i).is_ok_and(|s| s.bytes().is_empty())))
    }

    fn open_for_edit<'a>(&'a self, bytes: &'a [u8]) -> Result<PdfDocument<'a>> {
        let doc = self.open(bytes)?;
        if !Self::unprotected(&doc, bytes) {
            return Err("Documento firmato o protetto. Salvataggio non supportato.".into());
        }
        Ok(doc)
    }

    // Use this only to inspect a page before writing with the structural
    // editor. The checked index excludes temporary aliases. PDFium writers
    // must keep using editable() to distinguish embedded font subsets.
    fn structural_source<'a>(&'a self, bytes: &'a [u8]) -> Result<PdfDocument<'a>> {
        if pdf_depth::append::indexed(bytes) {
            self.open_for_edit(bytes)
        } else {
            self.editable(bytes)
        }
    }

    fn editable<'a>(&'a self, bytes: &'a [u8]) -> Result<PdfDocument<'a>> {
        let doc = self.open_for_edit(bytes)?;
        if let Some(prepared) = font_resources::prepare(bytes)? {
            drop(doc);
            pdf_depth::before_pdfium(&prepared)?;
            Ok(self.0.load_pdf_from_byte_vec(prepared, None)?)
        } else {
            Ok(doc)
        }
    }

    pub fn allows_replacement(&self, bytes: &[u8]) -> Result<bool> {
        let doc = self.open(bytes)?;
        Ok(Self::unprotected(&doc, bytes))
    }

    /// Prepare a new document in one isolated session. A supplied password
    /// stays scoped to these bytes and is attached only after UI acceptance.
    pub fn opening_preview(
        &self,
        bytes: &[u8],
        cancel: &std::sync::atomic::AtomicBool,
        password: &str,
    ) -> Result<(Preview, Option<ReadAccess>)> {
        self.first_preview(bytes, cancel, password, None)
    }

    pub fn opening_reader(
        &self,
        bytes: &Snapshot,
        cancel: &std::sync::atomic::AtomicBool,
        password: &str,
        reader: &worker::PageReader,
    ) -> Result<(Preview, Option<ReadAccess>)> {
        self.first_preview(bytes, cancel, password, Some((bytes, reader)))
    }

    fn first_preview(
        &self,
        bytes: &[u8],
        cancel: &std::sync::atomic::AtomicBool,
        password: &str,
        reuse: Option<(&Snapshot, &worker::PageReader)>,
    ) -> Result<(Preview, Option<ReadAccess>)> {
        use sha2::{Digest, Sha256};
        if password.contains('\0') || password.len() > 4096 {
            return Err("Password non valida.".into());
        }
        let check = || -> Result<()> {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err("Interrotto.".into());
            }
            Ok(())
        };
        check()?;
        let supplied = (!password.is_empty()).then_some(password);
        let mut p = if let Some(mut worker) =
            worker::Session::with_password(self, bytes, Some(cancel), supplied)?
        {
            if let Some((snapshot, reader)) = reuse {
                if bytes.len() >= 16 << 20
                    && supplied.is_none()
                    && self.1.borrow().is_empty()
                    && worker.prepare()?
                {
                    check()?;
                    reader.prepare_edits(snapshot);
                }
            }
            let first = worker.preview(0, false)?.0;
            check()?;
            if supplied.is_none()
                && self.1.borrow().is_empty()
                && !first.encrypted
                && first.pages > 1
            {
                if let Some((snapshot, reader)) = reuse {
                    reader.park(snapshot, worker);
                }
            }
            first
        } else {
            let doc = self.open_with_password(bytes, supplied)?;
            Self::preview_page(&doc, bytes, 0)?
        };
        check()?;
        if p.inspection.is_none() {
            p.inspection = Some(self.inspect_page(bytes, 0, &p));
        }
        if let Some((snapshot, _)) = reuse {
            p.prepared.bind(snapshot, 0);
        }
        check()?;
        let access = supplied.map(|pass| ReadAccess(Sha256::digest(bytes).into(), pass.to_owned()));
        Ok((p, access))
    }

    pub fn preview(&self, bytes: &[u8], page: i32) -> Result<Preview> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return Ok(worker.preview(page, false)?.0);
        }
        let doc = self.open(bytes)?;
        Self::preview_page(&doc, bytes, page)
    }

    /// A restored or newly created tab can be read outside the navigation
    /// pool. Bind its optional selection index to the same immutable bytes.
    pub fn preview_snapshot(&self, bytes: &Snapshot, page: i32) -> Result<Preview> {
        let mut p = self.preview(bytes, page)?;
        p.prepared.bind(bytes, page);
        Ok(p)
    }

    /// Navigation can cross the end after a page deletion or Undo. Resolve
    /// the index and render against one opened PDF, without a second parse.
    pub fn navigation_preview(&self, bytes: &[u8], requested: i32) -> Result<(Preview, i32)> {
        if let Some(mut worker) = worker::Session::start(self, bytes, None)? {
            return worker.preview(requested, true);
        }
        let doc = self.open(bytes)?;
        let page = requested.min(doc.pages().len() - 1).max(0);
        Ok((Self::preview_page(&doc, bytes, page)?, page))
    }

    fn preview_page(doc: &PdfDocument<'_>, bytes: &[u8], page: i32) -> Result<Preview> {
        Self::preview_indexed(doc, &pdf_index::Inspection::new(bytes), page, false)
    }

    fn page_dimensions(p: &PdfPage<'_>) -> Result<([f32; 2], u8)> {
        let points = [p.width().value, p.height().value];
        if !points.iter().all(|v| v.is_finite() && *v > 0.) {
            return Err("Dimensioni di pagina non valide.".into());
        }
        // PDFium espone dimensioni già ruotate ma gli oggetti restano nelle
        // coordinate della pagina. La conversione avviene solo sul foglio.
        let rotation = match p.rotation()? {
            PdfPageRenderRotation::None => 0,
            PdfPageRenderRotation::Degrees90 => 1,
            PdfPageRenderRotation::Degrees180 => 2,
            PdfPageRenderRotation::Degrees270 => 3,
        };
        Ok((points, rotation))
    }

    fn preview_indexed(
        doc: &PdfDocument<'_>,
        source_index: &pdf_index::Inspection<'_>,
        page: i32,
        transfer: bool,
    ) -> Result<Preview> {
        let bytes = source_index.bytes();
        let pages = doc.pages().len();
        if !(0..pages).contains(&page) {
            return Err("Pagina assente.".into());
        }
        let p = doc.pages().get(page)?;
        let (points, rotation) = Self::page_dimensions(&p)?;
        let area = visible_box(&p);
        let origin = area.map_or([0., 0.], |[x, y, _, _]| [x, y]);
        let protected = !Self::unprotected(doc, bytes);
        let read_only = protected || area.is_none();
        let mut items = Vec::new();
        let mut photo_frames = std::collections::BTreeMap::new();
        let mut rotated_text = std::collections::BTreeMap::new();
        if !read_only {
            // PdfPageTextObject::text loads and closes an entire text page
            // for every object. Share one read-only text page until this loop
            // ends, and skip it altogether for image-only scans.
            let page_text = std::cell::OnceCell::new();
            let spacing = text_stream::Spacing::default();
            let check_spaces = std::cell::OnceCell::new();
            for (index, o) in p.objects().iter().enumerate() {
                let quad = o.bounds()?;
                let r = quad.to_rect();
                let form = photo_form(&o);
                let mut bounds = [
                    r.left().value,
                    r.bottom().value,
                    r.right().value,
                    r.top().value,
                ];
                let mut font = o
                    .as_text_object()
                    .map(|t| (t.font().name(), operations::effective_font_size(t)));
                let kind = match o.object_type() {
                    ty if ty == PdfPageObjectType::Image || form => match photo_bounds(&o) {
                        Ok(visible) => {
                            bounds = visible;
                            if let Some(q) = rotation::photo_frame(&o, visible) {
                                photo_frames.insert(index, q);
                            }
                            Kind::Image
                        }
                        Err(_) => Kind::Other,
                    },
                    PdfPageObjectType::Text => {
                        let text = o.as_text_object().unwrap();
                        // Invisible search layers are selectable via PDF text
                        // extraction, but must not be edited as painted text.
                        if text.is_visible() {
                            if let Some(q) = TextQuad::rotated(&quad) {
                                rotated_text.insert(index, q);
                            }
                            Kind::Text(
                                page_text
                                    .get_or_init(|| p.text().ok())
                                    .as_ref()
                                    .map(|source| {
                                        let observed = source.for_object(text);
                                        if observed.ends_with(' ')
                                            || observed.contains(' ')
                                                && *check_spaces.get_or_init(|| {
                                                    text_stream::Spacing::possible(&source.chars())
                                                })
                                        {
                                            spacing.restore_from(
                                                source_index,
                                                page,
                                                &p,
                                                index,
                                                observed,
                                            )
                                        } else {
                                            observed
                                        }
                                    })
                                    .unwrap_or_default(),
                            )
                        } else {
                            Kind::Other
                        }
                    }
                    PdfPageObjectType::XObjectForm => {
                        if let Some(b) = page_text
                            .get_or_init(|| p.text().ok())
                            .as_ref()
                            .and_then(|t| form_text::read(&o, t))
                        {
                            font = Some((b.name, b.size));
                            Kind::Text(b.text)
                        } else {
                            Kind::Other
                        }
                    }
                    PdfPageObjectType::Path => Kind::Path,
                    _ => Kind::Other,
                };
                items.push(Item {
                    kind,
                    photo_form: form,
                    photo_clipped: o.as_image_object().is_some()
                        && o.get_clip_path().is_some_and(|p| !p.is_empty()),
                    font,
                    bounds,
                });
            }
        }
        // The form editor needs the raw dictionaries, but only Widget
        // annotations can be fields. Ink signatures share the same selection UI.
        // Avoid parsing every byte of a many-page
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
                                | PdfPageAnnotationType::Ink
                                | PdfPageAnnotationType::XfaWidget
                                | PdfPageAnnotationType::Unknown
                        )
                    })
                }));
        // Only a cross-page drop onto an empty sheet can use the interactive
        // image layer for the first frame. Both full background checks run
        // independently. Same-page verification always uses display_bitmap.
        let drag_layers = if transfer
            && !read_only
            && annotations.is_empty()
            && matches!(
                items.as_slice(),
                [Item {
                    kind: Kind::Image,
                    ..
                }]
            )
            && doc
                .permissions()
                .can_extract_text_and_graphics()
                .unwrap_or(false)
        {
            DragLayers::render(doc, page, vec![0]).ok()
        } else {
            None
        };
        let (size, rgba) = match &drag_layers {
            Some(layers) => (layers.size, layers.composite()),
            None => Self::display_bitmap(&p).map_err(|e| Incident::Preview.classify(e))?,
        };
        let graphics = if read_only {
            Vec::new()
        } else {
            graphic_detect::detect(&p, &items).unwrap_or_default()
        };
        Ok(Preview {
            drag_layers,
            prepared: Prepared::default(),
            inspection: None,
            photo_frames,
            rotated_text,
            origin,
            graphics,
            may_have_fields,
            size,
            rgba,
            rotation,
            points,
            pages,
            items,
            read_only,
            pages_editable: !protected,
            // The bindings report newer AES security revisions as unknown.
            encrypted: protected
                && !doc
                    .permissions()
                    .security_handler_revision()
                    .is_ok_and(|r| r == PdfSecurityHandlerRevision::Unprotected),
        })
    }

    fn display_bitmap(p: &PdfPage<'_>) -> Result<([usize; 2], Vec<u8>)> {
        let image = pdf_pixels::render(p, 1654, 2048, true)?;
        Ok((
            [image.width() as usize, image.height() as usize],
            image.into_raw(),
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
        ) && !photo_form(&object)
            && form_text::block(&source, &object).is_none()
        {
            return Err("Tipo di oggetto non supportato.".into());
        }
        Ok(Selection {
            snapshot: snapshot.clone(),
            page,
            indices: vec![index],
            grouped: false,
            original_pixels: None,
        })
    }

    pub fn replace_text(&self, bytes: &[u8], page: i32, from: &str, to: &str) -> Result<Snapshot> {
        if page < 0 || from.is_empty() || to.is_empty() || to.contains(['\n', '\r', '\0']) {
            return Err("Pagina o testo non valido per la sostituzione su una riga.".into());
        }
        let doc = self.structural_source(bytes)?;
        let target = doc.pages().get(page)?;
        let spacing = text_stream::Spacing::default();
        let mut matches = target.objects().iter().enumerate().filter(|(index, o)| {
            o.as_text_object().is_some_and(|text| {
                spacing.restore(bytes, page, &target, *index, text.text()) == from
            }) || form_text::block(&target, o).is_some_and(|b| b.text == from)
        });
        let (index, object) = matches
            .next()
            .ok_or("Testo non trovato come singolo oggetto.")?;
        if matches.next().is_some() {
            return Err("Esistono più oggetti con lo stesso testo.".into());
        }
        if let Some(b) = form_text::block(&target, &object) {
            return self.edit_text_form(bytes, page, index, to, b.style());
        }
        let text = object.as_text_object().ok_or("Oggetto non testuale.")?;
        if text.font().is_embedded()? && to.chars().any(|c| !c.is_ascii() || !from.contains(c)) {
            return Err(
                "Caratteri non verificabili nel font incorporato. Modifica scartata.".into(),
            );
        }
        // Anche la sostituzione per stringa usa la modifica puntuale verificata.
        // La riscrittura di tutta la pagina può perdere maschere e colori ICC.
        self.edit_line(bytes, page, index, to, self.style_at(bytes, page, index)?)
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
            let quad = object.bounds()?;
            let raw = quad.to_rect();
            if raw.does_overlap(&area) {
                match object.object_type() {
                    PdfPageObjectType::Image => indices.push(index),
                    PdfPageObjectType::Text => {
                        if TextQuad::rotated(&quad).is_none_or(|q| q.intersects(rect)) {
                            indices.push(index);
                        }
                    }
                    PdfPageObjectType::Path => {
                        // L'intersezione fra rettangoli non prova che il tratto
                        // passi di qui. Il riquadro deve racchiuderlo intero.
                        let [l, b, r, t] = graphic_detect::curve_bounds(&object).unwrap_or([
                            raw.left().value,
                            raw.bottom().value,
                            raw.right().value,
                            raw.top().value,
                        ]);
                        if l >= left && b >= bottom && r <= right && t <= top {
                            indices.push(index);
                        }
                    }
                    PdfPageObjectType::XObjectForm
                        if form_text::block(&source, &object).is_some() =>
                    {
                        indices.push(index)
                    }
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
            original_pixels: None,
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
        if std::ptr::eq(bytes, selection.snapshot.as_ref())
            && offset.x.is_finite()
            && offset.y.is_finite()
            && !selection.indices.is_empty()
            && selection.indices.windows(2).all(|p| p[0] < p[1])
        {
            if let Some(data) = self.paste_local(bytes, page, selection, offset)? {
                return Ok(data);
            }
        }
        let mut copy = crate::pdf_index::load(&selection.snapshot)?;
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
            pdf_depth::before_pdfium(&prepared)?;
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
#[derive(Clone)]
pub struct History {
    current: Snapshot,
    undo: Vec<HistoryStep>,
    redo: Vec<HistoryStep>,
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
        self.push(next, false)
    }

    pub fn apply_move(&mut self, next: Snapshot, saved: &Snapshot) {
        // A page patch appends a small revision to the untouched savepoint.
        // Charging the full original here would evict it on the next large
        // rewrite (e.g. photo move, resize, then rotate). Navigation restores
        // the saved Arc after reconstructing the exact original bytes.
        let compact = !Arc::ptr_eq(&self.current, saved)
            || pdf_depth::append::extension(&self.current, &next)
            || (saved.len() >= 16 << 20 && next.len() > saved.len() && next.starts_with(saved));
        self.push(next, compact)
    }

    fn push(&mut self, next: Snapshot, compact: bool) {
        if Arc::ptr_eq(&next, &self.current) {
            return;
        }
        let previous = std::mem::replace(&mut self.current, next);
        self.undo.push(if compact {
            HistoryStep::between(previous, &self.current)
        } else {
            HistoryStep::Whole(previous)
        });
        self.redo.clear();
        self.trim(256 * 1024 * 1024, 64);
    }

    // Always retain one undo, even if a single PDF is larger than the budget.
    fn trim(&mut self, budget: usize, steps: usize) {
        let mut bytes = 0usize;
        let mut keep = 0;
        for version in self.undo.iter().rev().take(steps) {
            bytes = bytes.saturating_add(version.cost());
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
        self.redo.push(previous.swap(&mut self.current));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(next.swap(&mut self.current));
        true
    }

    /// Saving between two moves can turn a reconstructed revision into
    /// the clean savepoint. Reuse its exact allocation for the dirty flag.
    pub fn navigate(&mut self, undo: bool, saved: &Snapshot) -> bool {
        let changed = if undo { self.undo() } else { self.redo() };
        if changed && !Arc::ptr_eq(&self.current, saved) && self.current == *saved {
            self.current = saved.clone();
        }
        changed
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

enum PhotoChange {
    Move { from: [f32; 4], to: [f32; 4] },
    Edit { matrix: [f32; 6], pixels: [u32; 2] },
}

impl Engine {
    /// Confronta solo copie temporanee, senza rigenerare o salvare i contenuti
    /// PDFium. I campi e le annotazioni devono rimanere visibili in entrambe
    /// le prove, anche dove l'immagine copre il foglio.
    #[cfg(test)]
    fn verify_image_appearance(
        &self,
        before: &[u8],
        after: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<()> {
        if !operations::inside(from) || !operations::inside(to) {
            return Err("Posizione non valida.".into());
        }
        self.verify_photo_change(before, after, sel, PhotoChange::Move { from, to })
    }

    fn verify_photo_change(
        &self,
        before: &[u8],
        after: &[u8],
        sel: &Selection,
        change: PhotoChange,
    ) -> Result<()> {
        if !std::ptr::eq(before, sel.snapshot.as_ref()) && before != sel.snapshot.as_ref() {
            return Err("Selezione immagine o posizione non valida.".into());
        }
        let original = self.open(before)?;
        let mut source = original.pages().get(sel.page)?;
        self.verify_photo_pages(
            &mut source,
            original.pages().len(),
            after,
            sel,
            change,
            None,
        )
    }

    fn verify_photo_pages(
        &self,
        source: &mut PdfPage<'_>,
        count: i32,
        after: &[u8],
        sel: &Selection,
        change: PhotoChange,
        background: Option<image::RgbaImage>,
    ) -> Result<()> {
        let &[index] = sel.indices() else {
            return Err("Seleziona una sola immagine.".into());
        };
        let candidate = self.open(after)?;
        let mut result = candidate.pages().get(sel.page)?;
        if count < 1
            || count != candidate.pages().len()
            || source.width() != result.width()
            || source.height() != result.height()
            || source.rotation()? != result.rotation()?
            || source.objects().len() != result.objects().len()
        {
            return Err("La struttura della pagina è cambiata. Modifica annullata.".into());
        }
        if let PhotoChange::Move { from, to } = change {
            if !operations::inside(from) || !operations::inside(to) {
                return Err("Posizione non valida.".into());
            }
            Self::verify_page_geometry(source, &result, sel, from, to)?;
        }
        source.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        result.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let mut photo = source.objects().get(index)?;
        let mut saved = result.objects().get(index)?;
        let pixels = match change {
            // The reader already decoded the source image for its size.
            // Still inspect the serialized image independently below.
            PhotoChange::Move { .. } => match sel.original_pixels {
                Some(size) => size,
                None => photo_size(&photo)?,
            },
            PhotoChange::Edit { pixels, .. } => pixels,
        };
        if photo.object_type() != saved.object_type()
            || !photo.is_active()?
            || !saved.is_active()?
            || pixels != photo_size(&saved)?
        {
            return Err("Immagine non riconoscibile. Modifica annullata.".into());
        }

        // Stessa risoluzione della pagina nell'editor. Non mascherare i due
        // riquadri: anche una variazione sotto la foto deve bloccare la modifica.
        let render = |page: &PdfPage<'_>| -> Result<_> {
            let image = pdf_pixels::render(page, 1654, 2048, true)?;
            Ok((image.width(), image.height(), image.into_raw()))
        };
        let before = if let Some(b) = background {
            (b.width(), b.height(), b.into_raw())
        } else {
            photo.set_inactive()?;
            let frame = render(source)?;
            photo.set_active()?;
            frame
        };
        saved.set_inactive()?;
        if before != render(&result)? {
            return Err(Incident::GraphicBackdrop.classify(
                "La modifica altererebbe la pagina o i campi del modulo. Operazione annullata.",
            ));
        }

        // Trasforma solo la foto in memoria nella pagina originale. Verifica
        // prima la destinazione richiesta, poi allinea gli ultimi decimali alla
        // matrice serializzata. Un bordo a cavallo di un pixel può altrimenti
        // cambiare di un pixel intero per un arrotondamento inferiore a 0,01 pt.
        drop(before);
        saved.set_active()?;
        let (from, to) = match change {
            PhotoChange::Move { from, to } => (from, to),
            PhotoChange::Edit { matrix, .. } => {
                return photo_object::verify_edit(&photo, &saved, matrix)
            }
        };
        let sx = (to[2] - to[0]) / (from[2] - from[0]);
        let sy = (to[3] - to[1]) / (from[3] - from[1]);
        let movement = PdfMatrix::new(sx, 0., 0., sy, to[0] - sx * from[0], to[1] - sy * from[1]);
        let source_clip = clip_paths(&photo, PdfMatrix::IDENTITY)?;
        let result_clip = clip_paths(&saved, PdfMatrix::IDENTITY)?;
        if !clip_matches(&source_clip, &result_clip, movement) {
            return Err("Il ritaglio esterno della foto è cambiato. Modifica annullata.".into());
        }
        if photo_form(&photo) {
            let old = photo_child(&photo)?;
            let new = photo_child(&saved)?;
            if old.matrix()? != new.matrix()?
                || !old.is_active()?
                || !new.is_active()?
                || !clip_matches(
                    &clip_paths(&old, photo.matrix()?)?,
                    &clip_paths(&new, saved.matrix()?)?,
                    movement,
                )
            {
                return Err(
                    "La foto o il suo ritaglio interno sono cambiati. Modifica annullata.".into(),
                );
            }
        }
        photo.apply_matrix(movement)?;
        let components = |m: PdfMatrix| [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()];
        let expected = components(photo.matrix()?);
        let actual = saved.matrix()?;
        let values = components(actual);
        if !expected
            .iter()
            .zip(values)
            .all(|(a, b)| (a - b).abs() <= 0.01)
        {
            return Err(Incident::GraphicGeometry.classify(
                "La posizione o le dimensioni della foto non corrispondono. Modifica annullata.",
            ));
        }
        if expected != values {
            photo.reset_matrix(actual)?;
        }
        // FPDFPageObj_Transform può lasciare la maschera esterna nella
        // posizione iniziale. Il rendering in memoria in quel caso non è
        // il riferimento corretto. Abbiamo già confrontato l'intera pagina
        // a foto nascosta, le matrici e ogni segmento nelle coordinate finali.
        // Controlliamo anche che il raster sia esattamente lo stesso.
        if !clip_matches(
            &clip_paths(&photo, PdfMatrix::IDENTITY)?,
            &result_clip,
            PdfMatrix::IDENTITY,
        ) {
            let digest = |obj: &PdfPageObject<'_>| -> Result<_> {
                use sha2::{Digest, Sha256};
                let child;
                let image = if let Some(image) = obj.as_image_object() {
                    image
                } else {
                    child = photo_child(obj)?;
                    child.as_image_object().ok_or("Foto non disponibile.")?
                };
                pdf_pixels::checked(image.width()?, image.height()?)?;
                let bytes = image.get_raw_image_data()?;
                if bytes.is_empty() {
                    return Err("Impossibile verificare il contenuto della foto.".into());
                }
                Ok(Sha256::digest(bytes))
            };
            if digest(&photo)? != digest(&saved)? {
                return Err("Il contenuto della foto è cambiato. Modifica annullata.".into());
            }
            return Ok(());
        }
        let (w, h, reference) = render(source)?;
        let matches = |size: [usize; 2], pixels: &[u8]| {
            size == [w as usize, h as usize]
                && reference.len() == pixels.len()
                && (reference == pixels
                    || reference
                        .iter()
                        .zip(pixels)
                        .all(|(a, b)| a.abs_diff(*b) <= 1))
        };
        let same = match worker::staged_pixels(self, after, sel.page, matches)? {
            Some(same) => same,
            None => {
                let (size, rgba) = Self::display_bitmap(&result)?;
                matches(size, &rgba)
            }
        };
        if !same {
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

    fn black_widget(e: &Engine, data: &[u8], id: lopdf::ObjectId) -> Result<Snapshot> {
        let mut d = lopdf::Document::load_mem(data)?;
        let appearance = d
            .get_dictionary(id)?
            .get(b"AP")?
            .as_dict()?
            .get(b"N")?
            .as_reference()?;
        d.get_object_mut(appearance)?
            .as_stream_mut()?
            .set_plain_content(b"q 0 g 0 0 144 25 re f Q".to_vec());
        e.write_structured(d, 1)
    }

    // Una foto dietro a un campo compilato. Il tracciato esterno include
    // un segmento curvo. Il Form ne aggiunge uno rettangolare locale.
    fn clipped(e: &Engine, kind: &str, shift: &str, control: u8, fill: u8) -> Result<Snapshot> {
        use lopdf::{dictionary, Document, Stream};
        let mut pdf = Document::load_mem(&with_field(e)?)?;
        let page = structure::page_id(&pdf, 0)?;
        let raster = pdf.add_object(Stream::new(
            dictionary! {
                "Type"=>"XObject", "Subtype"=>"Image", "Width"=>16, "Height"=>8,
                "BitsPerComponent"=>8,"ColorSpace"=>"DeviceRGB"
            },
            vec![fill; 16 * 8 * 3],
        ));
        let (target, call) = if kind == "direct" {
            (raster, "160 0 0 80 20 100 cm /Photo Do")
        } else {
            let other = if kind == "mixed" {
                "1 g 40 115 20 18 re f"
            } else {
                ""
            };
            let form = pdf.add_object(Stream::new(
                dictionary! {
                    "Type"=>"XObject","Subtype"=>"Form",
                    "BBox"=>vec![0.into(),0.into(),300.into(),300.into()],
                    "Resources"=>dictionary!{"XObject"=>dictionary!{"Img"=>raster}}
                },
                format!("q 30 110 130 60 re W n {other} 160 0 0 80 20 100 cm /Img Do Q")
                    .into_bytes(),
            ));
            (form, "/Photo Do")
        };
        let draw = format!("q {shift} q 60 120 m {control} 128 80 124 90 120 c 190 120 l 190 154 l 60 154 l h W n q {call} Q Q Q");
        let contents = pdf.add_object(Stream::new(lopdf::Dictionary::new(), draw.into_bytes()));
        let dict = pdf.get_dictionary_mut(page)?;
        dict.set("Contents", contents);
        dict.set(
            "Resources",
            dictionary! {"XObject"=>dictionary!{"Photo"=>target}},
        );
        e.write_structured(pdf, 1)
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_clip_bounds_distinguish_direct_form_and_mixed_objects() -> Result<()> {
        let e = engine()?;
        for kind in ["direct", "form", "mixed"] {
            let bytes = clipped(&e, kind, "", 70, 138)?;
            let doc = e.open(&bytes)?;
            let page = doc.pages().get(0)?;
            let obj = page.objects().get(0)?;
            let preview = e.preview(&bytes, 0)?;
            let item = &preview.items[0];
            assert_eq!(item.photo_form, kind == "form");
            if kind == "mixed" {
                assert!(matches!(item.kind, Kind::Other));
                assert!(photo_size(&obj).is_err());
                assert!(e.select_item(&bytes, 0, 0).is_err());
            } else {
                assert!(matches!(item.kind, Kind::Image));
                assert_eq!(photo_size(&obj)?, [16, 8]);
                assert_eq!(
                    item.bounds,
                    [60., 120., if kind == "form" { 160. } else { 180. }, 154.]
                );
                assert_eq!(e.select_item(&bytes, 0, 0)?.indices(), [0]);
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_clip_verifies_curves_raster_and_fields_after_movement() -> Result<()> {
        let e = engine()?;
        for kind in ["direct", "form"] {
            let before = clipped(&e, kind, "", 70, 138)?;
            let sel = e.select_item(&before, 0, 0)?;
            let from = e.preview(&before, 0)?.items[0].bounds;
            let to = [from[0] + 22., from[1] + 35., from[2] + 22., from[3] + 35.];
            let matrix = "1 0 0 1 22 35 cm";
            let after = clipped(&e, kind, matrix, 70, 138)?;
            assert_eq!(e.preview(&after, 0)?.items[0].bounds, to);
            e.verify_image_appearance(&before, &after, &sel, from, to)?;
            let wrong_shape = clipped(&e, kind, matrix, 75, 138)?;
            assert_eq!(e.preview(&wrong_shape, 0)?.items[0].bounds, to);
            assert!(e
                .verify_image_appearance(&before, &wrong_shape, &sel, from, to)
                .is_err());
            let wrong_image = clipped(&e, kind, matrix, 70, 0)?;
            assert!(e
                .verify_image_appearance(&before, &wrong_image, &sel, from, to)
                .is_err());
            let black = black_widget(&e, &after, e.fields(&after, 0)?[0].id)?;
            let err = e
                .verify_image_appearance(&before, &black, &sel, from, to)
                .unwrap_err();
            assert!(err.to_string().contains("campi del modulo"), "{err}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn edit_a_framed_photo_preserves_form_fields_and_rejects_black_widgets() -> Result<()> {
        let e = engine()?;
        for kind in ["direct", "form"] {
            let bytes = clipped(&e, kind, "", 70, 138)?;
            let sel = e.select_item(&bytes, 0, 0)?;
            let mut editor = photo::Editor::new(e.photo_image(&sel)?)?;
            editor.erase_stroke(&[[7., 5.]], 2., 0.6)?;
            let next = e.replace_photo(&bytes, &sel, &editor)?;
            let fields = e.fields(&next, 0)?;
            assert_eq!(fields.len(), 1);
            let black = black_widget(&e, &next, fields[0].id)?;
            let err = e
                .verify_photo_change(
                    &bytes,
                    &black,
                    &sel,
                    PhotoChange::Edit {
                        matrix: [160., 0., 0., 80., 20., 100.],
                        pixels: editor.pixels(),
                    },
                )
                .unwrap_err();
            assert!(err.to_string().contains("campi del modulo"), "{err}");
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn prepared_photo_size_belongs_only_to_its_original_selection() -> Result<()> {
        let engine = engine()?;
        let src = engine.add_image(&engine.blank()?, 0, FROM, &image())?;
        let doc = engine.open(&src)?;
        let mut preview = Engine::preview_page(&doc, &src, 0)?;
        preview.inspection = Some(engine.inspect_page(&src, 0, &preview));
        let mut hints = Prepared::read(&doc, 0, &preview);
        assert!(hints.valid(&preview));
        hints.bind(&src, 0);
        let mut selection = hints.selection(&src, 0, &[0]).expect("prepared image");
        assert_eq!(selection.original_pixels, Some([160, 80]));
        assert!(hints.selection(&src, 1, &[0]).is_none());
        assert!(hints.selection(&src, 0, &[1]).is_none());
        let next = engine.transform(&src, &selection, FROM, TO)?;
        assert!(hints.selection(&next, 0, &[0]).is_none());
        let fresh = engine.select_item(&next, 0, 0)?;
        assert_eq!(fresh.original_pixels, None);
        assert_eq!(engine.selected_image_pixels(&fresh)?, [160, 80]);
        // A bad hint must fail the independent check of the moved object.
        selection.original_pixels = Some([80, 160]);
        assert!(engine
            .verify_image_appearance(&src, &next, &selection, FROM, TO)
            .is_err());
        Ok(())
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
        let black = black_widget(&e, &after, field.id)?;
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
