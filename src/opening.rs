//! Only a completed first page may change the active tab. The reader owns
//! the snapshot until then. No AppKit object ever crosses the thread boundary.
use super::*;
use crate::language::tr;
use std::{
    io::Read,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, TryRecvError},
    },
    time::{Duration, Instant},
};
use studio_pdf::{worker::MAX_INPUT, Incident, ReadAccess};

#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    size: AtomicUsize,
    read: AtomicUsize,
}

impl Progress {
    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(tr("Apertura annullata.").into());
        }
        Ok(())
    }

    fn snapshot(&self, path: &Path) -> Result<Snapshot> {
        self.check()?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // A FIFO disguised as a PDF must not wait forever for a writer.
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = options.open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(tr("Scegli un documento PDF.").into());
        }
        if meta.len() > MAX_INPUT as u64 {
            return Err(tr("Il PDF supera il limite di 256 MiB.").into());
        }
        self.check()?;
        let len = meta.len() as usize;
        self.size.store(len, Ordering::Relaxed);
        // Allocate directly in the final Arc. A growable Vec followed by
        // Vec -> Arc temporarily duplicates even a 256 MiB file.
        let mut bytes: Snapshot = std::iter::repeat_n(0u8, len).collect();
        let data = Arc::get_mut(&mut bytes).ok_or("Snapshot condiviso prima della lettura.")?;
        for chunk in data.chunks_mut(1024 * 1024) {
            self.check()?;
            file.read_exact(chunk)?;
            self.read.fetch_add(chunk.len(), Ordering::Relaxed);
        }
        self.check()?;
        if file.read(&mut [0])? != 0 || file.metadata()?.modified()? != meta.modified()? {
            return Err(tr("Il PDF è cambiato durante la lettura. Riaprilo.").into());
        }
        Ok(bytes)
    }
}

pub(super) fn read_pdf(path: &Path) -> Result<Snapshot> {
    Progress::default().snapshot(path)
}

enum Loaded {
    Locked(Snapshot),
    Ready(
        Snapshot,
        Box<View>,
        Option<ReadAccess>,
        studio_pdf::worker::PageReader,
    ),
}

struct Failure(String, Option<Incident>);

type Reply = std::result::Result<Loaded, Failure>;

enum Source {
    File,
    Retry(Snapshot, String),
}

fn prepare(ctx: &Context, path: &Path, source: Source, progress: &Progress) -> Result<Loaded> {
    let (bytes, mut password) = match source {
        Source::File => (progress.snapshot(path)?, String::new()),
        Source::Retry(snapshot, password) => (snapshot, password),
    };
    let pages = studio_pdf::worker::PageReader::default();
    let preview = (|| {
        progress.check()?;
        let reader = Engine::load(&library()?)?;
        let (preview, access) =
            reader.opening_reader(&bytes, &progress.cancel, &password, &pages)?;
        progress.check()?;
        // As in the continuous view, convert the bitmap and compile the
        // interactive page before notifying the main thread.
        let view = View::from_preview(ctx, &reader, &bytes, 0, preview);
        Ok::<_, Box<dyn std::error::Error>>((view, access))
    })();
    workflows::clear_secret(&mut password);
    match preview {
        Ok((first, access)) => Ok(Loaded::Ready(bytes, Box::new(first), access, pages)),
        Err(e) if e.is::<studio_pdf::worker::Locked>() => Ok(Loaded::Locked(bytes)),
        Err(e) => Err(e),
    }
}

pub(super) struct Job {
    path: PathBuf,
    started: Instant,
    progress: Arc<Progress>,
    reply: mpsc::Receiver<Reply>,
    retry: bool,
    convert: Option<&'static str>,
    #[cfg(unix)]
    pub(super) forwarded: Option<instance::Request>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Release);
    }
}

impl Studio {
    pub(super) fn opening_busy(&self) -> bool {
        self.opening.is_some() || open_events::choosing()
    }

    pub(super) fn start_open(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        convert: Option<&'static str>,
    ) -> Result<()> {
        self.begin_read(ctx, path, Source::File, convert)
    }

    pub(super) fn retry_open(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        snapshot: Snapshot,
        password: String,
    ) -> Result<()> {
        self.begin_read(ctx, path, Source::Retry(snapshot, password), None)
    }

    fn begin_read(
        &mut self,
        ctx: &Context,
        path: PathBuf,
        source: Source,
        convert: Option<&'static str>,
    ) -> Result<()> {
        if self.opening_busy() {
            return Err(tr("Apertura già in corso.").into());
        }
        self.pause_update_installation();
        let (sender, reply) = mpsc::channel();
        let job = Job {
            path,
            reply,
            convert,
            started: Instant::now(),
            progress: Arc::default(),
            retry: matches!(source, Source::Retry(..)),
            #[cfg(unix)]
            forwarded: None,
        };
        let wake = ctx.clone();
        let file = job.path.clone();
        let progress = job.progress.clone();
        std::thread::Builder::new()
            .name("PDF open".into())
            .spawn(move || {
                let result = prepare(&wake, &file, source, &progress)
                    .map_err(|e| Failure(e.to_string(), Incident::from_error(e.as_ref())));
                let _ = sender.send(result);
                wake.request_repaint();
            })?;
        self.opening = Some(job);
        self.error = false;
        self.status.clear();
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn finish_open(&mut self, ctx: &Context) -> Result<()> {
        let Some(job) = &self.opening else {
            return Ok(());
        };
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            job.progress.cancel.store(true, Ordering::Release);
        }
        let result = match job.reply.try_recv() {
            Err(TryRecvError::Empty) => return Ok(()),
            Err(TryRecvError::Disconnected) => {
                Err(Failure(tr("Lettura del PDF interrotta.").into(), None))
            }
            Ok(value) => value,
        };
        let job = self.opening.take().unwrap();
        ctx.request_repaint();
        #[cfg(unix)]
        if let (Some(owner), Some(request)) = (&self.instance, job.forwarded.as_ref()) {
            owner.acknowledge(request)?;
        }
        // Esc may race the final response. Discard even a valid preview then.
        if job.progress.cancel.load(Ordering::Acquire) {
            self.status = tr("Apertura annullata.").into();
            self.ui.tip = Some(ctx.input(|i| i.time) + 2.);
            return Ok(());
        }
        let name = job.path.file_stem().unwrap_or_default().to_string_lossy();
        match result {
            Err(Failure(message, code)) => Err(match code {
                Some(incident) => incident.classify(message),
                None => message.into(),
            }),
            Ok(Loaded::Locked(bytes)) => {
                let title = if language::english() {
                    format!("Open {name}")
                } else {
                    format!("Apri {name}")
                };
                let mut dialog = Dialog::new("openpassword", &title, "");
                // Retry the same bytes even if the path has since been replaced.
                dialog.extra.opening = Some(bytes);
                dialog.extra.file = Some(job.path.clone());
                self.ui.dialog = Some(dialog);
                if job.retry {
                    return Err(tr("Password rifiutata. Verifica la password di apertura di questa copia del PDF e riprova.").into());
                }
                Ok(())
            }
            Ok(Loaded::Ready(bytes, view, access, pages)) => {
                let mut doc = Document::new(&name, bytes);
                doc.path = Some(job.path.clone());
                if let Some(access) = access {
                    access.attach(&self.engine);
                }
                if !view.read_only && !view.encrypted {
                    pages.prepare_edits(doc.history.current());
                }
                self.adopt_document(doc, *view);
                self.ui.page_cache.reader = pages;
                self.remember(job.path.clone());
                if let Some(cmd) = job.convert {
                    self.command(ctx, cmd)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn opening_ui(&self, ctx: &Context) {
        let Some(job) = &self.opening else { return };
        let p = &job.progress;
        // Allow short jobs to complete without flashing a progress panel.
        ctx.request_repaint_after(Duration::from_millis(100));
        let modal = egui::Modal::new(Id::new("pdf-open"));
        if job.started.elapsed() < Duration::from_millis(180) {
            modal
                .frame(Frame::NONE)
                .backdrop_color(Color32::TRANSPARENT)
                .show(ctx, |_| {});
            return;
        }
        modal.show(ctx, |ui| {
            ui.set_width(310.);
            let total = p.size.load(Ordering::Relaxed);
            let read = p.read.load(Ordering::Relaxed);
            ui.strong(tr("Apertura PDF"));
            ui.add(
                Label::new(
                    job.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref(),
                )
                .truncate(),
            );
            if total != 0 && read < total {
                ui.add(ProgressBar::new(read as f32 / total as f32).show_percentage());
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(if total == 0 && !job.retry {
                        tr("Lettura del file…")
                    } else {
                        tr("Preparazione della prima pagina…")
                    });
                });
            }
            ui.add_space(6.);
            if ui
                .add_enabled(
                    !p.cancel.load(Ordering::Acquire),
                    Button::new(tr("Annulla")),
                )
                .clicked()
            {
                p.cancel.store(true, Ordering::Release);
            }
        });
    }

    #[cfg(test)]
    pub(super) fn wait_for_open(&mut self, ctx: &Context) -> Result<()> {
        let start = Instant::now();
        while self.opening.is_some() {
            self.finish_open(ctx)?;
            if start.elapsed() > Duration::from_secs(30) {
                return Err("Timeout apertura di prova".into());
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn open_path(&mut self, ctx: &Context, path: PathBuf) -> Result<()> {
        self.start_open(ctx, path, None)?;
        self.wait_for_open(ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    struct Fixture(PathBuf);
    impl Fixture {
        fn create() -> Result<Self> {
            let path = env::temp_dir().join(format!(
                "studio-pdf-open-{}-{}.pdf",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
            ));
            fs::File::create_new(&path)?;
            Ok(Self(path))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn size_and_cancellation_are_checked_before_allocating() -> Result<()> {
        let file = Fixture::create()?;
        let p = Progress::default();
        assert!(p.snapshot(&file.0).is_err());
        fs::OpenOptions::new()
            .write(true)
            .open(&file.0)?
            .set_len(MAX_INPUT as u64 + 1)?;
        assert!(p
            .snapshot(&file.0)
            .unwrap_err()
            .to_string()
            .contains("256 MiB"));
        assert_eq!(p.size.load(Ordering::Relaxed), 0);
        p.cancel.store(true, Ordering::Release);
        fs::write(&file.0, b"%PDF-1.7")?;
        assert!(p.snapshot(&file.0).is_err());
        assert_eq!(p.read.load(Ordering::Relaxed), 0);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn cancel_after_read_and_failed_open_leave_dirty_tab_intact() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        studio.refresh(&ctx, 0, 0)?;
        studio.docs[0].needs_save = true;
        let old = studio.current().history.current().clone();
        let file = Fixture::create()?;
        fs::write(&file.0, &old)?;
        let recent = studio.ui.recent.clone();
        studio.start_open(&ctx, file.0.clone(), None)?;
        assert!(!studio.ready_for_update());
        let job = studio.opening.as_ref().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while job.progress.read.load(Ordering::Relaxed) < old.len() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key: Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| studio.finish_open(ctx).unwrap(),
        );
        studio.wait_for_open(&ctx)?;
        assert_eq!(studio.status, tr("Apertura annullata."));
        fs::write(&file.0, b"%PDF-not-readable")?;
        assert!(studio.open_path(&ctx, file.0.clone()).is_err());
        assert_eq!(studio.docs.len(), 2);
        assert_eq!(studio.active, 0);
        assert!(studio.current().dirty());
        assert!(Arc::ptr_eq(&old, studio.current().history.current()));
        assert_eq!(studio.ui.recent, recent);
        Ok(())
    }

    /// One actual uncompressed scan per page. In the packaged test harness
    /// STUDIO_PDF_TEST_SCAN_MIB selects a larger load up to 250 MiB.
    fn scans(path: &Path, pages: i32) -> Result<()> {
        use lopdf::{dictionary, Object, Stream};
        let mut doc = lopdf::Document::with_version("1.7");
        let parent = doc.new_object_id();
        let content = doc.add_object(Stream::new(
            dictionary! {},
            b"q 540 0 0 540 36 126 cm /Scan Do Q".to_vec(),
        ));
        let mut kids = Vec::new();
        for n in 0..pages {
            let mut pixels = vec![n as u8; 1024 * 1024];
            for strip in pixels.chunks_mut(1024).step_by(32) {
                strip[12..985].fill(255);
            }
            let image = doc.add_object(Stream::new(
                dictionary! {
                    "Type"=>"XObject", "Subtype"=>"Image", "Width"=>1024, "Height"=>1024,
                    "ColorSpace"=>"DeviceGray", "BitsPerComponent"=>8
                },
                pixels,
            ));
            let page = doc.add_object(dictionary! {
                "Type"=>"Page", "Parent"=>parent, "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],
                "Resources"=>dictionary!{"XObject"=>dictionary!{"Scan"=>image}}, "Contents"=>content,
            });
            kids.push(Object::Reference(page));
        }
        doc.objects.insert(
            parent,
            Object::Dictionary(dictionary! {
                "Type"=>"Pages","Count"=>pages,"Kids"=>kids
            }),
        );
        let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
        doc.trailer.set("Root", catalog);
        doc.save(path)?;
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn finder_scans_open_without_blocking_or_mutating_the_source() -> Result<()> {
        let pages = env::var("STUDIO_PDF_TEST_SCAN_MIB").map_or(Ok(2), |s| s.parse::<i32>())?;
        assert!((1..=250).contains(&pages));
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let file = Fixture::create()?;
        scans(&file.0, pages)?;
        let digest = || -> Result<_> {
            let mut hash = Sha256::new();
            std::io::copy(&mut fs::File::open(&file.0)?, &mut hash)?;
            Ok(hash.finalize())
        };
        let before = digest()?;
        let bytes = fs::metadata(&file.0)?.len();
        assert!(bytes >= pages as u64 * 1024 * 1024);
        let started = Instant::now();
        open_events::enqueue_paths([file.0.clone()]);
        studio.receive_open_requests(&ctx, true);
        let dispatch = started.elapsed();
        assert!(studio.ui.empty && studio.opening.is_some());
        studio.wait_for_open(&ctx)?;
        let elapsed = started.elapsed();
        assert_eq!(studio.docs.len(), 1);
        assert!(!studio.current().dirty());
        assert_eq!(studio.current().path.as_ref(), Some(&file.0));
        let view = studio.view.as_ref().unwrap();
        assert_eq!(view.pages, pages);
        assert!(view.texture.size()[0] > 0);
        assert!(!view.items.is_empty());
        assert_eq!(before, Sha256::digest(studio.current().history.current()));
        assert_eq!(before, digest()?);
        eprintln!("{bytes} bytes, {pages} pages, dispatch {dispatch:?}, first page {elapsed:?}");
        Ok(())
    }
}
