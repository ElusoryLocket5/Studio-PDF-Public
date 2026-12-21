//! One-shot preparation of an editable, already inspected image page.
//! PDFium handles stay on the thread that opened them. Only a job, never
//! a document or page pointer, can cross the rendezvous channel.
use super::*;
use crate::{pdf_depth, Selection};
use pdfium_render::prelude::{PdfPage, PdfPageContentRegenerationStrategy, PdfPageObjectsCommon};
use std::sync::mpsc::{sync_channel, SyncSender};

type Task = Box<dyn for<'a> FnOnce(Option<PhotoSource<'a>>) + Send>;

pub(super) struct Warm {
    id: Weak<[u8]>,
    page: i32,
    image: usize,
    sender: SyncSender<Task>,
}

pub struct PhotoSource<'a> {
    data: &'a Snapshot,
    number: i32,
    pages: i32,
    image: usize,
    background: image::RgbaImage,
    page: PdfPage<'a>,
}

impl PhotoSource<'_> {
    /// Only the originating immutable page with precisely this photo hidden.
    pub(crate) fn backdrop(self, removed: &Selection) -> Option<image::RgbaImage> {
        (self.number == removed.page
            && Arc::ptr_eq(self.data, &removed.snapshot)
            && removed.indices() == [self.image]
            && !removed.is_group())
        .then_some(self.background)
    }

    pub fn transform(
        mut self,
        engine: &Engine,
        data: &Snapshot,
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
    ) -> Result<Snapshot> {
        if self.number != sel.page
            || !Arc::ptr_eq(self.data, data)
            || !Arc::ptr_eq(&sel.snapshot, data)
            || sel.indices() != [self.image]
            || sel.is_group()
        {
            return engine.transform(data, sel, from, to);
        }
        crate::operations::transform_matrix(from, to)?;
        engine.transform_image(
            data,
            sel,
            from,
            to,
            &mut self.page,
            (self.pages, Some(self.background)),
        )
    }
}

impl PageReader {
    pub fn prepare_photo(&self, library: PathBuf, sel: &Selection) {
        static BUSY: AtomicBool = AtomicBool::new(false);
        if sel.snapshot.len() < 16 << 20
            || sel.original_pixels.is_none()
            || sel.is_group()
            || sel.count() != 1
        {
            return;
        }
        let id = Arc::downgrade(&sel.snapshot);
        let number = sel.page;
        let image = sel.indices()[0];
        let (sender, ready) = sync_channel::<Task>(0);
        {
            let Ok(mut pool) = self.0.try_lock() else {
                return;
            };
            if pool
                .photo
                .as_ref()
                .is_some_and(|p| p.id.ptr_eq(&id) && p.page == number && p.image == image)
            {
                return;
            }
            pool.photo = None;
            if BUSY.swap(true, Ordering::AcqRel) {
                return;
            }
            pool.photo = Some(Warm {
                id: id.clone(),
                page: number,
                image,
                sender,
            });
        }
        let checks = self.1.clone();
        let pool = Arc::downgrade(&self.0);
        let launch = std::thread::Builder::new()
            .name("PDF photo source".into())
            .spawn(move || {
                struct Guard;
                impl Drop for Guard {
                    fn drop(&mut self) {
                        BUSY.store(false, Ordering::Release);
                    }
                }
                let _guard = Guard;
                let Some(data) = id.upgrade() else { return };
                let Ok(engine) = Engine::load(&library) else {
                    return;
                };
                checks.scope(|| {
                    crate::with_snapshot(&data, || {
                        // Don't parse unknown input speculatively. The source must have
                        // passed preflight, be unencrypted and still be the same Arc.
                        let deadline = Instant::now() + Duration::from_millis(700);
                        while !pdf_depth::append::known(&data) {
                            let pending = pool.upgrade().is_some_and(|p| {
                                p.lock().is_ok_and(|p| {
                                    p.preparing.as_ref().is_some_and(|(key, _)| key.ptr_eq(&id))
                                        && p.photo
                                            .as_ref()
                                            .is_some_and(|w| w.id.ptr_eq(&id) && w.page == number)
                                })
                            });
                            if !pending || Instant::now() >= deadline {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(6));
                        }
                        let Ok(doc) = engine.open_for_edit(&data) else {
                            return;
                        };
                        let Ok(mut page) = doc.pages().get(number) else {
                            return;
                        };
                        // Capture the same full-resolution backdrop that the commit
                        // compares pixel for pixel, including annotations and widgets.
                        page.set_content_regeneration_strategy(
                            PdfPageContentRegenerationStrategy::Manual,
                        );
                        let background = {
                            let Ok(mut object) = page.objects().get(image) else {
                                return;
                            };
                            if !object.is_active().unwrap_or(false)
                                || object.set_inactive().is_err()
                            {
                                return;
                            }
                            let Ok(bitmap) = crate::pdf_pixels::render(&page, 1654, 2048, true)
                            else {
                                return;
                            };
                            if object.set_active().is_err() {
                                return;
                            }
                            bitmap
                        };
                        if let Ok(task) = ready.recv_timeout(Duration::from_secs(5)) {
                            task(Some(PhotoSource {
                                data: &data,
                                number,
                                pages: doc.pages().len(),
                                page,
                                image,
                                background,
                            }));
                        }
                    })
                });
            });
        if launch.is_err() {
            BUSY.store(false, Ordering::Release);
        }
    }

    pub fn start_photo(
        &self,
        data: &Snapshot,
        page: i32,
        task: impl for<'a> FnOnce(Option<PhotoSource<'a>>) + Send + 'static,
    ) -> Result<()> {
        let (warm, loan) = self
            .0
            .try_lock()
            .ok()
            .map(|mut p| {
                let loan = if p.idle.is_none() {
                    p.borrowed
                        .take()
                        .filter(|(id, _)| id.ptr_eq(&Arc::downgrade(data)))
                } else {
                    None
                };
                (p.photo.take(), loan)
            })
            .unwrap_or_default();
        let mut job: Task = Box::new(move |source| {
            // Never wait on the main thread, nor hold the pool lock. If the
            // prefetch needs longer, normal independent validation proceeds.
            if let Some((_, ready)) = loan {
                let _ = ready.recv_timeout(Duration::from_millis(32));
            }
            task(source);
        });
        if let Some(w) = warm.filter(|w| w.page == page && w.id.ptr_eq(&Arc::downgrade(data))) {
            // Never queue a closure behind a slow read or an expired lease.
            match w.sender.try_send(job) {
                Ok(()) => return Ok(()),
                Err(
                    std::sync::mpsc::TrySendError::Full(j)
                    | std::sync::mpsc::TrySendError::Disconnected(j),
                ) => job = j,
            }
        }
        std::thread::Builder::new()
            .name("PDF photo move".into())
            .spawn(move || job(None))?;
        Ok(())
    }
}
