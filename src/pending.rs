//! Edits to large documents run against one immutable revision. The window
//! owns the preview, selection, history and any requested save or close.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use studio_pdf::{worker::PageReader, Incident};

enum EditKind {
    Resize(Selection, [f32; 4], [f32; 4]),
    Rotate(f32),
    Translate([f32; 2]),
    Shape(Graphic, [f32; 4]),
    Group(bool),
}

// Intents carry no PDF indices. Reapply them to the selection reconstructed
// from the checked result. A failed operation drops the rest, including Save.
#[derive(Default)]
pub(super) struct Follow {
    steps: std::collections::VecDeque<Action>,
    save: Option<Action>,
    navigation: Option<Action>,
}
impl Follow {
    pub(super) fn can_focus(&self) -> bool {
        self.navigation.is_none() && !self.adjusting()
    }

    pub(super) fn adjusting(&self) -> bool {
        !self.steps.is_empty()
    }

    pub(super) fn enqueue(&mut self, action: Action) -> Result<()> {
        match (self.steps.back_mut(), action) {
            (_, cmd @ (Action::Save | Action::SaveAs | Action::SaveCopy)) => self.save = Some(cmd),
            (_, cmd @ (Action::Page(_) | Action::Home | Action::Close | Action::Switch(_))) => {
                self.navigation = Some(cmd)
            }
            (Some(Action::RotateSelection(old)), Action::RotateSelection(angle)) => {
                *old = (*old + angle) % 360.;
                if *old == 0. {
                    self.steps.pop_back();
                }
            }
            (Some(Action::ImageResize(old)), Action::ImageResize(size)) => *old = size,
            (_, cmd @ (Action::ImageResize(_) | Action::RotateSelection(_))) => {
                if self.steps.len() >= 32 {
                    return Err(working().into());
                }
                self.steps.push_back(cmd);
            }
            _ => return Err(working().into()),
        }
        Ok(())
    }

    pub(super) fn finish(self, studio: &mut Studio, ctx: &Context) -> Result<()> {
        for action in self
            .steps
            .into_iter()
            .chain(self.save)
            .chain(self.navigation)
        {
            studio.action(ctx, action)?;
        }
        Ok(())
    }
}

struct Prepared {
    data: Snapshot,
    history: History,
    reader: PageReader,
    view: View,
    selection: Option<Selection>,
    style: Option<TextStylePdf>,
}

struct Failure(String, Option<Incident>);

pub(super) struct Job {
    tab: u64,
    page: i32,
    rev: u64,
    source: Snapshot,
    items: Vec<Element>,
    angle: f32,
    to: [f32; 4],
    layer: Option<rotation_ui::Layers>,
    photo: Option<usize>,
    release: bool,
    reply: mpsc::Receiver<std::result::Result<Prepared, Failure>>,
    cancelled: Arc<AtomicBool>,
    delta: [f32; 2],
    grab: Option<Pos2>,
    preview_shift: Vec2,
    follow: crate::pending::Follow,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn interrupted() -> String {
    studio_pdf::localized!("La pagina è cambiata. Operazione annullata." => "The page changed. Operation cancelled.")
}
impl EditKind {
    fn apply(
        &self,
        engine: &Engine,
        data: &Snapshot,
        page: i32,
        items: &[Element],
    ) -> Result<Snapshot> {
        match self {
            Self::Resize(selection, from, to) => engine.transform(data, selection, *from, *to),
            Self::Rotate(angle) => engine.rotate_elements(data, page, items, *angle),
            Self::Translate(delta) => engine.translate_elements(data, page, items, *delta),
            Self::Shape(shape, to) => {
                engine.edit_graphic(data, page, shape, GraphicEdit::Transform(*to))
            }
            Self::Group(join) => engine.group_elements(data, page, items, *join),
        }
    }
}

impl Job {
    pub(super) fn paint(
        &mut self,
        ui: &Ui,
        p: &Painter,
        canvas: &Canvas,
        turn: u8,
        enabled: bool,
        view: &View,
    ) {
        let [dx, dy] = Canvas::delta((4 - canvas.rotation) % 4, self.delta);
        let target = canvas
            .screen(self.to)
            .translate(vec2(dx, -dy) * canvas.scale);
        let mut frame = rotation_ui::Grips {
            rect: target,
            angle: self.angle.to_radians(),
        };
        let (pressed, released, down, pos) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.primary_down(),
                i.pointer.interact_pos(),
            )
        });
        if !enabled || !ui.input(|i| i.focused) || (!down && !released) {
            self.grab = None;
            self.preview_shift = Vec2::ZERO;
        }
        if let Some(pos) = pos.filter(|_| enabled && !self.release) {
            if pressed
                && ui.clip_rect().contains(pos)
                && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
                && target.contains(frame.local(pos))
            {
                self.grab = Some(pos);
            }
            if let Some(start) = self.grab {
                self.preview_shift = pos - start;
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                frame.rect = target.translate(self.preview_shift);
                if released {
                    let shift = Canvas::delta(
                        canvas.rotation,
                        [
                            self.preview_shift.x / canvas.scale,
                            -self.preview_shift.y / canvas.scale,
                        ],
                    );
                    self.delta[0] += shift[0];
                    self.delta[1] += shift[1];
                    self.grab = None;
                    self.preview_shift = Vec2::ZERO;
                    ui.ctx().request_repaint();
                }
            }
        }
        if let Some(i) = self.photo {
            view.transformed_photo(p, canvas, turn, i, frame);
        }
        if let Some(layer) = &self.layer {
            layer.paint_at(p, canvas, turn, self.angle, canvas.pdf(frame.rect));
        }
        frame.paint(p, false, false);
    }
}

impl Studio {
    pub(super) fn editing_busy(&self) -> bool {
        self.photo_move.is_some()
            || self.pending.is_some()
            || self.submission.is_some()
            || self.travel.is_some()
            || self.writing.is_some()
    }

    pub(super) fn start_geometry(&mut self, ctx: &Context, action: &Action) -> Result<bool> {
        if self.ui.empty
            || self.ui.home
            || self.ui.compare
            || self.ui.photo_editor.is_some()
            || self.edit.is_some()
            || !self.modify
            || self.opening_busy()
            || !matches!(
                action,
                Action::Transform(..)
                    | Action::MoveTogether(..)
                    | Action::RotateSelection(..)
                    | Action::GraphicMove(..)
                    | Action::Cmd("group-objects" | "ungroup-objects")
            )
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
        let mut items = self.elements();
        let kind = match action {
            Action::Transform(a, b) => {
                let Some(sel) = self.selected.clone() else {
                    return Ok(false);
                };
                if a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.0001) {
                    return Ok(false);
                }
                let resized = (0..2).any(|k| ((a[k + 2] - a[k]) - (b[k + 2] - b[k])).abs() > 0.01);
                if resized && self.rotation_locked() {
                    return Ok(false);
                }
                if !resized && sel.count() > 1 {
                    EditKind::Translate([b[0] - a[0], b[1] - a[1]])
                } else {
                    EditKind::Resize(sel, *a, *b)
                }
            }
            Action::MoveTogether(elements, delta) => {
                items = elements.clone();
                EditKind::Translate(*delta)
            }
            Action::RotateSelection(angle)
                if angle.is_finite() && angle % 360. != 0. && !self.rotation_locked() =>
            {
                EditKind::Rotate(*angle)
            }
            Action::GraphicMove(i, to) => {
                let shape = self.graphic(*i)?.clone();
                items = vec![shape.element()];
                EditKind::Shape(shape, *to)
            }
            Action::Cmd(c @ ("group-objects" | "ungroup-objects")) if items.len() >= 2 => {
                EditKind::Group(*c == "group-objects")
            }
            _ => return Ok(false),
        };
        let Some(bounds) = items
            .iter()
            .map(|e| rotation_ui::object_bounds(view, e))
            .collect::<Option<Vec<_>>>()
            .and_then(|list| {
                list.into_iter().reduce(|a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                })
            })
        else {
            return Ok(false);
        };
        let mut angle = 0.;
        let to = match &kind {
            EditKind::Resize(_, _, to) | EditKind::Shape(_, to) => *to,
            EditKind::Translate([x, y]) => {
                [bounds[0] + x, bounds[1] + y, bounds[2] + x, bounds[3] + y]
            }
            EditKind::Rotate(a) => {
                angle = *a;
                bounds
            }
            _ => bounds,
        };
        if !to.iter().all(|v| v.is_finite()) || to[0] >= to[2] || to[1] >= to[3] {
            return Ok(false);
        }
        let release = matches!(kind, EditKind::Group(false));
        let photo = match items.as_slice() {
            [Element::Item(i)] if view.ready_photo(*i) => Some(*i),
            _ => None,
        };
        let layer = (photo.is_none() && !matches!(kind, EditKind::Group(_)))
            .then(|| rotation_ui::Layers::start(ctx, doc, items.clone(), bounds, true));
        let source = doc.history.current().clone();
        let data = source.clone();
        let reader = self.ui.page_cache.reader.clone();
        let mut history = doc.history.clone();
        let saved = doc.saved.clone();
        let page = doc.page;
        let (send, reply) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let work = items.clone();
        let context = ctx.clone();
        std::thread::Builder::new()
            .name("PDF geometry".into())
            .spawn(move || {
                let run = || -> Result<Prepared> {
                    let engine = Engine::load(&library()?)?;
                    reader.edit_scope(&data, Some(page), || {
                        if stop.load(Ordering::Acquire) {
                            return Err(interrupted().into());
                        }
                        let next = kind.apply(&engine, &data, page, &work)?;
                        if stop.load(Ordering::Acquire) {
                            return Err(interrupted().into());
                        }
                        let (reader, preview, actual) =
                            reader.after_edit(&engine, &data, &next, page)?;
                        if page != actual || preview.read_only {
                            return Err(interrupted().into());
                        }
                        let view = View::from_preview(&context, &engine, &next, page, preview);
                        let indices: Vec<_> = work
                            .iter()
                            .filter_map(|e| {
                                if let Element::Item(i) = e {
                                    Some(*i)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        let selection = if release || indices.len() != work.len() {
                            None
                        } else if indices.len() == 1 {
                            Some(view.pick_item(&engine, &next, page, indices[0])?)
                        } else {
                            Some(engine.select_items(&next, page, &indices)?)
                        };
                        if let EditKind::Resize(sel, ..) = &kind {
                            if sel.is_group()
                                && selection
                                    .as_ref()
                                    .is_none_or(|s| !s.is_group() || s.indices() != sel.indices())
                            {
                                return Err(interrupted().into());
                            }
                        }
                        let style = if indices.len() == 1
                            && matches!(
                                view.items.get(indices[0]).map(|it| &it.kind),
                                Some(Kind::Text(_))
                            ) {
                            engine.style_at(&next, page, indices[0]).ok()
                        } else {
                            None
                        };
                        if stop.load(Ordering::Acquire) {
                            return Err(interrupted().into());
                        }
                        history.apply_move(next.clone(), &saved);
                        Ok(Prepared {
                            data: next,
                            history,
                            view,
                            reader,
                            selection,
                            style,
                        })
                    })
                };
                let result =
                    run().map_err(|e| Failure(e.to_string(), Incident::from_error(e.as_ref())));
                let _ = send.send(result);
                context.request_repaint();
            })?;
        self.pending = Some(Job {
            tab: doc.id,
            page,
            rev: doc.revision,
            source,
            items,
            angle,
            to,
            layer,
            photo,
            release,
            reply,
            cancelled,
            delta: [0.; 2],
            grab: None,
            preview_shift: Vec2::ZERO,
            follow: Default::default(),
        });
        self.drag_start = None;
        self.status.clear();
        self.ui.tip = None;
        self.error = false;
        self.ui.page_cache.ahead = Default::default();
        self.pause_update_installation();
        ctx.request_repaint();
        Ok(true)
    }

    pub(super) fn during_geometry(&mut self, ctx: &Context, action: Action) -> Result<()> {
        let Some(job) = self.pending.as_mut() else {
            return Ok(());
        };
        match action {
            Action::Clear | Action::Undo => {
                self.pending = None;
                self.status.clear();
            }
            Action::Zoom(z) => self.set_document_zoom(z, None),
            Action::Nudge([x, y]) if !job.release => {
                job.delta[0] += x;
                job.delta[1] += y;
            }
            Action::Save
            | Action::SaveCopy
            | Action::SaveAs
            | Action::Close
            | Action::Page(_)
            | Action::Home
            | Action::Switch(_) => job.follow.enqueue(action)?,
            Action::RotateSelection(_) | Action::ImageResize(_) if !job.release => {
                job.follow.enqueue(action)?
            }
            _ => self.status = working(),
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn poll_geometry(&mut self, ctx: &Context) -> Result<()> {
        let Some(job) = self.pending.as_ref() else {
            return Ok(());
        };
        if job.grab.is_some()
            && ctx
                .input(|i| i.focused && (i.pointer.primary_down() || i.pointer.primary_released()))
        {
            return Ok(());
        }
        let reply = job.reply.try_recv();
        if matches!(reply, Err(mpsc::TryRecvError::Empty)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
            return Ok(());
        }
        let mut job = self.pending.take().unwrap();
        let doc = self.current();
        if doc.id != job.tab
            || doc.page != job.page
            || doc.revision != job.rev
            || !Arc::ptr_eq(&job.source, doc.history.current())
        {
            return Err(interrupted().into());
        }
        let ready = match reply {
            Ok(Ok(out)) => out,
            Ok(Err(Failure(err, category))) => {
                return Err(match category {
                    Some(code) => code.classify(err),
                    None => err.into(),
                })
            }
            Err(_) => return Err(interrupted().into()),
        };
        let mut editors = std::mem::take(&mut self.ui.image_editors);
        if let Some(editor) = self.ui.image_edit.take() {
            editors.insert((job.tab, job.page, editor.object), editor);
        }
        let partner = self.ui.partner.take();
        self.ui.continuous.keep_neighbours(
            &job.source,
            &ready.data,
            [job.page; 2],
            &self.ui.page_cache,
        );
        self.docs[self.active].history = ready.history;
        self.finish_view(job.page, ready.view, ready.reader, "");
        self.ui.partner = partner;
        self.note_placement(&job.items);
        let view = self.view.as_ref().unwrap();
        for element in &job.items {
            if let Element::Item(i) = element {
                if let (Some(editor), Some(item)) = (
                    editors.get_mut(&(job.tab, job.page, *i)),
                    view.items.get(*i),
                ) {
                    if job.angle % 180. != 0. {
                        let [a, b, x, y] = editor.original;
                        editor.original = if job.angle % 90. == 0. {
                            [a, b, a + y - b, b + x - a]
                        } else {
                            item.bounds
                        };
                    }
                    editor.sync_bounds(item.bounds);
                }
            }
        }
        self.ui.image_editors = editors;
        if let Some(style) = ready.style {
            self.ui.style = style;
        }
        if !job.release {
            if let Some(sel) = ready.selection {
                if let [index] = sel.indices() {
                    self.ui.image_edit = self
                        .ui
                        .image_editors
                        .get(&(job.tab, job.page, *index))
                        .cloned();
                }
                self.ui.explicit_multi = sel.count() > 1;
                self.selected = Some(sel);
            } else if job
                .items
                .iter()
                .all(|e| rotation_ui::object_bounds(view, e).is_some())
            {
                if let [element] = job.items.as_slice() {
                    if let Some(index) = view.graphic_index(element) {
                        let _ = self.pick_graphic(ctx, index, false);
                    }
                } else {
                    self.ui.mix = job.items.clone();
                    self.ui.explicit_multi = true;
                }
            }
        }
        self.error = false;
        self.ui.tip = None;
        ctx.request_repaint();
        if !job.release && job.delta != [0.; 2] && !self.elements().is_empty() {
            self.action(ctx, Action::Nudge(job.delta))?;
        }
        std::mem::take(&mut job.follow).finish(self, ctx)?;
        Ok(())
    }
}
pub(super) fn working() -> String {
    studio_pdf::localized!("Completamento della modifica in corso…" => "Finishing the edit…")
}
