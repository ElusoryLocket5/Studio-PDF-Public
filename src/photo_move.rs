//! Live photo placements share one immutable page. Pointer input never waits
//! for serialization. Only the UI can commit a checked, still-current move.
use super::*;
use std::collections::VecDeque;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use studio_pdf::{worker::PageReader, Incident};

pub(super) fn waiting() -> String {
    studio_pdf::localized!("Verifica dello spostamento in corso…" => "Checking the photo move…")
}
fn unchanged() -> String {
    studio_pdf::localized!("Spostamento annullato. Documento invariato." => "Move cancelled. The document is unchanged.")
}

// This slot belongs to a single immutable View and is cleared on eviction.
// Large pages keep at most one extra photo, released when leaving the page.
#[derive(Default)]
pub(super) struct Solo(std::sync::Mutex<Option<Pending>>);
struct Pending {
    index: usize,
    stop: Arc<AtomicBool>,
    layers: Arc<std::sync::OnceLock<Layers>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl View {
    pub(super) fn request_photo(
        &self,
        ctx: &Context,
        doc: &Document,
        reader: &PageReader,
        index: usize,
    ) {
        if self.read_only
            || self.encrypted
            || doc.history.current().len() < 4 << 20
            || !matches!(self.items.get(index).map(|o| &o.kind), Some(Kind::Image))
            || self
                .drag_layers
                .as_ref()
                .is_some_and(|l| l.indices.contains(&index))
        {
            return;
        }
        let Ok(mut slot) = self.solo_photo.0.lock() else {
            return;
        };
        if slot.as_ref().is_some_and(|pending| pending.index == index) {
            return;
        }
        let pending = Pending {
            index,
            stop: Arc::default(),
            layers: Arc::default(),
        };
        let stop = pending.stop.clone();
        let output = pending.layers.clone();
        let (ctx, bytes, page, reader) = (
            ctx.clone(),
            doc.history.current().clone(),
            doc.page,
            reader.clone(),
        );
        let started = std::thread::Builder::new()
            .name("PDF photo preview".into())
            .spawn(move || {
                let Ok(engine) = library().and_then(|path| Engine::load(&path)) else {
                    return;
                };
                let Ok(data) = reader.photo_layers(&engine, &bytes, page, index, &stop) else {
                    return;
                };
                if !stop.load(Ordering::Acquire) {
                    let _ = output.set(Layers::new(&ctx, data));
                    ctx.request_repaint();
                }
            });
        if started.is_ok() {
            *slot = Some(pending);
        }
    }

    fn photo_layers(&self, index: usize) -> Option<PhotoTextures> {
        let textures = |layers: &Layers| {
            layers.indices.contains(&index).then(|| PhotoTextures {
                below: layers.below.clone(),
                photos: layers.photos.clone(),
            })
        };
        if let Some(pair) = self.drag_layers.as_ref().and_then(textures) {
            return Some(pair);
        }
        let slot = self.solo_photo.0.lock().ok()?;
        textures(slot.as_ref()?.layers.get()?)
    }

    pub(super) fn paint_photo(
        &self,
        p: &Painter,
        page: Rect,
        turn: u8,
        index: usize,
        from: Rect,
        to: Rect,
    ) {
        if let Some(pair) = self.photo_layers(index) {
            if let Some((src, crop)) = pair.region(page, from) {
                Layers::patch(p, &pair.below, page, src, src, turn);
                let dest = emath::RectTransform::from_to(from, to).transform_rect(crop);
                Layers::patch(p, &pair.photos, page, crop, dest, turn);
            }
        }
    }
}

struct PhotoTextures {
    below: TextureHandle,
    photos: TextureHandle,
}
impl PhotoTextures {
    fn region(&self, page: Rect, from: Rect) -> Option<(Rect, Rect)> {
        let visible = from.intersect(page);
        visible
            .is_positive()
            .then(|| (visible.expand(0.75).intersect(page), visible))
    }
}

pub(super) struct Layers {
    indices: Vec<usize>,
    below: TextureHandle,
    photos: TextureHandle,
}

impl Layers {
    pub(super) fn new(ctx: &Context, data: studio_pdf::DragLayers) -> Self {
        let load = |name, bytes: &[u8]| {
            ctx.load_texture(
                name,
                ColorImage::from_rgba_unmultiplied(data.size, bytes),
                TextureOptions::LINEAR,
            )
        };
        Self {
            indices: data.indices,
            below: load("Sfondo pagina", &data.below),
            photos: load("Foto pagina", &data.photos),
        }
    }
    pub(super) fn bytes(&self) -> usize {
        self.below.byte_size() + self.photos.byte_size()
    }

    // Sample exactly the visible part of the selected object. In particular
    // never use an arbitrary crop of the page as a picture of that object.
    fn patch(p: &Painter, texture: &TextureHandle, page: Rect, crop: Rect, to: Rect, turn: u8) {
        p.add(Self::mesh(texture, page, crop, to, turn));
    }
    fn mesh(texture: &TextureHandle, page: Rect, crop: Rect, to: Rect, turn: u8) -> Mesh {
        let mut mesh = Mesh::with_texture(texture.id());
        let corners = |r: Rect| {
            [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ]
        };
        for (src, pos) in corners(crop).into_iter().zip(corners(to)) {
            let v = (src - page.min) / page.size();
            let uv = match turn % 4 {
                1 => pos2(v.y, 1. - v.x),
                2 => pos2(1. - v.x, 1. - v.y),
                3 => pos2(1. - v.y, v.x),
                _ => v.to_pos2(),
            };
            mesh.vertices.push(epaint::Vertex {
                pos,
                uv,
                color: WHITE,
            });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        mesh
    }
}

impl View {
    pub(super) fn ready_photo(&self, i: usize) -> bool {
        self.photo_layers(i).is_some()
    }
    pub(super) fn transformed_photo(
        &self,
        p: &Painter,
        canvas: &Canvas,
        turn: u8,
        i: usize,
        frame: rotation_ui::Grips,
    ) {
        let Some(pair) = self.photo_layers(i) else {
            return;
        };
        let from = canvas.screen(self.items[i].bounds);
        let Some((src, crop)) = pair.region(canvas.rect, from) else {
            return;
        };
        Layers::patch(p, &pair.below, canvas.rect, src, src, turn);
        let dest = emath::RectTransform::from_to(from, frame.rect).transform_rect(crop);
        let mut mesh = Layers::mesh(&pair.photos, canvas.rect, crop, dest, turn);
        for vertex in &mut mesh.vertices {
            vertex.pos = frame.world(vertex.pos);
        }
        p.add(mesh);
    }
}

#[derive(Clone)]
enum Target {
    Here(Option<Selection>, [f32; 4], [f32; 4]),
    Across(sheet::PageDrop),
}

#[derive(Clone)]
struct Plan {
    data: Snapshot,
    tab: u64,
    revision: u64,
    source: i32,
    dest: i32,
    index: usize,
    target: Target,
    upright: bool,
}

struct Checked {
    next: Snapshot,
    history: History,
    reader: PageReader,
    view: View,
    previous_page: Option<View>,
    selection: Selection,
    pixels: [u32; 2],
}

struct Failure(String, Option<Incident>);

// The picture is already on screen. Only serialization waits briefly for
// rapid corrections, so a burst of input can produce a single PDF revision.
const QUIET_TIME: Duration = Duration::from_millis(3);

pub(super) struct Job {
    plan: Plan,
    queue: VecDeque<Plan>,
    focus: usize,
    grab: Option<Grab>,
    tap: Option<gestures::Tap>,
    work: Option<Work>,
    ready_at: Instant,
    follow: crate::pending::Follow,
}

struct Grab {
    index: usize,
    origin: Pos2,
    rect: Rect,
    sheet: Rect,
    translated: Option<Rect>,
    guides: Option<guides::Guides>,
}

struct Work {
    result: mpsc::Receiver<std::result::Result<Checked, Failure>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Plan {
    fn back_at_origin(&self) -> bool {
        matches!(&self.target, Target::Here(_,from,to) if from.iter().zip(to).all(|(a,b)|(a-b).abs()<0.001))
    }

    fn matches(&self, doc: &Document) -> bool {
        self.tab == doc.id
            && self.revision == doc.revision
            && self.source == doc.page
            && Arc::ptr_eq(&self.data, doc.history.current())
    }

    fn run(
        &self,
        ctx: &Context,
        reader: PageReader,
        cancel: &AtomicBool,
        mut history: History,
        saved: Snapshot,
        warm: Option<studio_pdf::worker::PhotoSource<'_>>,
    ) -> Result<Checked> {
        let check = || {
            if cancel.load(Ordering::Acquire) {
                Err(unchanged())
            } else {
                Ok(())
            }
        };
        check()?;
        let engine = Engine::load(&library()?)?;
        let refinement = (self.source != self.dest)
            .then(Refinement::reserve)
            .flatten();
        reader.photo_scope(
            &self.data,
            Some(self.dest),
            refinement.as_ref().map(|_| self.source),
            || {
                check()?;
                let (next, index) = match &self.target {
                    Target::Here(sel, from, to) => {
                        let fresh;
                        let sel = match sel {
                            Some(sel) => sel,
                            None => {
                                fresh = engine.select_item(&self.data, self.source, self.index)?;
                                &fresh
                            }
                        };
                        let next = match warm {
                            Some(source) => {
                                source.transform(&engine, &self.data, sel, *from, *to)?
                            }
                            None => engine.transform(&self.data, sel, *from, *to)?,
                        };
                        (next, self.index)
                    }
                    Target::Across(drop) => {
                        let (next, moved) =
                            drop.transfer(&engine, &self.data, self.source, self.upright, warm)?;
                        let [Element::Item(index)] = moved.as_slice() else {
                            return Err(unchanged().into());
                        };
                        (next, *index)
                    }
                };
                check()?;
                let (reader, preview, page) =
                    reader.after_edit(&engine, &self.data, &next, self.dest)?;
                if page != self.dest
                    || preview.read_only
                    || !matches!(preview.items.get(index).map(|o| &o.kind), Some(Kind::Image))
                {
                    return Err(unchanged().into());
                }
                let view = View::from_preview(ctx, &engine, &next, page, preview);
                let selection = view.pick_item(&engine, &next, page, index)?;
                let pixels = match view.prepared.pixels(index) {
                    Some(size) => size,
                    None => engine.selected_image_pixels(&selection)?,
                };
                check()?;
                // Both sheets can be visible. Never flash the old photograph on
                // the source page while loading the other side of a spread.
                let previous_page = if self.source != self.dest {
                    let p = reader.preview(&engine, &next, self.source)?;
                    Some(View::from_preview(ctx, &engine, &next, self.source, p))
                } else {
                    None
                };
                check()?;
                if let Some(token) =
                    refinement.filter(|_| view.texture.size().iter().all(|n| *n <= 768))
                {
                    token.start(ctx, &reader, &next, page, &view.texture)?;
                }
                history.apply_move(next.clone(), &saved);
                check()?;
                Ok(Checked {
                    next,
                    history,
                    reader,
                    view,
                    previous_page,
                    selection,
                    pixels,
                })
            },
        )
    }
}

// One optional refinement in flight. If busy the next transfer requests
// the normal full-size frame immediately. A texture is unique to its own
// immutable View, so a late render can never overwrite another revision.
struct Refinement;
static REFINING: AtomicBool = AtomicBool::new(false);
impl Drop for Refinement {
    fn drop(&mut self) {
        REFINING.store(false, Ordering::Release);
    }
}
impl Refinement {
    fn reserve() -> Option<Self> {
        REFINING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
    fn start(
        self,
        ctx: &Context,
        reader: &PageReader,
        data: &Snapshot,
        page: i32,
        texture: &TextureHandle,
    ) -> Result<()> {
        let ctx = ctx.clone();
        let data = Arc::downgrade(data);
        let reader = reader.clone();
        let mut texture = texture.clone();
        let path = library()?;
        std::thread::Builder::new()
            .name("PDF photo detail".into())
            .spawn(move || {
                let _slot = self;
                let Some(data) = data.upgrade() else { return };
                let Ok(engine) = Engine::load(&path) else {
                    return;
                };
                if let Ok(p) = reader.preview(&engine, &data, page) {
                    let image = ColorImage::from_rgba_unmultiplied(p.size, &p.rgba);
                    texture.set(image, TextureOptions::LINEAR);
                    ctx.request_repaint();
                }
            })?;
        Ok(())
    }
}

impl Work {
    fn start(ctx: &Context, plan: &Plan, reader: PageReader, doc: &Document) -> Result<Self> {
        // Snapshot and delta buffers are shared; comparing the complete PDF
        // belongs on the worker, even for the second move of the same image.
        let history = doc.history.clone();
        let saved = doc.saved.clone();
        let (tx, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let work = plan.clone();
        let context = ctx.clone();
        reader
            .clone()
            .start_photo(&plan.data, plan.source, move |warm| {
                let reply = work
                    .run(&context, reader, &stop, history, saved, warm)
                    .map_err(|e| Failure(e.to_string(), Incident::from_error(e.as_ref())));
                let _ = tx.send(reply);
                context.request_repaint();
            })?;
        Ok(Self { result, cancel })
    }
}

mod gestures;
impl Studio {
    pub(super) fn start_photo_move(&mut self, ctx: &Context, action: &Action) -> Result<bool> {
        if !matches!(
            action,
            Action::Transform(..) | Action::MovePhoto(..) | Action::DropOnPage(_)
        ) || self.ui.empty
            || self.ui.home
            || self.ui.compare
            || self.ui.photo_editor.is_some()
            || self.edit.is_some()
            || !self.modify
            || self.opening_busy()
        {
            return Ok(false);
        }
        let Some(view) = self.view.as_ref() else {
            return Ok(false);
        };
        let doc = self.current();
        if view.read_only || view.encrypted || doc.history.current().len() < 4 << 20 {
            return Ok(false);
        }
        let target = match action {
            Action::Transform(a, b) => {
                let Some(sel) = self.selected.clone() else {
                    return Ok(false);
                };
                Target::Here(Some(sel), *a, *b)
            }
            Action::MovePhoto(s, a, b) => Target::Here(Some(s.clone()), *a, *b),
            Action::DropOnPage(drop) => Target::Across(drop.clone()),
            _ => return Ok(false),
        };
        let (index, dest) = match &target {
            Target::Here(Some(sel), a, b) => {
                let [i] = sel.indices() else {
                    return Ok(false);
                };
                if sel.is_group()
                    || (0..2).any(|k| ((b[k + 2] - b[k]) - (a[k + 2] - a[k])).abs() > 0.01)
                    || a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.0001)
                {
                    return Ok(false);
                }
                (*i, doc.page)
            }
            Target::Here(None, ..) => return Ok(false),
            Target::Across(drop) => match drop.single_photo() {
                Some((i, d)) if d != doc.page && (0..view.pages).contains(&d) => (i, d),
                _ => return Ok(false),
            },
        };
        if !matches!(view.items.get(index).map(|i| &i.kind), Some(Kind::Image))
            || view.group_of(&Element::Item(index)).is_some()
        {
            return Ok(false);
        }
        view.request_photo(ctx, doc, &self.ui.page_cache.reader, index);
        let plan = Plan {
            data: doc.history.current().clone(),
            tab: doc.id,
            revision: doc.revision,
            source: doc.page,
            dest,
            index,
            target,
            upright: self.ui.upright,
        };
        self.pause_update_installation();
        // An existing prefetch can return the shared reader. Cancelling it
        // here would close its socket and force a full reload on drop.
        // editing_busy pauses new prefetches, and bind retires the old cache.
        self.photo_move = Some(Job {
            plan,
            queue: VecDeque::new(),
            focus: index,
            grab: None,
            tap: None,
            work: None,
            ready_at: Instant::now() + QUIET_TIME,
            follow: Default::default(),
        });
        self.drag_start = None;
        self.status.clear();
        self.ui.tip = None;
        self.error = false;
        ctx.request_repaint();
        Ok(true)
    }

    pub(super) fn during_photo_move(&mut self, ctx: &Context, action: Action) -> Result<()> {
        let Some(job) = self.photo_move.as_mut() else {
            return Ok(());
        };
        match action {
            Action::Clear | Action::Undo => {
                if job.grab.is_some() {
                    job.end_gesture();
                } else if job.queue.pop_back().is_some() {
                    job.focus = job.queue.back().unwrap_or(&job.plan).index;
                } else {
                    self.photo_move = None;
                }
                self.status.clear();
            }
            Action::Zoom(z) if !job.dragging() => self.set_document_zoom(z, None),
            Action::Nudge(delta)
                if !job.dragging()
                    && job.tap.as_ref().is_none_or(|t| t.page == job.plan.source) =>
            {
                if let Some(view) = self.view.as_ref() {
                    job.nudge(ctx, delta, view);
                }
            }
            Action::RotateSelection(_) | Action::ImageResize(_)
                if job.queue.is_empty() && !job.dragging() && job.tap.is_none() =>
            {
                job.follow.enqueue(action)?
            }
            Action::Save | Action::SaveAs | Action::SaveCopy => {
                job.follow.enqueue(action)?;
                self.status = studio_pdf::localized!("Salvataggio in corso…" => "Saving…");
            }
            Action::Switch(_) | Action::Close | Action::Home | Action::Page(_) => {
                job.follow.enqueue(action)?
            }
            _ => self.status = waiting(),
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn collect_photo_move(&mut self, ctx: &Context) -> Result<()> {
        let Some(job) = self.photo_move.as_ref() else {
            return Ok(());
        };
        if !job.plan.matches(self.current()) {
            self.photo_move = None;
            return Err(unchanged().into());
        }
        // Never change the coordinate system or replace a sheet under a held pointer.
        if job.dragging() {
            return Ok(());
        }
        if job.plan.back_at_origin() && job.queue.is_empty() {
            let job = self.photo_move.take().unwrap();
            self.status.clear();
            return self.finish_photo_intent(ctx, job);
        }
        if let Some(delay) = job.ready_at.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(delay);
            return Ok(());
        }
        let reply = job.work.as_ref().map(|w| w.result.try_recv());
        if matches!(reply, Some(Err(mpsc::TryRecvError::Empty))) {
            ctx.request_repaint_after(Duration::from_millis(8));
            return Ok(());
        }
        let mut job = self.photo_move.take().unwrap();
        ctx.request_repaint();
        if job
            .work
            .as_ref()
            .is_none_or(|w| w.cancel.load(Ordering::Acquire))
        {
            // Even a successful reply can refer to an older mouse release.
            drop(reply);
            if job.plan.back_at_origin() {
                job.plan = job.queue.pop_front().ok_or_else(unchanged)?;
                job.focus = job.plan.index;
            }
            if let Target::Here(sel, ..) = &mut job.plan.target {
                if sel.is_none() {
                    *sel = self.view.as_ref().and_then(|v| {
                        v.prepared
                            .selection(&job.plan.data, job.plan.source, &[job.plan.index])
                    });
                }
            }
            job.work = Some(Work::start(
                ctx,
                &job.plan,
                self.ui.page_cache.reader.clone(),
                self.current(),
            )?);
            self.photo_move = Some(job);
            return Ok(());
        }
        let mut checked = match reply {
            Some(Ok(Ok(out))) => out,
            Some(Ok(Err(Failure(message, category)))) => {
                return Err(match category {
                    Some(code) => code.classify(message),
                    None => message.into(),
                });
            }
            _ => return Err(unchanged().into()),
        };
        if !job.queue.is_empty() {
            return self.advance_photo_queue(ctx, job, checked);
        }
        let plan = &job.plan;
        let index = checked.selection.indices()[0];
        let bounds = checked.view.items[index].bounds;
        let mut editor = self
            .ui
            .image_edit
            .clone()
            .filter(|e| e.object == plan.index)
            .or_else(|| {
                self.ui
                    .image_editors
                    .get(&(plan.tab, plan.source, plan.index))
                    .cloned()
            })
            .unwrap_or_else(|| {
                image_edit::ImageEdit::new(
                    index,
                    bounds,
                    checked.pixels,
                    checked.pixels[0] as f32 * 72. / (bounds[2] - bounds[0]),
                )
            });
        editor.object = index;
        editor.sync_bounds(bounds);
        let same = plan.source == plan.dest;
        let locks = if same {
            std::mem::take(&mut self.ui.image_editors)
        } else {
            Default::default()
        };
        let partner = if same { self.ui.partner.take() } else { None };
        self.ui.continuous.keep_neighbours(
            &plan.data,
            &checked.next,
            [plan.source, plan.dest],
            &self.ui.page_cache,
        );
        self.docs[self.active].history = checked.history;
        self.finish_view(plan.dest, checked.view, checked.reader, "");
        self.keep_photo_neighbour(plan.source, checked.previous_page.take(), partner);
        if same {
            self.ui.image_editors = locks;
        }
        self.selected = Some(checked.selection);
        self.ui.image_edit = Some(editor);
        self.note_placement(&[Element::Item(index)]);
        self.ui.tip = None;
        self.error = false;
        self.finish_photo_intent(ctx, job)
    }

    fn finish_photo_intent(&mut self, ctx: &Context, job: Job) -> Result<()> {
        if let Some(tap) = job.tap.filter(|_| job.follow.can_focus()) {
            tap.finish(self, ctx)?;
        }
        job.follow.finish(self, ctx)
    }

    fn keep_photo_neighbour(
        &mut self,
        page: i32,
        other: Option<View>,
        partner: Option<(TextureHandle, Vec2, u8)>,
    ) {
        if let Some(previous) = other {
            if self.ui.facing {
                let turn = previous.turn(self.ui.upright, 0);
                let mut size = previous.points * previous.user_unit;
                if turn % 2 == 1 {
                    size = vec2(size.y, size.x);
                }
                self.ui.partner = Some((previous.texture.clone(), size, turn));
            }
            self.ui.page_cache.remember(page, previous);
        } else {
            self.ui.partner = partner;
        }
    }

    fn advance_photo_queue(&mut self, ctx: &Context, mut job: Job, checked: Checked) -> Result<()> {
        let plan = &job.plan;
        let (source, other) = match checked.previous_page {
            Some(original) => (original, Some(checked.view)),
            None => (checked.view, None),
        };
        // Same-page translations retain object order. A transfer removes one
        // item on the source page. Reject any other change to the mapping.
        let before = self.view.as_ref().ok_or_else(unchanged)?;
        let removed = other.is_some();
        if source.read_only
            || source.encrypted
            || source.items.len() + usize::from(removed) != before.items.len()
        {
            return Err(unchanged().into());
        }
        for pending in &mut job.queue {
            let old = pending.index;
            let index = old - usize::from(removed && old > plan.index);
            let a = before.items.get(old).ok_or_else(unchanged)?;
            let b = source.items.get(index).ok_or_else(unchanged)?;
            if !matches!(b.kind, Kind::Image)
                || b.photo_form != a.photo_form
                || b.photo_clipped != a.photo_clipped
                || a.bounds
                    .iter()
                    .zip(b.bounds)
                    .any(|(x, y)| (x - y).abs() > 0.01)
                || source.group_of(&Element::Item(index)).is_some()
            {
                return Err(unchanged().into());
            }
            pending.data = checked.next.clone();
            pending.revision = plan.revision.wrapping_add(1);
            pending.index = index;
            match &mut pending.target {
                Target::Here(sel, from, _) => {
                    *sel = None;
                    *from = b.bounds;
                }
                Target::Across(drop) => drop.reindex_photo(index),
            }
        }
        job.focus -= usize::from(removed && job.focus > plan.index);
        let partner = self.ui.partner.take();
        self.ui.continuous.keep_neighbours(
            &plan.data,
            &checked.next,
            [plan.source, plan.dest],
            &self.ui.page_cache,
        );
        self.ui.continuous.focus_without_scroll(plan.source);
        self.docs[self.active].history = checked.history;
        self.finish_view(plan.source, source, checked.reader, "");
        self.keep_photo_neighbour(plan.dest, other, partner);
        job.plan = job.queue.pop_front().ok_or_else(unchanged)?;
        if !job.motions().any(|p| p.index == job.focus) {
            job.focus = job.plan.index;
        }
        let reader = self.ui.page_cache.reader.clone();
        if let Some(view) = self.view.as_ref() {
            view.request_photo(ctx, self.current(), &reader, job.plan.index);
        }
        job.work = None;
        job.ready_at = Instant::now();
        ctx.request_repaint();
        self.photo_move = Some(job);
        Ok(())
    }
}
