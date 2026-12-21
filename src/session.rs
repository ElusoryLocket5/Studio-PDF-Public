//! Private, durable handoff of the in-memory session to an approved updater.
//! No original PDF is overwritten and no document password is serialized.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use studio_pdf::fonts;

const MAX_MANIFEST: u64 = 8 * 1024 * 1024;
const MAX_PDF: u64 = 512 * 1024 * 1024;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DOCUMENTS: usize = 128;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedStyle {
    font: String,
    system: bool,
    size: f32,
    rgb: [u8; 3],
}
impl SavedStyle {
    pub(super) fn capture(style: TextStylePdf) -> Self {
        Self {
            font: match style.face {
                Typeface::System(id) => fonts::installed()
                    .get(id as usize)
                    .map(|font| font.postscript.clone())
                    .unwrap_or_default(),
                other => other.label().into(),
            },
            system: matches!(style.face, Typeface::System(_)),
            size: style.size,
            rgb: style.rgb,
        }
    }
    fn system_face<'a>(
        &self,
        mut catalog: impl Iterator<Item = (u32, &'a str, &'a str)> + Clone,
    ) -> Result<Typeface> {
        catalog.clone().find(|(_, postscript, _)| *postscript == self.font)
            .or_else(|| catalog.find(|(_, _, label)| *label == self.font))
            .map(|(id, _, _)| Typeface::System(id))
            .ok_or_else(|| "Il carattere della bozza non è disponibile. La sessione conservata non è stata eliminata.".into())
    }

    pub(super) fn restore(&self) -> Result<TextStylePdf> {
        if self.font.is_empty()
            || self.font.len() > 1024
            || !self.size.is_finite()
            || self.size <= 0.
            || self.size > 100_000.
        {
            return Err("Carattere della sessione non valido.".into());
        }
        let face = if self.system {
            // Helvetica and Courier can be both real installed fonts and
            // built-in PDF aliases. Old schema-1 sessions used the UI label.
            self.system_face(
                fonts::installed()
                    .iter()
                    .map(|f| (f.id, f.postscript.as_str(), f.label.as_str())),
            )?
        } else {
            Typeface::from_name(&self.font)
        };
        Ok(TextStylePdf {
            face,
            size: self.size,
            rgb: self.rgb,
        })
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub(super) enum SavedAt {
    Existing(usize),
    New([f32; 2]),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedEdit {
    pub(super) at: SavedAt,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) fragments: Vec<usize>,
    pub(super) old: String,
    pub(super) new: String,
    pub(super) original_style: SavedStyle,
    pub(super) style: SavedStyle,
    pub(super) marks: [bool; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) highlight_rgb: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) paragraph: Option<studio_pdf::Paragraph>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Blob {
    name: String,
    bytes: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedDocument {
    name: String,
    path: Option<PathBuf>,
    page: i32,
    pages: i32,
    needs_save: bool,
    dirty: bool,
    current: Blob,
    saved: Blob,
    pending_edit: Option<SavedEdit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<(i32, image_edit::ImageEdit)>,
}

fn image_settings(studio: &Studio, doc: &Document) -> Vec<(i32, image_edit::ImageEdit)> {
    let mut items = studio
        .ui
        .image_editors
        .range((doc.id, 0, 0)..=(doc.id, i32::MAX, usize::MAX))
        .map(|((_, page, index), e)| ((*page, *index), e))
        .collect::<std::collections::BTreeMap<_, _>>();
    if let Some(e) = studio
        .ui
        .image_edit
        .as_ref()
        .filter(|_| studio.current().id == doc.id)
    {
        items.insert((doc.page, e.object), e);
    }
    items
        .into_iter()
        .filter(|(_, e)| e.valid_session())
        .map(|((page, _), e)| (page, e.clone()))
        .collect()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SavedSidebar {
    Closed,
    Thumbnails,
    Bookmarks,
}

impl SavedSidebar {
    fn capture(studio: &Studio) -> Self {
        if studio.ui.bookmarks_open {
            Self::Bookmarks
        } else if studio.ui.sidebar {
            Self::Thumbnails
        } else {
            Self::Closed
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    documents: Vec<SavedDocument>,
    active: usize,
    zoom: f32,
    width_fit: bool,
    facing: bool,
    #[serde(default)]
    layout: Option<SavedLayout>,
    angle: u8,
    home: bool,
    empty: bool,
    tab: usize,
    #[serde(default)]
    sidebar: Option<SavedSidebar>,
    modify: bool,
    style: SavedStyle,
    edit: Option<SavedEdit>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    schema: u32,
    generation: String,
    manifest_sha256: String,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedLayout {
    upright: bool,
    spread_left: Option<i32>,
    flow: Option<continuous::Flow>,
}
impl SavedLayout {
    fn capture(studio: &Studio) -> Self {
        studio.current().pending_layout.unwrap_or(Self {
            upright: studio.ui.upright,
            spread_left: studio.ui.facing.then_some(studio.ui.spread.left),
            flow: studio.ui.continuous.flow,
        })
    }

    pub(super) fn restore(self, studio: &mut Studio) {
        studio.ui.upright = self.upright;
        studio.ui.continuous = Default::default();
        studio.start_spread();
        let Some(view) = &studio.view else { return };
        if studio.ui.facing {
            let active = studio.current().page;
            if let Some(left) = self.spread_left.filter(|&left| {
                (0..view.pages - 1).contains(&left) && (active == left || active == left + 1)
            }) {
                studio.ui.spread.left = left;
            }
        } else if let Some(flow) = self.flow {
            // Geometry is optional. Failed previews must never prevent draft recovery.
            let name = match flow {
                continuous::Flow::Vertical => "continuous-vertical",
                continuous::Flow::Horizontal => "continuous-horizontal",
            };
            studio.ui.continuous = continuous::Reader::new(
                &studio.engine,
                &studio.ui.page_cache.reader,
                studio.current().history.current(),
                name,
                self.upright,
            )
            .unwrap_or_default();
        }
    }
}

pub(super) struct Restored {
    manifest: Manifest,
    documents: Vec<Document>,
    view: Option<View>,
    edit: Option<Edit>,
    style: TextStylePdf,
}
impl Restored {
    pub(super) fn apply(self, studio: &mut Studio) {
        studio.ui.image_editors.clear();
        for (doc, record) in self.documents.iter().zip(&self.manifest.documents) {
            for (page, editor) in &record.images {
                if (0..record.pages).contains(page) && editor.valid_session() {
                    studio
                        .ui
                        .image_editors
                        .insert((doc.id, *page, editor.object), editor.clone());
                }
            }
        }
        studio.docs = self.documents;
        studio.active = self.manifest.active;
        studio.view = self.view;
        studio.reset_page();
        studio.edit = self.edit;
        studio.ui.style = self.style;
        studio.ui.home = self.manifest.home || self.manifest.empty;
        studio.ui.empty = self.manifest.empty;
        studio.ui.tab = self.manifest.tab;
        // Older sessions only recorded the category. Match Action::Tab's
        // default for Pagina, but respect an explicit close in newer sessions.
        let sidebar = self.manifest.sidebar.unwrap_or(if self.manifest.tab == 4 {
            SavedSidebar::Thumbnails
        } else {
            SavedSidebar::Closed
        });
        studio.ui.sidebar = sidebar == SavedSidebar::Thumbnails;
        studio.ui.bookmarks_open = sidebar == SavedSidebar::Bookmarks;
        studio.modify = self.manifest.modify;
        studio.zoom = self.manifest.zoom;
        studio.ui.width_fit = self.manifest.width_fit;
        studio.ui.facing = self.manifest.facing;
        studio.ui.angle = self.manifest.angle;
        if studio.current().locked {
            studio.docs[studio.active].pending_layout = self.manifest.layout;
        } else {
            self.manifest.layout.unwrap_or_default().restore(studio);
        }
        studio.error = false;
        studio.status =
            "Sessione ripristinata dopo l’aggiornamento; le modifiche non salvate sono conservate."
                .into();
    }
}

// Keep PDFium and the UI on the main thread. The writer only receives
// immutable Arcs and serializable data, without passwords, handles or views.
struct SnapshotJob {
    manifest: Manifest,
    blobs: Vec<[Snapshot; 2]>,
}
impl SnapshotJob {
    fn capture(studio: &Studio) -> Result<Self> {
        if studio.docs.is_empty()
            || studio.docs.len() > MAX_DOCUMENTS
            || studio.active >= studio.docs.len()
        {
            return Err("Troppi documenti per il recupero automatico.".into());
        }
        let mut blobs = Vec::new();
        let mut documents = Vec::new();
        let mut total = 0u64;
        for (index, doc) in studio.docs.iter().enumerate() {
            let pages = if doc.locked {
                doc.locked_pages
                    .ok_or("Numero di pagine del documento bloccato non disponibile.")?
            } else {
                match &studio.view {
                    Some(v) if index == studio.active => v.pages,
                    _ => studio.engine.page_count(doc.history.current())?,
                }
            };
            if pages < 1 || doc.page < 0 || doc.page >= pages {
                return Err("Pagina della sessione non valida.".into());
            }
            let mut blob = |suffix: &str, bytes: &Snapshot| -> Result<Blob> {
                total = total
                    .checked_add(bytes.len() as u64)
                    .ok_or("Sessione troppo grande.")?;
                if bytes.len() as u64 > MAX_PDF || total > MAX_TOTAL {
                    return Err(
                        "Sessione troppo grande per il ripristino sicuro; installazione sospesa."
                            .into(),
                    );
                }
                let name = format!("document-{index:03}-{suffix}.pdf");
                Ok(Blob {
                    name,
                    bytes: bytes.len() as u64,
                    sha256: String::new(),
                })
            };
            let current = blob("current", doc.history.current())?;
            let saved = blob("saved", &doc.saved)?;
            blobs.push([doc.history.current().clone(), doc.saved.clone()]);
            documents.push(SavedDocument {
                name: doc.name.clone(),
                path: doc.path.clone(),
                page: doc.page,
                pages,
                needs_save: doc.needs_save,
                dirty: doc.dirty(),
                current,
                saved,
                pending_edit: doc.pending_edit.clone(),
                images: image_settings(studio, doc),
            });
        }
        let manifest = Manifest {
            schema: 1,
            documents,
            active: studio.active,
            zoom: studio.zoom,
            width_fit: studio.ui.width_fit,
            facing: studio.ui.facing,
            layout: Some(SavedLayout::capture(studio)),
            angle: studio.ui.angle,
            home: studio.ui.home,
            empty: studio.ui.empty,
            tab: studio.ui.tab,
            sidebar: Some(SavedSidebar::capture(studio)),
            modify: studio.modify,
            style: SavedStyle::capture(studio.ui.style),
            edit: studio
                .edit
                .as_ref()
                .map(|edit| edit.persisted(studio.ui.style))
                .or_else(|| studio.current().pending_edit.clone()),
        };

        manifest.style.restore()?;
        Ok(Self { manifest, blobs })
    }
}

pub(super) struct Store {
    directory: PathBuf,
    _lock: fs::File,
    cached: Option<String>,
    generation: Option<String>,
    pending_adoption: Option<Marker>,
    armed: Option<Marker>,
    adoption_painted: Arc<AtomicBool>,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// Do not use Path::exists or create_dir_all through an unverified ancestor.
// A dangling link is an unsafe entry, not an absent file.
pub(super) fn private_exists(path: &Path) -> Result<bool> {
    use std::path::Component;
    let mut prefix = PathBuf::new();
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Percorso di recupero non valido.".into());
    }
    for part in path.components() {
        prefix.push(part);
        match fs::symlink_metadata(&prefix) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err("Collegamento simbolico nella cartella privata.".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

fn owned_metadata(path: &Path, directory: bool) -> Result<fs::Metadata> {
    if !private_exists(path)? {
        return Err("File privato mancante.".into());
    }
    let metadata = fs::symlink_metadata(path)?;
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err("Il percorso della sessione non è un file/cartella privato regolare.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        unsafe extern "C" {
            fn geteuid() -> u32;
        }
        // SAFETY: geteuid has no arguments or side effects.
        let owner = unsafe { geteuid() };
        if metadata.uid() != owner || (!directory && metadata.nlink() != 1) {
            return Err("Proprietario o collegamenti del file privato non validi.".into());
        }
    }
    Ok(metadata)
}

pub(super) fn private_metadata(path: &Path, directory: bool) -> Result<fs::Metadata> {
    let metadata = owned_metadata(path, directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let expected = if directory { 0o700 } else { 0o600 };
        if metadata.mode() & 0o7777 != expected {
            return Err("Permessi della sessione non sicuri: richiesti cartella 0700 e file 0600 del proprio utente.".into());
        }
    }
    Ok(metadata)
}

fn private_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        #[cfg(target_os = "macos")]
        options.custom_flags(0x20000000); // O_NOFOLLOW_ANY, Darwin.
        #[cfg(target_os = "linux")]
        options.custom_flags(0x20000); // O_NOFOLLOW, Linux.
    }
    options
}

fn verify_opened(file: &fs::File, metadata: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        if opened.ino() != metadata.ino()
            || opened.dev() != metadata.dev()
            || opened.uid() != metadata.uid()
            || opened.mode() != metadata.mode()
            || (opened.is_file() && opened.nlink() != 1)
        {
            return Err("Il file della sessione è cambiato durante l’apertura.".into());
        }
    }
    Ok(())
}

// Migration at startup only. Restrict legacy read/list permissions on owned,
// recognized files. Never trust contents previously writable by other users,
// grant permissions, or chmod a path (it could have been replaced by a link).
pub(super) fn secure_existing(path: &Path, directory: bool) -> Result<()> {
    if !private_exists(path)? {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let metadata = owned_metadata(path, directory)?;
        let expected = if directory { 0o700 } else { 0o600 };
        let mode = metadata.mode() & 0o7777;
        if mode == expected {
            return Ok(());
        }
        if mode & 0o7022 != 0 || mode & expected != expected {
            return Err("Permessi della cartella o del file privato non affidabili.".into());
        }
        let file = private_options().open(path)?;
        verify_opened(&file, &metadata)?;
        file.set_permissions(fs::Permissions::from_mode(expected))?;
        verify_opened(&file, &private_metadata(path, directory)?)?;
    }
    #[cfg(not(unix))]
    private_metadata(path, directory)?;
    Ok(())
}

pub(super) fn create_private_directory(path: &Path) -> Result<()> {
    if private_exists(path)? {
        return secure_existing(path, true);
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    private_metadata(path, true)?;
    Ok(())
}

pub(super) fn open_private(path: &Path, new: bool) -> Result<fs::File> {
    private_metadata(path.parent().ok_or("Percorso non valido.")?, true)?;
    if !new && private_exists(path)? {
        private_metadata(path, false)?;
    }
    let file = private_options()
        .write(true)
        .create_new(new)
        .create(!new)
        .open(path)?;
    verify_opened(&file, &private_metadata(path, false)?)?;
    Ok(file)
}

fn sync_directory(path: &Path) -> Result<()> {
    let metadata = private_metadata(path, true)?;
    let dir = private_options().open(path)?;
    verify_opened(&dir, &metadata)?;
    dir.sync_all()?;
    Ok(())
}

fn private_reader(path: &Path, maximum: u64) -> Result<(fs::File, usize)> {
    private_metadata(path.parent().ok_or("Percorso non valido.")?, true)?;
    let metadata = private_metadata(path, false)?;
    if metadata.len() > maximum {
        return Err("La sessione conservata supera il limite di sicurezza.".into());
    }
    let file = private_options().open(path)?;
    verify_opened(&file, &metadata)?;
    Ok((file, usize::try_from(metadata.len())?))
}

pub(super) fn read_private(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let (mut file, len) = private_reader(path, maximum)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len)?;
    bytes.resize(len, 0);
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err("Dimensione della sessione non valida.".into());
    }
    Ok(bytes)
}

// A clean PDF still has two files in schema 1. Verify the second independently
// using bounded memory, then share the immutable bytes and their PDFium result.
fn verify_duplicate(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Read;
    let (mut file, len) = private_reader(path, data.len() as u64)?;
    let mut buf = vec![0; 65536];
    if len == data.len() {
        for chunk in data.chunks(buf.len()) {
            let buffer = &mut buf[..chunk.len()];
            file.read_exact(buffer)?;
            if buffer != chunk {
                return Err("La copia originale di recupero è danneggiata.".into());
            }
        }
        if file.read(&mut [0])? == 0 {
            return Ok(());
        }
    }
    Err("Dimensione della copia di recupero non valida.".into())
}

pub(super) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = open_private(path, true)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn snapshot_file(name: &str) -> bool {
    name == "manifest.json"
        || name
            .strip_prefix("document-")
            .and_then(|s| s.split_once('-'))
            .is_some_and(|(index, suffix)| {
                index.len() == 3
                    && index.bytes().all(|b| b.is_ascii_digit())
                    && matches!(suffix, "current.pdf" | "saved.pdf")
            })
}

fn valid_generation(name: &str) -> bool {
    name.strip_prefix("checkpoint-").is_some_and(|suffix| {
        let parts: Vec<_> = suffix.split('-').collect();
        parts.len() == 2
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    })
}

pub(super) fn directory() -> Result<PathBuf> {
    if let Some(override_path) = env::var_os("STUDIO_SESSION_DIRECTORY") {
        if env::var_os("STUDIO_SESSION_TEST").as_deref() != Some(std::ffi::OsStr::new("1")) {
            return Err(
                "La cartella di sessione alternativa richiede il profilo di prova isolato.".into(),
            );
        }
        let path = PathBuf::from(override_path);
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err("La cartella della sessione di prova deve essere assoluta.".into());
        }
        // The build machine's workspace must never be embedded in a release.
        #[cfg(debug_assertions)]
        if path.starts_with(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/e2e-080")) {
            return Ok(path);
        }
        let temporary = env::temp_dir();
        if !path.starts_with(&temporary) && !path.starts_with("/private/tmp") {
            return Err("Usa la cartella temporanea del sistema per la sessione di prova.".into());
        }
        return Ok(path);
    }
    #[cfg(target_os = "macos")]
    let path = PathBuf::from(env::var_os("HOME").ok_or("Cartella utente non disponibile.")?)
        .join("Library/Application Support/Studio PDF/Update Session");
    #[cfg(target_os = "windows")]
    let path = PathBuf::from(env::var_os("APPDATA").ok_or("Cartella utente non disponibile.")?)
        .join("Studio PDF/Update Session");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let path = PathBuf::from(env::var_os("HOME").ok_or("Cartella utente non disponibile.")?)
        .join(".config/studio-pdf/update-session");
    Ok(path)
}

impl Store {
    pub(super) fn open(directory: PathBuf) -> Result<Self> {
        create_private_directory(&directory)?;
        let lock_path = directory.join("session.lock");
        secure_existing(&lock_path, false)?;
        let lock = open_private(&lock_path, false)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            unsafe extern "C" {
                fn flock(fd: std::ffi::c_int, operation: std::ffi::c_int) -> std::ffi::c_int;
            }
            // SAFETY: the retained file descriptor is valid; LOCK_EX|LOCK_NB.
            if unsafe { flock(lock.as_raw_fd(), 2 | 4) } != 0 {
                return Err(
                    "La sessione è già utilizzata da un’altra istanza. Aggiornamento sospeso."
                        .into(),
                );
            }
        }
        #[cfg(not(unix))]
        return Err("Ripristino aggiornamenti non disponibile su questa piattaforma.".into());
        #[allow(unreachable_code)]
        let store = Self {
            directory,
            _lock: lock,
            cached: None,
            generation: None,
            pending_adoption: None,
            armed: None,
            adoption_painted: Arc::new(AtomicBool::new(false)),
        };
        for name in ["resume.json", "prepared.json", "interval"] {
            secure_existing(&store.directory.join(name), false)?;
        }
        for name in ["resume.json", "prepared.json"] {
            // An unrelated or corrupt marker must never be used to pick files
            // for migration. Restore still handles its own integrity errors.
            if let Ok(Some(marker)) = store.marker(name) {
                let folder = store.directory.join(marker.generation);
                if private_exists(&folder)? {
                    secure_existing(&folder, true)?;
                    for child in fs::read_dir(&folder)? {
                        let child = child?;
                        if child.file_name().to_str().is_some_and(snapshot_file) {
                            secure_existing(&child.path(), false)?;
                        }
                    }
                }
            }
        }
        // The lock excludes other writers. An interrupted publish may have left
        // a private staging directory or an unreferenced completed generation.
        let _ = store.prune_orphans();
        Ok(store)
    }

    fn prune_orphans(&self) -> Result<()> {
        let resume = self.marker("resume.json")?;
        let prepared = self.marker("prepared.json")?;
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let generation = name.strip_prefix(".pending-").unwrap_or(name);
            if !valid_generation(generation)
                || [resume.as_ref(), prepared.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|m| m.generation == generation)
            {
                continue;
            }
            // Never recurse into an unexpected directory, follow symlinks or
            // remove unrelated files from a user-configured test directory.
            let dir = entry.path();
            if private_metadata(&dir, true).is_err() {
                continue;
            }
            let owned = fs::read_dir(&dir)?.all(|child| {
                let Ok(child) = child else { return false };
                let name = child.file_name();
                let Some(name) = name.to_str() else {
                    return false;
                };
                let recognized = snapshot_file(name);
                recognized && private_metadata(&child.path(), false).is_ok()
            });
            if owned {
                fs::remove_dir_all(dir)?;
            }
        }
        Ok(())
    }

    // Only retire data after the handoff is acknowledged or a save/discard
    // decision has been made. Never remove a different process's resume marker.
    pub(super) fn retire(&mut self) -> Result<()> {
        if self.marker("resume.json")?.is_some() {
            return Err("La sessione di recupero è ancora attiva.".into());
        }
        let generation = self.generation.take();
        self.cached = None;
        // A malformed or unrelated *prepared* marker cannot trigger a restore.
        // Leave it for inspection without trapping the user in a quit loop.
        match self.marker("prepared.json") {
            Err(_) => return Ok(()),
            Ok(Some(prepared))
                if generation
                    .as_ref()
                    .is_none_or(|g| *g == prepared.generation) =>
            {
                fs::remove_file(self.directory.join("prepared.json"))?;
                sync_directory(&self.directory)?;
            }
            _ => {}
        }
        self.prune_orphans()
    }

    fn marker(&self, name: &str) -> Result<Option<Marker>> {
        let path = self.directory.join(name);
        private_metadata(&self.directory, true)?;
        if !private_exists(&path)? {
            return Ok(None);
        }
        let marker: Marker = serde_json::from_slice(&read_private(&path, 4096)?)?;
        if marker.schema != 1
            || !valid_generation(&marker.generation)
            || marker.manifest_sha256.len() != 64
            || !marker
                .manifest_sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit())
        {
            return Err(
                "Indicatore della sessione non valido; dati conservati e aggiornamento sospeso."
                    .into(),
            );
        }
        Ok(Some(marker))
    }

    fn atomic_marker(&self, name: &str, marker: &Marker) -> Result<()> {
        let previous = self.marker(name)?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let temporary = self
            .directory
            .join(format!(".{name}-{}-{stamp}", std::process::id()));
        let mut renamed = false;
        let result = (|| {
            write_private(&temporary, &serde_json::to_vec(marker)?)?;
            fs::rename(&temporary, self.directory.join(name))?;
            renamed = true;
            sync_directory(&self.directory)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
            if renamed {
                // Preserve an older recovery handoff when replacing its marker
                // fails. Without one, never leave a newly armed update behind.
                if let Some(previous) = previous {
                    let rollback = self
                        .directory
                        .join(format!(".rollback-{name}-{}-{stamp}", std::process::id()));
                    let restored = serde_json::to_vec(&previous).ok().is_some_and(|bytes| {
                        write_private(&rollback, &bytes).is_ok()
                            && fs::rename(&rollback, self.directory.join(name)).is_ok()
                    });
                    let _ = fs::remove_file(rollback);
                    if !restored && self.marker(name).ok().flatten().as_ref() == Some(marker) {
                        let _ = fs::remove_file(self.directory.join(name));
                    }
                } else {
                    let _ = fs::remove_file(self.directory.join(name));
                }
                let _ = sync_directory(&self.directory);
            }
        }
        result
    }

    fn fingerprint(studio: &Studio) -> Result<String> {
        // serde_json::json! would panic on a non-UTF-8 path. Keep the last
        // valid snapshot and report the unsupported filename instead.
        if studio
            .docs
            .iter()
            .any(|d| d.path.as_ref().is_some_and(|p| p.to_str().is_none()))
        {
            return Err("Percorso non rappresentabile nella sessione. Usa Salva con nome.".into());
        }
        let docs: Vec<_> = studio.docs.iter().map(|doc| serde_json::json!({
            "id":doc.id,"images":image_settings(studio,doc),"revision":doc.revision,"name":doc.name,"path":doc.path,
            "page":doc.page,"needs_save":doc.needs_save,"dirty":doc.dirty(),
            "current":doc.history.current().as_ptr() as usize,"saved":doc.saved.as_ptr() as usize,"pending_edit":doc.pending_edit,
        })).collect();
        Ok(digest(&serde_json::to_vec(&serde_json::json!({
            "documents":docs,"active":studio.active,"zoom":studio.zoom,"width_fit":studio.ui.width_fit,"facing":studio.ui.facing,"angle":studio.ui.angle,"home":studio.ui.home,
            "empty":studio.ui.empty,"tab":studio.ui.tab,"modify":studio.modify,
            "sidebar":SavedSidebar::capture(studio),
            "layout":SavedLayout::capture(studio),
            "style":SavedStyle::capture(studio.ui.style),"edit":studio.edit.as_ref().map(|edit|edit.persisted(studio.ui.style)),
        }))?))
    }

    /// Readiness writes only a prepared checkpoint. Only the actual approved
    /// updater close arms resume.json, so cancelling a quit cannot activate it.
    pub(super) fn checkpoint(&mut self, studio: &Studio, arm: bool) -> Result<()> {
        if studio.ui.photo_editor.is_some() {
            return Err("Applica o annulla l’editor foto prima di installare l’aggiornamento; la copia fotografica resta aperta.".into());
        }
        if self.pending_adoption.is_some() {
            return Err("Il ripristino della sessione deve completarsi prima di un altro aggiornamento; i dati conservati restano disponibili.".into());
        }
        if studio.ui.dialog.is_some() || studio.ui.settings_open {
            return Err(
                "Completa o annulla il dialogo prima di installare l’aggiornamento.".into(),
            );
        }
        if studio.docs.is_empty()
            || studio.docs.len() > MAX_DOCUMENTS
            || studio.active >= studio.docs.len()
        {
            return Err("Numero di documenti della sessione non valido.".into());
        }
        if let Some(editor) = studio.ui.image_edit.as_ref().filter(|editor| editor.open) {
            let bounds = studio
                .view
                .as_ref()
                .and_then(|view| view.items.get(editor.object))
                .map(|item| item.bounds)
                .ok_or("Impossibile verificare il pannello immagine: chiudilo dopo aver applicato o annullato le misure prima dell’aggiornamento.")?;
            let actual = [bounds[2] - bounds[0], bounds[3] - bounds[1]];
            if editor.draft_points().is_none_or(|points| {
                (points[0] - actual[0]).abs() > 0.001 || (points[1] - actual[1]).abs() > 0.001
            }) {
                return Err("Applica o annulla le misure nel pannello immagine prima di installare l’aggiornamento.".into());
            }
        }
        // A neutral mouse click also leaves its origin in ui.points. Only an
        // in-progress drag or a partly drawn measurement contains unfinished
        // work; selecting a tool or editing text after a click must not block.
        if studio.drag_start.is_some()
            || (studio.ui.draw.starts_with("measure_") && !studio.ui.points.is_empty())
        {
            return Err(
                "Completa o annulla lo strumento attivo prima di installare l’aggiornamento."
                    .into(),
            );
        }
        let old_armed = self.marker("resume.json")?.map(|marker| marker.generation);
        let key = Self::fingerprint(studio)?;
        if !arm && self.cached.as_ref() == Some(&key) {
            return Ok(());
        }
        let job = SnapshotJob::capture(studio)?;
        self.publish(job, key, arm, old_armed)
    }

    fn publish(
        &mut self,
        job: SnapshotJob,
        key: String,
        arm: bool,
        old_armed: Option<String>,
    ) -> Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        // Detect an unusable marker *before* allocating another potentially
        // large generation on each retry.
        self.marker("prepared.json")?;
        self.marker("resume.json")?;
        let generation = format!("checkpoint-{}-{stamp}", std::process::id());
        let staging = self.directory.join(format!(".pending-{generation}"));
        let destination = self.directory.join(&generation);
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&staging)?;
        private_metadata(&staging, true)?;
        let result = (|| -> Result<Marker> {
            let SnapshotJob {
                mut manifest,
                blobs,
            } = job;
            for (doc, pair) in manifest.documents.iter_mut().zip(blobs) {
                let current = staging.join(&doc.current.name);
                let saved = staging.join(&doc.saved.name);
                write_private(&current, &pair[0])?;
                doc.current.sha256 = digest(&pair[0]);
                if Arc::ptr_eq(&pair[0], &pair[1]) {
                    // Never let fs::copy overwrite a link. Use exclusive
                    // creation with the same verified bytes already in memory.
                    write_private(&saved, &pair[1])?;
                    doc.saved.sha256 = doc.current.sha256.clone();
                } else {
                    write_private(&saved, &pair[1])?;
                    doc.saved.sha256 = digest(&pair[1]);
                }
            }
            let bytes = serde_json::to_vec(&manifest)?;
            if bytes.len() as u64 > MAX_MANIFEST {
                return Err("Bozza/sessione troppo grande; installazione sospesa.".into());
            }
            write_private(&staging.join("manifest.json"), &bytes)?;
            sync_directory(&staging)?;
            fs::rename(&staging, &destination)?;
            sync_directory(&self.directory)?;
            let marker = Marker {
                schema: 1,
                generation: generation.clone(),
                manifest_sha256: digest(&bytes),
            };
            self.atomic_marker("prepared.json", &marker)?;
            if arm {
                self.atomic_marker("resume.json", &marker)?;
            }
            Ok(marker)
        })();
        let marker = match result {
            Ok(marker) => marker,
            Err(error) => {
                let _ = fs::remove_dir_all(&staging);
                let _ = self.prune_orphans();
                return Err(error);
            }
        };
        if arm {
            self.armed = Some(marker);
        }
        let previous = self.generation.replace(generation);
        self.cached = Some(key);
        if let Some(previous) = previous {
            let armed = if arm {
                self.generation.clone()
            } else {
                old_armed
            };
            if Some(&previous) != self.generation.as_ref()
                && Some(&previous) != armed.as_ref()
                && valid_generation(&previous)
            {
                let _ = fs::remove_dir_all(self.directory.join(previous));
            }
        }
        Ok(())
    }

    pub(super) fn restore(&mut self, ctx: &Context, engine: &Engine) -> Result<Option<Restored>> {
        let Some(marker) = self.marker("resume.json")? else {
            return Ok(None);
        };
        let generation = self.directory.join(&marker.generation);
        private_metadata(&generation, true)?;
        let bytes = read_private(&generation.join("manifest.json"), MAX_MANIFEST)?;
        if digest(&bytes) != marker.manifest_sha256 {
            return Err(
                "Sessione danneggiata: firma di integrità del manifest diversa. Dati conservati."
                    .into(),
            );
        }
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        if manifest.schema != 1
            || manifest.documents.is_empty()
            || manifest.documents.len() > MAX_DOCUMENTS
            || manifest.active >= manifest.documents.len()
            || !manifest.zoom.is_finite()
            || (manifest.zoom != 0. && !(0.125..=5.).contains(&manifest.zoom))
            || manifest.tab >= MODULES.len()
            || manifest.angle > 3
        {
            return Err("Metadati della sessione non validi. Dati conservati.".into());
        }
        let mut documents = Vec::new();
        let mut total = 0u64;
        for (index, saved) in manifest.documents.iter().enumerate() {
            if saved.name.len() > 4096 || saved.page < 0 {
                return Err("Documento della sessione non valido.".into());
            }
            let mut load_blob =
                |blob: &Blob, suffix: &str, duplicate: Option<&Snapshot>| -> Result<Snapshot> {
                    if blob.name != format!("document-{index:03}-{suffix}.pdf")
                        || blob.bytes > MAX_PDF
                    {
                        return Err("Percorso snapshot della sessione non valido.".into());
                    }
                    total = total
                        .checked_add(blob.bytes)
                        .ok_or("Sessione troppo grande.")?;
                    if total > MAX_TOTAL {
                        return Err("Sessione troppo grande.".into());
                    }
                    if let Some(data) = duplicate {
                        verify_duplicate(&generation.join(&blob.name), data)?;
                        return Ok(data.clone());
                    }
                    let raw = read_private(&generation.join(&blob.name), blob.bytes)?;
                    if raw.len() as u64 != blob.bytes || digest(&raw) != blob.sha256 {
                        return Err(
                        "Snapshot della sessione danneggiata. Nessun originale è stato modificato."
                            .into(),
                    );
                    }
                    Ok(raw.into())
                };
            let current = load_blob(&saved.current, "current", None)?;
            let identical = (!saved.dirty || saved.needs_save || saved.pending_edit.is_some())
                && saved.current.sha256 == saved.saved.sha256
                && saved.current.bytes == saved.saved.bytes;
            let baseline = load_blob(&saved.saved, "saved", identical.then_some(&current))?;
            let (pages, locked) = match engine.page_count(&current) {
                Ok(pages) if pages == saved.pages => (pages, false),
                Ok(_) => {
                    return Err("Conteggio pagine della sessione diverso dallo snapshot.".into())
                }
                Err(error) => {
                    if !error.is::<studio_pdf::worker::Locked>() {
                        return Err(error);
                    }
                    // AES-encrypted object streams can hide the page tree from
                    // lopdf before authentication. The authenticated page count
                    // was saved with the hashed manifest; no password is stored.
                    (saved.pages, true)
                }
            };
            if pages < 1 || saved.page >= pages {
                return Err("Pagina della sessione non valida.".into());
            }
            // The baseline is also checked; password-protected originals remain
            // encrypted and will require authentication again after relaunch.
            if !identical {
                if let Err(error) = engine.page_count(&baseline) {
                    if !error.is::<studio_pdf::worker::Locked>() {
                        return Err("Baseline PDF della sessione non valida.".into());
                    }
                }
            }
            if !saved.dirty && (!identical || saved.needs_save) {
                return Err("Stato salvato della sessione incoerente.".into());
            }
            let mut doc = Document::new(&saved.name, baseline);
            if saved.dirty && !identical {
                doc.history.apply(current);
            }
            doc.needs_save = saved.needs_save;
            doc.path = saved.path.clone();
            doc.page = saved.page;
            doc.locked = locked;
            doc.locked_pages = locked.then_some(pages);
            doc.pending_edit = saved.pending_edit.clone();
            documents.push(doc);
        }
        if documents[manifest.active].locked {
            documents[manifest.active].pending_edit = manifest.edit.clone();
        }
        let active = &documents[manifest.active];
        let view = if manifest.empty || active.locked {
            None
        } else {
            Some(View::load(ctx, engine, active)?)
        };
        let edit = match &manifest.edit {
            Some(edit) if !active.locked && !manifest.empty => {
                Some(Edit::resume(edit, engine, active)?)
            }
            Some(_) if active.locked => None,
            Some(_) => return Err("Bozza associata a un documento assente.".into()),
            None => None,
        };
        let style = manifest.style.restore()?;
        self.generation = Some(marker.generation.clone());
        self.pending_adoption = Some(marker);
        // A callback queued for an older adoption must not acknowledge a later
        // generation, even if a caller retries restore within the same process.
        self.adoption_painted = Arc::new(AtomicBool::new(false));
        Ok(Some(Restored {
            manifest,
            documents,
            view,
            edit,
            style,
        }))
    }

    fn remove_matching_resume(&self, expected: &Marker) -> Result<()> {
        match self.marker("resume.json")? {
            Some(current) if &current == expected => {}
            _ => return Err(
                "L’indicatore della sessione è cambiato; dati conservati e aggiornamento sospeso."
                    .into(),
            ),
        }
        fs::remove_file(self.directory.join("resume.json"))?;
        if let Err(error) = sync_directory(&self.directory) {
            // A failed acknowledgement must remain retryable after relaunch.
            let _ = self.atomic_marker("resume.json", expected);
            return Err(error);
        }
        Ok(())
    }

    /// Called only after a normal frame has successfully adopted the documents
    /// and draft. A first-launch failure before that leaves resume.json intact.
    pub(super) fn consume(&mut self) -> Result<()> {
        let Some(expected) = &self.pending_adoption else {
            return Ok(());
        };
        self.remove_matching_resume(expected)?;
        if self.armed.as_ref() == Some(expected) {
            self.armed = None;
        }
        self.pending_adoption = None;
        Ok(())
    }
    pub(super) fn disarm(&mut self) -> Result<()> {
        // Cancelling a new update may only undo an arm created by this Store;
        // it must never remove a recovery marker from a prior process.
        if self.pending_adoption.is_some() {
            return Ok(());
        }
        let Some(expected) = &self.armed else {
            return Ok(());
        };
        self.remove_matching_resume(expected)?;
        self.armed = None;
        Ok(())
    }
}

impl Studio {
    pub(super) fn request_session_unlock(&mut self) {
        let document = self.current();
        self.ui.session_unlock_prompted = Some(document.id);
        self.ui.dialog = Some(Dialog::new(
            "sessionpassword",
            crate::language::tr("Sblocca documento ripristinato"),
            "",
        ));
    }

    pub(super) fn initialize_session(&mut self, ctx: &Context) {
        if self.session_initialized || self.ui.capture.is_some() || cfg!(test) {
            return;
        }
        self.session_initialized = true;
        let result = (|| -> Result<()> {
            let mut store = Store::open(directory()?)?;
            let update = store.restore(ctx, &self.engine)?;
            let recovered = update.is_some();
            if let Some(restored) = update {
                restored.apply(self);
            }
            let recovery_path = store.directory.join("Recovery");
            self.session = Some(store);
            self.recovery = Some(Recovery::open(recovery_path, self, ctx, recovered)?);
            Ok(())
        })();
        if let Err(error) = result {
            let message = studio_pdf::localized!("Impossibile ripristinare la sessione: {}. I dati conservati non sono stati eliminati." => "Couldn’t restore the session. {}. Your saved data has been kept.", crate::language::message(&error));
            self.status = message.clone();
            self.error = true;
            self.ui.tip = Some(f64::INFINITY);
            self.ui.update_error = Some(message);
        }
    }

    /// Schedule a renderer acknowledgement at the end of a normal frame. Only
    /// a subsequent normal frame may consume the recovery marker after paint;
    /// startup failures, cancelled paints and the updater close keep it intact.
    pub(super) fn complete_session_restore(&mut self, ctx: &Context) -> Result<()> {
        let Some(store) = &self.session else {
            return Ok(());
        };
        if store.pending_adoption.is_none() {
            return Ok(());
        }
        if store.adoption_painted.load(Ordering::Acquire) {
            // The updater deleted the old crash snapshot before restarting.
            // A renderer acknowledgement alone is not durable. Keep resume.json
            // armed until the first *new* crash snapshot is actually on disk.
            let mut recovery = self
                .recovery
                .take()
                .ok_or("Recupero non disponibile. La copia dell’aggiornamento resta conservata.")?;
            let result = recovery.tick(self, ctx);
            let protected = (self.ui.empty
                || (!self.docs.iter().any(Document::dirty) && self.edit.is_none()))
                && !recovery.dirty
                || (recovery.store.cached.is_some() && recovery.store.armed.is_some());
            self.recovery = Some(recovery);
            if let Err(error) = result {
                ctx.request_repaint_after(std::time::Duration::from_secs(5));
                return Err(error);
            }
            if !protected {
                ctx.request_repaint_after(std::time::Duration::from_millis(400));
                return Ok(());
            }
            let store = self.session.as_mut().unwrap();
            store.consume()?;
            return store.retire();
        }
        let painted = store.adoption_painted.clone();
        let repaint = ctx.clone();
        let painter = ctx.layer_painter(LayerId::new(
            Order::Foreground,
            Id::new("session-adoption-paint"),
        ));
        let rect = ctx.content_rect();
        #[cfg(target_os = "macos")]
        if crate::metal::active(ctx) {
            painter.add(eframe::egui_wgpu::Callback::new_paint_callback(
                rect,
                crate::metal::Acknowledge(painted, repaint),
            ));
            return Ok(());
        }
        painter.add(eframe::egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_, _| {
                painted.store(true, Ordering::Release);
                repaint.request_repaint();
            })),
        });
        Ok(())
    }

    pub(super) fn session_restore_pending(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|store| store.pending_adoption.is_some())
    }

    pub(super) fn checkpoint_session(&mut self, arm: bool) -> Result<()> {
        if self.editing_busy() {
            return Err(crate::pending::working().into());
        }
        let mut store = self
            .session
            .take()
            .ok_or("Sessione privata non disponibile; aggiornamento sospeso.")?;
        let result = store.checkpoint(self, arm);
        self.session = Some(store);
        result
    }
}

// Separate from the updater store. A crash must never arm an update, and
// an interrupted background write must leave the preceding snapshot usable.
type Writer = std::thread::JoinHandle<(Store, std::result::Result<(), String>)>;
pub(super) struct Recovery {
    store: Store,
    writer: Option<Writer>,
    due: std::time::Instant,
    interval: u64,
    dirty: bool,
    failed: bool,
}

impl Recovery {
    fn open(path: PathBuf, studio: &mut Studio, ctx: &Context, updated: bool) -> Result<Self> {
        let mut store = Store::open(path)?;
        let interval = read_private(&store.directory.join("interval"), 8)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|s| matches!(s, 5 | 10 | 30 | 60))
            .unwrap_or(10);
        let mut dirty = false;
        if !updated {
            if let Some(snapshot) = store.restore(ctx, &studio.engine)? {
                snapshot.apply(studio);
                // Keep the marker armed until an explicit save/discard or a newer
                // atomic snapshot. A second crash even before paint is recoverable.
                store.armed = store.pending_adoption.take();
                studio.status="Sessione recuperata dopo una chiusura imprevista. Controlla le modifiche prima di salvarle.".into();
                studio.ui.tip = Some(ctx.input(|i| i.time) + 10.);
                dirty = true;
            }
        } else if let Some(old) = store.marker("resume.json")? {
            store.generation = Some(old.generation.clone());
            store.armed = Some(old);
            dirty = true;
        }
        Ok(Self {
            store,
            writer: None,
            due: std::time::Instant::now(),
            interval,
            dirty,
            failed: false,
        })
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(thread) = self.writer.take() {
            let (store, result) = thread
                .join()
                .map_err(|_| "Scrittura della copia di recupero interrotta.")?;
            self.store = store;
            result?;
        }
        Ok(())
    }

    fn clear(&mut self) -> Result<()> {
        self.finish()?;
        self.store.disarm()?;
        self.store.retire()?;
        self.dirty = false;
        Ok(())
    }

    fn tick(&mut self, studio: &Studio, ctx: &Context) -> Result<()> {
        use std::time::{Duration, Instant};
        if let Some(worker) = &self.writer {
            if !worker.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(400));
                return Ok(());
            }
            self.finish()?;
        }
        // An older writer can still be replacing a previously clean file.
        // Keep the last recovery point until its exact savepoint is known.
        if studio.writing.is_some()
            && !studio.docs.iter().any(Document::dirty)
            && studio.edit.is_none()
        {
            ctx.request_repaint_after(Duration::from_millis(100));
            return Ok(());
        }
        if studio.ui.empty || (!studio.docs.iter().any(Document::dirty) && studio.edit.is_none()) {
            if self.dirty {
                self.clear()?;
            }
            self.due = Instant::now();
            return Ok(());
        }
        let now = Instant::now();
        if self.due > now {
            ctx.request_repaint_after(self.due - now);
            return Ok(());
        }
        self.due = now + Duration::from_secs(self.interval);
        ctx.request_repaint_after(Duration::from_secs(self.interval));
        let key = Store::fingerprint(studio)?;
        let state = &self.store;
        if state.cached.as_ref() == Some(&key) {
            return Ok(());
        }
        let job = SnapshotJob::capture(studio)?;
        // A thread creation failure or panic must not drop the only lock or
        // permanently disable recovery. The UI retains the last valid handle.
        let mut store = Store {
            directory: state.directory.clone(),
            _lock: state._lock.try_clone()?,
            cached: state.cached.clone(),
            generation: state.generation.clone(),
            pending_adoption: None,
            armed: state.armed.clone(),
            adoption_painted: state.adoption_painted.clone(),
        };
        let wake = ctx.clone();
        self.dirty = true;
        self.writer = Some(
            std::thread::Builder::new()
                .name("studio-pdf-recovery".into())
                .spawn(move || {
                    let result = store
                        .publish(job, key, true, None)
                        .map_err(|e| e.to_string());
                    wake.request_repaint();
                    (store, result)
                })?,
        );
        Ok(())
    }

    pub(super) fn interval(&self) -> u64 {
        self.interval
    }
    pub(super) fn set_interval(&mut self, secs: u64) -> Result<()> {
        if !matches!(secs, 5 | 10 | 30 | 60) {
            return Err("Intervallo di recupero non valido.".into());
        }
        self.finish()?;
        let store = &self.store;
        let tmp = store.directory.join(format!(
            "interval-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let result = write_private(&tmp, secs.to_string().as_bytes())
            .and_then(|()| Ok(fs::rename(&tmp, store.directory.join("interval"))?))
            .and_then(|()| sync_directory(&store.directory));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result?;
        self.interval = secs;
        self.due = std::time::Instant::now();
        Ok(())
    }
}

impl Studio {
    pub(super) fn autorecover(&mut self, ctx: &Context) {
        if self.session_restore_pending() || self.ui.update_close_approved {
            return;
        }
        if let Some(mut recovery) = self.recovery.take() {
            match recovery.tick(self, ctx) {
                Err(error) => {
                    if !recovery.failed {
                        self.status = studio_pdf::localized!("Recupero automatico sospeso. Salva il documento. {}" => "Automatic recovery paused. Save the document. {}", crate::language::message(&error));
                        self.error = true;
                        self.ui.tip = Some(ctx.input(|i| i.time) + 12.);
                    }
                    recovery.failed = true;
                    ctx.request_repaint_after(std::time::Duration::from_secs(10));
                }
                Ok(()) => recovery.failed = false,
            }
            self.recovery = Some(recovery);
        }
    }

    pub(super) fn clear_recovery(&mut self) -> Result<()> {
        if let Some(recovery) = &mut self.recovery {
            recovery.clear()?;
        }
        Ok(())
    }

    pub(super) fn recovery_changed(&mut self) {
        if let Some(recovery) = &mut self.recovery {
            recovery.due = std::time::Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new(label: &str) -> Result<Self> {
            let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
                "target/e2e-080/unit-{label}-{}-{stamp}",
                std::process::id()
            ));
            create_private_directory(&path)?;
            Ok(Self(path))
        }
        fn session(&self) -> PathBuf {
            self.0.join("session")
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn app() -> Result<Studio> {
        Ok(Studio::new(Engine::load(&library()?)?, false, None))
    }

    #[cfg(unix)]
    #[test]
    fn legacy_checkpoint_is_restricted_before_restore() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let temp = TestDirectory::new("migration")?;
        let root = temp.session();
        let studio = app()?;
        let mut store = Store::open(root.clone())?;
        store.checkpoint(&studio, true)?;
        let dir = root.join(store.marker("resume.json")?.unwrap().generation);
        write_private(&root.join("interval"), b"10")?;
        drop(store);
        let files = [
            root.join("session.lock"),
            root.join("interval"),
            root.join("resume.json"),
            root.join("prepared.json"),
            dir.join("manifest.json"),
            dir.join("document-000-current.pdf"),
            dir.join("document-000-saved.pdf"),
        ];
        for file in &files {
            private_metadata(file, false)?;
            fs::set_permissions(file, fs::Permissions::from_mode(0o644))?;
        }
        for folder in [&root, &dir] {
            private_metadata(folder, true)?;
            fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
        }
        let unknown = root.join("unrelated");
        fs::write(&unknown, b"external")?;
        fs::set_permissions(&unknown, fs::Permissions::from_mode(0o644))?;
        let mut reopened = Store::open(root.clone())?;
        for file in &files {
            private_metadata(file, false)?;
        }
        for folder in [&root, &dir] {
            private_metadata(folder, true)?;
        }
        assert_eq!(fs::metadata(&unknown)?.permissions().mode() & 0o777, 0o644);
        assert!(reopened
            .restore(&Context::default(), &studio.engine)?
            .is_some());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_linked_or_untrusted_session_paths_without_touching_targets() -> Result<()> {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = TestDirectory::new("links")?;
        let root = temp.session();
        let other = temp.0.join("other");
        fs::create_dir(&other)?;
        fs::set_permissions(&other, fs::Permissions::from_mode(0o755))?;
        symlink(&other, &root)?;
        assert!(Store::open(root.clone()).is_err());
        assert!(Store::open(root.join("child")).is_err());
        assert_eq!(fs::metadata(&other)?.permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read_dir(&other)?.count(), 0);
        fs::remove_file(&root)?;
        create_private_directory(&root)?;
        let external = other.join("external");
        fs::write(&external, b"do not touch")?;
        fs::set_permissions(&external, fs::Permissions::from_mode(0o644))?;
        let lock = root.join("session.lock");
        symlink(&external, &lock)?;
        assert!(Store::open(root.clone()).is_err());
        fs::remove_file(&lock)?;
        fs::hard_link(&external, &lock)?;
        assert!(Store::open(root.clone()).is_err());
        fs::remove_file(&lock)?;
        let marker = root.join("resume.json");
        symlink(&external, &marker)?;
        assert!(Store::open(root.clone()).is_err());
        fs::remove_file(&marker)?;
        symlink(other.join("missing"), &marker)?;
        assert!(Store::open(root.clone()).is_err());
        fs::remove_file(&marker)?;
        fs::write(&marker, b"untrusted")?;
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o666))?;
        assert!(Store::open(root).is_err());
        assert_eq!(fs::metadata(&external)?.permissions().mode() & 0o777, 0o644);
        assert_eq!(fs::read(&external)?, b"do not touch");
        assert!(!other.join("missing").exists());
        Ok(())
    }

    #[test]
    fn home_senza_pdf_anche_ripristinando_sessioni_precedenti() -> Result<()> {
        let temp = TestDirectory::new("home")?;
        let mut before = app()?;
        // Le versioni precedenti potevano lasciare una scheda attiva senza PDF.
        before.ui.home = false;
        before.ui.tab = 4;
        let mut store = Store::open(temp.session())?;
        store.checkpoint(&before, true)?;
        let mut after = app()?;
        store
            .restore(&Context::default(), &after.engine)?
            .unwrap()
            .apply(&mut after);
        assert!(after.ui.home && after.ui.empty && after.view.is_none());
        Ok(())
    }

    #[test]
    fn crash_recovery_keeps_unsaved_pdf_and_active_text_until_explicit_save() -> Result<()> {
        let temp = TestDirectory::new("recovery")?;
        let ctx = Context::default();
        let dir = temp.session();
        let mut before = app()?;
        let original = before.engine.blank()?;
        before.open_doc(&ctx, "Test", original.clone())?;
        let changed = before.engine.insert_text(
            &original,
            0,
            [50., 200.],
            "Prima",
            TextStylePdf::default(),
        )?;
        before.change(&ctx, changed.clone(), "")?;
        before.modify = true;
        before.action(&ctx, Action::AddText([49., 150.]))?;
        before.edit.as_mut().unwrap().new = "Bozza ancora aperta".to_string();
        let mut r = Recovery::open(dir.clone(), &mut before, &ctx, false)?;
        r.set_interval(5)?;
        r.tick(&before, &ctx)?;
        r.finish()?;
        let first = r.store.marker("resume.json")?.unwrap();
        r.due = std::time::Instant::now();
        r.tick(&before, &ctx)?;
        assert!(r.writer.is_none());
        before.edit.as_mut().unwrap().new.push('!');
        r.due = std::time::Instant::now();
        r.tick(&before, &ctx)?;
        r.finish()?;
        assert_ne!(r.store.marker("resume.json")?.unwrap(), first);
        drop(r);
        for attempt in 0..2 {
            let mut after = app()?;
            let mut read = Recovery::open(dir.clone(), &mut after, &ctx, false)?;
            assert_eq!(read.interval(), 5);
            assert!(after.current().dirty());
            assert_eq!(after.current().history.current().as_ref(), changed.as_ref());
            assert_eq!(after.current().saved.as_ref(), original.as_ref());
            assert_eq!(after.edit.as_ref().unwrap().new, "Bozza ancora aperta!");
            if attempt == 1 {
                read.clear()?;
            }
        }
        assert!(!dir.join("resume.json").exists());
        assert!(!dir.join("prepared.json").exists());
        Ok(())
    }

    #[test]
    fn system_fonts_restore_by_postscript_and_accept_legacy_labels() -> Result<()> {
        let installed = fonts::installed();
        for font in installed {
            let style = TextStylePdf {
                face: Typeface::System(font.id),
                size: 15.5,
                rgb: [13, 30, 66],
            };
            let mut saved = SavedStyle::capture(style);
            assert_eq!(saved.font, font.postscript);
            assert!(saved.restore()? == style);
            saved.font = font.label.clone();
            let legacy = saved.restore()?;
            assert!(matches!(legacy.face, Typeface::System(_)));
        }
        // Some CoreText catalogues offer only Helvetica Neue and Courier New.
        // Model the colliding names explicitly, including a label that shadows
        // another entry's PostScript name.
        let catalog = [
            (10, "Other", "Helvetica"),
            (11, "Helvetica", "Helvetica Regular"),
            (22, "CourierPS", "Courier"),
        ];
        let mut alias = SavedStyle::capture(TextStylePdf::default());
        alias.system = true;
        alias.font = "Helvetica".into();
        assert_eq!(
            alias.system_face(catalog.into_iter())?,
            Typeface::System(11)
        );
        alias.font = "Courier".into();
        assert_eq!(
            alias.system_face(catalog.into_iter())?,
            Typeface::System(22)
        );
        let standard = TextStylePdf::default();
        assert!(SavedStyle::capture(standard).restore()? == standard);
        let mut missing = SavedStyle::capture(standard);
        missing.system = true;
        missing.font = "StudioTest-Assente-682409".into();
        assert!(missing.restore().is_err());
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn draft_with_distinct_system_font_label_round_trips_through_updater() -> Result<()> {
        let temp = TestDirectory::new("system-font")?;
        let ctx = Context::default();
        let mut studio = app()?;
        let font = fonts::installed()
            .iter()
            .find(|f| f.postscript != f.label && f.unavailable.is_none())
            .ok_or("Nessuna faccia installata con etichetta distinta")?;
        studio.open_doc(&ctx, "In corso", studio.engine.blank()?)?;
        studio.ui.style.face = Typeface::System(font.id);
        studio.action(&ctx, Action::AddText([32., 120.]))?;
        studio.edit.as_mut().unwrap().new = "Bozza con font di sistema".into();
        let mut store = Store::open(temp.session())?;
        store.checkpoint(&studio, true)?;
        let mut after = app()?;
        store
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        assert_eq!(after.ui.style.face, Typeface::System(font.id));
        assert_eq!(after.edit.unwrap().new, "Bozza con font di sistema");
        Ok(())
    }

    #[test]
    fn ready_update_can_resume_from_preferences_with_open_draft() -> Result<()> {
        let temp = TestDirectory::new("settings-relaunch")?;
        let ctx = Context::default();
        let mut studio = app()?;
        studio.open_doc(&ctx, "Campione", studio.engine.blank()?)?;
        studio.action(&ctx, Action::AddText([32., 75.]))?;
        studio.edit.as_mut().unwrap().new = "Modifica ancora in corso".into();
        studio.session = Some(Store::open(temp.session())?);
        studio.ui.settings_open = true;
        assert!(!studio.ready_for_update());
        assert!(studio.ui.settings_open);
        studio.ui.test_update_pending = true;
        assert!(studio.ready_for_update());
        assert!(!studio.ui.settings_open);
        studio.checkpoint_session(true)?;
        let mut after = app()?;
        studio
            .session
            .as_mut()
            .unwrap()
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        assert_eq!(after.edit.unwrap().new, "Modifica ancora in corso");
        Ok(())
    }

    #[test]
    fn updater_preserves_locked_image_and_original_ratio() -> Result<()> {
        let temp = TestDirectory::new("photo-lock")?;
        let ctx = Context::default();
        let mut studio = app()?;
        studio.open_doc(&ctx, "Immagine", studio.engine.blank()?)?;
        let photo = DynamicImage::new_rgb8(160, 80);
        studio.insert_image(
            &ctx,
            &photo,
            studio_pdf::image_layout::ImageInfo::from_image(&photo),
        )?;
        let index = studio.ui.image_edit.as_ref().unwrap().object;
        let mut store = Store::open(temp.session())?;
        store.checkpoint(&studio, false)?;
        studio.ui.image_edit.as_mut().unwrap().locked = true;
        store.checkpoint(&studio, true)?;
        let mut after = app()?;
        store
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        after.action(&ctx, Action::Pick(index, false))?;
        after.prepare_image_editor()?;
        let editor = after.ui.image_edit.as_ref().unwrap();
        assert!(editor.locked);
        assert!((editor.original_ratio() - 2.).abs() < 0.001);
        Ok(())
    }

    #[test]
    fn split_and_extract_are_recoverable_before_first_save() -> Result<()> {
        let temp = TestDirectory::new("derived")?;
        let ctx = Context::default();
        let mut studio = app()?;
        let blank = studio.engine.blank()?;
        let original = studio
            .engine
            .page_op(&blank, 0, studio_pdf::PageOp::Blank)?;
        studio.open_doc(&ctx, "Iniziale", original.clone())?;
        studio.command(&ctx, "split")?;
        studio.submit(&ctx)?;
        studio.command(&ctx, "extract")?;
        studio.submit(&ctx)?;
        let mut recovery = Recovery::open(temp.session(), &mut studio, &ctx, false)?;
        recovery.tick(&studio, &ctx)?;
        recovery.finish()?;
        drop(recovery);
        let mut after = app()?;
        let mut restored = Recovery::open(temp.session(), &mut after, &ctx, false)?;
        assert_eq!(after.docs.len(), 4);
        assert!(!after.docs[0].dirty());
        assert_eq!(after.docs[0].history.current().as_ref(), original.as_ref());
        for doc in &after.docs[1..] {
            assert!(doc.path.is_none() && doc.dirty() && doc.needs_save);
            assert!(!doc.history.can_undo());
            assert_eq!(after.engine.page_count(doc.history.current())?, 1);
        }
        restored.clear()?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unsupported_path_does_not_panic_or_replace_the_last_good_snapshot() -> Result<()> {
        use std::os::unix::ffi::OsStringExt;
        let temp = TestDirectory::new("path")?;
        let ctx = Context::default();
        let mut studio = app()?;
        studio.open_generated(&ctx, "Bozza", studio.engine.blank()?)?;
        let mut recovery = Recovery::open(temp.session(), &mut studio, &ctx, false)?;
        recovery.tick(&studio, &ctx)?;
        recovery.finish()?;
        let saved = recovery.store.marker("resume.json")?.unwrap();
        studio.docs[0].path = Some(std::ffi::OsString::from_vec(vec![0xff]).into());
        recovery.due = std::time::Instant::now();
        assert!(recovery.tick(&studio, &ctx).is_err());
        assert_eq!(recovery.store.marker("resume.json")?, Some(saved));
        recovery.clear()?;
        Ok(())
    }

    #[test]
    fn writer_failure_keeps_previous_snapshot_and_retries_with_the_same_lock() -> Result<()> {
        let temp = TestDirectory::new("recovery-errors")?;
        let ctx = Context::default();
        let dir = temp.session();
        let mut studio = app()?;
        studio.open_doc(&ctx, "In corso", studio.engine.blank()?)?;
        studio.action(&ctx, Action::AddText([40., 100.]))?;
        studio.edit.as_mut().unwrap().new = "Prima".into();
        let mut recovery = Recovery::open(dir.clone(), &mut studio, &ctx, false)?;
        recovery.tick(&studio, &ctx)?;
        recovery.finish()?;
        let previous = recovery.store.marker("resume.json")?.unwrap();
        let prepared = dir.join("prepared.json");
        fs::remove_file(&prepared)?;
        create_private_directory(&prepared)?;
        studio.edit.as_mut().unwrap().new = "Dopo".into();
        recovery.due = std::time::Instant::now();
        recovery.tick(&studio, &ctx)?;
        assert!(recovery.finish().is_err());
        assert_eq!(
            recovery.store.marker("resume.json")?,
            Some(previous.clone())
        );
        assert!(dir.join(&previous.generation).exists());
        fs::remove_dir(prepared)?;
        recovery.writer = Some(std::thread::spawn(|| panic!("Interruzione simulata")));
        assert!(recovery.finish().is_err());
        assert!(Store::open(dir.clone()).is_err());
        recovery.due = std::time::Instant::now();
        recovery.tick(&studio, &ctx)?;
        assert!(Store::open(dir.clone()).is_err());
        recovery.finish()?;
        drop(recovery);
        let mut after = app()?;
        let mut restored = Recovery::open(dir.clone(), &mut after, &ctx, false)?;
        assert_eq!(after.edit.unwrap().new, "Dopo");
        restored.clear()?;
        assert_eq!(fs::read_dir(dir)?.count(), 1, "Resta solo il lock");
        Ok(())
    }

    #[test]
    fn corrupted_preparation_cannot_fill_disk_or_prevent_normal_quit() -> Result<()> {
        let temp = TestDirectory::new("prepared-error")?;
        let dir = temp.session();
        let mut studio = app()?;
        let mut store = Store::open(dir.clone())?;
        write_private(&dir.join("prepared.json"), b"interrotto")?;
        for _ in 0..2 {
            assert!(store.checkpoint(&studio, false).is_err());
        }
        assert_eq!(fs::read_dir(&dir)?.count(), 2);
        studio.session = Some(store);
        assert!(studio.finish_normal_close(&Context::default())?);
        assert!(!dir.join("resume.json").exists());
        assert_eq!(fs::read(dir.join("prepared.json"))?, b"interrotto");
        Ok(())
    }

    #[test]
    fn recovered_document_cannot_overwrite_a_changed_original() -> Result<()> {
        let temp = TestDirectory::new("restored-external-conflict")?;
        let ctx = Context::default();
        let mut studio = app()?;
        let source = temp.0.join("originale.pdf");
        let blank = studio.engine.blank()?;
        fs::write(&source, &blank)?;
        studio.open_path(&ctx, source.clone())?;
        let changed =
            studio
                .engine
                .insert_text(&blank, 0, [40., 160.], "Bozza", TextStylePdf::default())?;
        studio.change(&ctx, changed.clone(), "")?;
        let mut recovery = Recovery::open(temp.session(), &mut studio, &ctx, false)?;
        recovery.tick(&studio, &ctx)?;
        recovery.finish()?;
        drop(recovery);
        let mut external = blank.to_vec();
        external[10] ^= 1;
        fs::write(&source, &external)?;
        let mut after = app()?;
        after.recovery = Some(Recovery::open(temp.session(), &mut after, &ctx, false)?);
        assert!(after.action(&ctx, Action::Save).is_err());
        assert_eq!(fs::read(&source)?, external);
        assert_eq!(after.current().history.current().as_ref(), changed.as_ref());
        assert!(after.current().dirty());
        assert!(temp.session().join("resume.json").is_file());
        after.clear_recovery()?;
        Ok(())
    }

    #[test]
    fn orphan_cleanup_preserves_active_snapshot_foreign_files_and_symlinks() -> Result<()> {
        let temp = TestDirectory::new("cleanup")?;
        let dir = temp.session();
        let mut store = Store::open(dir.clone())?;
        let studio = app()?;
        store.checkpoint(&studio, true)?;
        let armed = store.marker("resume.json")?.unwrap();
        let stale = dir.join(".pending-checkpoint-1-2");
        create_private_directory(&stale)?;
        write_private(&stale.join("document-000-current.pdf"), b"incompleto")?;
        let foreign = dir.join("checkpoint-1-3");
        create_private_directory(&foreign)?;
        write_private(&foreign.join("da-tenere.pdf"), b"altro")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&foreign, dir.join("checkpoint-3-4"))?;
        drop(store);
        let mut store = Store::open(dir.clone())?;
        assert!(!stale.exists());
        assert!(store.retire().is_err());
        assert!(dir.join(&armed.generation).exists());
        assert!(store
            .restore(&Context::default(), &studio.engine)?
            .is_some());
        store.consume()?;
        store.retire()?;
        assert!(!dir.join(&armed.generation).exists());
        assert!(foreign.join("da-tenere.pdf").is_file());
        #[cfg(unix)]
        assert!(dir.join("checkpoint-3-4").is_symlink());
        Ok(())
    }

    #[test]
    fn equal_blobs_share_memory_but_each_file_is_verified() -> Result<()> {
        let temp = TestDirectory::new("duplicate-baseline")?;
        let ctx = Context::default();
        let mut studio = app()?;
        studio.open_doc(&ctx, "Originale", studio.engine.blank()?)?;
        let mut store = Store::open(temp.session())?;
        store.checkpoint(&studio, true)?;
        let restored = store.restore(&ctx, &studio.engine)?.unwrap();
        let doc = &restored.documents[restored.manifest.active];
        assert!(Arc::ptr_eq(&doc.saved, doc.history.current()));
        let path = temp
            .session()
            .join(store.marker("resume.json")?.unwrap().generation)
            .join("document-000-saved.pdf");
        let mut bytes = fs::read(&path)?;
        bytes[10] ^= 1;
        fs::write(&path, bytes)?;
        assert!(store.restore(&ctx, &studio.engine).is_err());
        assert!(temp.session().join("resume.json").exists());
        Ok(())
    }

    #[test]
    fn first_launch_failure_before_paint_leaves_handoff_retryable() -> Result<()> {
        let directory = TestDirectory::new("retry-before-paint")?;
        let ctx = Context::default();
        let mut original = app()?;
        let blank = original.engine.blank()?;
        let original_path = directory.0.join("originale.pdf");
        fs::write(&original_path, &blank)?;
        original.open_doc(&ctx, "Recuperabile", blank.clone())?;
        original.docs[original.active].path = Some(original_path.clone());
        let changed = original.engine.insert_text(
            &blank,
            0,
            [60., 400.],
            "Non salvato",
            TextStylePdf::default(),
        )?;
        original.docs[original.active]
            .history
            .apply(changed.clone());
        original.view = Some(View::load(&ctx, &original.engine, original.current())?);
        original.action(&ctx, Action::Pick(0, true))?;
        original.edit.as_mut().unwrap().new = "Ultimo testo ancora in bozza".into();
        original.ui.style.size = 21.;
        let mut writer = Store::open(directory.session())?;
        writer.checkpoint(&original, true)?;
        let expected = writer.marker("resume.json")?.unwrap();
        drop(writer);

        let mut first = app()?;
        let mut reader = Store::open(directory.session())?;
        reader
            .restore(&ctx, &first.engine)?
            .unwrap()
            .apply(&mut first);
        assert!(
            Store::open(directory.session()).is_err(),
            "Il lock è trattenuto durante l’adozione"
        );
        assert!(reader.checkpoint(&first, true).is_err());
        reader.disarm()?;
        assert_eq!(reader.marker("resume.json")?, Some(expected.clone()));
        first.session = Some(reader);
        let mut scheduled = None;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(100., 100.))),
                ..Default::default()
            },
            |ctx| {
                scheduled = Some(first.complete_session_restore(ctx));
            },
        );
        scheduled.unwrap()?;
        assert!(
            directory.session().join("resume.json").exists(),
            "Il solo draw non è un paint del renderer"
        );
        // Simulate the first process failing before the renderer callback.
        drop(first);

        let mut second = app()?;
        let mut reader = Store::open(directory.session())?;
        reader
            .restore(&ctx, &second.engine)?
            .unwrap()
            .apply(&mut second);
        assert_eq!(
            second.current().history.current().as_ref(),
            changed.as_ref()
        );
        assert_eq!(second.current().saved.as_ref(), blank.as_ref());
        assert!(second.current().dirty());
        assert_eq!(
            second.edit.as_ref().unwrap().new,
            "Ultimo testo ancora in bozza"
        );
        assert_eq!(second.ui.style.size, 21.);
        reader.adoption_painted.store(true, Ordering::Release);
        second.session = Some(reader);
        let recovery_dir = directory.session().join("Recovery");
        second.recovery = Some(Recovery::open(
            recovery_dir.clone(),
            &mut second,
            &ctx,
            true,
        )?);
        second.complete_session_restore(&ctx)?;
        assert!(
            directory.session().join("resume.json").exists(),
            "Il primo paint non basta senza una copia di recupero"
        );
        second.recovery.as_mut().unwrap().finish()?;
        second.complete_session_restore(&ctx)?;
        assert!(!directory.session().join("resume.json").exists());
        assert!(!directory.session().join("prepared.json").exists());
        drop(second);
        let mut third = app()?;
        let mut recovery = Recovery::open(recovery_dir, &mut third, &ctx, false)?;
        assert_eq!(third.current().history.current().as_ref(), changed.as_ref());
        assert_eq!(
            third.edit.as_ref().unwrap().new,
            "Ultimo testo ancora in bozza"
        );
        recovery.clear()?;
        assert_eq!(fs::read(original_path)?, blank.as_ref());
        Ok(())
    }

    #[test]
    fn stale_ack_and_cancel_never_consume_a_different_generation() -> Result<()> {
        let directory = TestDirectory::new("conditional-ack")?;
        let ctx = Context::default();
        let original = app()?;
        let mut writer = Store::open(directory.session())?;
        writer.checkpoint(&original, true)?;
        let first = writer.marker("resume.json")?.unwrap();
        drop(writer);
        let mut after = app()?;
        let mut reader = Store::open(directory.session())?;
        reader.disarm()?;
        assert_eq!(
            reader.marker("resume.json")?,
            Some(first.clone()),
            "Un nuovo Store non può annullare un handoff precedente"
        );
        reader
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        let second = Marker {
            generation: format!(
                "checkpoint-{}-{}",
                std::process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            ),
            ..first.clone()
        };
        let second_path = directory.session().join(&second.generation);
        create_private_directory(&second_path)?;
        for entry in fs::read_dir(directory.session().join(&first.generation))? {
            let entry = entry?;
            write_private(
                &second_path.join(entry.file_name()),
                &fs::read(entry.path())?,
            )?;
        }
        reader.atomic_marker("resume.json", &second)?;
        assert!(
            reader.consume().is_err(),
            "L’ack precedente non vale per un’altra generazione"
        );
        reader.disarm()?;
        assert_eq!(reader.marker("resume.json")?, Some(second.clone()));
        drop(reader);
        let mut retry = Store::open(directory.session())?;
        retry
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        retry.consume()?;
        assert!(!directory.session().join("resume.json").exists());
        Ok(())
    }

    #[test]
    fn pending_dialog_or_unverifiable_image_panel_never_arms_update() -> Result<()> {
        let directory = TestDirectory::new("pending-ui")?;
        let mut original = app()?;
        let mut store = Store::open(directory.session())?;
        original.ui.dialog = Some(Dialog::new("permissions", "Permessi", ""));
        assert!(store.checkpoint(&original, true).is_err());
        original.ui.dialog = None;
        original.ui.image_edit = Some(image_edit::ImageEdit::new(
            usize::MAX,
            [0., 0., 100., 50.],
            [100, 50],
            72.,
        ));
        original.ui.image_edit.as_mut().unwrap().open = true;
        assert!(store.checkpoint(&original, true).is_err());
        assert!(!directory.session().join("resume.json").exists());
        Ok(())
    }

    #[test]
    fn real_double_click_draft_survives_checkpoint_despite_neutral_click_points() -> Result<()> {
        let directory = TestDirectory::new("pointer-draft")?;
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        let mut time = 0.;
        let mut frame = |studio: &mut Studio, events: Vec<Event>| {
            time += 0.035;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| studio.draw(ctx),
            );
        };
        frame(&mut studio, vec![]);
        frame(&mut studio, vec![]);
        let rect = studio.ui.sheet_rect.unwrap();
        let view = studio.view.as_ref().unwrap();
        let item = view
            .items
            .iter()
            .find(|item| matches!(&item.kind, Kind::Text(text) if text.contains("Roma")))
            .expect("Riga sintetica Roma assente");
        let [left, bottom, right, top] = item.bounds;
        let scale = rect.width() / view.points.x;
        let point = rect.left_bottom() + vec2((left + right) * 0.5, -(bottom + top) * 0.5) * scale;
        let original = studio.current().history.current().clone();
        for _ in 0..2 {
            for pressed in [true, false] {
                frame(
                    &mut studio,
                    vec![
                        Event::PointerMoved(point),
                        Event::PointerButton {
                            pos: point,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
            frame(&mut studio, vec![]);
        }
        assert!(
            studio.edit.is_some(),
            "Il vero doppio clic deve aprire l’editor"
        );
        assert!(studio.ui.draw.is_empty());
        assert!(
            !studio.ui.points.is_empty(),
            "Riproduce il punto neutro rimasto dal clic reale"
        );
        assert!(studio.drag_start.is_none());
        frame(
            &mut studio,
            vec![Event::Text("Bozza mouse non confermata".into())],
        );
        let draft = studio.edit.as_ref().unwrap().new.clone();
        assert!(draft.contains("Bozza mouse non confermata"));
        assert!(Arc::ptr_eq(&original, studio.current().history.current()));
        let mut store = Store::open(directory.session())?;
        store.checkpoint(&studio, true)?;
        let mut after = app()?;
        store
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        assert_eq!(after.edit.as_ref().unwrap().new, draft);
        assert_eq!(
            after.current().history.current().as_ref(),
            original.as_ref()
        );
        store.consume()?;

        studio.ui.draw = "measure_distance";
        studio.ui.points = vec![[60., 200.]];
        assert!(
            store.checkpoint(&studio, true).is_err(),
            "Una misurazione incompleta deve restare aperta"
        );
        assert!(!directory.session().join("resume.json").exists());
        studio.ui.draw = "";
        studio.drag_start = Some(sheet::PagePress::area(point, Rect::EVERYTHING, ""));
        assert!(
            store.checkpoint(&studio, true).is_err(),
            "Un trascinamento incompleto deve restare aperto"
        );
        studio.drag_start = None;
        studio.ui.points.clear();
        studio.ui.draw = "ink"; // A selected but idle tool contains no pending work.
        store.checkpoint(&studio, true)?;
        store.disarm()?;
        Ok(())
    }

    #[test]
    fn updater_close_checkpoints_text_from_the_same_raw_input_frame() -> Result<()> {
        let directory = TestDirectory::new("last-keystroke")?;
        let ctx = Context::default();
        let mut studio = app()?;
        studio.open_doc(&ctx, "Ultimi caratteri", studio.engine.blank()?)?;
        studio.session = Some(Store::open(directory.session())?);
        studio.session_initialized = true;
        studio.action(&ctx, Action::AddText([60., 400.]))?;
        for time in [1., 2.] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| studio.draw(ctx),
            );
        }
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                time: Some(3.),
                events: vec![Event::Text("inizio".into())],
                ..Default::default()
            },
            |ctx| studio.draw(ctx),
        );
        assert_eq!(studio.edit.as_ref().unwrap().new, "inizio");
        studio.ui.test_update_pending = true;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
            time: Some(4.),
            events: vec![Event::Text(" finale".into())],
            ..Default::default()
        };
        input
            .viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .events
            .push(ViewportEvent::Close);
        let output = ctx.run(input, |ctx| studio.draw(ctx));
        assert_eq!(studio.edit.as_ref().unwrap().new, "inizio finale");
        assert!(studio.ui.update_close_approved);
        assert!(output.viewport_output[&ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::Close));
        let mut store = studio.session.take().unwrap();
        let mut after = app()?;
        store
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        assert_eq!(after.edit.as_ref().unwrap().new, "inizio finale");
        assert!(
            !after.current().dirty(),
            "La bozza è ancora nell’editor, senza essere confermata nel PDF"
        );
        store.consume()?;
        Ok(())
    }

    #[test]
    fn paragrafo_ripristina_righe_e_misure_del_pannello() -> Result<()> {
        let directory = TestDirectory::new("paragraph")?;
        let ctx = Context::default();
        let mut original = app()?;
        let style = TextStylePdf::default();
        let first = original.engine.insert_text(
            &original.engine.blank()?,
            0,
            [42., 540.],
            "Titolo",
            style,
        )?;
        let second = original
            .engine
            .insert_text(&first, 0, [42., 510.], "Seconda riga", style)?;
        original.open_doc(&ctx, "Testo su più righe", second.clone())?;
        original.action(&ctx, Action::Pick(0, true))?;
        let draft = "Lezione di vela\nNuovo paragrafo";
        let mut saved = original.edit.as_ref().unwrap().persisted(style);
        assert!(saved.paragraph.is_none());
        let serialized = serde_json::to_string(&saved)?;
        assert!(!serialized.contains("paragraph"));
        let mut options = studio_pdf::Paragraph::new(280.);
        options.alignment = studio_pdf::Alignment::Center;
        options.spacing = 1.5;
        options.following.push((1, "Seconda riga".to_owned()));
        saved.paragraph = Some(options.clone());
        saved.new = draft.into();
        original.edit = Some(Edit::resume(&saved, &original.engine, original.current())?);
        let mut writer = Store::open(directory.session())?;
        writer.checkpoint(&original, true)?;
        drop(writer);
        let mut restored = app()?;
        let mut reader = Store::open(directory.session())?;
        reader
            .restore(&ctx, &restored.engine)?
            .ok_or("Bozza non riletta")?
            .apply(&mut restored);
        let edit = restored.edit.as_ref().unwrap();
        assert_eq!(edit.new, draft);
        assert!(edit.persisted(restored.ui.style).paragraph == Some(options));
        assert_eq!(
            restored.current().history.current().as_ref(),
            second.as_ref()
        );
        restored.action(&ctx, Action::Replace)?;
        let result = restored.current().history.current();
        assert_eq!(restored.engine.object_count(result, 0)?, 2);
        let top = restored.engine.line_geometry(result, 0, 0)?;
        let bottom = restored.engine.line_geometry(result, 0, 1)?;
        assert!(top.anchor[0] > 42. && (top.anchor[1] - bottom.anchor[1] - 24.).abs() < 0.1);
        reader.consume()?;
        Ok(())
    }

    #[test]
    fn update_restores_flow_and_active_right_page() -> Result<()> {
        let directory = TestDirectory::new("layout")?;
        let ctx = Context::default();
        let mut original = app()?;
        let mut bytes = original.engine.blank()?;
        for _ in 0..2 {
            bytes = original
                .engine
                .page_op(&bytes, 0, studio_pdf::PageOp::Blank)?;
        }
        original.open_doc(&ctx, "Viste", bytes)?;
        original.action(&ctx, Action::Page(1))?;
        original.action(&ctx, Action::Cmd("upright"))?;
        let mut store = Store::open(directory.session())?;
        for command in ["continuous-horizontal", "continuous-vertical", "spread"] {
            let key = Store::fingerprint(&original)?;
            original.action(&ctx, Action::Cmd(command))?;
            if command == "spread" {
                original.ui.spread.left = 0;
            }
            assert_ne!(key, Store::fingerprint(&original)?);
            store.checkpoint(&original, true)?;
            let mut after = app()?;
            store
                .restore(&ctx, &after.engine)?
                .unwrap()
                .apply(&mut after);
            assert_eq!(after.current().page, 1);
            assert_eq!(after.ui.continuous.flow, original.ui.continuous.flow);
            assert_eq!(after.ui.facing, command == "spread");
            assert!(after.ui.upright);
            if after.ui.facing {
                assert_eq!(after.ui.spread.left, 0);
                assert!(after.page_step(1).is_some());
            }
            store.consume()?;
        }
        Ok(())
    }

    #[test]
    fn update_restores_thumbnails_bookmarks_and_explicit_close() -> Result<()> {
        let directory = TestDirectory::new("sidebar")?;
        let ctx = Context::default();
        let mut original = app()?;
        original.open_doc(&ctx, "Prima", original.engine.blank()?)?;
        original.open_doc(&ctx, "Seconda", original.engine.blank()?)?;
        let mut store = Store::open(directory.session())?;
        for (tab, command, thumbnails, bookmarks) in [
            (4, None, true, false),
            (4, Some("sidebar"), false, false),
            (4, Some("bookmarks"), false, true),
            (0, Some("bookmarks"), false, true),
            (0, Some("sidebar"), true, false),
            (0, None, false, false),
        ] {
            original.action(&ctx, Action::Tab(tab))?;
            if let Some(command) = command {
                let key = Store::fingerprint(&original)?;
                original.action(&ctx, Action::Cmd(command))?;
                assert_ne!(key, Store::fingerprint(&original)?);
            }
            store.checkpoint(&original, true)?;
            let mut after = app()?;
            store
                .restore(&ctx, &after.engine)?
                .unwrap()
                .apply(&mut after);
            assert_eq!(after.active, 1);
            assert_eq!(after.ui.tab, tab);
            assert_eq!(after.modify, tab != 0);
            assert_eq!(after.ui.sidebar, thumbnails);
            assert_eq!(after.ui.bookmarks_open, bookmarks);
            store.consume()?;
        }
        Ok(())
    }

    #[test]
    fn old_session_without_sidebar_uses_category_default() -> Result<()> {
        let directory = TestDirectory::new("legacy-sidebar")?;
        let ctx = Context::default();
        let mut original = app()?;
        original.open_doc(&ctx, "Prova", original.engine.blank()?)?;
        let mut store = Store::open(directory.session())?;
        for tab in [0, 3, 4] {
            original.action(&ctx, Action::Tab(tab))?;
            store.checkpoint(&original, true)?;
            let mut after = app()?;
            let mut restored = store.restore(&ctx, &after.engine)?.unwrap();
            let mut legacy = serde_json::to_value(&restored.manifest)?;
            legacy.as_object_mut().unwrap().remove("sidebar");
            legacy.as_object_mut().unwrap().remove("layout");
            restored.manifest = serde_json::from_value(legacy)?;
            restored.apply(&mut after);
            assert_eq!(after.ui.tab, tab);
            assert_eq!(after.ui.sidebar, tab == 4);
            assert!(!after.ui.bookmarks_open);
            store.consume()?;
        }
        Ok(())
    }

    #[test]
    fn update_session_roundtrip_preserves_two_documents_dirty_baseline_and_live_draft() -> Result<()>
    {
        let directory = TestDirectory::new("roundtrip")?;
        let ctx = Context::default();
        let mut original = app()?;
        let blank = original.engine.blank()?;
        let changed = original.engine.insert_text(
            &blank,
            0,
            [60., 400.],
            "Revisione non salvata",
            TextStylePdf::default(),
        )?;
        let path_a = directory.0.join("Originale con spazi è.pdf");
        let path_b = directory.0.join("Secondo originale.pdf");
        fs::write(&path_a, &blank)?;
        fs::write(&path_b, &blank)?;
        let mut a = Document::new("Originale con spazi è", blank.clone());
        a.path = Some(path_a.clone());
        let mut b = Document::new("Secondo originale", blank.clone());
        b.path = Some(path_b.clone());
        b.history.apply(changed.clone());
        original.docs = vec![a, b];
        original.active = 1;
        original.ui.empty = false;
        original.ui.home = false;
        original.zoom = 1.75;
        original.view = Some(View::load(&ctx, &original.engine, original.current())?);
        original.action(&ctx, Action::Pick(0, true))?;
        original.edit.as_mut().unwrap().new = "Bozza ancora aperta: città e papà".into();
        original.edit.as_mut().unwrap().marks = [false, true, false];
        original.ui.style.size = 22.;
        original.ui.style.face = Typeface::Bold;
        let mut store = Store::open(directory.session())?;
        store.checkpoint(&original, false)?;
        assert!(
            store.restore(&ctx, &original.engine)?.is_none(),
            "Un checkpoint preparato non autorizza il ripristino"
        );
        store.checkpoint(&original, true)?;
        drop(store);

        let mut after = app()?;
        let mut store = Store::open(directory.session())?;
        store
            .restore(&ctx, &after.engine)?
            .expect("Sessione assente")
            .apply(&mut after);
        store.consume()?;
        assert_eq!(after.docs.len(), 2);
        assert_eq!(after.active, 1);
        assert_eq!(after.zoom, 1.75);
        assert!(!after.docs[0].dirty());
        assert!(after.docs[1].dirty());
        assert!(
            after.docs[1].history.can_undo(),
            "La revisione non salvata conserva almeno il ritorno alla baseline"
        );
        assert_eq!(after.docs[0].path.as_ref(), Some(&path_a));
        assert_eq!(after.docs[1].path.as_ref(), Some(&path_b));
        assert_eq!(after.current().history.current().as_ref(), changed.as_ref());
        assert_eq!(after.current().saved.as_ref(), blank.as_ref());
        assert_eq!(
            after.edit.as_ref().unwrap().new,
            "Bozza ancora aperta: città e papà"
        );
        assert_eq!(after.edit.as_ref().unwrap().marks, [false, true, false]);
        assert_eq!(after.ui.style.size, 22.);
        assert_eq!(after.ui.style.face, Typeface::Bold);
        assert!(
            store.restore(&ctx, &after.engine)?.is_none(),
            "Il marker è monouso"
        );
        after.action(&ctx, Action::Replace)?;
        let text = after
            .engine
            .preview(after.current().history.current(), 0)?
            .items
            .into_iter()
            .filter_map(|item| {
                if let Kind::Text(t) = item.kind {
                    Some(t)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Bozza ancora aperta"));
        assert_eq!(fs::read(path_a)?, blank.as_ref());
        assert_eq!(fs::read(path_b)?, blank.as_ref());
        after.zoom = 0.; // The existing fit-to-page sentinel is a valid zoom mode.
        after.ui.width_fit = true;
        store.checkpoint(&after, true)?;
        let mut fit = app()?;
        store.restore(&ctx, &fit.engine)?.unwrap().apply(&mut fit);
        assert_eq!(fit.zoom, 0.);
        assert!(fit.ui.width_fit);
        assert!(fit.docs[1].dirty());
        store.consume()?;
        Ok(())
    }

    #[test]
    fn session_corruption_lock_and_disk_failure_never_adopt_or_arm_partial_data() -> Result<()> {
        let directory = TestDirectory::new("corruption")?;
        let ctx = Context::default();
        let original = app()?;
        let snapshot = original.current().history.current().clone();
        let mut store = Store::open(directory.session())?;
        assert!(
            Store::open(directory.session()).is_err(),
            "Le istanze concorrenti non condividono la sessione"
        );
        store.checkpoint(&original, true)?;
        let marker = store.marker("resume.json")?.unwrap();
        let path = directory
            .session()
            .join(marker.generation)
            .join("document-000-current.pdf");
        let mut corrupted = fs::read(&path)?;
        corrupted[10] ^= 1;
        fs::write(&path, corrupted)?;
        assert!(store.restore(&ctx, &original.engine).is_err());
        assert!(directory.session().join("resume.json").exists());
        assert!(Arc::ptr_eq(original.current().history.current(), &snapshot));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(directory.session())?.permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
            assert!(store.restore(&ctx, &original.engine).is_err());
        }
        store.disarm()?;
        let prepared = directory.session().join("prepared.json");
        fs::remove_file(&prepared)?;
        create_private_directory(&prepared)?;
        assert!(
            store.checkpoint(&original, true).is_err(),
            "Un errore disco deve bloccare il checkpoint"
        );
        assert!(!directory.session().join("resume.json").exists());
        assert!(Arc::ptr_eq(original.current().history.current(), &snapshot));
        Ok(())
    }

    #[test]
    fn encrypted_session_reauthenticates_preserved_snapshot_without_persisting_password(
    ) -> Result<()> {
        let directory = TestDirectory::new("encrypted")?;
        let ctx = Context::default();
        let mut original = app()?;
        let password = "Session-test-secret-not-for-storage";
        let encrypted = studio_pdf::crypto::protect(
            &original.engine.blank()?,
            &studio_pdf::crypto::Protection {
                opening_password: password.into(),
                owner_password: "Session-test-owner".into(),
                allow_printing: true,
                allow_copying: true,
                allow_modifying: false,
                allow_annotations: false,
                allow_forms: false,
                ..Default::default()
            },
        )?;
        original.engine.authenticate(&encrypted, password)?;
        let mut doc = Document::new("Protetto sintetico", encrypted.clone());
        // A missing original proves the unlock path uses the snapshot, not fs::read(path).
        doc.path = Some(directory.0.join("originale-non-presente.pdf"));
        original.docs = vec![doc];
        original.active = 0;
        original.ui.empty = false;
        original.ui.home = false;
        original.edit = Some(Edit::start(
            EditAt::New([60., 300.]),
            "",
            TextStylePdf::default(),
            studio_pdf::LineGeometry::blank([60., 300.], 16.),
        ));
        original.edit.as_mut().unwrap().new = "Bozza del documento protetto".into();
        let mut store = Store::open(directory.session())?;
        store.checkpoint(&original, true)?;
        let marker = store.marker("resume.json")?.unwrap();
        let generation = directory.session().join(marker.generation);
        for entry in fs::read_dir(&generation)? {
            let raw = fs::read(entry?.path())?;
            assert!(!raw
                .windows(password.len())
                .any(|part| part == password.as_bytes()));
        }
        drop(store);
        let mut after = app()?;
        after.ui.esign_directory = Some(directory.0.join("signatures-unused"));
        let mut store = Store::open(directory.session())?;
        store
            .restore(&ctx, &after.engine)?
            .unwrap()
            .apply(&mut after);
        store.consume()?;
        assert!(after.current().locked);
        assert!(generation.join("document-000-current.pdf").is_file());
        assert!(after.edit.is_none());
        assert!(after.current().pending_edit.is_some());
        assert_eq!(
            after.current().history.current().as_ref(),
            encrypted.as_ref()
        );
        after.request_session_unlock();
        after.ui.dialog.as_mut().unwrap().extra.secret = "wrong".into();
        assert!(after.action(&ctx, Action::Submit).is_err());
        assert!(after.current().locked);
        after.ui.dialog.as_mut().unwrap().extra.secret = password.into();
        after.action(&ctx, Action::Submit)?;
        assert!(!after.current().locked);
        assert!(after.view.is_some());
        assert_eq!(
            after.edit.as_ref().unwrap().new,
            "Bozza del documento protetto"
        );
        assert_eq!(
            after.current().history.current().as_ref(),
            encrypted.as_ref()
        );
        assert!(!after.current().path.as_ref().unwrap().exists());
        Ok(())
    }
}
