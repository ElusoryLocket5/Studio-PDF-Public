//! A photo is a visual overlay until the move, both page checks and the
//! next editable view have succeeded. Only the UI can commit a revision.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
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

    pub(super) fn paint_photo(
        &self,
        p: &Painter,
        page: Rect,
        turn: u8,
        index: usize,
        from: Rect,
        to: Rect,
    ) {
        if self
            .drag_layers
            .as_ref()
            .is_some_and(|l| l.paint(p, page, turn, index, from, to))
        {
            return;
        }
        if let Ok(slot) = self.solo_photo.0.lock() {
            if let Some(layers) = slot.as_ref().and_then(|pending| pending.layers.get()) {
                layers.paint(p, page, turn, index, from, to);
            }
        }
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
        p.add(mesh);
    }

    pub(super) fn paint(
        &self,
        p: &Painter,
        page: Rect,
        turn: u8,
        index: usize,
        from: Rect,
        to: Rect,
    ) -> bool {
        if !self.indices.contains(&index) || !from.is_positive() || !to.is_positive() {
            return false;
        }
        let visible = from.intersect(page);
        if !visible.is_positive() {
            return false;
        }
        let src = visible.expand(0.75).intersect(page);
        let mapping = emath::RectTransform::from_to(from, to);
        Self::patch(p, &self.below, page, src, src, turn);
        Self::patch(
            p,
            &self.photos,
            page,
            visible,
            mapping.transform_rect(visible),
            turn,
        );
        true
    }
}

#[derive(Clone)]
enum Target {
    Here(Selection, [f32; 4], [f32; 4]),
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
    reader: PageReader,
    view: View,
    previous_page: Option<View>,
    selection: Selection,
    pixels: [u32; 2],
}

struct Failure(String, Option<Incident>);

pub(super) struct Job {
    plan: Plan,
    result: mpsc::Receiver<std::result::Result<Checked, Failure>>,
    cancel: Arc<AtomicBool>,
    deferred: Option<Action>,
    pub(super) close_after: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Plan {
    fn matches(&self, doc: &Document) -> bool {
        self.tab == doc.id
            && self.revision == doc.revision
            && self.source == doc.page
            && Arc::ptr_eq(&self.data, doc.history.current())
    }

    fn run(&self, ctx: &Context, reader: PageReader, cancel: &AtomicBool) -> Result<Checked> {
        let check = || {
            if cancel.load(Ordering::Acquire) {
                Err(unchanged())
            } else {
                Ok(())
            }
        };
        check()?;
        let engine = Engine::load(&library()?)?;
        reader.edit_scope(&self.data, Some(self.dest), || {
            check()?;
            let (next, index) = match &self.target {
                Target::Here(sel, from, to) => {
                    (engine.transform(&self.data, sel, *from, *to)?, self.index)
                }
                Target::Across(drop) => {
                    let (next, moved) =
                        drop.transfer(&engine, &self.data, self.source, self.upright)?;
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
            Ok(Checked {
                next,
                reader,
                view,
                previous_page,
                selection,
                pixels,
            })
        })
    }
}

impl Job {
    pub(super) fn paint(
        &self,
        p: &Painter,
        view: &View,
        canvas: &Canvas,
        turn: u8,
        neighbours: &[(i32, Rect)],
    ) {
        if self.cancel.load(Ordering::Acquire) {
            return;
        }
        let Some(item) = view.items.get(self.plan.index) else {
            return;
        };
        let from = canvas.screen(item.bounds);
        let to = match &self.plan.target {
            Target::Here(_, _, bounds) => canvas.screen(*bounds),
            Target::Across(drop) => {
                let Some((_, page)) = neighbours.iter().find(|(i, _)| *i == self.plan.dest) else {
                    return;
                };
                drop.preview_at(canvas, *page, from)
            }
        };
        view.paint_photo(p, canvas.rect, turn, self.plan.index, from, to);
        p.rect_stroke(
            to,
            1,
            Stroke::new(1.5_f32, appearance::accent(p.ctx())),
            StrokeKind::Outside,
        );
    }
}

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
                Target::Here(sel, *a, *b)
            }
            Action::MovePhoto(s, a, b) => Target::Here(s.clone(), *a, *b),
            Action::DropOnPage(drop) => Target::Across(drop.clone()),
            _ => return Ok(false),
        };
        let (index, dest) = match &target {
            Target::Here(sel, a, b) => {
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
        self.ui.page_cache.ahead = Default::default();
        let reader = self.ui.page_cache.reader.clone();
        let (tx, result) = mpsc::sync_channel(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let work = plan.clone();
        let context = ctx.clone();
        std::thread::Builder::new()
            .name("PDF photo move".into())
            .spawn(move || {
                let reply = work
                    .run(&context, reader, &stop)
                    .map_err(|e| Failure(e.to_string(), Incident::from_error(e.as_ref())));
                let _ = tx.send(reply);
                context.request_repaint();
            })?;
        self.photo_move = Some(Job {
            plan,
            result,
            cancel,
            deferred: None,
            close_after: false,
        });
        self.drag_start = None;
        self.status = waiting();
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
                job.cancel.store(true, Ordering::Release);
                job.deferred = None;
                job.close_after = false;
                self.status = unchanged();
            }
            Action::Save | Action::SaveAs | Action::SaveCopy
                if !job.cancel.load(Ordering::Acquire) =>
            {
                job.deferred = Some(action);
                self.status = studio_pdf::localized!("Salvataggio dopo la verifica della foto…" => "Saving once the photo has been checked…");
            }
            Action::Switch(_) | Action::Close | Action::Home | Action::Page(_)
                if job.deferred.is_none() =>
            {
                job.deferred = Some(action);
                self.status = waiting();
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
        let result = job.result.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            ctx.request_repaint_after(Duration::from_millis(40));
            return Ok(());
        }
        let mut job = self.photo_move.take().unwrap();
        ctx.request_repaint();
        if job.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        if !job.plan.matches(self.current()) {
            return Err(unchanged().into());
        }
        let mut checked = match result {
            Ok(Ok(out)) => out,
            Ok(Err(Failure(message, category))) => {
                return Err(match category {
                    Some(code) => code.classify(message),
                    None => message.into(),
                })
            }
            Err(_) => return Err(unchanged().into()),
        };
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
        self.ui
            .continuous
            .moved_photo(&plan.data, &checked.next, [plan.source, plan.dest]);
        self.commit_view(
            checked.next,
            plan.dest,
            checked.view,
            checked.reader,
            true,
            crate::language::tr("Selezione spostata."),
        );
        if let Some(previous) = checked.previous_page.take() {
            if self.ui.facing {
                let turn = previous.turn(self.ui.upright, 0);
                let mut size = previous.points * previous.user_unit;
                if turn % 2 == 1 {
                    size = vec2(size.y, size.x);
                }
                self.ui.partner = Some((previous.texture.clone(), size, turn));
            }
            self.ui.page_cache.remember(plan.source, previous);
        } else {
            self.ui.partner = partner;
        }
        if same {
            self.ui.image_editors = locks;
        }
        self.selected = Some(checked.selection);
        self.ui.image_edit = Some(editor);
        self.note_placement(&[Element::Item(index)]);
        self.ui.tip = Some(ctx.input(|i| i.time) + 2.);
        self.error = false;
        if let Some(cmd) = job.deferred.take() {
            self.action(ctx, cmd)?;
        }
        if job.close_after {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        Ok(())
    }
}
