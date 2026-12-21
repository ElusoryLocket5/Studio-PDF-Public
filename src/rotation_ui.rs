//! All rotation controls dispatch the same atomic edit. Angles are relative to
//! the current selection, not the document view rotation.
use super::*;
use crate::language::tr;

pub(super) fn controls(ui: &mut Ui, angle: &mut f32, action: &mut Option<Action>) {
    ui.strong(tr("Ruota selezione"));
    ui.horizontal_wrapped(|ui| {
        for (label, hint, turn) in [
            ("−90°", tr("Ruota a sinistra di 90°"), -90.),
            ("+90°", tr("Ruota a destra di 90°"), 90.),
            ("180°", tr("Ruota di 180°"), 180.),
        ] {
            let response = ui.button(label).on_hover_text(hint);
            #[cfg(test)]
            interaction::record(ui, label, response.rect);
            if response.clicked() {
                *action = Some(Action::RotateSelection(turn));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        let field = ui
            .add(
                DragValue::new(angle)
                    .range(-360.0..=360.0)
                    .speed(1.)
                    .max_decimals(2)
                    .suffix("°"),
            )
            .on_hover_text(tr(
                "Valori positivi in senso orario, negativi in senso antiorario.",
            ));
        let valid = angle.is_finite() && *angle % 360. != 0.;
        let apply = ui.add_enabled(valid, Button::new(tr("Ruota")));
        if valid
            && (apply.clicked() || field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
        {
            *action = Some(Action::RotateSelection(*angle));
        }
    });
}

pub(super) fn menu(ui: &mut Ui, action: &mut Option<Action>) {
    ui.menu_button(tr("Ruota selezione"), |ui| {
        for (label, turn) in [
            (tr("Ruota a sinistra di 90°"), -90.),
            (tr("Ruota a destra di 90°"), 90.),
            (tr("Ruota di 180°"), 180.),
        ] {
            if ui.button(label).clicked() {
                *action = Some(Action::RotateSelection(turn));
                ui.close();
            }
        }
    });
}

impl Studio {
    pub(super) fn rotation_locked(&self) -> bool {
        let doc = self.current();
        let locked = |index: usize| {
            self.ui
                .image_edit
                .as_ref()
                .filter(|editor| editor.object == index)
                .or_else(|| self.ui.image_editors.get(&(doc.id, doc.page, index)))
                .is_some_and(|editor| editor.locked)
        };
        self.selected
            .as_ref()
            .is_some_and(|s| s.indices().iter().copied().any(locked))
            || self
                .ui
                .mix
                .iter()
                .any(|e| matches!(e,Element::Item(i) if locked(*i)))
    }

    pub(super) fn rotate_selection(&mut self, ctx: &Context, angle: f32) -> Result<()> {
        if angle % 360. == 0. {
            return Ok(());
        }
        if self.rotation_locked() {
            return Err(tr("Sblocca le dimensioni dell’immagine prima di ruotarla.").into());
        }
        let elements = self.elements();
        let doc = self.current();
        let (id, page) = (doc.id, doc.page);
        if elements.is_empty() {
            return Err(tr("Seleziona un elemento da ruotare.").into());
        }
        let next = self
            .engine
            .rotate_elements(doc.history.current(), page, &elements, angle)
            .map_err(|error| tr(&error.to_string()).to_owned())?;
        let mut editors = self.ui.image_editors.clone();
        if let Some(editor) = &self.ui.image_edit {
            editors.insert((id, page, editor.object), editor.clone());
        }
        let status = tr("Selezione ruotata.");
        self.change(ctx, next, status)?;
        self.note_placement(&elements);
        if let Some(view) = &self.view {
            for e in &elements {
                if let Element::Item(index) = e {
                    if let Some(editor) = editors.get_mut(&(id, page, *index)) {
                        let bounds = view.items[*index].bounds;
                        // After a quarter turn width and height exchange roles.
                        // Preserve the initial size for the Restore button.
                        if angle % 180. != 0. {
                            if angle % 90. == 0. {
                                let [l, b, r, t] = editor.original;
                                editor.original = [l, b, l + (t - b), b + (r - l)];
                            } else {
                                editor.original = bounds;
                            }
                        }
                        editor.sync_bounds(bounds);
                    }
                }
            }
        }
        self.ui.image_editors = editors;
        // A non-orthogonal text object may not support an inline editor.
        // Never report a failed edit once this revision is already committed.
        if self.select_elements(ctx, elements).is_err() {
            self.ui.mix.clear();
            self.ui.graphic = None;
            self.selected = None;
        }
        self.status = status.into();
        Ok(())
    }
}

use egui::emath::Rot2;
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};

// The frame follows the photo axes. The radius and the stem use screen
// points and therefore stay usable at both low and high magnification.
#[derive(Clone, Copy)]
pub(super) struct Grips {
    pub rect: Rect,
    pub angle: f32,
}

impl Grips {
    pub fn new(bounds: Rect, corners: Option<&studio_pdf::TextQuad>, canvas: &Canvas) -> Self {
        if let Some(q) = corners {
            let [tl, tr, _, bl] = q.corners().map(|v| canvas.project(v));
            let (w, h) = (tl.distance(tr), tl.distance(bl));
            if w > 0. && h > 0. && w.is_finite() && h.is_finite() {
                return Self {
                    rect: Rect::from_center_size(bounds.center(), vec2(w, h)),
                    angle: (tr - tl).angle(),
                };
            }
        }
        Self {
            rect: bounds,
            angle: 0.,
        }
    }
    pub fn world(self, point: Pos2) -> Pos2 {
        self.rect.center() + Rot2::from_angle(self.angle) * (point - self.rect.center())
    }
    pub fn local(self, point: Pos2) -> Pos2 {
        self.rect.center() + Rot2::from_angle(-self.angle) * (point - self.rect.center())
    }
    pub fn knob(self, clip: Rect) -> (Pos2, Pos2) {
        let r = self.rect;
        let mut fallback = None;
        for (pt, dir) in [
            (r.center_top(), Vec2::UP),
            (r.center_bottom(), Vec2::DOWN),
            (r.right_center(), Vec2::RIGHT),
            (r.left_center(), Vec2::LEFT),
        ] {
            let pair = (self.world(pt), self.world(pt + dir * 22.));
            if clip.shrink(10.).contains(pair.1) {
                return pair;
            }
            fallback.get_or_insert(pair);
        }
        fallback.unwrap()
    }
    pub fn paint(self, p: &Painter, hot: bool, turning: bool) {
        let points = [
            self.rect.left_top(),
            self.rect.right_top(),
            self.rect.right_bottom(),
            self.rect.left_bottom(),
        ]
        .map(|pt| self.world(pt));
        let grey = Color32::from_gray(115);
        for (width, color) in [(2_f32, Color32::from_white_alpha(155)), (1_f32, grey)] {
            p.add(Shape::closed_line(
                points.to_vec(),
                Stroke::new(width, color),
            ));
        }
        let (stem, knob) = self.knob(p.clip_rect());
        p.line_segment([stem, knob], Stroke::new(1_f32, grey));
        for pt in crate::sheet::handles(self.rect) {
            let handle = Rect::from_center_size(self.world(pt), Vec2::splat(7.));
            p.rect(
                handle,
                0,
                WHITE,
                Stroke::new(1_f32, grey),
                StrokeKind::Inside,
            );
        }
        let color = if hot || turning {
            appearance::ui_color(p.ctx(), BLUE)
        } else {
            grey
        };
        p.circle_filled(knob + vec2(0., 1.), 9.5, Color32::from_black_alpha(30));
        p.circle(knob, 8.5, WHITE, Stroke::new(1_f32, color));
        p.add(Shape::line(
            (0..=24)
                .map(|i| knob + Vec2::angled(0.35 + i as f32 * 0.215) * 4.1)
                .collect(),
            Stroke::new(1.35_f32, color),
        ));
        p.add(Shape::convex_polygon(
            vec![
                knob + vec2(4.5, -1.),
                knob + vec2(4.5, -5.5),
                knob + vec2(0., -1.),
            ],
            color,
            Stroke::NONE,
        ));
    }
}

pub(super) fn turn_delta(pivot: Pos2, start: Pos2, end: Pos2, initial: f32, snap: bool) -> f32 {
    let (a, b) = (start - pivot, end - pivot);
    if b.length_sq() < 4. || start.distance_sq(end) < 4. {
        return 0.;
    }
    let degrees = (a.x * b.y - a.y * b.x).atan2(a.dot(b)).to_degrees();
    if snap {
        return (degrees / 15.).round() * 15.;
    }
    // Snap the resulting orientation, even on a second drag of a tilted photo.
    // The returned transform is still relative to the original object.
    let target = initial + degrees;
    let axis = (target / 90.).round() * 90.;
    if (target - axis).abs() <= 4. {
        axis - initial
    } else {
        degrees
    }
}

// Decode once per gesture in the reader, never in the pointer-move loop.
// A delayed response belongs to that gesture alone and cannot replace a
// texture belonging to another page, document or revision.
pub(super) struct Layers {
    front: Arc<OnceLock<TextureHandle>>,
    back: Arc<OnceLock<TextureHandle>>,
    with_back: bool,
    stop: Arc<AtomicBool>,
    bounds: [f32; 4],
}
impl Drop for Layers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Layers {
    pub fn start(
        ctx: &Context,
        doc: &Document,
        elements: Vec<Element>,
        bounds: [f32; 4],
        with_back: bool,
    ) -> Self {
        let result = Self {
            front: Arc::default(),
            back: Arc::default(),
            with_back,
            stop: Arc::default(),
            bounds,
        };
        let (front, back, stop) = (
            result.front.clone(),
            result.back.clone(),
            result.stop.clone(),
        );
        let (ctx, bytes, page) = (ctx.clone(), doc.history.current().clone(), doc.page);
        let _ = std::thread::Builder::new()
            .name("studio-layer".to_owned())
            .spawn(move || {
                let Ok(engine) = library().and_then(|lib| Engine::load(&lib)) else {
                    return;
                };
                for (background, target) in [(false, front), (true, back)] {
                    if stop.load(Ordering::Relaxed) || (background && !with_back) {
                        return;
                    }
                    let Ok(pixels) = engine.workspace_layer(
                        &bytes,
                        page,
                        &elements,
                        bounds,
                        background,
                        Some(&stop),
                    ) else {
                        return;
                    };
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let size = [pixels.width() as usize, pixels.height() as usize];
                    let image = ColorImage::from_rgba_unmultiplied(size, pixels.as_raw());
                    let _ = target.set(ctx.load_texture(
                        "workspace-layer",
                        image,
                        TextureOptions::LINEAR,
                    ));
                    ctx.request_repaint();
                }
            });
        result
    }
    pub fn paint(&self, p: &Painter, canvas: &Canvas, turn: u8, degrees: f32) {
        self.paint_at(p, canvas, turn, degrees, self.bounds);
    }
    pub(super) fn paint_at(
        &self,
        p: &Painter,
        canvas: &Canvas,
        turn: u8,
        degrees: f32,
        bounds: [f32; 4],
    ) {
        let Some(texture) = self.front.get() else {
            return;
        };
        // Avoid showing a second copy over the original while the worker
        // is still rendering the rest of the sheet.
        if self.with_back {
            let Some(back) = self.back.get() else { return };
            crate::sheet::paper(p, canvas.rect, back, turn);
        }
        let center = canvas.screen(bounds).center();
        let [l, b, r, t] = bounds;
        let mut mesh = Mesh::with_texture(texture.id());
        let rotation = Rot2::from_angle(degrees.to_radians());
        for (point, uv) in [
            ([l, t], pos2(0., 0.)),
            ([r, t], pos2(1., 0.)),
            ([r, b], pos2(1., 1.)),
            ([l, b], pos2(0., 1.)),
        ] {
            mesh.vertices.push(epaint::Vertex {
                pos: center + rotation * (canvas.project(point) - center),
                uv,
                color: WHITE,
            });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        p.add(mesh);
    }
}

type PageKey = (u64, i32);

pub(super) fn object_bounds(view: &View, e: &Element) -> Option<[f32; 4]> {
    match e {
        Element::Item(i) => view.items.get(*i).map(|o| o.bounds),
        _ => view.graphic_index(e).map(|i| view.graphics[i].bounds),
    }
}

#[derive(Default)]
pub(super) struct Pasteboard {
    moved: BTreeMap<PageKey, BTreeMap<Element, Vec<[f32; 4]>>>,
    current: Option<(PageKey, u64, Vec<Rect>, Layers)>,
}

impl Pasteboard {
    pub fn close(&mut self, id: u64) {
        self.moved.retain(|(doc, _), _| *doc != id);
        if self
            .current
            .as_ref()
            .is_some_and(|((doc, _), ..)| *doc == id)
        {
            self.current = None;
        }
    }
    pub fn paint(
        &mut self,
        p: &Painter,
        doc: &Document,
        v: &View,
        canvas: &Canvas,
        clip: Rect,
    ) -> Rect {
        let key = (doc.id, doc.page);
        let Some(moved) = self.moved.get(&key) else {
            self.current = None;
            return Rect::NOTHING;
        };
        if !self
            .current
            .as_ref()
            .is_some_and(|(k, revision, ..)| *k == key && *revision == doc.revision)
        {
            let mut ids = vec![];
            let mut rects = vec![];
            let mut union = Rect::NOTHING;
            for (e, positions) in moved {
                // Slots can be reused after deletion or a page replacement.
                // Only expose objects that were explicitly placed here.
                let Some(bounds @ [l, b, r, t]) =
                    object_bounds(v, e).filter(|b| positions.contains(b))
                else {
                    continue;
                };
                let raw = Rect::from_min_max(pos2(l, b), pos2(r, t));
                if raw.is_positive()
                    && !canvas
                        .rect
                        .expand(0.01)
                        .contains_rect(canvas.screen(bounds))
                {
                    ids.push(e.clone());
                    rects.push(raw);
                    union = union.union(raw);
                }
            }
            self.current = (!ids.is_empty()).then(|| {
                (
                    key,
                    doc.revision,
                    rects,
                    Layers::start(
                        p.ctx(),
                        doc,
                        ids,
                        [union.min.x, union.min.y, union.max.x, union.max.y],
                        false,
                    ),
                )
            });
        }
        let Some((_, _, rects, layers)) = &self.current else {
            return Rect::NOTHING;
        };
        let page = canvas.rect;
        // Never paint over the paper, its neighbours, or the tool panels.
        let mut hit = Rect::NOTHING;
        let point = p
            .ctx()
            .input(|i| i.pointer.press_origin().or(i.pointer.hover_pos()));
        for r in rects {
            let screen = canvas.screen([r.min.x, r.min.y, r.max.x, r.max.y]);
            if point.is_some_and(|a| clip.contains(a) && screen.expand(3.).contains(a)) {
                hit = hit.union(screen.expand(3.));
            }
        }
        for area in [
            Rect::from_min_max(clip.min, pos2(page.left(), clip.bottom())),
            Rect::from_min_max(pos2(page.right(), clip.top()), clip.max),
            Rect::from_min_max(pos2(page.left(), clip.top()), page.right_top()),
            Rect::from_min_max(page.left_bottom(), pos2(page.right(), clip.bottom())),
        ] {
            let part = area.intersect(clip);
            if part.is_positive() {
                let painter = p.with_clip_rect(part);
                if layers.front.get().is_none() {
                    for r in rects {
                        painter.rect_stroke(
                            canvas.screen([r.min.x, r.min.y, r.max.x, r.max.y]),
                            0,
                            Stroke::new(1_f32, SLATE),
                            StrokeKind::Inside,
                        );
                    }
                } else {
                    layers.paint(&painter, canvas, 0, 0.);
                }
            }
        }
        hit.intersect(clip)
    }
}

impl Studio {
    pub(super) fn select_outside(&mut self, ctx: &Context) -> Result<()> {
        let v = self
            .view
            .as_ref()
            .filter(|v| !v.read_only && self.modify)
            .ok_or("Pagina in sola lettura.")?;
        let page = Rect::from_min_max(v.origin.to_pos2(), v.logical_max().to_pos2()).expand(0.01);
        let outside = |[l, b, r, t]: [f32; 4]| {
            !page.contains_rect(Rect::from_min_max(pos2(l, b), pos2(r, t)))
        };
        let graphics = v
            .graphics
            .iter()
            .filter(|g| outside(g.bounds))
            .map(Graphic::element);
        let items = v
            .items
            .iter()
            .enumerate()
            .filter(|(_, o)| matches!(o.kind, Kind::Image | Kind::Text(_)) && outside(o.bounds))
            .map(|(i, _)| Element::Item(i));
        let current = self.elements();
        let mut options = graphics.chain(items);
        let first = options
            .next()
            .ok_or(tr("Non ci sono elementi fuori pagina."))?;
        let mut found = current.contains(&first);
        let next = options
            .find(|item| {
                if current.contains(item) {
                    found = true;
                    false
                } else {
                    found
                }
            })
            .unwrap_or(first);
        self.ui.draw = "";
        self.select_elements(ctx, vec![next])?;
        self.note_placement(&self.elements());
        self.status=tr("Elemento fuori pagina selezionato. Trascinalo oppure usa Vista → Riporta selezione sul foglio.").into();
        Ok(())
    }

    pub(super) fn return_outside(&mut self, ctx: &Context) -> Result<()> {
        let v = self
            .view
            .as_ref()
            .filter(|v| !v.read_only && self.modify)
            .ok_or("Pagina in sola lettura.")?;
        let canvas = Canvas {
            origin: v.origin,
            scale: 1.,
            rotation: 0,
            rect: Rect::from_min_size(Pos2::ZERO, v.logical_points()),
        };
        let objects = self.elements();
        let area = objects
            .iter()
            .filter_map(|obj| v.element_rect(obj, &canvas))
            .reduce(Rect::union)
            .ok_or("Selezione assente.")?;
        if canvas.rect.expand(0.01).contains_rect(area) {
            return Ok(());
        }
        let delta = canvas.rect.center() - area.center();
        self.nudge(ctx, [delta.x, -delta.y])
    }

    pub(super) fn note_placement(&mut self, elements: &[Element]) {
        let key = (self.current().id, self.current().page);
        let Some(view) = &self.view else { return };
        let page = Rect::from_min_max(view.origin.to_pos2(), view.logical_max().to_pos2());
        let moved = self.ui.pasteboard.moved.entry(key).or_default();
        for e in elements {
            let Some(bounds @ [l, b, r, t]) = object_bounds(view, e) else {
                continue;
            };
            if !page
                .expand(0.001)
                .contains_rect(Rect::from_min_max(pos2(l, b), pos2(r, t)))
            {
                // Keep only coordinates for the current placement and the
                // 64 possible undo steps. Do not retain any PDF snapshots.
                let locations = moved.entry(e.clone()).or_default();
                if locations.last() != Some(&bounds) {
                    if locations.len() >= 65 {
                        locations.remove(0);
                    }
                    locations.push(bounds);
                }
            }
        }
        self.ui.pasteboard.current = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation_selection_undo_redo_and_image_ratio() -> Result<()> {
        let ctx = Context::default();
        let mut app = Studio::new(Engine::load(&library()?)?, false, None);
        let blank = app.engine.blank()?;
        let image = DynamicImage::new_rgb8(48, 24);
        let src = app
            .engine
            .add_image(&blank, 0, [100., 100., 220., 160.], &image)?;
        app.open_doc(&ctx, "Rotation", src.clone())?;
        app.action(&ctx, Action::Pick(0, false))?;
        app.action(&ctx, Action::RotateSelection(90.))?;
        let rotated = app.current().history.current().clone();
        assert_ne!(rotated, src);
        assert_eq!(
            app.view.as_ref().unwrap().items[0].bounds,
            [130., 70., 190., 190.]
        );
        assert_eq!(app.ui.image_edit.as_ref().unwrap().original_ratio(), 0.5);
        assert_eq!(app.selected.as_ref().unwrap().indices(), &[0]);
        app.action(&ctx, Action::Undo)?;
        assert_eq!(*app.current().history.current(), src);
        app.action(&ctx, Action::Redo)?;
        assert_eq!(*app.current().history.current(), rotated);
        Ok(())
    }
    #[test]
    fn group_rotates_as_one_revision_and_remains_selected() -> Result<()> {
        let ctx = Context::default();
        let mut app = Studio::new(Engine::load(&library()?)?, false, None);
        let mut data = app.engine.blank()?;
        for i in [180., 260.] {
            data = app.engine.insert_text(
                &data,
                0,
                [180., i],
                "Studio PDF",
                TextStylePdf::default(),
            )?;
        }
        app.open_doc(&ctx, "Rotation", data)?;
        app.action(&ctx, Action::Box([160., 155., 320., 300.]))?;
        app.action(&ctx, Action::Cmd("group-objects"))?;
        let grouped = app.current().history.current().clone();
        app.action(&ctx, Action::RotateSelection(-90.))?;
        assert!(app.group_selected());
        app.action(&ctx, Action::Undo)?;
        assert_eq!(*app.current().history.current(), grouped);
        Ok(())
    }
}

#[test]
fn quarter_turn_detents_are_absolute_and_release_outside_the_band() {
    let drag = |initial, d: f32, shift| {
        turn_delta(
            Pos2::ZERO,
            pos2(100., 0.),
            Pos2::ZERO + Vec2::angled(d.to_radians()) * 100.,
            initial,
            shift,
        )
    };
    for (initial, motion, delta) in [
        (0., 87., 90.),
        (0., -92., -90.),
        (0., 179., 180.),
        (0., 3., 0.),
        (33., 59., 57.),
        (-32., -61., -58.),
        (173., 95., 97.),
        (88., 0., 0.),
        (0., 22., 15.),
    ] {
        assert!((drag(initial, motion, motion == 22.) - delta).abs() < 0.001);
    }
    assert!((drag(0., 84., false) - 84.).abs() < 0.001);
    assert!((drag(0., 96., false) - 96.).abs() < 0.001);
}
