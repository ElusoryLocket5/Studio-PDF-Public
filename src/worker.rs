//! Interfaccia stretta per il processo di lettura. Il chiamante sceglie il
//! documento e la destinazione. Al processo isolato non passano percorsi.
use crate::{
    pdf_pixels, Element, Engine, Field, Graphic, Office, PageOp, Preview, Result, Snapshot,
};
mod photo;
mod revision;
use image::RgbaImage;
pub use photo::PhotoSource;
pub(super) use revision::{stage, stage_append, staged_pixels};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::os::{
    fd::{FromRawFd, OwnedFd},
    unix::net::UnixStream,
};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

pub const MAX_INPUT: usize = 256 << 20;
const MAX_OUTPUT: usize = 128 << 20;
const META: usize = 32 << 20;
const MAX_GRAPHICS: usize = 100_000;
const VERTICES: usize = crate::graphic_detect::MAX_VERTICES;
const CONTOUR_BYTES: usize = MAX_GRAPHICS * 4 + VERTICES * 8;
const SECONDS: u64 = 12;
const BAD: &str = "Risposta del lettore PDF non valida.";
const TIME: &str = "Lettura interrotta per tempo o memoria. La copia precedente è intatta.";
const INVALID: &str = "Documento non leggibile. Nessuna modifica applicata.";
const MEMORY_LIMIT: u64 = 768 * 1024 * 1024;

// Only a measured memory overrun in a reused reader is recoverable. A
// timeout, invalid response or cancellation must never trigger a retry.
#[derive(Debug)]
struct MemoryLimit;

impl std::fmt::Display for MemoryLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(TIME)
    }
}
impl std::error::Error for MemoryLimit {}

const BUNDLE: &str = "Helpers/StudioPDFWorker.app/Contents/MacOS/studio-pdf-worker";
#[derive(Debug)]
pub struct Locked;
impl std::fmt::Display for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Il PDF richiede la password.")
    }
}
impl std::error::Error for Locked {}

#[derive(Debug)]
struct UnsupportedProtection;
impl std::fmt::Display for UnsupportedProtection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Questo tipo di protezione PDF non è supportato.")
    }
}
impl std::error::Error for UnsupportedProtection {}

// Solo un rifiuto esplicito delle credenziali deve aprire la finestra
// password. Un documento cifrato può anche fallire per struttura o limiti.
pub(crate) fn opening_error(error: Box<dyn std::error::Error>) -> Box<dyn std::error::Error> {
    use lopdf::encryption::DecryptionError as Decrypt;
    use pdfium_render::prelude::{PdfiumError::PdfiumLibraryInternalError, PdfiumInternalError};
    match error.downcast_ref() {
        Some(PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)) => {
            return Locked.into()
        }
        Some(PdfiumLibraryInternalError(PdfiumInternalError::SecurityError)) => {
            return UnsupportedProtection.into()
        }
        _ => {}
    }
    let cause = match error.downcast_ref() {
        Some(lopdf::Error::Decryption(reason)) => Some(reason),
        _ => error.downcast_ref::<Decrypt>(),
    };
    match cause {
        Some(Decrypt::IncorrectPassword) => Locked.into(),
        Some(
            Decrypt::UnsupportedEncryption
            | Decrypt::UnsupportedVersion
            | Decrypt::UnsupportedRevision,
        ) => UnsupportedProtection.into(),
        _ => error,
    }
}

#[derive(Serialize, Deserialize)]
pub struct Inspection {
    pub fields: Vec<Field>,
    pub groups: Vec<Vec<Element>>,
    pub targets: Vec<Graphic>,
    pub lines: Vec<crate::text_fragments::FragmentLine>,
    pub unit: f32,
}

// Scoped to one immutable input in serve(). Looking up /UserUnit in
// compressed objects can require walking the entire cross-reference table.
struct PageInfo<'a> {
    source: crate::pdf_index::Inspection<'a>,
    units: std::cell::OnceCell<Vec<f32>>,
    groups: std::cell::OnceCell<bool>,
}

impl<'a> PageInfo<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            source: crate::pdf_index::Inspection::new(bytes),
            units: Default::default(),
            groups: Default::default(),
        }
    }

    fn units(&self) -> &[f32] {
        self.units
            .get_or_init(|| crate::operations::inspected_units(&self.source))
    }
}

impl Engine {
    pub fn inspect_page(&self, bytes: &[u8], page: i32, p: &Preview) -> Inspection {
        self.inspect_with(None, page, p, &PageInfo::new(bytes))
    }

    fn inspect_with<'a>(
        &'a self,
        opened: Option<&pdfium_render::prelude::PdfDocument<'a>>,
        page: i32,
        p: &Preview,
        info: &PageInfo<'a>,
    ) -> Inspection {
        let bytes = info.source.bytes();
        // Reuse the deferred index that supplies the text spacing and units.
        // On tagged PDFs a second live page tree can exceed the reader budget.
        let fields = if !p.read_only && p.may_have_fields {
            info.source
                .with_document(None, |doc| {
                    if doc.is_encrypted() {
                        return Ok(Vec::new());
                    }
                    let mut fields =
                        crate::structure::form_fields::fields(doc, page).unwrap_or_default();
                    fields.extend(Self::inspected_ink(doc, page).unwrap_or_default());
                    Ok(fields)
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let groups = if *info
            .groups
            .get_or_init(|| crate::layers::may_have_groups(bytes))
        {
            info.source
                .with_document(Some(page), |doc| {
                    if doc.is_encrypted() {
                        return Ok(Some(Vec::new()));
                    }
                    let id = crate::structure::page_id(doc, page)?;
                    // Unsupported nested groups use the complete representation.
                    Ok(crate::layers::page_groups(doc, id, true).ok())
                })
                .ok()
                .flatten()
                .or_else(|| crate::layers::read_groups(bytes, page).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let targets = self
            .grouped_path_targets(bytes, page, &p.items, &groups)
            .unwrap_or_default();
        let lines = self
            .fragment_lines_in(bytes, page, &p.items, opened)
            .unwrap_or_default();
        Inspection {
            fields,
            groups,
            targets,
            lines,
            unit: info.units().get(page as usize).copied().unwrap_or(1.),
        }
    }
}

fn executable() -> Result<Option<PathBuf>> {
    let exe = std::env::current_exe()?;
    // The helper uses only its own local engine. A missing helper in a
    // packaged host must never silently re-enable in-process rendering.
    if exe.ends_with(BUNDLE) || !exe.parent().is_some_and(|p| p.ends_with("Contents/MacOS")) {
        return Ok(None);
    }
    let package = exe.ancestors().nth(3).ok_or(BAD)?;
    bundled_reader(package).map(Some)
}

// macOS can launch a mounted image through /var or /tmp. Resolve the
// outer path once, then reject redirects anywhere inside the app.
fn bundled_reader(package: &std::path::Path) -> Result<PathBuf> {
    let path = package.canonicalize()?.join("Contents").join(BUNDLE);
    if path.canonicalize()? != path || !path.is_file() {
        return Err("Lettore PDF non disponibile.".into());
    }
    Ok(path)
}
pub fn packaged() -> Result<bool> {
    Ok(executable()?.is_some())
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
enum Frame {
    Full,
    PhotoDrop,
    // Preserve full resolution, defer optional drag layers on the passive sheet.
    Neighbour,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Prepare,
    Revision,
    Append(usize),
    Rewind(usize),
    Find(String),
    Preview(i32, bool, Frame),
    Lift(i32, usize),
    Render(i32, i32),
    Layer(i32, Vec<Element>, [f32; 4], bool),
    Count,
    Sizes,
    Rotations,
    Batch(usize),
}

impl Request {
    fn reusable(&self) -> bool {
        matches!(
            self,
            Self::Prepare | Self::Render(..) | Self::Preview(..) | Self::Lift(..) | Self::Sizes
        )
    }
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Editable(bool),
    Preview(Box<Preview>),
    Image(u32, u32),
    Count(i32),
    Sizes(Vec<[f32; 2]>),
    Rotations(Vec<u8>),
    Output,
    Found(Vec<crate::Found>),
    Locked,
    UnsupportedProtection,
    Failed,
    PreviewFailed,
    NoReduction,
}

impl Reply {
    // Solo il codice previsto per la richiesta corrente. Non serializzare mai
    // il messaggio del motore o una categoria ricavata dal testo dell'errore.
    fn failure(opening: bool, preview: bool, error: &(dyn std::error::Error + 'static)) -> Self {
        if opening && error.is::<Locked>() {
            Self::Locked
        } else if opening && error.is::<UnsupportedProtection>() {
            Self::UnsupportedProtection
        } else if preview && crate::Incident::from_error(error) == Some(crate::Incident::Preview) {
            Self::PreviewFailed
        } else {
            Self::Failed
        }
    }

    fn result(self, req: &Request) -> Result<Self> {
        match self {
            Self::Failed => Err(INVALID.into()),
            Self::Locked | Self::UnsupportedProtection
                if !matches!(
                    req,
                    Request::Count | Request::Prepare | Request::Preview(..)
                ) =>
            {
                Err(BAD.into())
            }
            Self::Locked => Err(Locked.into()),
            Self::UnsupportedProtection => Err(UnsupportedProtection.into()),
            Self::PreviewFailed if matches!(req, Request::Preview(..)) => {
                Err(crate::Incident::Preview.classify(INVALID))
            }
            Self::PreviewFailed => Err(BAD.into()),
            Self::NoReduction => Err("Nessuna riduzione possibile. Nessuna copia creata.".into()),
            _ => Ok(self),
        }
    }
}

// Preserve each sampled hit-test vertex exactly. A few dense CAD sheets
// can exceed the JSON budget just by formatting these floats in decimal.
// The separate binary frame has its own fixed bound, checked at both ends.
fn take_contours(graphics: &mut [Graphic]) -> Result<Vec<u8>> {
    if graphics.len() > MAX_GRAPHICS {
        return Err(BAD.into());
    }
    let mut left = VERTICES;
    let mut out = Vec::new();
    for points in graphics.iter_mut().filter_map(Graphic::contour_mut) {
        left = left.checked_sub(points.len()).ok_or(BAD)?;
        out.extend_from_slice(&(points.len() as u32).to_le_bytes());
        for v in std::mem::take(points).into_iter().flatten() {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    Ok(out)
}

fn restore_contours(graphics: &mut [Graphic], mut data: &[u8]) -> Result<()> {
    if graphics.len() > MAX_GRAPHICS || data.len() > CONTOUR_BYTES {
        return Err(BAD.into());
    }
    let mut left = VERTICES;
    for points in graphics.iter_mut().filter_map(Graphic::contour_mut) {
        let (size, rest) = data.split_first_chunk::<4>().ok_or(BAD)?;
        let n = u32::from_le_bytes(*size) as usize;
        if !points.is_empty() || n < 2 {
            return Err(BAD.into());
        }
        left = left.checked_sub(n).ok_or(BAD)?;
        let (raw, next) = rest.split_at_checked(n * 8).ok_or(BAD)?;
        points.reserve_exact(n);
        for pair in raw.as_chunks::<8>().0 {
            let x = f32::from_le_bytes(pair[..4].try_into()?);
            let y = f32::from_le_bytes(pair[4..].try_into()?);
            if !x.is_finite() || !y.is_finite() || x.abs() > 1e9 || y.abs() > 1e9 {
                return Err(BAD.into());
            }
            points.push([x, y]);
        }
        data = next;
    }
    if !data.is_empty() {
        return Err(BAD.into());
    }
    Ok(())
}

fn valid(p: &Preview) -> bool {
    let Some(info) = &p.inspection else {
        return false;
    };
    let n = p.items.len();
    let ids = |v: &[usize]| !v.is_empty() && v.len() <= n && v.iter().all(|i| *i < n);
    let finite = |v: &[f32]| v.iter().all(|x| x.is_finite() && x.abs() <= 1.0e9);
    (1..=1_000_000).contains(&p.pages)
        && p.rotation <= 3
        && finite(&p.origin)
        && p.points.iter().all(|&x| x > 0. && x <= 1.0e9)
        && n <= 500_000
        && p.graphics.len() <= MAX_GRAPHICS
        && info.fields.len() <= 100_000
        && p.items.iter().all(|o| {
            finite(&o.bounds)
                && o.font
                    .as_ref()
                    .is_none_or(|(name, sz)| name.len() <= 8192 && sz.is_finite())
        })
        && p.photo_frames.len() <= n
        && p.rotated_text
            .iter()
            .chain(&p.photo_frames)
            .all(|(i, q)| *i < n && q.0.iter().all(|pair| finite(pair)))
        && info.unit > 0.
        && info.unit <= 75000.
        && info.fields.iter().all(|f| finite(&f.rect))
        && info
            .lines
            .iter()
            .all(|l| ids(&l.indices) && finite(&l.bounds))
        && p.graphics.iter().chain(&info.targets).all(|g| {
            finite(&g.bounds) && ids(&g.indices) && g.children.iter().all(|&c| c <= 1_000_000)
        })
        && info.groups.iter().all(|group| {
            !group.is_empty()
                && group.iter().all(|e| match e {
                    Element::Item(i) => *i < n,
                    Element::Graphic { indices, children } => {
                        ids(indices) && children.iter().all(|&c| c <= 1_000_000)
                    }
                })
        })
}

pub(crate) struct Session<'a> {
    connection: Connection,
    deadline: Instant,
    retry_until: Option<Instant>,
    cancel: Option<&'a AtomicBool>,
}

// Only the connection may outlive the opening job. Its cancellation flag
// and deadline are local to the job that owns the connection.
struct Connection {
    io: UnixStream,
    child: Child,
}
impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.io.shutdown(std::net::Shutdown::Both);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "macos")]
fn resident_bytes(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: proc_pidinfo fills exactly size bytes on success. Never read a partial record.
    unsafe {
        (libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) == size)
            .then(|| info.assume_init().pti_resident_size)
    }
}
#[cfg(not(target_os = "macos"))]
fn resident_bytes(_: u32) -> Option<u64> {
    Some(0)
}

impl<'a> Session<'a> {
    pub(crate) fn start(
        engine: &Engine,
        bytes: &[u8],
        cancel: Option<&'a AtomicBool>,
    ) -> Result<Option<Self>> {
        Self::with_password(engine, bytes, cancel, None)
    }
    pub(crate) fn with_password(
        engine: &Engine,
        bytes: &[u8],
        cancel: Option<&'a AtomicBool>,
        password: Option<&str>,
    ) -> Result<Option<Self>> {
        Self::connect(engine, bytes, cancel, password, None)
    }

    fn connect(
        engine: &Engine,
        bytes: &[u8],
        cancel: Option<&'a AtomicBool>,
        password: Option<&str>,
        retry_until: Option<Instant>,
    ) -> Result<Option<Self>> {
        let Some(exe) = executable()? else {
            return Ok(None);
        };
        if bytes.is_empty() || bytes.len() > MAX_INPUT {
            return Err(INVALID.into());
        }
        let (io, other) = UnixStream::pair()?;
        #[cfg(target_os = "macos")]
        if bytes.len() >= 16 << 20 {
            use std::os::fd::AsRawFd;
            // Keep the same memory and deadline checks on each read. A
            // larger local queue avoids thousands of small socket transfers.
            for stream in [&io, &other] {
                for option in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
                    let size: libc::c_int = 512 * 1024;
                    // SAFETY: both descriptors and the correctly sized option
                    // live through the call. A rejected hint keeps the default.
                    unsafe {
                        libc::setsockopt(
                            stream.as_raw_fd(),
                            libc::SOL_SOCKET,
                            option,
                            std::ptr::from_ref(&size).cast(),
                            std::mem::size_of_val(&size) as libc::socklen_t,
                        );
                    }
                }
            }
        }
        let interval = Some(Duration::from_millis(50));
        io.set_read_timeout(interval)?;
        io.set_write_timeout(interval)?;
        let child = Command::new(exe)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::from(OwnedFd::from(other)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut s = Self {
            connection: Connection { io, child },
            cancel,
            retry_until,
            deadline: retry_until.unwrap_or_else(|| Instant::now() + Duration::from_secs(SECONDS)),
        };
        let cache = engine.1.borrow();
        let pass = if cache.is_empty() {
            None
        } else {
            let key: [u8; 32] = Sha256::digest(bytes).into();
            cache.get(&key)
        };
        let value = password.or(pass.map(String::as_str)).unwrap_or_default();
        if value.len() > 4096 {
            return Err("Password troppo lunga.".into());
        }
        s.send(value.as_bytes())?;
        s.send(bytes)?;
        Ok(Some(s))
    }
    fn check(&self) -> Result<()> {
        if self.cancel.is_some_and(|v| v.load(Ordering::Acquire)) {
            return Err("Interrotto.".into());
        }
        if Instant::now() >= self.deadline {
            return Err(TIME.into());
        }
        match resident_bytes(self.connection.child.id()) {
            Some(n) if n > MEMORY_LIMIT => Err(MemoryLimit.into()),
            None => Err(TIME.into()),
            Some(_) => Ok(()),
        }
    }
    fn transfer(
        &mut self,
        size: usize,
        mut step: impl FnMut(&mut UnixStream, usize) -> io::Result<usize>,
    ) -> Result<()> {
        let mut pos = 0;
        while pos < size {
            self.check()?;
            match step(&mut self.connection.io, pos) {
                Ok(0) => return Err(INVALID.into()),
                Ok(k) => pos += k,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(INVALID.into()),
            }
        }
        Ok(())
    }
    fn send(&mut self, data: &[u8]) -> Result<()> {
        let n = u32::try_from(data.len())?.to_le_bytes();
        self.transfer(4, |io, i| io.write(&n[i..]))?;
        self.transfer(data.len(), |io, i| io.write(&data[i..]))
    }
    fn receive(&mut self, limit: usize, exact: bool) -> Result<Vec<u8>> {
        let mut n = [0; 4];
        self.transfer(4, |io, i| io.read(&mut n[i..]))?;
        let n = u32::from_le_bytes(n) as usize;
        if n > limit || (exact && n != limit) {
            return Err(BAD.into());
        }
        let mut out = vec![0u8; n];
        self.transfer(n, |io, i| io.read(&mut out[i..]))?;
        Ok(out)
    }
    fn request(&mut self, req: Request) -> Result<Reply> {
        let multi = matches!(req, Request::Batch(..) | Request::Find(..));
        let wall = Instant::now() + Duration::from_secs(90);
        self.deadline = self
            .retry_until
            .take()
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(SECONDS));
        let frame = serde_json::to_vec(&req)?;
        if frame.len() > 65_536 {
            return Err("Ricerca troppo lunga.".into());
        }
        self.send(&frame)?;
        let max = match req {
            Request::Prepare
            | Request::Count
            | Request::Render(..)
            | Request::Layer(..)
            | Request::Lift(..)
            | Request::Batch(..) => 1024,
            _ => META,
        };
        let answer = loop {
            let frame = self.receive(max, false)?;
            if frame.is_empty() && multi {
                // A zero length control frame announces a new page. The job
                // deadline cannot be moved, even by a faulty helper.
                self.deadline = wall.min(Instant::now() + Duration::from_secs(SECONDS));
                continue;
            }
            break serde_json::from_slice::<Reply>(&frame)?;
        };
        answer.result(&req)
    }
    // Only the isolated reader may decide when it has finished opening the
    // file. Rendering page one and the host's own checks can then overlap.
    pub(crate) fn prepare(&mut self) -> Result<bool> {
        let Reply::Editable(allowed) = self.request(Request::Prepare)? else {
            return Err(BAD.into());
        };
        // One deadline for both phases of the same first-page request.
        self.retry_until = Some(self.deadline);
        Ok(allowed)
    }
    pub(crate) fn preview(&mut self, page: i32, clamp: bool) -> Result<(Preview, i32)> {
        let reply = self.request(Request::Preview(page, clamp, Frame::Full))?;
        self.read_preview(reply, page, clamp)
    }
    fn read_preview(&mut self, reply: Reply, page: i32, clamp: bool) -> Result<(Preview, i32)> {
        let Reply::Preview(mut p) = reply else {
            return Err(BAD.into());
        };
        if !valid(&p) || !clamp && !(0..p.pages).contains(&page) {
            return Err(BAD.into());
        }
        if !p.prepared.valid(&p) {
            p.prepared = Default::default();
        }
        restore_contours(&mut p.graphics, &self.receive(CONTOUR_BYTES, false)?)?;
        let n = pdf_pixels::input(p.size[0].try_into()?, p.size[1].try_into()?)?;
        p.rgba = self.receive(n, true)?;
        if let Some(layers) = &mut p.drag_layers {
            if p.encrypted || p.read_only {
                return Err(BAD.into());
            }
            let len = layers.length(&p.items).ok_or(BAD)?;
            layers.below = self.receive(len, true)?;
            layers.photos = self.receive(len, true)?;
        }
        let selected = page.clamp(0, p.pages - 1);
        Ok((*p, selected))
    }
    pub(crate) fn find(&mut self, query: &str) -> Result<Vec<crate::Found>> {
        match self.request(Request::Find(query.to_owned()))? {
            Reply::Found(v)
                if v.len() <= 500
                    && v.iter().all(|r| {
                        (0..1_000_000).contains(&r.page)
                            && r.rect.is_none_or(|a| a.iter().all(|x| x.is_finite()))
                    }) =>
            {
                Ok(v)
            }
            _ => Err(BAD.into()),
        }
    }
    pub(crate) fn sizes(&mut self) -> Result<Vec<[f32; 2]>> {
        match self.request(Request::Sizes)? {
            Reply::Sizes(v)
                if (1..=1_000_000).contains(&v.len())
                    && v.iter().flatten().all(|&x| x > 0. && x <= 1.0e9) =>
            {
                Ok(v)
            }
            _ => Err(BAD.into()),
        }
    }
    pub(crate) fn rotations(&mut self) -> Result<Vec<u8>> {
        match self.request(Request::Rotations)? {
            Reply::Rotations(v)
                if (1..=1_000_000).contains(&v.len()) && v.iter().all(|&x| x < 4) =>
            {
                Ok(v)
            }
            _ => Err(BAD.into()),
        }
    }
    pub(crate) fn count(&mut self) -> Result<i32> {
        match self.request(Request::Count)? {
            Reply::Count(n @ 1..=1_000_000) => Ok(n),
            _ => Err(BAD.into()),
        }
    }
    pub(crate) fn layer(
        &mut self,
        page: i32,
        elements: &[Element],
        bounds: [f32; 4],
        background: bool,
    ) -> Result<RgbaImage> {
        let Reply::Image(w @ 1..=1280, h @ 1..=1280) =
            self.request(Request::Layer(page, elements.to_vec(), bounds, background))?
        else {
            return Err(BAD.into());
        };
        let rgba = self.receive(pdf_pixels::input(w, h)?, true)?;
        Ok(RgbaImage::from_raw(w, h, rgba).ok_or(BAD)?)
    }
    pub(crate) fn render(&mut self, page: i32, width: i32) -> Result<RgbaImage> {
        let Reply::Image(w, h) = self.request(Request::Render(page, width))? else {
            return Err(BAD.into());
        };
        let rgba = self.receive(pdf_pixels::input(w, h)?, true)?;
        Ok(RgbaImage::from_raw(w, h, rgba).ok_or(BAD)?)
    }
}
// The host lends the isolated reader to one operation at a time. Only an
// idle, successfully framed session is reusable. The lock never spans IPC,
// rendering, process termination or a wait on the UI. A foreground action
// need not wait for a speculative render already in flight.
#[derive(Clone, Default)]
pub struct PageReader(Arc<Mutex<Pool>>, crate::pdf_depth::Checks);

#[derive(Default)]
struct Pool {
    draft: Option<crate::pdf_depth::append::PreviewKey>,
    transferred: Option<(Weak<[u8]>, i32, Box<Preview>)>,
    photo: Option<photo::Warm>,
    preparing: Option<(Weak<[u8]>, std::sync::mpsc::Receiver<()>)>,
    borrowed: Option<(Weak<[u8]>, std::sync::mpsc::Receiver<()>)>,
    idle: Option<Idle>,
    watching: bool,
}

struct Idle {
    source: Weak<[u8]>,
    since: Instant,
    connection: Connection,
}

const IDLE_TIMEOUT: Duration = Duration::from_secs(15);
// A reader can retain decoded images and allocator pages after dropping
// a revision. Recycle that process between requests while there is still
// headroom for the next page. In-flight reads keep their original limit.
const REUSE_LIMIT: u64 = MEMORY_LIMIT * 3 / 4;

impl Idle {
    fn healthy(&mut self) -> bool {
        self.since.elapsed() < IDLE_TIMEOUT
            && matches!(self.connection.child.try_wait(), Ok(None))
            && resident_bytes(self.connection.child.id()).is_some_and(|n| n <= REUSE_LIMIT)
    }
}

impl PageReader {
    /// Warm the host's own bounded structural checks only after the isolated
    /// reader accepted a large editable PDF. Nothing in this task calls PDFium.
    pub(crate) fn prepare_edits(&self, bytes: &Snapshot) {
        static BUSY: AtomicBool = AtomicBool::new(false);
        if bytes.len() < 16 << 20 || BUSY.swap(true, Ordering::AcqRel) {
            return;
        }
        let source = Arc::downgrade(bytes);
        let (done, ready) = std::sync::mpsc::channel();
        if let Ok(mut pool) = self.0.lock() {
            pool.preparing = Some((source.clone(), ready));
        }
        let checks = self.1.clone();
        let launch = std::thread::Builder::new()
            .name("PDF preflight".into())
            .spawn(move || {
                struct Reset;
                impl Drop for Reset {
                    fn drop(&mut self) {
                        BUSY.store(false, Ordering::Release);
                    }
                }
                let _reset = Reset;
                if let Some(data) = source.upgrade() {
                    checks.prepare(&data);
                }
                let _ = done.send(());
            });
        if launch.is_err() {
            BUSY.store(false, Ordering::Release);
        }
    }

    // A move immediately after opening can otherwise race a nearly finished
    // preflight and repeat the entire walk. Never wait for another revision
    // or hold the pool lock. On timeout normal verification still runs.
    fn finish_preparation(&self, bytes: &Snapshot) {
        let pending = self
            .0
            .lock()
            .ok()
            .and_then(|mut pool| pool.preparing.take());
        if let Some((id, ready)) = pending {
            if id.ptr_eq(&Arc::downgrade(bytes)) {
                let _ = ready.recv_timeout(Duration::from_millis(700));
            }
        }
    }

    fn take(&self, bytes: &Snapshot) -> Option<Session<'static>> {
        let mut idle = self.0.lock().ok()?.idle.take()?;
        (idle.source.ptr_eq(&Arc::downgrade(bytes)) && idle.healthy()).then_some(Session {
            connection: idle.connection,
            retry_until: None,
            deadline: Instant::now() + Duration::from_secs(SECONDS),
            cancel: None,
        })
    }

    pub(super) fn park(&self, bytes: &Snapshot, worker: Session<'_>) {
        let Ok(mut pool) = self.0.lock() else { return };
        if pool.idle.is_some() {
            return;
        }
        if !pool.watching {
            let weak = Arc::downgrade(&self.0);
            let timer = std::thread::Builder::new()
                .name("Riposo lettore PDF".into())
                .spawn(move || loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let Some(owner) = weak.upgrade() else { return };
                    let Ok(mut pool) = owner.lock() else { return };
                    if pool.idle.as_mut().is_some_and(Idle::healthy) {
                        continue;
                    }
                    pool.watching = false;
                    let old = pool.idle.take();
                    drop(pool);
                    drop(old);
                    return;
                });
            if timer.is_err() {
                return;
            }
            pool.watching = true;
        }
        pool.idle = Some(Idle {
            connection: worker.connection,
            since: Instant::now(),
            source: Arc::downgrade(bytes),
        });
    }

    fn run<T>(
        &self,
        engine: &Engine,
        bytes: &Snapshot,
        work: impl FnMut(Option<&mut Session<'static>>) -> Result<T>,
    ) -> Result<T> {
        self.run_until(engine, bytes, None, work)
    }

    fn run_until<'a, T>(
        &self,
        engine: &Engine,
        bytes: &Snapshot,
        cancel: Option<&'a AtomicBool>,
        mut work: impl FnMut(Option<&mut Session<'a>>) -> Result<T>,
    ) -> Result<T> {
        // Never keep a session that received a password. For development
        // builds without a helper use the existing direct engine as before.
        let reuse = engine.1.borrow().is_empty();
        let mut session: Option<Session<'a>> = reuse.then(|| self.take(bytes)).flatten();
        let reused = session.is_some();
        // Keep the sender until the checked session is parked or discarded.
        // Only a cancellable read that actually borrowed the warm connection
        // can delay an edit, and only on the same immutable document.
        let _loan = if reused && cancel.is_some() && bytes.len() >= 16 << 20 {
            let (done, ready) = std::sync::mpsc::channel();
            if let Ok(mut pool) = self.0.lock() {
                pool.borrowed = Some((Arc::downgrade(bytes), ready));
            }
            Some(done)
        } else {
            None
        };
        if let Some(worker) = &mut session {
            worker.cancel = cancel;
        } else {
            session = Session::start(engine, bytes, cancel)?;
        }
        let result = match work(session.as_mut()) {
            Err(e) if reused && e.is::<MemoryLimit>() => {
                // PDFium can retain decoded images and fonts. Reclaim them
                // before trying this single read on a clean worker. Keep the
                // same deadline and guard for both attempts.
                let previous = session.take().ok_or(BAD)?;
                let end = previous.deadline;
                drop(previous);
                if Instant::now() >= end {
                    return Err(e);
                }
                session =
                    Some(Session::connect(engine, bytes, cancel, None, Some(end))?.ok_or(BAD)?);
                work(session.as_mut())?
            }
            result => result?,
        };
        if let Some(worker) = session.filter(|_| reuse) {
            self.park(bytes, worker);
        }
        Ok(result)
    }

    pub fn preview(&self, engine: &Engine, bytes: &Snapshot, page: i32) -> Result<Preview> {
        if let Some((id, n, mut p)) = self
            .0
            .lock()
            .ok()
            .and_then(|mut pool| pool.transferred.take())
        {
            if n == page && id.ptr_eq(&Arc::downgrade(bytes)) {
                p.prepared.bind(bytes, page);
                return Ok(*p);
            }
        }
        self.preview_until(engine, bytes, page, None)
    }

    /// One extra, bounded pair for an image that overlaps other photos.
    /// The caller cannot choose the resolution or the number of layers.
    pub fn photo_layers(
        &self,
        engine: &Engine,
        bytes: &Snapshot,
        page: i32,
        index: usize,
        stop: &AtomicBool,
    ) -> Result<crate::DragLayers> {
        self.run_until(engine, bytes, Some(stop), |session| {
            let Some(worker) = session else {
                let doc = engine.open(bytes)?;
                return crate::DragLayers::single(&doc, bytes, page, index);
            };
            let Reply::Image(w, h) = worker.request(Request::Lift(page, index))? else {
                return Err(BAD.into());
            };
            let n = crate::DragLayers::frame_size([w as usize, h as usize]).ok_or(BAD)?;
            let mut below = worker.receive(2 * n, true)?;
            let photos = below.split_off(n);
            Ok(crate::DragLayers {
                indices: vec![index],
                size: [w as usize, h as usize],
                below,
                photos,
            })
        })
    }

    pub fn preview_until(
        &self,
        engine: &Engine,
        bytes: &Snapshot,
        page: i32,
        cancel: Option<&AtomicBool>,
    ) -> Result<Preview> {
        let mut p = self.run_until(engine, bytes, cancel, |worker| match worker {
            Some(w) => Ok(w.preview(page, false)?.0),
            None => engine.preview(bytes, page),
        })?;
        p.prepared.bind(bytes, page);
        Ok(p)
    }

    pub fn navigation(
        &self,
        engine: &Engine,
        bytes: &Snapshot,
        requested: i32,
    ) -> Result<(Preview, i32)> {
        let (mut view, page) = self.run(engine, bytes, |worker| match worker {
            Some(w) => w.preview(requested, true),
            None => engine.navigation_preview(bytes, requested),
        })?;
        view.prepared.bind(bytes, page);
        Ok((view, page))
    }

    pub fn sizes(&self, engine: &Engine, bytes: &Snapshot) -> Result<Vec<[f32; 2]>> {
        self.run(engine, bytes, |worker| match worker {
            Some(w) => w.sizes(),
            None => engine.page_sizes(bytes),
        })
    }

    pub fn render_strip(
        &self,
        engine: &Engine,
        bytes: &Snapshot,
        pages: impl IntoIterator<Item = (i32, i32)>,
        mut deliver: impl FnMut(i32, Option<RgbaImage>) -> bool,
    ) -> Result<()> {
        let mut pages = pages.into_iter().peekable();
        self.run(engine, bytes, |worker| {
            engine.render_strip_with(worker, bytes, &mut pages, &mut deliver)
        })
    }
}

pub fn batch(
    engine: &Engine,
    bytes: &[u8],
    choice: usize,
    stop: &AtomicBool,
) -> Result<Option<Snapshot>> {
    let Some(mut s) = Session::start(engine, bytes, Some(stop))? else {
        return Ok(None);
    };
    if !matches!(s.request(Request::Batch(choice))?, Reply::Output) {
        return Err(BAD.into());
    }
    let data = s.receive(MAX_OUTPUT, false)?;
    let valid = match choice {
        0 => data.starts_with(b"%PDF-") && data.len() < bytes.len(),
        1..=4 => data.starts_with(b"PK\x03\x04"),
        5 => std::str::from_utf8(&data).is_ok(),
        _ => false,
    };
    if !valid {
        return Err(BAD.into());
    }
    Ok(Some(data.into()))
}

fn read_frame(io: &mut UnixStream, limit: usize) -> Result<Vec<u8>> {
    let mut size = [0; 4];
    io.read_exact(&mut size)?;
    read_payload(io, size, limit)
}

// End of a strip is a clean socket close between requests. A partial length
// or payload is still an error and must never be treated as a completed job.
fn next_request(io: &mut UnixStream) -> Result<Option<Request>> {
    let mut size = [0; 4];
    if io.read(&mut size[..1])? == 0 {
        return Ok(None);
    }
    io.read_exact(&mut size[1..])?;
    Ok(Some(serde_json::from_slice(&read_payload(
        io, size, 65536,
    )?)?))
}
fn read_payload(io: &mut UnixStream, size: [u8; 4], limit: usize) -> Result<Vec<u8>> {
    let len = u32::from_le_bytes(size) as usize;
    if len > limit {
        return Err(BAD.into());
    }
    let mut data = vec![0; len];
    io.read_exact(&mut data)?;
    Ok(data)
}
fn write_frame(io: &mut UnixStream, data: &[u8]) -> Result<()> {
    io.write_all(&u32::try_from(data.len())?.to_le_bytes())?;
    io.write_all(data)?;
    Ok(())
}

fn process<'a>(
    e: &'a Engine,
    job: Request,
    strip: &mut Option<pdfium_render::prelude::PdfDocument<'a>>,
    info: &PageInfo<'a>,
) -> Result<(Reply, Vec<u8>)> {
    let bytes = info.source.bytes();
    // Rendering, page geometry and editable previews only read the same
    // validated, immutable document. No editing or batch jobs share it.
    if strip.is_none() && job.reusable() {
        if e.1.borrow().is_empty() {
            info.source.prepare().map_err(opening_error)?;
        }
        *strip = Some(e.open(bytes)?);
    }
    match job {
        Request::Prepare => {
            let doc = strip.as_ref().ok_or(BAD)?;
            let allowed = Engine::unprotected(doc, bytes)
                && crate::visible_box(&doc.pages().get(0)?).is_some();
            Ok((Reply::Editable(allowed), vec![]))
        }
        Request::Revision | Request::Append(_) | Request::Rewind(_) => Err(BAD.into()),
        Request::Find(q) => Ok((Reply::Found(e.find(bytes, &q)?), vec![])),
        Request::Preview(requested, clamp, frame) => {
            let doc = strip.as_ref().ok_or(BAD)?;
            let page = if clamp {
                requested.min(doc.pages().len() - 1).max(0)
            } else {
                requested
            };
            let mut preview =
                Engine::preview_indexed(doc, &info.source, page, frame == Frame::PhotoDrop)?;
            preview.inspection = Some(e.inspect_with(Some(doc), page, &preview, info));
            if bytes.len() >= 4 << 20 && info.groups.get() == Some(&false) {
                preview.prepared =
                    crate::Prepared::indexed(doc, page, &preview, Some(&info.source));
            }
            if bytes.len() >= 4 << 20 && preview.drag_layers.is_none() && frame != Frame::Neighbour
            {
                preview.drag_layers = crate::DragLayers::prepare(doc, page, &preview);
            }
            let rgba = std::mem::take(&mut preview.rgba);
            Ok((Reply::Preview(Box::new(preview)), rgba))
        }
        Request::Count => Ok((Reply::Count(e.page_count(bytes)?), vec![])),
        Request::Sizes => Ok((
            Reply::Sizes(Engine::open_page_sizes(
                strip.as_ref().ok_or(BAD)?,
                info.units(),
            )?),
            vec![],
        )),
        Request::Rotations => Ok((Reply::Rotations(e.page_rotations(bytes)?), vec![])),
        Request::Lift(page, index) => {
            let mut data =
                crate::DragLayers::single(strip.as_ref().ok_or(BAD)?, bytes, page, index)?;
            data.below.extend_from_slice(&data.photos);
            Ok((
                Reply::Image(data.size[0] as u32, data.size[1] as u32),
                data.below,
            ))
        }
        Request::Layer(page, elements, bounds, background) => {
            let bitmap = e.workspace_layer(bytes, page, &elements, bounds, background, None)?;
            Ok((
                Reply::Image(bitmap.width(), bitmap.height()),
                bitmap.into_raw(),
            ))
        }
        Request::Render(page, width) => {
            let bitmap = Engine::render_open_page(strip.as_ref().ok_or(BAD)?, page, width)?;
            Ok((
                Reply::Image(bitmap.width(), bitmap.height()),
                bitmap.into_raw(),
            ))
        }
        Request::Batch(code) => {
            let data = match code {
                0 => {
                    let small = e.page_op(bytes, 0, PageOp::Compress)?;
                    if small.len() >= bytes.len() {
                        return Ok((Reply::NoReduction, vec![]));
                    }
                    small.to_vec()
                }
                1..=4 => e.office(
                    bytes,
                    [
                        Office::WordTables,
                        Office::Excel,
                        Office::Slides,
                        Office::SlideImages,
                    ][code - 1],
                )?,
                5 => e.export_text(bytes, &AtomicBool::new(false))?.into_bytes(),
                _ => return Err(BAD.into()),
            };
            if data.len() > MAX_OUTPUT {
                return Err(BAD.into());
            }
            Ok((Reply::Output, data))
        }
    }
}

thread_local! {
    static PROGRESS:std::cell::RefCell<Option<UnixStream>>=const{std::cell::RefCell::new(None)};
}
pub(crate) fn page_checkpoint() -> Result<()> {
    PROGRESS.with(|stream| {
        if let Some(io) = stream.borrow_mut().as_mut() {
            write_frame(io, &[])?;
        }
        Ok(())
    })
}

/// Entry point of the signed helper only. A private socket, inherited as
/// descriptor zero, is the sole source and destination of document data.
pub fn serve() -> Result<()> {
    let exe = std::env::current_exe()?;
    if !exe.ends_with(BUNDLE) {
        return Err(BAD.into());
    }
    let lib = exe
        .ancestors()
        .nth(2)
        .ok_or(BAD)?
        .join("Frameworks/libpdfium.dylib");
    // SAFETY: the launcher owns the other socket. Require a connected Unix
    // stream before taking ownership. The helper does not use std::io::stdin.
    let mut io = unsafe { UnixStream::from_raw_fd(0) };
    io.peer_addr()?;
    let password = String::from_utf8(read_frame(&mut io, 4096)?)?;
    let e = Engine::load(&lib)?;
    let checks = crate::pdf_depth::Checks::default();
    let mut pass = Some(password);
    let mut pending: Option<PendingRevision> = None;
    loop {
        let (bytes, deferred) = if let Some(patch) = pending.take() {
            (patch.data, patch.index)
        } else {
            let mut size = [0; 4];
            io.read_exact(&mut size)?;
            let len = u32::from_le_bytes(size) as usize;
            if !(1..=MAX_INPUT).contains(&len) {
                return Err(BAD.into());
            }
            let mut bytes: Snapshot = std::iter::repeat_n(0u8, len).collect();
            io.read_exact(Arc::get_mut(&mut bytes).ok_or(BAD)?)?;
            (bytes, None)
        };
        if let Some(password) = pass.take().filter(|s| !s.is_empty()) {
            e.1.borrow_mut()
                .insert(Sha256::digest(&bytes).into(), password);
        }
        // All PDFium handles die before the next input. A section can
        // extend only this reader's own independently validated table.
        let again = checks.scope(|| {
            crate::with_snapshot(&bytes, || {
                let info = PageInfo::new(&bytes);
                if let Some((doc, cost)) = deferred {
                    crate::pdf_depth::append::mark(&bytes, cost);
                    info.source.resume(doc);
                }
                serve_revision(&e, &info, &mut io, &mut pending)
            })
        })?;
        if !again {
            return Ok(());
        }
    }
}

struct PendingRevision {
    data: Snapshot,
    index: Option<(lopdf::Document, crate::pdf_depth::append::Cost)>,
}

fn serve_revision<'a>(
    e: &'a Engine,
    info: &PageInfo<'a>,
    io: &mut UnixStream,
    pending: &mut Option<PendingRevision>,
) -> Result<bool> {
    let mut strip = None;
    while let Some(req) = next_request(io)? {
        if let Request::Rewind(len) = req {
            let bytes = info.source.bytes();
            if len < 16 << 20
                || len >= bytes.len()
                || bytes.len() - len > crate::pdf_depth::append::MAX_PATCH
                || strip.is_none()
                || !e.1.borrow().is_empty()
            {
                return Err(BAD.into());
            }
            drop(strip);
            let data = crate::image_move::snapshot::extend(&bytes[..len], &[])?;
            let index = if let Some(mut doc) = info.source.take_deferred() {
                crate::pdf_depth::append::rewind(&mut doc, bytes, &data)?.map(|cost| (doc, cost))
            } else {
                None
            };
            *pending = Some(PendingRevision { data, index });
            return Ok(true);
        }
        if let Request::Append(prefix) = req {
            let bytes = info.source.bytes();
            if prefix != bytes.len() || strip.is_none() || !e.1.borrow().is_empty() {
                return Err(BAD.into());
            }
            drop(strip);
            let section = read_frame(io, crate::pdf_depth::append::MAX_PATCH)?;
            let data = crate::image_move::snapshot::extend(bytes, &section)?;
            let index = if let Some(mut doc) = info.source.take_deferred() {
                crate::pdf_depth::append::advance(&mut doc, bytes, &data)?.map(|cost| (doc, cost))
            } else {
                None
            };
            *pending = Some(PendingRevision { data, index });
            return Ok(true);
        }
        if matches!(req, Request::Revision) {
            if strip.is_none() || !e.1.borrow().is_empty() {
                return Err(BAD.into());
            }
            return Ok(true);
        }
        let keep = req.reusable();
        if !keep {
            strip = None;
        }
        let preview = matches!(req, Request::Preview(..));
        let opening = preview || matches!(req, Request::Prepare | Request::Count);
        if matches!(req, Request::Batch(..) | Request::Find(..)) {
            PROGRESS.set(Some(io.try_clone()?));
        }
        let (mut reply, payload) = match process(e, req, &mut strip, info) {
            Ok(ok) => ok,
            Err(error) => (Reply::failure(opening, preview, error.as_ref()), Vec::new()),
        };
        let contours = match &mut reply {
            Reply::Preview(p) => Some(take_contours(&mut p.graphics)?),
            _ => None,
        };
        let mut json = serde_json::to_vec(&reply)?;
        if json.len() > META {
            // Optional editing hints must never displace essential page data.
            if let Reply::Preview(p) = &mut reply {
                p.prepared = Default::default();
                p.drag_layers = None;
                json = serde_json::to_vec(&reply)?;
            }
        }
        if json.len() > META {
            return Err(BAD.into());
        }
        write_frame(io, &json)?;
        if let Some(data) = contours {
            write_frame(io, &data)?;
        }
        if matches!(reply, Reply::Image(..) | Reply::Preview(..) | Reply::Output) {
            write_frame(io, &payload)?;
            if let Reply::Preview(p) = &reply {
                if let Some(layers) = &p.drag_layers {
                    write_frame(io, &layers.below)?;
                    write_frame(io, &layers.photos)?;
                }
            }
        }
        if !keep {
            // Wait for acknowledgement or caller teardown.
            let mut end = [0u8];
            let _ = io.read(&mut end);
            return Ok(false);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outer_mount_alias_is_allowed_but_a_redirected_helper_is_not() -> Result<()> {
        let temp = std::env::temp_dir().join(format!("studio-reader-{}", std::process::id()));
        std::fs::create_dir(&temp)?;
        let bundle = temp.join("Test.app");
        let alias = temp.join("alias");
        let file = bundle.join("Contents").join(BUNDLE);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, b"test")?;
        std::os::unix::fs::symlink(&bundle, &alias)?;
        assert_eq!(bundled_reader(&alias)?, file.canonicalize()?);
        let other = temp.join("other");
        std::fs::rename(&file, &other)?;
        std::os::unix::fs::symlink(other, &file)?;
        assert!(bundled_reader(&alias).is_err());
        std::fs::remove_dir_all(&temp)?;
        Ok(())
    }

    #[test]
    fn binary_contours_round_trip_exactly_and_reject_invalid_frames() -> Result<()> {
        let photo: Graphic = serde_json::from_value(serde_json::json!({
            "kind":"Background", "bounds":[0.,0.,5.,5.], "indices":[0], "children":[], "hit":null
        }))?;
        let shape: Graphic = serde_json::from_value(serde_json::json!({
            "kind":"Shape", "bounds":[0.,0.,5.,5.], "indices":[1], "children":[],
            "hit":{"points":[[0.125,-0.5],[1.33333,2.1],[5.,5.]],"interior":true,"radius":0.5,"masks":[]}
        }))?;
        let original = vec![shape.clone(), photo, shape];
        let mut metadata = original.clone();
        let data = take_contours(&mut metadata)?;
        assert_eq!(data.len(), 2 * (4 + 3 * 8));
        let mut received: Vec<Graphic> = serde_json::from_slice(&serde_json::to_vec(&metadata)?)?;
        restore_contours(&mut received, &data)?;
        assert_eq!(received, original);
        assert!(restore_contours(&mut received, &data).is_err());
        for len in 0..data.len() {
            assert!(restore_contours(&mut metadata.clone(), &data[..len]).is_err());
        }
        let mut bad = data.clone();
        bad[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(restore_contours(&mut metadata.clone(), &bad).is_err());
        assert!(restore_contours(&mut metadata.clone(), &u32::MAX.to_le_bytes()).is_err());
        assert!(restore_contours(&mut [], &data).is_err());
        Ok(())
    }

    #[test]
    fn strip_closure_only_between_complete_frames() -> Result<()> {
        for cut in 0..5 {
            let (mut client, mut worker) = UnixStream::pair()?;
            client.write_all(&[1, 0, 0, 0][..cut])?;
            drop(client);
            if cut == 0 {
                assert!(next_request(&mut worker)?.is_none());
            } else {
                assert!(next_request(&mut worker).is_err());
            }
        }
        Ok(())
    }
    #[test]
    fn preview_failure_preserves_only_the_code_and_password_has_priority() -> Result<()> {
        use crate::Incident;
        let error = Incident::Preview.classify("File riservato /esempio/privato.pdf");
        let preview = Request::Preview(0, false, Frame::Full);
        let wire = serde_json::to_vec(&Reply::failure(false, true, error.as_ref()))?;
        assert_eq!(wire, br#""PreviewFailed""#);
        let from_wire = || serde_json::from_slice::<Reply>(&wire).unwrap();
        let err = from_wire().result(&preview).err().unwrap();
        assert_eq!(Incident::from_error(err.as_ref()), Some(Incident::Preview));
        assert_eq!(err.to_string(), INVALID);
        let mismatch = from_wire().result(&Request::Count).err().unwrap();
        assert_eq!(mismatch.to_string(), BAD);
        assert!(Incident::from_error(mismatch.as_ref()).is_none());
        let locked = Reply::failure(true, true, &Locked)
            .result(&preview)
            .err()
            .unwrap();
        assert!(locked.is::<Locked>());
        assert!(Incident::from_error(locked.as_ref()).is_none());
        let other = Incident::SaveWrite.classify("PreviewFailed");
        let plain: Box<dyn std::error::Error> = "PreviewFailed".into();
        for (request, e) in [(false, error), (true, other), (true, plain)] {
            assert!(matches!(
                Reply::failure(false, request, e.as_ref()),
                Reply::Failed
            ));
        }
        Ok(())
    }

    #[test]
    fn early_preparation_preserves_the_password_prompt() {
        assert!(Request::Prepare.reusable());
        assert!(Reply::Locked
            .result(&Request::Prepare)
            .err()
            .unwrap()
            .is::<Locked>());
        assert!(Reply::UnsupportedProtection
            .result(&Request::Prepare)
            .err()
            .unwrap()
            .is::<UnsupportedProtection>());
        assert!(Reply::PreviewFailed.result(&Request::Prepare).is_err());
    }

    #[test]
    fn opening_classifies_only_explicit_password_failures() {
        use lopdf::encryption::DecryptionError as Decrypt;
        use pdfium_render::prelude::{
            PdfiumError::PdfiumLibraryInternalError as Pdf, PdfiumInternalError as Code,
        };
        for error in [
            opening_error(Pdf(Code::PasswordError).into()),
            opening_error(lopdf::Error::Decryption(Decrypt::IncorrectPassword).into()),
            opening_error(Decrypt::IncorrectPassword.into()),
        ] {
            assert!(error.is::<Locked>());
            assert!(matches!(
                Reply::failure(true, false, error.as_ref()),
                Reply::Locked
            ));
        }
        for error in [
            opening_error(Pdf(Code::SecurityError).into()),
            opening_error(lopdf::Error::Decryption(Decrypt::UnsupportedRevision).into()),
            opening_error(Decrypt::UnsupportedEncryption.into()),
        ] {
            let failed = Reply::failure(true, true, error.as_ref());
            assert!(matches!(failed, Reply::UnsupportedProtection));
            let message = failed
                .result(&Request::Preview(0, false, Frame::Full))
                .err()
                .unwrap();
            assert!(message.is::<UnsupportedProtection>());
        }
        for error in [
            opening_error(Pdf(Code::FormatError).into()),
            opening_error(Decrypt::MissingOwnerPassword.into()),
            opening_error(TIME.into()),
            opening_error("PasswordError".into()),
        ] {
            assert!(matches!(
                Reply::failure(true, false, error.as_ref()),
                Reply::Failed
            ));
        }
        assert_eq!(
            Reply::Locked
                .result(&Request::Sizes)
                .err()
                .unwrap()
                .to_string(),
            BAD
        );
    }

    #[test]
    fn protocol_rejects_oversize_and_truncated_frames() -> Result<()> {
        for len in [5, u32::MAX] {
            let (mut a, mut b) = UnixStream::pair()?;
            a.write_all(&len.to_le_bytes())?;
            drop(a);
            assert!(read_frame(&mut b, 16).is_err());
        }
        Ok(())
    }
    #[test]
    fn idle_reader_is_scoped_to_one_snapshot_and_expires() -> Result<()> {
        let pool = PageReader::default();
        let bytes: Snapshot = Arc::from(b"un documento".as_slice());
        let other: Snapshot = Arc::from(&bytes[..]);
        let cancel = AtomicBool::new(false);
        let session = || -> Result<Session<'_>> {
            let (io, _) = UnixStream::pair()?;
            let child = Command::new("/bin/sleep").arg("20").spawn()?;
            Ok(Session {
                connection: Connection { io, child },
                cancel: Some(&cancel),
                retry_until: None,
                deadline: Instant::now(),
            })
        };
        pool.park(&bytes, session()?);
        cancel.store(true, Ordering::Release);
        let recycled = pool.take(&bytes).unwrap();
        assert!(recycled.cancel.is_none());
        assert!(recycled.deadline > Instant::now());
        assert!(pool.take(&bytes).is_none());
        pool.park(&bytes, recycled);
        assert!(pool.take(&other).is_none());
        pool.park(&bytes, session()?);
        pool.0.lock().unwrap().idle.as_mut().unwrap().since -= IDLE_TIMEOUT;
        assert!(pool.take(&bytes).is_none());
        assert_eq!(Arc::strong_count(&bytes), 1);
        Ok(())
    }

    #[test]
    fn watchdog_terminates_stalled_child() -> Result<()> {
        let (io, _other) = UnixStream::pair()?;
        let child = Command::new("/bin/sleep").arg("20").spawn()?;
        let now = Instant::now();
        io.set_read_timeout(Some(Duration::from_millis(20)))?;
        let mut s = Session {
            connection: Connection { io, child },
            cancel: None,
            retry_until: Some(now + Duration::from_millis(100)),
            deadline: now + Duration::from_millis(100),
        };
        assert!(s.request(Request::Sizes).is_err());
        assert_eq!(s.deadline, now + Duration::from_millis(100));
        drop(s);
        assert!(now.elapsed() < Duration::from_secs(2));
        Ok(())
    }
}
