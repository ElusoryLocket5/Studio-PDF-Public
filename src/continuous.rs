//! Lettura e modifica in un'unica striscia di pagine. Lo scorrimento usa la
//! sola geometria. Le anteprime e gli oggetti della nuova pagina centrale
//! vengono preparati fuori dal ciclo di disegno.
use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
    Weak,
};
use std::time::Duration;
use studio_pdf::worker::PageReader;

const GAP: f32 = 20.;
const MAX_BYTES: usize = 32 * 1024 * 1024;
// Full-resolution editing views have a separate budget. Keep small
// previews on either side of the viewport, evicting least recently used
// sheets before they can take any space needed by the visible ones.
const RECENT_BYTES: usize = 32 * 1024 * 1024;
const RECENT_PAGES: usize = 24;
const QUIET: f64 = 0.10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Flow {
    Vertical,
    Horizontal,
}

#[derive(Default)]
pub(super) struct Reader {
    pub(super) flow: Option<Flow>,
    source: Option<Weak<[u8]>>,
    access: Option<studio_pdf::ReadAccess>,
    pages: Vec<PageBox>,
    largest: Vec2,
    expected: Option<usize>,
    prior: Option<(Layout, Vec2)>,
    last_viewport: Option<Rect>,
    idle_after: f64,
    following: bool,
    visible: BTreeMap<usize, Option<TextureHandle>>,
    recent: VecDeque<(usize, TextureHandle)>,
    pending: Option<Pending>,
    failed_page: Option<usize>,
}

struct PageBox {
    index: usize,
    turn: u8,
    points: Vec2,
    offset: f32,
}

// Ogni lettore dispone di un solo risultato in transito. Il vincolo per
// contesto impedisce di moltiplicare i lettori anche passando rapidamente
// ad altre schede, cambiando direzione o annullando una modifica.
struct Busy(Arc<AtomicBool>);
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
enum Job {
    Raster(usize, i32),
    Activate(usize),
}

enum Output {
    Raster(Option<ColorImage>, Option<Job>),
    Activate(Box<View>),
}

struct Pending {
    job: Job,
    rx: Receiver<Output>,
}

impl Job {
    fn start(
        self,
        following: Vec<(i32, i32)>,
        ctx: &Context,
        bytes: &Snapshot,
        access: Option<&studio_pdf::ReadAccess>,
        reader: &PageReader,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Option<Pending> {
        let busy = ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<Arc<AtomicBool>>(Id::new("lettore-continuo-occupato"))
                .clone()
        });
        if busy.swap(true, Ordering::AcqRel) {
            ctx.request_repaint_after(Duration::from_millis(32));
            return None;
        }
        let guard = Busy(busy);
        let reader = reader.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let access = access.cloned();
        let data = bytes.clone();
        let context = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("Pagina continua".into())
            .spawn(move || {
                let render = || -> Result<()> {
                    let engine = Engine::load(&library()?)?;
                    if let Some(access) = access {
                        access.attach(&engine);
                    }
                    match self {
                        Job::Raster(page, width) => {
                            let requests = std::iter::once((page as i32, width))
                                .chain(following.iter().copied());
                            let mut next = following.iter();
                            reader.render_strip(&engine, &data, requests, |_, image| {
                                let raster = image.filter(|im| im.len() <= MAX_BYTES).map(|im| {
                                    ColorImage::from_rgba_unmultiplied(
                                        [im.width() as usize, im.height() as usize],
                                        im.as_raw(),
                                    )
                                });
                                let more = next.next().map(|&(i, w)| Job::Raster(i as usize, w));
                                let live = tx.send(Output::Raster(raster, more)).is_ok();
                                context.request_repaint();
                                live
                            })?;
                        }
                        Job::Activate(page) => {
                            let preview = reader.preview_until(
                                &engine,
                                &data,
                                page as i32,
                                cancel.as_deref(),
                            )?;
                            if cancel
                                .as_ref()
                                .is_some_and(|stop| stop.load(Ordering::Acquire))
                            {
                                return Ok(());
                            }
                            let view =
                                View::from_preview(&context, &engine, &data, page as i32, preview);
                            let _ = tx.send(Output::Activate(Box::new(view)));
                        }
                    }
                    Ok(())
                };
                let _ = render();
                drop(tx);
                drop(guard);
                context.request_repaint();
            });
        // In caso di errore di avvio il canale risulta chiuso, come per
        // una pagina non leggibile. Nessuna lettura sincrona di ripiego.
        ctx.request_repaint_after(Duration::from_millis(100));
        Some(Pending { job: self, rx })
    }
}

impl Reader {
    pub(super) fn new(
        engine: &Engine,
        reader_pool: &PageReader,
        bytes: &Snapshot,
        command: &str,
        upright: bool,
    ) -> Result<Self> {
        let flow = if command == "continuous-horizontal" {
            Flow::Horizontal
        } else {
            Flow::Vertical
        };
        let mut reader = Self {
            flow: Some(flow),
            source: Some(Arc::downgrade(bytes)),
            access: engine.read_access(bytes),
            ..Default::default()
        };
        let mut offset = 0.;
        let axis = usize::from(flow == Flow::Vertical);
        let turns = if upright {
            engine.page_rotations(bytes)?
        } else {
            Vec::new()
        };
        for (index, mut size) in reader_pool.sizes(engine, bytes)?.into_iter().enumerate() {
            let turn = (4 - turns.get(index).copied().unwrap_or_default()) % 4;
            if turn % 2 == 1 {
                size.swap(0, 1);
            }
            if !size.iter().all(|v| v.is_finite() && *v > 0. && *v < 1e7) {
                return Err("Dimensioni pagina non valide per la lettura continua.".into());
            }
            let points = Vec2::from(size);
            reader.largest = reader.largest.max(points);
            reader.pages.push(PageBox {
                index,
                turn,
                points,
                offset,
            });
            offset += points[axis];
        }
        if reader.pages.is_empty() {
            return Err("Il documento non contiene pagine.".into());
        }
        Ok(reader)
    }

    // Only for edits that leave every other page visually unchanged.
    pub(super) fn keep_neighbours(
        &mut self,
        before: &Snapshot,
        next: &Snapshot,
        pages: [i32; 2],
        cache: &super::page_cache::Cache,
    ) {
        if self.flow.is_none() || !self.same(Some(before)) {
            return;
        }
        self.source = Some(Arc::downgrade(next));
        self.pending = None;
        self.failed_page = None;
        for page in pages {
            self.visible.remove(&(page as usize));
            self.recent.retain(|(n, _)| *n != page as usize);
        }
        let mut surfaces = cache.surfaces(before);
        surfaces.sort_by_key(|(index, _)| std::cmp::Reverse(index.abs_diff(pages[1] as usize)));
        for (page, texture) in surfaces {
            if page >= self.pages.len() || pages.contains(&(page as i32)) {
                continue;
            }
            if self.visible.contains_key(&page) && self.room(page, texture.byte_size()) {
                self.recent.retain(|(idx, _)| *idx != page);
                self.visible.insert(page, Some(texture));
            } else if !self.visible.contains_key(&page) {
                self.remember(page, texture);
            }
        }
        self.focus_without_scroll(pages[1]);
    }

    pub(super) fn focus_without_scroll(&mut self, page: i32) {
        if self.flow.is_some() {
            self.expected = Some(page as usize);
            self.following = false;
        }
    }

    fn same(&self, source: Option<&Snapshot>) -> bool {
        self.source
            .as_ref()
            .zip(source)
            .is_some_and(|(old, new)| old.ptr_eq(&Arc::downgrade(new)))
    }

    pub(super) fn reset(&mut self, source: Option<&Snapshot>) {
        if self.flow.is_some() && !self.same(source) {
            *self = Self::default();
        }
    }

    pub(super) fn rebind(
        &mut self,
        engine: &Engine,
        reader_pool: &PageReader,
        source: Option<&Snapshot>,
        upright: bool,
    ) -> Result<()> {
        let Some(flow) = self.flow else { return Ok(()) };
        if self.same(source) {
            return Ok(());
        }
        // Scarta anche la coda precedente. Un risultato tardivo non può
        // entrare nella nuova revisione neppure se ha lo stesso numero di pagina.
        let expected = self.expected;
        *self = Self::default();
        if let Some(bytes) = source {
            let command = match flow {
                Flow::Horizontal => "continuous-horizontal",
                Flow::Vertical => "continuous-vertical",
            };
            *self = Self::new(engine, reader_pool, bytes, command, upright)?;
            self.expected = expected.filter(|i| *i < self.pages.len());
        }
        Ok(())
    }

    fn remember(&mut self, page: usize, texture: TextureHandle) {
        let size = texture.byte_size();
        if size == 0 || size > RECENT_BYTES {
            return;
        }
        self.recent.retain(|(index, _)| *index != page);
        while self.recent.len() >= RECENT_PAGES
            || self
                .recent
                .iter()
                .map(|(_, t)| t.byte_size())
                .sum::<usize>()
                + size
                > RECENT_BYTES
        {
            self.recent.pop_front();
        }
        self.recent.push_back((page, texture));
    }

    fn set_window(&mut self, range: Range<usize>, retain: bool, full: impl Fn(usize) -> bool) {
        if !retain {
            self.recent.clear();
        }
        let mut retired = Vec::new();
        self.visible.retain(|i, entry| {
            if range.contains(i) && !full(*i) {
                return true;
            }
            if retain {
                if let Some(texture) = entry.take() {
                    retired.push((*i, texture));
                }
            }
            false
        });
        // Promote the returning pages before the outgoing ones can evict
        // them. A cached image is immediately usable at any zoom level.
        for n in (0..self.recent.len()).rev() {
            let (page, texture) = &self.recent[n];
            if range.contains(page) && !full(*page) && self.room(*page, texture.byte_size()) {
                let (i, t) = self.recent.remove(n).unwrap();
                self.visible.insert(i, Some(t));
            }
        }
        for (page, texture) in retired {
            self.remember(page, texture);
        }
    }

    fn collect(
        &mut self,
        ctx: &Context,
        range: Range<usize>,
        current: usize,
        active: usize,
    ) -> Option<(usize, View)> {
        let pending = self.pending.take()?;
        match pending.rx.try_recv() {
            Ok(Output::Activate(view)) => {
                if let Job::Activate(page) = pending.job {
                    if page != active {
                        return Some((page, *view));
                    }
                }
            }
            Ok(Output::Raster(image, next)) => {
                if let Job::Raster(page, _) = pending.job {
                    if page != active && range.contains(&page) {
                        if let Some(image) = image {
                            if self.room(page, image.pixels.len() * 4) {
                                self.visible.insert(
                                    page,
                                    Some(ctx.load_texture(
                                        "Pagina continua",
                                        image,
                                        TextureOptions::LINEAR,
                                    )),
                                );
                            }
                        } else {
                            self.visible.entry(page).or_insert(None);
                        }
                    }
                }
                if let Some(job @ Job::Raster(page, _)) = next {
                    if range.contains(&page) {
                        self.pending = Some(Pending {
                            job,
                            rx: pending.rx,
                        });
                        ctx.request_repaint();
                    }
                }
            }
            Err(TryRecvError::Empty) => {
                self.pending = Some(pending);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            Err(TryRecvError::Disconnected) => match pending.job {
                Job::Raster(page, _) if range.contains(&page) => {
                    self.visible.entry(page).or_insert(None);
                }
                Job::Activate(page) if page == current => self.failed_page = Some(page),
                _ => {}
            },
        }
        None
    }

    #[cfg(test)]
    pub(super) fn cached_surface(&self, page: usize) -> Option<egui::TextureId> {
        self.visible
            .get(&page)
            .and_then(Option::as_ref)
            .or_else(|| {
                self.recent
                    .iter()
                    .find(|(p, _)| *p == page)
                    .map(|(_, tex)| tex)
            })
            .map(TextureHandle::id)
    }
    fn bytes_used(&self) -> usize {
        self.visible
            .values()
            .flatten()
            .map(TextureHandle::byte_size)
            .sum()
    }

    fn room(&self, page: usize, bytes: usize) -> bool {
        let old = self
            .visible
            .get(&page)
            .and_then(Option::as_ref)
            .map_or(0, TextureHandle::byte_size);
        self.bytes_used() - old + bytes <= MAX_BYTES
    }

    fn raster_jobs(
        &self,
        range: Range<usize>,
        shown: Range<usize>,
        (active, current): (usize, usize),
        density: f32,
        refine: bool,
        ready: impl Fn(usize) -> bool,
    ) -> Vec<(i32, i32)> {
        // Anche la pagina più alta è limitata a tre volte la larghezza.
        // Se cresce il numero di fogli visibili, sostituire prima le
        // anteprime troppo grandi, conservandole fino al risultato nuovo.
        let per_page = MAX_BYTES / range.len().max(1);
        let free = MAX_BYTES - self.bytes_used();
        let limit = ((per_page / 12) as f32).sqrt().clamp(16., 1400.);
        let mut jobs: Vec<_> = range
            .filter(|&i| i != active && !ready(i))
            .filter_map(|i| {
                let p = &self.pages[i];
                let width = p.points[usize::from(p.turn % 2)];
                let height = p.points[1 - usize::from(p.turn % 2)];
                let target = (width * density).max(384.).min(limit) as i32;
                let visible = shown.contains(&i);
                let priority = match self.visible.get(&i) {
                    None if free >= per_page => {
                        if visible {
                            0
                        } else {
                            2
                        }
                    }
                    Some(Some(t)) if t.byte_size() > per_page && free < per_page => 1,
                    Some(Some(t))
                        if refine
                            && visible
                            && free + t.byte_size() >= per_page
                            && t.size()[0] as f32 * 1.5
                                < target as f32 * (3. * width / height).min(1.) =>
                    {
                        3
                    }
                    _ => return None,
                };
                Some(((priority, i.abs_diff(current)), (i as i32, target)))
            })
            .collect();
        jobs.sort_unstable();
        // Keep the viewport ahead of prefetch, with a bounded queue. During
        // a zoom-out, shrink the previous textures before filling free slots.
        let mut slots = free / per_page.max(1);
        jobs.into_iter()
            .filter_map(|((priority, _), request)| {
                if priority == 0 || priority == 2 {
                    slots = slots.checked_sub(1)?;
                }
                Some(request)
            })
            .take(8)
            .collect()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    axis: usize,
    scale: f32,
    leading: f32,
    size: Vec2,
    jump: Option<Vec2>,
}

impl Layout {
    fn start(&self, p: &PageBox) -> f32 {
        self.leading + p.offset * self.scale + GAP * p.index as f32
    }
    fn end(&self, p: &PageBox) -> f32 {
        self.start(p) + p.points[self.axis] * self.scale
    }
    fn nearest(&self, pages: &[PageBox], at: Pos2) -> usize {
        pages
            .partition_point(|p| self.end(p) + GAP * 0.5 < at[self.axis])
            .min(pages.len() - 1)
    }
    fn bounds(&self, p: &PageBox) -> Rect {
        let size = p.points * self.scale;
        let mut origin = (self.size - size) * 0.5;
        origin[self.axis] = self.start(p);
        Rect::from_min_size(origin.to_pos2(), size)
    }
    pub(super) fn scroll_area(&self, area: ScrollArea, id: u64) -> ScrollArea {
        let area = area.id_salt(("continuous", id, self.axis));
        if let Some(offset) = self.jump {
            area.scroll_offset(offset)
        } else {
            area
        }
    }
}

impl Studio {
    pub(super) fn continuous_layout(&mut self, ui: &Ui) -> Option<Layout> {
        let active = self.current().page as usize;
        let reader = &mut self.ui.continuous;
        let flow = reader.flow?;
        let axis = usize::from(flow == Flow::Vertical);
        let viewport = ui.available_rect_before_wrap();
        let avail = viewport.size();
        // La rotella a un solo asse avanza nel verso della lettura.
        // Il gesto a due assi del trackpad rimane libero.
        if axis == 0
            && ui.rect_contains_pointer(viewport)
            && !self.ui.settings_open
            && self.ui.dialog.is_none()
            && !Popup::is_any_open(ui.ctx())
        {
            ui.input_mut(|i| {
                if i.smooth_scroll_delta.x.abs() < 0.01 && !i.modifiers.command && !i.modifiers.ctrl
                {
                    i.smooth_scroll_delta = vec2(i.smooth_scroll_delta.y, 0.);
                }
            });
        }
        let fit = (avail - vec2(72., 60.)) / reader.largest;
        let scale = if self.ui.width_fit {
            fit.x
        } else if self.zoom == 0. {
            fit.min_elem()
        } else {
            self.zoom * 4. / 3.
        }
        .max(0.01);
        let leading = ((avail[axis] - reader.pages.first()?.points[axis] * scale) * 0.5).max(24.);
        let mut layout = Layout {
            axis,
            scale,
            leading,
            size: (reader.largest * scale + vec2(64., 48.)).max(avail),
            jump: None,
        };
        let last = reader.pages.last()?;
        layout.size[axis] =
            layout.end(last) + ((avail[axis] - last.points[axis] * scale) * 0.5).max(24.);
        let limit = (layout.size - avail).max(Vec2::ZERO);
        let anchor = self.ui.zoom_anchor.take();
        if let (Some((_, pointer)), Some((previous, origin))) = (anchor, reader.prior) {
            // Si calcola lo spostamento PRIMA di disegnare. Il punto sotto
            // il cursore può trovarsi anche su una pagina diversa da quella
            // attiva. Le distanze fra i fogli restano fisse durante il gesto.
            let page = &reader.pages[previous.nearest(&reader.pages, pointer - origin)];
            let old = previous.bounds(page).translate(origin);
            let new = layout.bounds(page);
            let relative = (pointer - old.min) / old.size().max(Vec2::splat(f32::EPSILON));
            let offset = new.min + relative * new.size() - (pointer - viewport.min);
            layout.jump = Some(offset.to_vec2().clamp(Vec2::ZERO, limit));
        } else if reader.expected != Some(active)
            || reader.prior.is_some_and(|(old, _)| old.scale != scale)
        {
            let rect = layout.bounds(reader.pages.get(active)?);
            let mut offset = rect.center().to_vec2() - avail * 0.5;
            if rect.size()[axis] > avail[axis] {
                offset[axis] = rect.min[axis] - 24.;
            }
            if rect.height() > avail.y {
                offset.y = rect.min.y - 24.;
            }
            layout.jump = Some(offset.clamp(Vec2::ZERO, limit));
        }
        reader.expected = Some(active);
        Some(layout)
    }

    pub(super) fn continuous_ui(
        &mut self,
        ui: &mut Ui,
        layout: &Layout,
        viewport: Rect,
        action: &mut Option<Action>,
    ) {
        if self.view.is_none() {
            return;
        }
        let mut active = self.current().page as usize;
        self.ui.page_cache.collect_ahead(active as i32);
        let origin = ui
            .allocate_exact_size(layout.size, Sense::hover())
            .0
            .min
            .to_vec2();
        let reader = &self.ui.continuous;
        if active >= reader.pages.len() {
            return;
        }
        let first = reader
            .pages
            .partition_point(|p| layout.end(p) < viewport.min[layout.axis]);
        let limit = reader
            .pages
            .partition_point(|p| layout.start(p) <= viewport.max[layout.axis]);
        let current = layout.nearest(&reader.pages, viewport.center());
        let shown = (first..limit)
            .map(|i| (i, layout.bounds(&reader.pages[i]).translate(origin)))
            .collect::<Vec<_>>();
        let mut clicked = false;
        if action.is_none() && !self.ui.diagnostics.previewing() {
            for &(index, rect) in &shown {
                if index == active {
                    continue;
                }
                if self.activate_visible_page(ui, index as i32, rect) {
                    active = index;
                    clicked = true;
                    break;
                }
            }
        }
        let bytes = self.current().history.current().clone();
        let reader = &mut self.ui.continuous;
        if !reader.same(Some(&bytes)) || active >= reader.pages.len() {
            ui.ctx().request_repaint();
            return;
        }
        reader.expected = Some(active);
        reader.prior = Some((*layout, origin));
        let now = ui.input(|i| i.time);
        // Il clic sceglie un foglio anche se non si trova al centro.
        // Solo una nuova azione di scorrimento può spostare il focus.
        if layout.jump.is_some() || clicked {
            reader.following = false;
            reader.idle_after = now + QUIET;
        } else if reader
            .last_viewport
            .is_some_and(|old| old.min != viewport.min)
            || ui.input(|i| i.smooth_scroll_delta.length_sq() > 0.0001)
        {
            reader.following = true;
            reader.idle_after = now + QUIET;
        }
        reader.last_viewport = Some(viewport);
        let auto = self.photo_move.is_none()
            && self.pending.is_none()
            && reader.following
            && current != active
            && action.is_none()
            && !self.ui.settings_open
            && !self.ui.diagnostics.previewing()
            && !self.ui.menu
            && !self.ui.zoom_menu
            && self.ui.dialog.is_none()
            && self.ui.photo_editor.is_none()
            && self.ui.signature.is_none()
            && self.ui.signature_widget.is_none()
            && self.ui.draw.is_empty()
            && self.edit.is_none()
            && self.selected.is_none()
            && self.ui.graphic.is_none()
            && self.ui.mix.is_empty()
            && self.drag_start.is_none()
            && !ui.input(|i| i.pointer.any_down())
            && !Popup::is_any_open(ui.ctx());
        let doc = &self.docs[self.active];
        let range = first.saturating_sub(1)..(limit + 1).min(reader.pages.len());
        let retain = self
            .view
            .as_ref()
            .is_some_and(|v| !v.read_only && !v.encrypted);
        reader.set_window(range.clone(), retain, |i| {
            i == active || self.ui.page_cache.ready(doc, i as i32)
        });
        let mut prepared = None;
        if let Some((page, view)) = reader.collect(ui.ctx(), range.clone(), current, active) {
            if page == current && auto && now >= reader.idle_after {
                prepared = Some(view);
            } else {
                // A late preview still belongs to this snapshot. Never let
                // it move the focus back to a sheet the user has passed.
                self.ui.page_cache.remember(page as i32, view);
            }
        }
        if reader.failed_page != Some(current) {
            reader.failed_page = None;
        }
        let mut job = None;
        if auto {
            if now < reader.idle_after {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(reader.idle_after - now));
            } else if self.ui.page_cache.ready(doc, current as i32)
                || prepared.is_some_and(|v| self.ui.page_cache.prepare(doc, current as i32, v))
            {
                reader.following = false;
                reader.expected = Some(current);
                *action = Some(Action::Page(current as i32));
            } else if reader.failed_page.is_none() && reader.visible.contains_key(&current) {
                // Put a lightweight image on screen before extracting all
                // editable objects. A failed raster still gets a full retry.
                job = Some(Job::Activate(current));
            }
        }
        if reader.pending.is_none() && self.photo_move.is_none() && self.pending.is_none() {
            let mut following = Vec::new();
            if job.is_none() {
                let mut batch = reader
                    .raster_jobs(
                        range,
                        first..limit,
                        (active, current),
                        layout.scale * ui.pixels_per_point(),
                        now >= reader.idle_after,
                        |i| self.ui.page_cache.ready(doc, i as i32),
                    )
                    .into_iter();
                job = batch
                    .next()
                    .map(|(i, width)| Job::Raster(i as usize, width));
                following.extend(batch);
            }
            if let Some(job) = job {
                // Yield to a newly visible sheet after a jump. If we are
                // already preparing that sheet, collect its complete view.
                self.ui.page_cache.ahead.prioritize(first..limit);
                reader.pending = job.start(
                    following,
                    ui.ctx(),
                    &bytes,
                    reader.access.as_ref(),
                    &self.ui.page_cache.reader,
                    None,
                );
            }
        }
        let idle = job.is_none() && reader.pending.is_none() && now >= reader.idle_after;
        if now < reader.idle_after {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(reader.idle_after - now));
        }
        let page = &reader.pages[active];
        let rect = layout.bounds(page).translate(origin);
        let turn = page.turn;
        self.ui.sheet_rect = Some(rect);
        for &(i, rect) in &shown {
            if i == active || !ui.is_rect_visible(rect) {
                continue;
            }
            let texture = self
                .ui
                .page_cache
                .view(doc, i as i32)
                .map(|v| &v.texture)
                .or_else(|| reader.visible.get(&i).and_then(Option::as_ref));
            if let Some(texture) = texture {
                sheet::paper(ui.painter(), rect, texture, reader.pages[i].turn);
                Canvas {
                    origin: Vec2::ZERO,
                    rotation: 0,
                    rect,
                    scale: layout.scale,
                }
                .guides(ui.painter(), self.ui.grid, self.ui.rulers);
            } else {
                ui.painter().rect_filled(rect, 0, WHITE);
                if reader.visible.contains_key(&i) {
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        crate::language::tr("Pagina non disponibile"),
                        FontId::proportional(14.),
                        Color32::DARK_GRAY,
                    );
                }
            }
        }
        if self.photo_move.is_some()
            || self.pending.is_some()
            || ui.is_rect_visible(rect.expand(6.))
            || self.edit.is_some()
            || self.drag_start.is_some()
        {
            let neighbours = shown
                .iter()
                .filter(|(i, _)| *i != active)
                .map(|&(i, rect)| (i as i32, rect))
                .collect::<Vec<_>>();
            self.active_page_ui(ui, rect, layout.scale, turn, &neighbours, action);
        }
        self.read_ahead(
            ui,
            if clicked || !self.ui.continuous.following {
                active as i32
            } else {
                current as i32
            },
            idle && action.is_none(),
        );
    }
}
// Only one speculative read per window. It shares the foreground reader
// and is dropped on a revision/tab change, along with its result channel.
#[derive(Default)]
pub(super) struct Ahead {
    anchor: Option<i32>,
    reverse: bool,
    after: f64,
    photo: Option<(i32, usize)>,
    reserved_until: f64,
    attempts: Vec<i32>,
    budget: usize,
    pending: Option<(Pending, Arc<AtomicBool>)>,
}
impl Drop for Ahead {
    fn drop(&mut self) {
        if let Some((_, stop)) = &self.pending {
            stop.store(true, Ordering::Release)
        }
    }
}
impl Ahead {
    // Leave the verified reader available for a newly selected image. Only
    // speculative off-screen work pauses. Reading resumes even if the user
    // leaves the photo selected, and visible pages keep their own priority.
    fn ready_at(&mut self, now: f64, photo: Option<(i32, usize)>) -> f64 {
        if self.photo != photo {
            self.photo = photo;
            self.reserved_until = if photo.is_some() { now + 1.0 } else { now };
        }
        self.after.max(self.reserved_until)
    }

    fn prioritize(&self, visible: Range<usize>) {
        if let Some((
            Pending {
                job: Job::Activate(page),
                ..
            },
            stop,
        )) = &self.pending
        {
            if !visible.contains(page) {
                stop.store(true, Ordering::Release)
            }
        }
    }
    fn target(
        &mut self,
        now: f64,
        anchor: i32,
        count: i32,
        paused: bool,
        ready: impl Fn(i32) -> bool,
    ) -> Option<i32> {
        if self.anchor != Some(anchor) {
            self.reverse = self.anchor.is_some_and(|old| anchor < old);
            self.anchor = Some(anchor);
            self.attempts.clear();
            self.after = now + if self.budget == 3 { 0.20 } else { 0.32 };
        }
        if paused {
            self.after = now + if self.budget == 3 { 0.20 } else { 0.32 };
            return None;
        }
        if self.pending.is_some() || self.attempts.len() >= self.budget.clamp(2, 3) {
            return None;
        }
        let dir = if self.reverse { -1 } else { 1 };
        [dir, dir * 2, dir * 3, -dir]
            .into_iter()
            .map(|step| anchor + step)
            .find(|i| (0..count).contains(i) && !self.attempts.contains(i) && !ready(*i))
    }
}
impl page_cache::Cache {
    pub(super) fn collect_ahead(&mut self, active: i32) {
        let Some((pending, stop)) = self.ahead.pending.take() else {
            return;
        };
        match pending.rx.try_recv() {
            Ok(Output::Activate(view)) => {
                if let Job::Activate(page) = pending.job {
                    if page as i32 != active && !stop.load(Ordering::Acquire) {
                        self.remember(page as i32, *view);
                    }
                }
            }
            Err(TryRecvError::Empty) => self.ahead.pending = Some((pending, stop)),
            _ => {}
        }
    }
}
impl Studio {
    pub(super) fn read_ahead(&mut self, ui: &Ui, anchor: i32, idle: bool) {
        let Some(view) = self.view.as_ref() else {
            return;
        };
        if view.pages < 2 || view.read_only || view.encrypted || self.ui.compare {
            return;
        }
        let paused = self.editing_busy()
            || !idle
            || self.drag_start.is_some()
            || self.edit.is_some()
            || self.ui.dialog.is_some()
            || self.ui.photo_editor.is_some()
            || self.ui.settings_open
            || self.opening.is_some()
            || ui.input(|i| i.pointer.any_down() || i.smooth_scroll_delta.length_sq() > 0.0001);
        let now = ui.input(|i| i.time);
        let doc = &self.docs[self.active];
        let cache = &mut self.ui.page_cache;
        let Some(recent) = cache.recent(doc) else {
            return;
        };
        cache.ahead.budget = cache.prefetch_budget();
        let photo = self
            .ui
            .image_edit
            .as_ref()
            .filter(|_| doc.history.current().len() >= 16 << 20 && self.selected.is_some())
            .map(|edit| (doc.page, edit.object));
        let target = cache.ahead.target(now, anchor, view.pages, paused, |p| {
            p == doc.page || recent.contains(&p)
        });
        let after = cache.ahead.ready_at(now, photo);
        let Some(page) = target else {
            return;
        };
        if after > now {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(after - now));
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(task) = Job::Activate(page as usize).start(
            vec![],
            ui.ctx(),
            doc.history.current(),
            None,
            &cache.reader,
            Some(stop.clone()),
        ) {
            cache.ahead.attempts.push(page);
            cache.ahead.pending = Some((task, stop));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn new_photo_gets_priority_without_starving_prefetch() {
        let mut a = super::Ahead::default();
        let photo = Some((8, 136));
        let first = a.ready_at(2., photo);
        assert!(first > 2.2);
        assert_eq!(a.ready_at(2.5, photo), first);
        assert!(a.ready_at(3.1, photo) <= 3.1);
        assert!(a.ready_at(3.2, Some((9, 136))) > 3.2);
        assert!(a.ready_at(3.3, None) <= 3.3);
        a.after = 6.;
        assert_eq!(a.ready_at(4., photo), 6.);
    }

    #[test]
    fn prefetch_changes_direction_and_skips_visible_or_prepared_pages() {
        let mut a = super::Ahead::default();
        assert_eq!(a.target(0., 2, 8, true, |_| false), None);
        assert_eq!(a.target(1., 2, 8, false, |i| i == 3), Some(4));
        a.attempts.push(4);
        assert_eq!(a.target(2., 2, 8, false, |i| i == 3), Some(5));
        a.attempts.push(5);
        assert_eq!(a.target(3., 2, 8, false, |_| false), None);
        assert_eq!(a.target(4., 1, 8, false, |_| false), Some(0));
        assert_eq!(a.target(5., 0, 8, false, |_| false), Some(1));
        assert_eq!(a.target(6., 7, 8, false, |_| false), Some(6));
    }

    use super::*;
    #[test]
    fn recent_previews_survive_a_round_trip_and_leave_room_for_the_viewport() {
        let ctx = Context::default();
        let texture = ctx.load_texture(
            "Prova",
            ColorImage::filled([1024, 1024], WHITE),
            TextureOptions::LINEAR,
        );
        let mut reader = Reader::default();
        for index in 0..15 {
            reader.pages.push(PageBox {
                index,
                turn: 0,
                points: vec2(612., 792.),
                offset: 792. * index as f32,
            });
        }
        // A texture is either visible or in the recent list, never charged
        // to both budgets. Use the same handle to keep the test lightweight.
        for page in 1..=12 {
            reader.set_window(page..page + 1, true, |_| false);
            reader.visible.insert(page, Some(texture.clone()));
        }
        assert_eq!(reader.recent.len(), RECENT_BYTES / texture.byte_size());
        assert_eq!(reader.recent.front().unwrap().0, 4);
        reader.set_window(4..7, true, |_| false);
        assert!(reader
            .raster_jobs(4..7, 4..7, (0, 5), 1., true, |_| false)
            .is_empty());
        assert_eq!(reader.visible[&4].as_ref().unwrap().id(), texture.id());
        assert!(reader.recent.iter().all(|(i, _)| !(4..7).contains(i)));
        // A detailed view supersedes the lightweight image without blocking
        // a new raster, even when scrolling back through the same range.
        reader.set_window(4..7, true, |i| i == 5);
        assert!(!reader.visible.contains_key(&5));
        assert!(reader
            .raster_jobs(4..7, 4..7, (0, 5), 1., true, |i| i == 5)
            .is_empty());
        reader.set_window(0..1, false, |_| false);
        assert!(reader.visible.is_empty() && reader.recent.is_empty());
        let small = ctx.load_texture(
            "Piccola",
            ColorImage::filled([8, 8], WHITE),
            TextureOptions::LINEAR,
        );
        for i in 0..RECENT_PAGES + 8 {
            reader.remember(i, small.clone());
        }
        assert_eq!(reader.recent.len(), RECENT_PAGES);
        assert_eq!(reader.recent.front().unwrap().0, 8);
    }

    #[test]
    fn strip_prioritizes_every_visible_sheet_before_preloading_neighbours() {
        let mut reader = Reader::default();
        for index in 0..15 {
            reader.pages.push(PageBox {
                index,
                turn: 0,
                points: vec2(612., 792.),
                offset: 792. * index as f32,
            });
        }
        let jobs = reader.raster_jobs(1..8, 2..7, (3, 4), 0.65, true, |_| false);
        let pages: Vec<_> = jobs.iter().map(|(i, _)| *i).collect();
        assert_eq!(pages, [4, 5, 2, 6, 1, 7]);
        let total: usize = jobs
            .iter()
            .map(|&(_, w)| 12 * w as usize * w as usize)
            .sum();
        assert!(total <= MAX_BYTES);
        assert_eq!(
            reader
                .raster_jobs(0..15, 1..14, (1, 13), 0.65, true, |_| false)
                .len(),
            8
        );
    }

    #[test]
    fn riduzione_delle_anteprime_senza_superare_il_budget() {
        let ctx = Context::default();
        let texture = ctx.load_texture(
            "Prova",
            ColorImage::filled([1024, 1024], WHITE),
            TextureOptions::LINEAR,
        );
        let mut reader = Reader::default();
        for index in 0..15 {
            reader.pages.push(PageBox {
                index,
                turn: 0,
                points: vec2(600., 1800.),
                offset: index as f32 * 1800.,
            });
        }
        for page in 1..=8 {
            reader.visible.insert(page, Some(texture.clone()));
        }
        assert_eq!(reader.bytes_used(), MAX_BYTES);
        // Il primo lavoro libera spazio ridimensionando un'anteprima.
        // Le altre pagine visibili possono quindi entrare nella stessa memoria.
        let mut n = 0;
        while let Some((page, width)) = reader
            .raster_jobs(0..15, 0..14, (0, 7), 3., true, |_| false)
            .into_iter()
            .next()
        {
            let job = Job::Raster(page as usize, width);
            n += 1;
            assert!(n <= 24, "Ricalcolo ripetuto a vista ferma");
            let Job::Raster(i, width) = job else {
                unreachable!()
            };
            if n == 1 {
                assert!(i <= 8 && width < 1024);
            }
            let image = ColorImage::filled([width as usize, 3 * width as usize], WHITE);
            let (tx, rx) = mpsc::sync_channel(1);
            reader.pending = Some(Pending { job, rx });
            assert!(tx.send(Output::Raster(Some(image), None)).is_ok());
            assert!(reader.collect(&ctx, 0..15, 7, 0).is_none());
            assert!(reader.bytes_used() <= MAX_BYTES);
        }
        assert_eq!(reader.visible.values().flatten().count(), 14);
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn una_risposta_tardiva_non_sostituisce_la_revisione_attiva() -> Result<()> {
        let ctx = Context::default();
        let engine = Engine::load(&library()?)?;
        let source = engine.page_op(&engine.blank()?, 0, studio_pdf::PageOp::Blank)?;
        let updated = engine.page_op(&source, 1, studio_pdf::PageOp::Rotate)?;
        let mut app = Studio::new(engine, false, None);
        app.open_doc(&ctx, "Versioni", source.clone())?;
        app.action(&ctx, Action::Cmd("continuous-vertical"))?;
        let preview = app.engine.preview(&source, 1)?;
        let view = View::from_preview(&ctx, &app.engine, &source, 1, preview);
        assert!(app.ui.page_cache.prepare(&app.docs[app.active], 1, view));
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = &mut app.ui.continuous;
        reader.pending = Some(Pending {
            job: Job::Raster(1, 200),
            rx,
        });
        reader.rebind(&app.engine, &app.ui.page_cache.reader, Some(&source), false)?;
        assert!(reader.pending.is_some());
        reader.remember(1, app.view.as_ref().unwrap().texture.clone());
        assert_eq!(reader.recent.len(), 1);
        app.change(&ctx, updated.clone(), "Ruotata")?;
        assert!(tx
            .send(Output::Raster(
                Some(ColorImage::filled([1, 1], WHITE)),
                None
            ))
            .is_err());
        assert_eq!(app.ui.continuous.flow, Some(Flow::Vertical));
        assert!(app.ui.continuous.same(Some(&updated)));
        assert!(app.ui.continuous.visible.is_empty());
        assert!(app.ui.continuous.recent.is_empty());
        app.action(&ctx, Action::Page(1))?;
        assert_eq!(app.view.as_ref().unwrap().rotation, 1);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn continuous_both_directions_zoom_navigation_and_return_to_editing() -> Result<()> {
        let ctx = Context::default();
        let engine = Engine::load(&library()?)?;
        let mut bytes = engine.blank()?;
        for _ in 0..4 {
            bytes = engine.page_op(&bytes, 0, studio_pdf::PageOp::Blank)?;
        }
        bytes = engine.page_op(&bytes, 2, studio_pdf::PageOp::Rotate)?;
        let mut app = Studio::new(engine, false, None);
        app.open_doc(&ctx, "Test lettura", bytes.clone())?;
        let mut time = 0.;
        let mut frame = |app: &mut Studio, events: Vec<Event>| {
            time += 0.035;
            let _ = ctx.run(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                    events,
                    ..Default::default()
                },
                |ctx| app.draw(ctx),
            );
        };
        for (command, axis) in [("continuous-vertical", 1), ("continuous-horizontal", 0)] {
            app.action(&ctx, Action::Page(0))?;
            app.action(&ctx, Action::Cmd(command))?;
            app.action(&ctx, Action::Cmd("fit"))?;
            frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            assert!(app.modify && !app.ui.facing);
            let before = app.ui.sheet_rect.unwrap();
            let position = app.ui.canvas_viewport.unwrap().center();
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(position),
                    Event::MouseWheel {
                        unit: MouseWheelUnit::Point,
                        delta: vec2(0., -470.),
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
            let start = std::time::Instant::now();
            while app.current().page != 1 && start.elapsed() < Duration::from_secs(8) {
                frame(&mut app, vec![]);
                std::thread::sleep(Duration::from_millis(5));
            }
            frame(&mut app, vec![]);
            assert_eq!(app.current().page, 1, "{command}: {:?}", app.ui.sheet_rect);
            assert_eq!(app.ui.goto, "2");
            assert!(app.ui.sheet_rect.unwrap().min[axis] > before.min[axis]);
            app.action(&ctx, Action::Page(4))?;
            frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            assert_eq!(app.current().page, 4);
            assert!(app.ui.sheet_rect.unwrap().contains(position));
            app.action(&ctx, Action::Page(2))?;
            frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            assert_eq!(app.current().page, 2);
            let rect = app.ui.sheet_rect.unwrap();
            assert!(rect.width() > rect.height());
            app.action(&ctx, Action::Zoom(1.25))?;
            frame(&mut app, vec![]);
            frame(&mut app, vec![]);
            assert_eq!(app.current().page, 2);
            assert!((app.document_zoom() - 1.25).abs() < 0.01);
            let enlarged = app.ui.sheet_rect.unwrap();
            assert!(enlarged.center().distance(position) < 3.);
            frame(
                &mut app,
                vec![Event::PointerMoved(position), Event::Zoom(1.2)],
            );
            frame(&mut app, vec![]);
            assert!((app.document_zoom() - 1.5).abs() < 0.01);
            assert!(app.ui.sheet_rect.unwrap().center().distance(position) < 3.);
            app.action(&ctx, Action::Zoom(0.125))?;
            let start = std::time::Instant::now();
            let displayed = |studio: &Studio| {
                (0..5)
                    .filter(|&i| {
                        i != studio.current().page
                            && (studio.ui.page_cache.ready(studio.current(), i)
                                || matches!(
                                    studio.ui.continuous.visible.get(&(i as usize)),
                                    Some(Some(_))
                                ))
                    })
                    .count()
            };
            while displayed(&app) != 4 && start.elapsed() < Duration::from_secs(8) {
                frame(&mut app, vec![]);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(app.current().page, 2);
            assert_eq!(displayed(&app), 4);
            assert!(
                app.ui
                    .continuous
                    .visible
                    .values()
                    .flatten()
                    .map(TextureHandle::byte_size)
                    .sum::<usize>()
                    <= MAX_BYTES
            );
            let original = app.ui.continuous.flow;
            app.action(&ctx, Action::Tab(0))?;
            assert!(!app.modify);
            app.action(&ctx, Action::Tab(3))?;
            frame(&mut app, vec![]);
            assert!(app.modify && app.ui.continuous.flow == original);
            assert_eq!(displayed(&app), 4);
            assert!(Arc::ptr_eq(app.current().history.current(), &bytes));
        }
        app.action(&ctx, Action::Page(4))?;
        app.action(&ctx, Action::Cmd("spread"))?;
        frame(&mut app, vec![]);
        assert!(app.ui.sheet_rect.unwrap().left() > app.ui.canvas_viewport.unwrap().center().x);
        app.action(&ctx, Action::Cmd("single"))?;
        assert!(!app.ui.facing && app.ui.continuous.flow.is_none());
        app.action(&ctx, Action::Cmd("continuous-vertical"))?;
        frame(&mut app, vec![]);
        let other = app.engine.blank()?;
        app.open_doc(&ctx, "Altro PDF", other)?;
        assert!(app.ui.continuous.flow.is_none() && app.ui.continuous.visible.is_empty());
        Ok(())
    }
}
