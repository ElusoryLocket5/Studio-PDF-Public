//! Interfaccia stretta per il processo di lettura. Il chiamante sceglie il
//! documento e la destinazione. Al processo isolato non passano percorsi.
use crate::{
    pdf_pixels, Element, Engine, Field, Graphic, Office, PageOp, Preview, Result, Snapshot,
};
use image::RgbaImage;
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
use std::time::{Duration, Instant};

pub const MAX_INPUT: usize = 256 << 20;
const MAX_OUTPUT: usize = 128 << 20;
const META: usize = 32 << 20;
const SECONDS: u64 = 12;
const BAD: &str = "Risposta del lettore PDF non valida.";
const TIME: &str = "Lettura interrotta per tempo o memoria. La copia precedente è intatta.";
const INVALID: &str = "Documento non leggibile. Nessuna modifica applicata.";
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

impl Engine {
    pub fn inspect_page(&self, bytes: &[u8], page: i32, p: &Preview) -> Inspection {
        let mut fields = Vec::new();
        if !p.read_only && p.may_have_fields {
            fields = self.fields(bytes, page).unwrap_or_default();
            fields.extend(self.ink_signatures(bytes, page).unwrap_or_default());
        }
        let groups = self.element_groups(bytes, page).unwrap_or_default();
        let targets = self
            .grouped_path_targets(bytes, page, &p.items, &groups)
            .unwrap_or_default();
        let lines = self
            .fragment_lines(bytes, page, &p.items)
            .unwrap_or_default();
        Inspection {
            fields,
            groups,
            targets,
            lines,
            unit: self.user_unit(bytes, page),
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
    let contents = exe.parent().and_then(|p| p.parent()).ok_or(BAD)?;
    let path = contents.join(BUNDLE);
    if path.canonicalize()? != path || !path.is_file() {
        return Err("Lettore PDF non disponibile.".into());
    }
    Ok(Some(path))
}
pub fn packaged() -> Result<bool> {
    Ok(executable()?.is_some())
}

#[derive(Serialize, Deserialize)]
enum Request {
    Find(String),
    Preview(i32, bool),
    Render(i32, i32),
    Layer(i32, Vec<Element>, [f32; 4], bool),
    Count,
    Sizes,
    Rotations,
    Batch(usize),
}

#[derive(Serialize, Deserialize)]
enum Reply {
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
                if !matches!(req, Request::Count | Request::Preview(..)) =>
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
        && p.graphics.len() <= 100_000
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
    io: UnixStream,
    child: Child,
    deadline: Instant,
    cancel: Option<&'a AtomicBool>,
}
impl Drop for Session<'_> {
    fn drop(&mut self) {
        let _ = self.io.shutdown(std::net::Shutdown::Both);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "macos")]
fn within_memory(pid: u32) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: proc_pidinfo fills exactly size bytes on success. Never read a partial record.
    unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        ) == size
            && info.assume_init().pti_resident_size <= 768 * 1024 * 1024
    }
}
#[cfg(not(target_os = "macos"))]
fn within_memory(_: u32) -> bool {
    true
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
        let Some(exe) = executable()? else {
            return Ok(None);
        };
        if bytes.is_empty() || bytes.len() > MAX_INPUT {
            return Err(INVALID.into());
        }
        let (io, other) = UnixStream::pair()?;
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
            io,
            child,
            cancel,
            deadline: Instant::now() + Duration::from_secs(SECONDS),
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
        if Instant::now() >= self.deadline || !within_memory(self.child.id()) {
            return Err(TIME.into());
        }
        Ok(())
    }
    fn transfer(
        &mut self,
        size: usize,
        mut step: impl FnMut(&mut UnixStream, usize) -> io::Result<usize>,
    ) -> Result<()> {
        let mut pos = 0;
        while pos < size {
            self.check()?;
            match step(&mut self.io, pos) {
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
        self.deadline = Instant::now() + Duration::from_secs(SECONDS);
        let frame = serde_json::to_vec(&req)?;
        if frame.len() > 65_536 {
            return Err("Ricerca troppo lunga.".into());
        }
        self.send(&frame)?;
        let max = match req {
            Request::Count | Request::Render(..) | Request::Layer(..) | Request::Batch(..) => 1024,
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
    pub(crate) fn preview(&mut self, page: i32, clamp: bool) -> Result<(Preview, i32)> {
        let Reply::Preview(mut p) = self.request(Request::Preview(page, clamp))? else {
            return Err(BAD.into());
        };
        if !valid(&p) || !clamp && !(0..p.pages).contains(&page) {
            return Err(BAD.into());
        }
        let n = pdf_pixels::input(p.size[0].try_into()?, p.size[1].try_into()?)?;
        p.rgba = self.receive(n, true)?;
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
    bytes: &'a [u8],
    job: Request,
    strip: &mut Option<pdfium_render::prelude::PdfDocument<'a>>,
) -> Result<(Reply, Vec<u8>)> {
    match job {
        Request::Find(q) => Ok((Reply::Found(e.find(bytes, &q)?), vec![])),
        Request::Preview(requested, clamp) => {
            let (mut preview, page) = if clamp {
                e.navigation_preview(bytes, requested)?
            } else {
                (e.preview(bytes, requested)?, requested)
            };
            preview.inspection = Some(e.inspect_page(bytes, page, &preview));
            let rgba = std::mem::take(&mut preview.rgba);
            Ok((Reply::Preview(Box::new(preview)), rgba))
        }
        Request::Count => Ok((Reply::Count(e.page_count(bytes)?), vec![])),
        Request::Sizes => Ok((Reply::Sizes(e.page_sizes(bytes)?), vec![])),
        Request::Rotations => Ok((Reply::Rotations(e.page_rotations(bytes)?), vec![])),
        Request::Layer(page, elements, bounds, background) => {
            let bitmap = e.workspace_layer(bytes, page, &elements, bounds, background, None)?;
            Ok((
                Reply::Image(bitmap.width(), bitmap.height()),
                bitmap.into_raw(),
            ))
        }
        Request::Render(page, width) => {
            if strip.is_none() {
                *strip = Some(e.open(bytes)?);
            }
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
    let bytes = read_frame(&mut io, MAX_INPUT)?;
    let e = Engine::load(&lib)?;
    if !password.is_empty() {
        e.1.borrow_mut()
            .insert(Sha256::digest(&bytes).into(), password);
    }
    let mut strip = None;
    while let Some(req) = next_request(&mut io)? {
        let keep = matches!(req, Request::Render(..));
        if !keep {
            strip = None;
        }
        let preview = matches!(req, Request::Preview(..));
        let opening = preview || matches!(req, Request::Count);
        if matches!(req, Request::Batch(..) | Request::Find(..)) {
            PROGRESS.set(Some(io.try_clone()?));
        }
        let (reply, payload) = match process(&e, &bytes, req, &mut strip) {
            Ok(ok) => ok,
            Err(error) => (Reply::failure(opening, preview, error.as_ref()), Vec::new()),
        };
        let json = serde_json::to_vec(&reply)?;
        if json.len() > META {
            return Err(BAD.into());
        }
        write_frame(&mut io, &json)?;
        if matches!(reply, Reply::Image(..) | Reply::Preview(..) | Reply::Output) {
            write_frame(&mut io, &payload)?;
        }
        if !keep {
            // Wait for acknowledgement or caller teardown.
            let mut end = [0u8];
            let _ = io.read(&mut end);
            return Ok(());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let preview = Request::Preview(0, false);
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
            let message = failed.result(&Request::Preview(0, false)).err().unwrap();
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
    fn watchdog_terminates_stalled_child() -> Result<()> {
        let (io, _other) = UnixStream::pair()?;
        let child = Command::new("/bin/sleep").arg("20").spawn()?;
        let now = Instant::now();
        io.set_read_timeout(Some(Duration::from_millis(20)))?;
        let mut s = Session {
            io,
            child,
            cancel: None,
            deadline: now + Duration::from_millis(100),
        };
        assert!(s.receive(1, true).is_err());
        drop(s);
        assert!(now.elapsed() < Duration::from_secs(2));
        Ok(())
    }
}
