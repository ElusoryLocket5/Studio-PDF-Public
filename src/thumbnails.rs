//! Anteprime del solo intervallo visibile. PDFium opera su una copia immutabile
//! condivisa, mentre la creazione delle texture resta sul thread di egui.
use crate::{library, Engine, Snapshot};
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::RgbaImage;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Arc, Weak,
};
use std::time::Duration;

const MAX_ITEMS: usize = 36;
const MAX_BYTES: usize = 12 * 1024 * 1024;
const MAX_BATCH: usize = 4;
// Even the tallest thumbnails (174 x 522 pixels) fit simultaneously.
const MAX_VISIBLE: usize = 32;

struct Entry {
    texture: Option<TextureHandle>,
    bytes: usize,
    used: u64,
}

struct Pending {
    pages: Vec<i32>,
    received: usize,
    cancel: Arc<AtomicBool>,
    rx: Receiver<(i32, Option<ColorImage>)>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn color_image(image: RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    )
}

impl Pending {
    fn start(
        ctx: &Context,
        source: &Snapshot,
        pages: Vec<i32>,
        access: Option<studio_pdf::ReadAccess>,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let pending = Self {
            pages: pages.clone(),
            received: 0,
            cancel: cancel.clone(),
            rx,
        };
        let source = source.clone();
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("Miniature PDF".into())
            .spawn(move || {
                // The background engine gets read access to this snapshot
                // only. PDF handles and the full session stay on the UI thread.
                if !cancel.load(Ordering::Acquire) {
                    if let Ok(engine) = library().and_then(|path| Engine::load(&path)) {
                        if let Some(access) = access {
                            access.attach(&engine);
                        }
                        let _ = engine.thumbnails(&source, &pages, |page, image| {
                            if cancel.load(Ordering::Acquire)
                                || tx.send((page, image.map(color_image))).is_err()
                            {
                                return false;
                            }
                            ctx.request_repaint();
                            !cancel.load(Ordering::Acquire)
                        });
                    }
                }
                drop(tx);
                ctx.request_repaint();
            })?;
        Ok(pending)
    }
}

#[derive(Default)]
pub(super) struct Thumbnails {
    source: Option<Weak<[u8]>>,
    entries: BTreeMap<i32, Entry>,
    memory: usize,
    counter: u64,
    pending: Option<Pending>,
    local_only: bool,
    #[cfg(test)]
    batches: usize,
}

impl Thumbnails {
    pub fn reset(&mut self, source: Option<&Snapshot>) {
        let next = source.map(Arc::downgrade);
        if self
            .source
            .as_ref()
            .zip(next.as_ref())
            .is_some_and(|(old, new)| old.ptr_eq(new))
        {
            return;
        }
        if let Some(task) = &self.pending {
            // Keep the receiver until the old worker has stopped. Fast page
            // changes cannot accumulate worker threads or old PDF snapshots.
            task.cancel.store(true, Ordering::Release);
        }
        self.source = next;
        self.entries.clear();
        self.memory = 0;
        self.local_only = false;
    }

    fn insert(&mut self, ctx: &Context, page: i32, image: Option<ColorImage>) {
        // A failed thumbnail is remembered until eviction or a new revision.
        let image = image.filter(|im| im.pixels.len() <= MAX_BYTES / 4);
        let bytes = image.as_ref().map_or(0, |im| im.pixels.len() * 4);
        if let Some(old) = self.entries.remove(&page) {
            self.memory -= old.bytes;
        }
        while self.entries.len() >= MAX_ITEMS || self.memory + bytes > MAX_BYTES {
            let Some((&old, _)) = self.entries.iter().min_by_key(|(_, entry)| entry.used) else {
                break;
            };
            self.memory -= self.entries.remove(&old).unwrap().bytes;
        }
        self.counter = self.counter.wrapping_add(1);
        let texture =
            image.map(|im| ctx.load_texture(format!("pag-{page}"), im, TextureOptions::LINEAR));
        self.entries.insert(
            page,
            Entry {
                texture,
                bytes,
                used: self.counter,
            },
        );
        self.memory += bytes;
    }

    fn collect(&mut self, ctx: &Context, visible: &[i32]) {
        let Some(mut pending) = self.pending.take() else {
            return;
        };
        if !pending.pages.iter().any(|i| visible.contains(i)) {
            pending.cancel.store(true, Ordering::Release);
        }
        loop {
            match pending.rx.try_recv() {
                Ok((page, image)) => {
                    pending.received += 1;
                    if !pending.cancel.load(Ordering::Acquire) && visible.contains(&page) {
                        self.insert(ctx, page, image);
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.pending = Some(pending);
                    // Handles a disconnect even if the worker has to unwind.
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    if !pending.cancel.load(Ordering::Acquire)
                        && pending.received != pending.pages.len()
                    {
                        self.local_only = true;
                    }
                    return;
                }
            }
        }
    }

    pub fn prepare(
        &mut self,
        ctx: &Context,
        engine: &Engine,
        source: &Snapshot,
        current: i32,
        range: Range<usize>,
    ) {
        self.reset(Some(source));
        let mut visible: Vec<_> = range.take(MAX_VISIBLE).map(|p| p as i32).collect();
        // Pin the current viewport before evicting an older entry.
        for i in &visible {
            if let Some(entry) = self.entries.get_mut(i) {
                self.counter = self.counter.wrapping_add(1);
                entry.used = self.counter;
            }
        }
        self.collect(ctx, &visible);
        if self.pending.is_some() {
            return;
        }
        visible.retain(|i| !self.entries.contains_key(i));
        if visible.is_empty() {
            return;
        }
        visible.sort_by_key(|&page| page.abs_diff(current));
        visible.truncate(MAX_BATCH);
        let first = visible[0];
        if !self.local_only {
            match Pending::start(ctx, source, visible, engine.read_access(source)) {
                Ok(worker) => {
                    self.pending = Some(worker);
                    #[cfg(test)]
                    {
                        self.batches += 1;
                    }
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                }
                Err(_) => self.local_only = true,
            }
        }
        // If the background task failed, do only one item per frame.
        let image = engine.render_page(source, first, 174).ok().map(color_image);
        self.insert(ctx, first, image);
        ctx.request_repaint();
    }

    pub fn texture(&self, page: i32) -> Option<&TextureHandle> {
        self.entries.get(&page)?.texture.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Mark, Result, Studio};
    use eframe::egui::Color32;
    use lopdf::{dictionary, Document, Object, Stream};
    use pdfium_render::prelude::PdfPageObjectsCommon;
    use std::time::Instant;

    fn image(side: usize) -> ColorImage {
        ColorImage::filled([side, side], Color32::WHITE)
    }

    fn document(page_count: i32, attachment: usize) -> Result<Snapshot> {
        let mut d = Document::with_version("1.7");
        let pages = d.new_object_id();
        let content = d.add_object(Stream::new(
            dictionary! {},
            b"0.3 0.6 0.9 rg 100 250 75 28 re f".to_vec(),
        ));
        let mut kids = Vec::new();
        for _ in 0..page_count {
            let id = d.add_object(dictionary!{
                "Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],
                "Resources"=>dictionary!{}, "Contents"=>content,
            });
            kids.push(Object::Reference(id))
        }
        d.objects.insert(
            pages,
            Object::Dictionary(dictionary! {
                "Type"=>"Pages","Count"=>page_count,"Kids"=>kids
            }),
        );
        let payload = d.add_object(Stream::new(
            dictionary! {"Type"=>"EmbeddedFile"},
            vec![0x5a; attachment],
        ));
        let spec=d.add_object(dictionary!{"Type"=>"Filespec","F"=>Object::string_literal("allegato.bin"),"EF"=>dictionary!{"F"=>payload}});
        let names = dictionary! {"EmbeddedFiles"=>dictionary!{"Names"=>vec![Object::string_literal("allegato.bin"),Object::Reference(spec)]}};
        let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages,"Names"=>names});
        d.trailer.set("Root", root);
        let mut bytes = Vec::new();
        d.save_to(&mut bytes)?;
        assert!(bytes.len() >= attachment);
        Ok(bytes.into())
    }

    fn settle(
        cache: &mut Thumbnails,
        ctx: &Context,
        engine: &Engine,
        source: &Snapshot,
        range: Range<usize>,
    ) {
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(30));
            cache.prepare(ctx, engine, source, range.start as i32, range.clone());
            if cache.pending.is_none() && range.clone().all(|i| cache.texture(i as i32).is_some()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn dense_text_has_identical_objects_and_search_hits() -> Result<()> {
        // Compare with the previous per-object loader, without relying on a
        // machine-specific timing threshold or a real user's document.
        let engine = Engine::load(&library()?)?;
        let mut d = Document::load_mem(&document(1, 0)?)?;
        let page = d.get_pages()[&1];
        let font =
            d.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
        let mut content = String::new();
        for i in 0..180 {
            let x = 25 + (i / 45) * 140;
            let y = 760 - (i % 45) * 16;
            content.push_str(&format!("BT /F1 9 Tf {x} {y} Td (Articolo-{i:04}) Tj ET\n"));
        }
        let stream = d.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let dict = d.get_dictionary_mut(page)?;
        dict.set("Contents", stream);
        dict.set("Resources", dictionary! {"Font"=>dictionary!{"F1"=>font}});
        let mut bytes = Vec::new();
        d.save_to(&mut bytes)?;
        let pdfium = pdfium_render::prelude::Pdfium::default();
        let doc = pdfium.load_pdf_from_byte_slice(&bytes, None)?;
        let p = doc.pages().get(0)?;
        let start = Instant::now();
        let old: Vec<_> = p
            .objects()
            .iter()
            .filter_map(|obj| obj.as_text_object().map(|t| t.text()))
            .collect();
        let separate = start.elapsed();
        assert_eq!(old.len(), 180);
        let start = Instant::now();
        let preview = engine.preview(&bytes, 0)?;
        let preview_time = start.elapsed();
        let strings: Vec<_> = preview
            .items
            .into_iter()
            .filter_map(|item| {
                if let studio_pdf::Kind::Text(s) = item.kind {
                    Some(s)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(strings, old);
        let start = Instant::now();
        let hits = engine.find(&bytes, "articolo-0176")?;
        assert_eq!(hits.len(), 1);
        assert!(hits[0].rect.is_some());
        eprintln!("180 oggetti. Estrazione separata {separate:?}, anteprima completa {preview_time:?}, ricerca {:?}.",start.elapsed());
        Ok(())
    }

    #[test]
    fn memory_and_count_limits_remove_only_oldest() {
        let ctx = Context::default();
        let mut cache = Thumbnails::default();
        for i in 0..MAX_ITEMS as i32 {
            cache.insert(&ctx, i, Some(image(12)));
        }
        let last = cache.texture(MAX_ITEMS as i32 - 1).unwrap().id();
        cache.insert(&ctx, 50, Some(image(12)));
        assert_eq!(cache.entries.len(), MAX_ITEMS);
        assert!(cache.texture(0).is_none());
        assert_eq!(cache.texture(MAX_ITEMS as i32 - 1).unwrap().id(), last);
        for i in 101..118 {
            cache.insert(&ctx, i, Some(image(512)));
            assert!(cache.memory <= MAX_BYTES);
        }
        assert_eq!(cache.entries.len(), MAX_BYTES / (512 * 512 * 4));
        cache.reset(None);
        assert_eq!(cache.memory, 0);
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn late_reply_after_tab_change_is_discarded_without_reusing_a_page_number() {
        let ctx = Context::default();
        let mut cache = Thumbnails::default();
        let a: Snapshot = Arc::from(&b"uno"[..]);
        let b: Snapshot = Arc::from(&b"due"[..]);
        cache.reset(Some(&a));
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        cache.pending = Some(Pending {
            pages: vec![0],
            received: 0,
            cancel: cancel.clone(),
            rx,
        });
        cache.reset(Some(&b));
        assert!(cancel.load(Ordering::Acquire));
        tx.send((0, Some(image(16)))).unwrap();
        drop(tx);
        cache.collect(&ctx, &[0]);
        assert!(cache.pending.is_none());
        assert!(cache.entries.is_empty());
        assert!(!cache.local_only);
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn only_visible_pages_are_requested_and_navigation_reuses_them() -> Result<()> {
        let ctx = Context::default();
        let engine = Engine::load(&library()?)?;
        let source = document(600, 12 * 1024 * 1024)?;
        let mut cache = Thumbnails::default();
        let start = Instant::now();
        cache.prepare(&ctx, &engine, &source, 203, 200..207);
        let scheduled = start.elapsed();
        assert_eq!(cache.entries.len(), 0);
        assert_eq!(cache.pending.as_ref().unwrap().pages, [203, 202, 204, 201]);
        settle(&mut cache, &ctx, &engine, &source, 200..207);
        let loaded = start.elapsed();
        assert_eq!(cache.entries.len(), 7);
        assert_eq!(cache.batches, 2);
        assert!(!cache.local_only);
        let id = cache.texture(203).unwrap().id();
        let start = Instant::now();
        for page in 200..207 {
            cache.reset(Some(&source));
            cache.prepare(&ctx, &engine, &source, page, 200..207);
        }
        let revisits = start.elapsed();
        assert_eq!(id, cache.texture(203).unwrap().id());
        assert_eq!(cache.batches, 2);
        settle(&mut cache, &ctx, &engine, &source, 202..209);
        assert_eq!(cache.batches, 3);
        assert_eq!(cache.entries.len(), 9);
        assert!(!cache.entries.contains_key(&209));
        let first = Instant::now();
        for page in 200..207 {
            let _ = engine.render_page(&source, page, 174)?;
        }
        let old = first.elapsed();
        let first = Instant::now();
        assert!(engine.fields(&source, 203)?.is_empty());
        let parse = first.elapsed();
        let first = Instant::now();
        let (p, i) = engine.navigation_preview(&source, 203)?;
        let preview = first.elapsed();
        assert!(!p.may_have_fields);
        assert_eq!((p.pages, i), (600, 203));
        eprintln!("600 pagine, {} byte. 7 miniature sincrone {old:?}, accodamento {scheduled:?}, pronte {loaded:?}, sette cambi pagina a cache calda {revisits:?}. Parsing moduli evitato {parse:?}, anteprima {preview:?}.",source.len());
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn navigation_keeps_textures_while_edit_undo_and_switch_invalidate() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        studio.refresh(&ctx, 1, 0)?;
        let source = studio.current().history.current().clone();
        settle(&mut studio.ui.thumbs, &ctx, &studio.engine, &source, 0..2);
        let id = studio.ui.thumbs.texture(1).unwrap().id();
        studio.action(&ctx, Action::Page(777))?;
        assert_eq!(studio.current().page, 1);
        assert_eq!(studio.ui.thumbs.texture(1).unwrap().id(), id);
        studio.action(&ctx, Action::Page(-1))?;
        assert_eq!(studio.current().page, 0);
        let fields = &studio.view.as_ref().unwrap().fields;
        assert!(fields
            .iter()
            .any(|f| f.name == "codice" && f.value == "IT-042"));
        let data = studio.engine.annotate(
            &source,
            0,
            Mark::TextField,
            [20., 110., 175., 140.],
            "Numero prova",
            &[],
        )?;
        studio.change(&ctx, data, "Campo aggiunto.")?;
        assert!(studio.ui.thumbs.entries.is_empty());
        assert!(studio
            .view
            .as_ref()
            .unwrap()
            .fields
            .iter()
            .any(|f| f.name == "Numero prova"));
        studio.ui.thumbs.insert(&ctx, 1, Some(image(2)));
        studio.action(&ctx, Action::Undo)?;
        assert!(studio.ui.thumbs.entries.is_empty());
        let fields = &studio.view.as_ref().unwrap().fields;
        assert!(fields
            .iter()
            .any(|f| f.name == "codice" && f.value == "IT-042"));
        assert!(!fields.iter().any(|f| f.name == "Numero prova"));
        studio.ui.thumbs.insert(&ctx, 1, Some(image(2)));
        studio.action(&ctx, Action::Switch(0))?;
        assert!(studio.ui.thumbs.entries.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn authenticated_documents_batch_with_snapshot_scoped_access() -> Result<()> {
        let ctx = Context::default();
        let engine = Engine::load(&library()?)?;
        let bytes = include_bytes!("../output/pdf/B-destinazione.pdf");
        let permissions = studio_pdf::crypto::Protection {
            opening_password: "sola-prova".into(),
            owner_password: "permessi-prova".into(),
            ..Default::default()
        };
        let protected = studio_pdf::crypto::protect(bytes, &permissions)?;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "test-miniature-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
            ));
        std::fs::create_dir_all(&dir)?;
        let file = dir.join("Scansione protetta.pdf");
        std::fs::write(&file, &protected)?;
        let mut studio = Studio::new(engine, true, Some(dir.clone()));
        let original = studio.current().id;
        studio.open_path(&ctx, file.clone())?;
        assert_eq!(studio.current().id, original);
        assert_eq!(studio.docs.len(), 2);
        let dialog = studio.ui.dialog.as_mut().unwrap();
        assert_eq!(dialog.cmd, "openpassword");
        dialog.extra.secret = permissions.opening_password.clone();
        studio.action(&ctx, Action::Submit)?;
        studio.wait_for_open(&ctx)?;
        assert_eq!(studio.docs.len(), 3);
        assert_eq!(studio.current().path.as_ref(), Some(&file));
        assert!(studio.view.as_ref().unwrap().read_only);
        std::fs::remove_file(file)?;
        std::fs::remove_dir(dir)?;
        let engine = &studio.engine;
        let mut cache = Thumbnails::default();
        settle(&mut cache, &ctx, engine, &protected, 0..2);
        assert!(!cache.local_only);
        assert!(cache.texture(0).is_some() && cache.texture(1).is_some());
        assert_eq!(cache.batches, 1);
        assert!(engine.preview(&protected, 0)?.read_only);
        cache.reset(None);
        assert!(cache.entries.is_empty());
        engine.forget_password(&protected);
        assert!(engine.page_count(&protected).is_err());
        Ok(())
    }
}
