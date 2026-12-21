use super::*;
use crate::chrome::label;
pub(super) fn paper(p: &Painter, r: Rect, tex: &TextureHandle, angle: u8) {
    p.add(
        epaint::Shadow {
            offset: [0, 2],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(24),
        }
        .as_shape(r, CornerRadius::ZERO),
    );
    p.rect_filled(r, 0, WHITE);
    let uv = [pos2(0., 0.), pos2(1., 0.), pos2(1., 1.), pos2(0., 1.)];
    #[cfg(target_os = "macos")]
    if p.is_visible() && p.clip_rect().intersects(r) {
        lens::metal::page(r, tex.id(), angle);
    }
    let mut mesh = Mesh::with_texture(tex.id());
    for (n, point) in [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
    ]
    .into_iter()
    .enumerate()
    {
        mesh.vertices.push(epaint::Vertex {
            pos: point,
            uv: uv[(4 + n - angle as usize) % 4],
            color: WHITE,
        });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    p.add(mesh);
    p.rect_stroke(
        r,
        0,
        Stroke::new(1.25_f32, Color32::from_gray(207)),
        StrokeKind::Outside,
    );
}
impl Canvas {
    fn point(&self, point: Pos2) -> [f32; 2] {
        self.unproject(self.rect.clamp(point))
    }
    pub(super) fn guides(&self, p: &Painter, grid: bool, rulers: bool) {
        if !grid && !rulers {
            return;
        }
        let step = 36. * self.scale;
        if step < 1. {
            return;
        }
        let r = self.rect;
        for i in 0..=(r.width().max(r.height()) / step).min(500.) as i32 {
            let d = i as f32 * step;
            if d < r.width() {
                if grid {
                    p.vline(
                        r.left() + d,
                        r.y_range(),
                        (1_f32, Color32::from_black_alpha(20)),
                    );
                }
                if rulers {
                    let a = r.left_top() + vec2(d, 0.);
                    p.line_segment(
                        [a, a - vec2(0., 6.)],
                        (1_f32, appearance::ui_color(p.ctx(), SLATE)),
                    );
                    if i % 2 == 0 {
                        label(p, a - vec2(0., 13.), &(i * 36).to_string(), 10., SLATE);
                    }
                }
            }
            if d < r.height() {
                if grid {
                    p.hline(
                        r.x_range(),
                        r.top() + d,
                        (1_f32, Color32::from_black_alpha(20)),
                    );
                }
                if rulers {
                    let a = r.left_top() + vec2(0., d);
                    p.line_segment(
                        [a, a - vec2(6., 0.)],
                        (1_f32, appearance::ui_color(p.ctx(), SLATE)),
                    );
                    if i % 2 == 0 {
                        label(p, a - vec2(18., 0.), &(i * 36).to_string(), 10., SLATE);
                    }
                }
            }
        }
    }
}
pub(super) fn handles(r: Rect) -> [Pos2; 8] {
    [
        r.left_top(),
        r.center_top(),
        r.right_top(),
        r.right_center(),
        r.right_bottom(),
        r.center_bottom(),
        r.left_bottom(),
        r.left_center(),
    ]
}

// Con poco zoom i raggi di presa si sovrappongono sulle righe sottili.
fn handle_at(r: Rect, pos: Pos2) -> Option<usize> {
    // Sotto un certo zoom le otto aree di presa si sovrappongono fino al
    // centro. Riservare il cuore dell’oggetto al trascinamento, senza
    // spostare né rimpicciolire le maniglie visibili.
    let core = Rect::from_center_size(r.center(), r.size().min(vec2(24., 24.)) * 0.5);
    if core.contains(pos) {
        return None;
    }
    handles(r)
        .into_iter()
        .enumerate()
        .map(|(i, point)| (i, point.distance_sq(pos)))
        .filter(|&(_, d)| d < 8. * 8.)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

// La selezione rettangolare resta disponibile partendo dallo spazio vuoto.
// Il gesto su una foto ne conserva l'indice, anche attraversando altri oggetti.
enum DragTarget {
    Turn(Element, Box<rotation_ui::Layers>),
    Area,
    Selected,
    Photo(usize),
    Signature(usize, Rect, bool),
    Graphic(usize),
    Moving(Selection, Rect),
    Together(Vec<Element>, Rect),
}

pub(super) struct PagePress {
    point: Pos2,
    sheet: Rect,
    tool: &'static str,
    target: DragTarget,
    guides: Option<guides::Guides>,
    lifted_at: Option<f64>,
}

impl PagePress {
    pub(super) fn turning(&self) -> bool {
        matches!(self.target, DragTarget::Turn(..))
    }
    pub(super) fn area(point: Pos2, sheet: Rect, tool: &'static str) -> Self {
        Self {
            point,
            sheet,
            tool,
            target: DragTarget::Area,
            guides: None,
            lifted_at: None,
        }
    }

    fn lift(&mut self, ctx: &Context) -> Option<f32> {
        if !appearance::can_animate(ctx) {
            return None;
        }
        let now = ctx.input(|i| i.time);
        let t = ((now - *self.lifted_at.get_or_insert(now)) / 0.13).clamp(0., 1.) as f32;
        if t < 1. {
            ctx.request_repaint();
        }
        Some(1. - (1. - t).powi(3))
    }
}

// La texture del foglio include sfondi, annotazioni e campi. Un ritaglio
// trascinerebbe anche quelli nell'anteprima. Si anima solo la sagoma,
// senza interpolare la posizione del puntatore o rileggere il PDF.
// The selection is a measuring aid, not a glass control. Keep the
// stroke inside the exact projected bounds at every animation frame.
fn drag_outline(p: &Painter, r: Rect, lift: Option<f32>) {
    let edge = appearance::accent(p.ctx());
    if let Some(t) = lift {
        p.rect_filled(r, 0, edge.gamma_multiply((12. + t * 21.) / 255.));
    }
    p.rect_stroke(r, 0, Stroke::new(1.5_f32, edge), StrokeKind::Inside);
}

// Molte cornici sovrapposte coprirebbero il disegno. Mantieni la sola
// cornice complessiva anche durante il trascinamento della selezione.
const MAX_INNER_OUTLINES: usize = 16;

pub(super) fn exclude_neighbour(clip: &mut Rect, page: Rect, other: Rect) {
    if other.left() >= page.right() {
        clip.max.x = clip.right().min(other.left());
    } else if other.right() <= page.left() {
        clip.min.x = clip.left().max(other.right());
    } else if other.top() >= page.bottom() {
        clip.max.y = clip.bottom().min(other.top());
    } else if other.bottom() <= page.top() {
        clip.min.y = clip.top().max(other.bottom());
    }
}
fn object_bounds(s: &Selection, view: &View, canvas: &Canvas) -> Rect {
    s.indices().iter().fold(Rect::NOTHING, |r, &i| {
        r.union(canvas.screen(view.items[i].bounds))
    })
}

/// egui's click-and-drag response omits a drag whose movement and release arrive
/// in one frame. Keep the primary press until its actual release position; a
/// later hover event in the same frame must not change the committed geometry.
fn primary_release(
    ui: &Ui,
    visible: Rect,
    start: &mut Option<PagePress>,
    press: impl Fn(Pos2) -> PagePress,
) -> Option<Pos2> {
    enum Pointer {
        Press(Pos2, bool),
        Release(Pos2),
        Cancel,
    }
    let events = ui.input(|input| {
        input
            .raw
            .events
            .iter()
            .filter_map(|event| match event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                } => Some(if *pressed {
                    Pointer::Press(*pos, cfg!(target_os = "macos") && modifiers.ctrl)
                } else {
                    Pointer::Release(*pos)
                }),
                Event::PointerGone | Event::WindowFocused(false) => Some(Pointer::Cancel),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    let mut released = None;
    for event in events {
        match event {
            Pointer::Press(pos, context) => {
                *start = (!context
                    && visible.contains(pos)
                    && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
                    && !Popup::is_any_open(ui.ctx()))
                .then(|| press(pos));
                released = None;
            }
            Pointer::Release(pos) => released = Some(pos),
            Pointer::Cancel if released.is_none() => *start = None,
            Pointer::Cancel => {}
        }
    }
    released
}

fn drag_to(
    r: Rect,
    start: Pos2,
    end: Pos2,
    aspect_ratio: Option<f32>,
    locked: bool,
) -> Option<Rect> {
    if let Some(i) = handle_at(r, start) {
        if locked {
            return Some(r);
        }
        let end = handles(r)[i] + (end - start);
        if let Some(ratio) = aspect_ratio {
            let bounds = [r.left(), -r.bottom(), r.right(), -r.top()];
            return studio_pdf::image_layout::constrained_resize(bounds, i, [end.x, -end.y], ratio)
                .map(|[l, b, r, t]| Rect::from_min_max(pos2(l, -t), pos2(r, -b)))
                .or(Some(r));
        }
        let mut dest = r;
        if matches!(i, 0 | 6 | 7) {
            dest.min.x = end.x;
        }
        if matches!(i, 0..=2) {
            dest.min.y = end.y;
        }
        if matches!(i, 2..=4) {
            dest.max.x = end.x;
        }
        if matches!(i, 4..=6) {
            dest.max.y = end.y;
        }
        Some(dest)
    } else if r.contains(start) {
        Some(r.translate(end - start))
    } else {
        None
    }
}
#[derive(Default)]
pub(super) struct Spread {
    pub(super) left: i32,
    delta: f32,
    last_wheel: f64,
    consumed: bool,
    pub(super) other: Option<Rect>,
}

struct PageLayout {
    size: Vec2,
    scale: f32,
    turn: u8,
    active: Rect,
    other: Option<Rect>,
}

impl View {
    pub(super) fn item_at(&self, canvas: &Canvas, pos: Pos2, margin: f32) -> Option<usize> {
        self.items.iter().enumerate().rposition(|(i, item)| {
            matches!(item.kind, Kind::Image | Kind::Text(_))
                && canvas.screen(item.bounds).expand(margin).contains(pos)
                && self
                    .photo_frames
                    .get(&i)
                    .or_else(|| self.rotated_text.get(&i))
                    .is_none_or(|quad| {
                        quad.intersects(
                            canvas.pdf(Rect::from_center_size(pos, Vec2::splat(2. * margin))),
                        )
                    })
        })
    }
}

impl Studio {
    // La coppia visibile e il foglio che riceve i comandi sono indipendenti.
    pub(super) fn start_spread(&mut self) {
        let pages = self.view.as_ref().map_or(1, |v| v.pages);
        self.ui.spread.left = self.current().page.min((pages - 2).max(0));
        self.ui.spread.other = None;
    }

    pub(super) fn page_step(&self, step: i32) -> Option<Action> {
        let count = self.view.as_ref()?.pages;
        let (page, max) = if self.ui.facing && !self.ui.compare {
            (self.ui.spread.left, count - 2)
        } else {
            (self.current().page, count - 1)
        };
        let next = page + step;
        (0..=max).contains(&next).then_some(Action::Page(next))
    }

    pub(super) fn spread_scroll(
        &mut self,
        ui: &Ui,
        scroll: &egui::scroll_area::ScrollAreaOutput<Vec2>,
        action: &mut Option<Action>,
    ) {
        if !self.ui.facing
            || self.ui.compare
            || self.ui.settings_open
            || self.ui.dialog.is_some()
            || self.ui.photo_editor.is_some()
            || self.edit.is_some()
            || self.drag_start.is_some()
            || action.is_some()
            || Popup::is_any_open(ui.ctx())
            || !ui.rect_contains_pointer(scroll.inner_rect)
        {
            return;
        }
        let (delta, now) = ui.input(|i| {
            let mut delta = Vec2::ZERO;
            if !i.pointer.any_down() {
                for e in &i.events {
                    if let Event::MouseWheel {
                        unit,
                        delta: d,
                        modifiers,
                    } = e
                    {
                        if !modifiers.ctrl && !modifiers.command && !modifiers.mac_cmd {
                            delta += *d
                                * match unit {
                                    MouseWheelUnit::Point => 1.,
                                    MouseWheelUnit::Line => 40.,
                                    MouseWheelUnit::Page => 400.,
                                };
                        }
                    }
                }
            }
            (delta, i.time)
        });
        let axis = usize::from(delta.y.abs() >= delta.x.abs());
        let d = -delta[axis];
        if d.abs() < 0.1 {
            return;
        }
        // A pagina ingrandita la rotella scorre prima il foglio. Al margine,
        // una sola transizione per gesto, comprese le code inerziali.
        let max = (scroll.content_size[axis] - scroll.inner_rect.size()[axis]).max(0.);
        let at_edge = if d > 0. {
            scroll.inner[axis] >= max - 0.5
        } else {
            scroll.inner[axis] <= 0.5
        };
        let spread = &mut self.ui.spread;
        if now - spread.last_wheel > 0.20 || d * spread.delta < 0. {
            spread.delta = 0.;
            spread.consumed = false;
        }
        spread.last_wheel = now;
        if !at_edge || spread.consumed {
            return;
        }
        spread.delta += d;
        if spread.delta.abs() >= 32. {
            spread.consumed = true;
            *action = self.page_step(if d > 0. { 1 } else { -1 });
        }
    }

    // Registra anche le pagine passive con l'identificatore che useranno dopo
    // il cambio di focus. Così il primo clic o trascinamento appartiene già al
    // foglio puntato, anche quando il rilascio avviene nel fotogramma dopo.
    pub(super) fn activate_visible_page(&mut self, ui: &Ui, page: i32, rect: Rect) -> bool {
        let press = ui.input(|i| {
            // With tap-to-click, press and release may arrive together. egui
            // has already cleared press_origin by the time we draw that frame.
            i.pointer
                .any_pressed()
                .then(|| {
                    i.pointer.press_origin().or_else(|| {
                        i.raw.events.iter().rev().find_map(|e| match e {
                            Event::PointerButton {
                                pos,
                                button: PointerButton::Primary,
                                pressed: true,
                                ..
                            } => Some(*pos),
                            _ => None,
                        })
                    })
                })
                .flatten()
        });
        let allowed = !self.editing_busy()
            && !self.ui.settings_open
            && self.ui.dialog.is_none()
            && self.ui.photo_editor.is_none()
            && !self.ui.diagnostics.previewing()
            && !self.ui.menu
            && !self.ui.zoom_menu
            && !Popup::is_any_open(ui.ctx())
            && self.ui.angle == 0
            && !self.edit.as_ref().is_some_and(Edit::is_paragraph);
        if !allowed
            || !press.is_some_and(|p| {
                rect.contains(p)
                    && ui.clip_rect().contains(p)
                    && ui.ctx().layer_id_at(p) == Some(ui.layer_id())
            })
        {
            ui.interact(
                rect.expand(6.),
                ui.id().with(("foglio", page)),
                Sense::click_and_drag(),
            );
            return false;
        }
        let left = self.ui.spread.left;
        let old_page = self
            .ui
            .facing
            .then(|| {
                let view = self.view.as_ref()?;
                let turn = view.turn(self.ui.upright, self.ui.angle);
                let mut size = view.points * view.user_unit;
                if turn % 2 == 1 {
                    size = vec2(size.y, size.x);
                }
                Some((self.current().revision, (view.texture.clone(), size, turn)))
            })
            .flatten();
        let tool = self.ui.draw;
        let info = self.ui.img_info;
        let profile = self.ui.signature.clone();
        let preview = self.ui.signature_preview.clone();
        if let Err(e) = self.action(ui.ctx(), Action::Page(page)) {
            self.error = true;
            self.status = e.to_string();
            self.ui.tip = Some(ui.input(|i| i.time) + 5.);
            return false;
        }
        self.ui.spread.left = left;
        self.ui.pressed_viewport_width = self.ui.canvas_viewport.map(|r| r.width());
        // L'anteprima del foglio appena lasciato può passare all'altro lato,
        // salvo se abbiamo confermato una modifica prima di cambiare pagina.
        if let Some((revision, partner)) = old_page {
            if self.current().revision == revision {
                self.ui.partner = Some(partner);
            }
        }
        if !tool.is_empty()
            && !commands::repeatable(tool)
            && self
                .view
                .as_ref()
                .is_some_and(|v| !v.read_only || tool == "ocrarea")
        {
            self.ui.draw = tool;
            self.ui.img_info = info;
            self.ui.signature = profile;
            self.ui.signature_preview = preview;
            #[cfg(target_os = "macos")]
            if tool == "ocrarea" {
                if let Some(pending) = self.ui.pending_ocr.as_mut() {
                    pending.page = page;
                }
            }
        }
        ui.ctx().request_repaint();
        true
    }

    pub(super) fn partner(&mut self, ctx: &Context) {
        if (!self.ui.compare && !self.ui.facing) || self.ui.partner.is_some() {
            return;
        }
        let Some(view) = &self.view else { return };
        let (doc, page) = if self.ui.compare {
            let pair = self.ui.compare_with.as_ref().and_then(|pair| {
                let current = self.current();
                if pair.left != (current.id, current.revision) {
                    return None;
                }
                let other = self
                    .docs
                    .iter()
                    .find(|doc| !doc.locked && (doc.id, doc.revision) == pair.right)?;
                let page = pair.pages.get(current.page as usize).copied().flatten();
                Some((other, page))
            });
            let Some((other, page)) = pair else {
                self.ui.compare = false;
                self.ui.compare_with = None;
                return;
            };
            // Nessuna pagina corrispondente per una pagina rimossa.
            let Some(page) = page else { return };
            (other, page)
        } else {
            let current = &self.docs[self.active];
            if view.pages < 2 {
                self.ui.facing = false;
                return;
            }
            let left = self.ui.spread.left.min(view.pages - 2).max(0);
            let left = if (left..=left + 1).contains(&current.page) {
                left
            } else {
                current.page.min(view.pages - 2)
            };
            self.ui.spread.left = left;
            let page = if current.page == left { left + 1 } else { left };
            (current, page)
        };
        let partner = |v: &View| {
            let turn = v.turn(self.ui.upright, 0);
            let mut size = v.points * v.user_unit;
            if turn % 2 == 1 {
                size = vec2(size.y, size.x);
            }
            (v.texture.clone(), size, turn)
        };
        if let Some(saved) = self.ui.page_cache.view(doc, page) {
            self.ui.partner = Some(partner(saved));
            return;
        }
        let bytes = doc.history.current();
        let preview = if self.ui.compare {
            self.engine.preview(bytes, page)
        } else {
            self.ui.page_cache.reader.preview(&self.engine, bytes, page)
        };
        if let Ok(preview) = preview {
            let other = View::from_preview(ctx, &self.engine, bytes, page, preview);
            self.ui.partner = Some(partner(&other));
            if !self.ui.compare {
                self.ui.page_cache.remember(page, other);
            }
        }
    }
    fn page_layout(&self, avail: Vec2) -> Option<PageLayout> {
        let view = self.view.as_ref()?;
        let partner = self
            .ui
            .partner
            .as_ref()
            .filter(|_| self.ui.facing || self.ui.compare);
        let turn = view.turn(self.ui.upright, self.ui.angle);
        let base = if turn % 2 == 1 {
            vec2(view.points.y, view.points.x)
        } else {
            view.points
        } * view.user_unit;
        let total = partner.map_or(base, |(_, s, _)| vec2(base.x + s.x, base.y.max(s.y)));
        let delta = if partner.is_some() { 20. } else { 0. };
        let fit = ((avail.x - 72. - delta) / total.x).max(0.01);
        let scale = if self.ui.width_fit {
            fit
        } else if self.zoom == 0. {
            fit.min((avail.y - 60.) / total.y).max(0.01)
        } else {
            self.zoom * 4. / 3.
        };
        let size = total * scale + vec2(delta, 0.);
        let pad = ((avail - size) * 0.5).max(vec2(32., 24.));
        let last = self.ui.facing && !self.ui.compare && self.current().page != self.ui.spread.left;
        let left = if last {
            partner.map_or(0., |(_, s, _)| s.x * scale + delta)
        } else {
            0.
        };
        let rect = Rect::from_min_size(
            pad.to_pos2() + vec2(left, (size.y - base.y * scale) * 0.5 - 2.),
            base * scale,
        );
        let other = partner.map(|(_, s, _)| {
            Rect::from_min_size(
                pos2(
                    if last { pad.x } else { rect.right() + delta },
                    rect.center().y - s.y * scale * 0.5,
                ),
                *s * scale,
            )
        });
        Some(PageLayout {
            size: size + 2. * pad,
            scale,
            turn,
            active: rect,
            other,
        })
    }

    pub(super) fn page_scroll_area(&mut self, ui: &Ui, area: ScrollArea) -> ScrollArea {
        let first = if self.ui.facing {
            self.ui.spread.left
        } else {
            self.current().page
        };
        let area = area.id_salt((self.current().id, first, self.ui.facing, self.ui.compare));
        // Calcola lo spostamento prima del disegno. La correzione a fine frame
        // mostrava alternativamente l'offset vecchio e quello nuovo sul Mac.
        if let Some((point, pointer)) = self.ui.zoom_anchor.take() {
            let viewport = ui.available_rect_before_wrap();
            if let Some(layout) = self.page_layout(viewport.size()) {
                let mut target = layout.active.min + point * layout.active.size();
                if self.ui.facing {
                    if let Some((old, new)) = self
                        .ui
                        .spread
                        .other
                        .zip(layout.other)
                        .filter(|(r, _)| r.contains(pointer))
                    {
                        target = new.min + (pointer - old.min) / old.size() * new.size();
                    }
                }
                let offset = target.to_vec2() - (pointer - viewport.min);
                return area.scroll_offset(
                    offset.clamp(Vec2::ZERO, (layout.size - viewport.size()).max(Vec2::ZERO)),
                );
            }
        }
        area
    }

    pub(super) fn page_ui(&mut self, ui: &mut Ui, action: &mut Option<Action>) {
        self.ui.page_cache.collect_ahead(self.current().page);
        let Some(mut layout) = self.page_layout(ui.available_size()) else {
            return;
        };
        let origin = ui
            .allocate_exact_size(layout.size, Sense::hover())
            .0
            .min
            .to_vec2();
        let mut active = layout.active.translate(origin);
        self.ui.spread.other = None;
        if let Some(other) = layout.other {
            let mut rect = other.translate(origin);
            if self.ui.facing && !self.ui.compare && action.is_none() {
                let page = if self.current().page == self.ui.spread.left {
                    self.ui.spread.left + 1
                } else {
                    self.ui.spread.left
                };
                if self.activate_visible_page(ui, page, rect) {
                    std::mem::swap(&mut rect, &mut active);
                    layout.turn = self
                        .view
                        .as_ref()
                        .unwrap()
                        .turn(self.ui.upright, self.ui.angle);
                    self.partner(ui.ctx());
                }
            }
            self.ui.spread.other = Some(rect);
            if let Some((tex, _, turn)) = &self.ui.partner {
                paper(ui.painter(), rect, tex, *turn);
                Canvas {
                    origin: Vec2::ZERO,
                    rotation: 0,
                    rect,
                    scale: layout.scale,
                }
                .guides(ui.painter(), self.ui.grid, self.ui.rulers);
            }
        }
        // The active side can have changed on this very press.
        let neighbour = self.ui.spread.other.map(|rect| {
            let left = self.ui.spread.left;
            let index = if self.current().page == left {
                left + 1
            } else {
                left
            };
            (index, rect)
        });
        self.active_page_ui(
            ui,
            active,
            layout.scale,
            layout.turn,
            neighbour.as_slice(),
            action,
        );
        self.read_ahead(ui, self.current().page, action.is_none());
    }

    pub(super) fn active_page_ui(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        scale: f32,
        turn: u8,
        neighbours: &[(i32, Rect)],
        action: &mut Option<Action>,
    ) {
        let mut work = ui.clip_rect();
        for &(_, rect_other) in neighbours {
            exclude_neighbour(&mut work, rect, rect_other);
        }
        let Some(view) = &self.view else {
            return;
        };
        self.ui.sheet_rect = Some(rect);
        let p = ui.painter().clone();
        let canvas = Canvas {
            origin: view.origin,
            rect,
            scale: scale * view.user_unit,
            rotation: (view.rotation + turn) % 4,
        };
        let settings_open = self.ui.settings_open;
        let edit_output = self
            .edit
            .as_mut()
            .filter(|_| !settings_open)
            .and_then(|edit| {
                let output = if edit.is_paragraph() {
                    edit.paragraph_window(ui.ctx(), view, self.ui.style, action);
                    None
                } else {
                    Some(edit.input(ui, &canvas, self.ui.style, action))
                };
                let had_error = edit.problem().is_some();
                if self.submission.is_none() {
                    edit.update(
                        ui.ctx(),
                        &self.engine,
                        &self.docs[self.active],
                        self.ui.style,
                        &self.ui.page_cache.reader,
                    );
                }
                if had_error && edit.problem().is_none() {
                    self.status.clear();
                    self.error = false;
                }
                output
            });
        let page = self
            .edit
            .as_ref()
            .and_then(Edit::texture)
            .unwrap_or(&view.texture);
        paper(&p, rect, page, turn);
        if let Some(job) = &mut self.pending {
            let enabled = !settings_open
                && self.ui.dialog.is_none()
                && !self.ui.menu
                && !self.ui.zoom_menu
                && self.modify
                && !Popup::is_any_open(ui.ctx());
            job.paint(ui, &p, &canvas, turn, enabled, view);
            return;
        }
        if let Some(job) = &mut self.photo_move {
            if !settings_open
                && self.ui.dialog.is_none()
                && self.ui.photo_editor.is_none()
                && !self.ui.diagnostics.previewing()
                && !self.ui.menu
                && !self.ui.zoom_menu
                && self.modify
                && self.ui.angle == 0
                && self.ui.draw.is_empty()
                && !Popup::is_any_open(ui.ctx())
            {
                job.interact(
                    ui,
                    view,
                    &canvas,
                    neighbours,
                    &self.docs[self.active],
                    &self.ui.page_cache.reader,
                );
            } else {
                job.end_gesture();
            }
            job.paint(&p, view, &canvas, turn, neighbours);
            return;
        }
        let editable =
            self.modify && !view.read_only && self.ui.angle == 0 && self.ui.draw.is_empty();
        let outside = if editable {
            self.ui
                .pasteboard
                .paint(&p, &self.docs[self.active], view, &canvas, work)
        } else {
            Rect::NOTHING
        };
        Canvas { scale, ..canvas }.guides(&p, self.ui.grid, self.ui.rulers);
        let scale = canvas.scale;
        if settings_open {
            self.drag_start = None;
            return;
        }
        if let Some(edit) = self.edit.as_ref().filter(|e| e.is_paragraph()) {
            edit.paint_paragraph(&p, &canvas);
            return;
        }
        if let (Some(edit), Some(out)) = (&self.edit, edit_output) {
            edit.paint(&p, &canvas, self.ui.style, &out);
            #[cfg(target_os = "macos")]
            if context_click(&out.response) && !cfg!(test) {
                self.native_object_menu();
            }
            return;
        }
        if self.ui.angle != 0 {
            #[cfg(target_os = "macos")]
            {
                let response = ui.interact(rect, ui.id().with("pagina-ruotata"), Sense::click());
                if context_click(&response) && !cfg!(test) {
                    native_menu::popup_at_cursor(&[
                        native_menu::MenuEntry::item(crate::language::tr("Stampa…"), "print", true),
                        native_menu::MenuEntry::item(
                            crate::language::tr("Proprietà"),
                            "properties",
                            true,
                        ),
                    ]);
                }
            }
            return;
        }
        if let Some(r) = self
            .ui
            .hit_index
            .and_then(|i| self.ui.hits.get(i))
            .and_then(|f| f.rect)
        {
            p.rect_filled(
                canvas.screen(r).expand(2.),
                1,
                Color32::from_rgba_unmultiplied(255, 201, 15, 104),
            );
        }
        if self.ui.fields || self.ui.tab == 7 {
            for field in view.fields.iter().filter(|f| !f.ink_signature) {
                let rr = canvas.screen(field.rect);
                p.rect_filled(rr, 0, Color32::from_rgba_unmultiplied(100, 145, 228, 48));
                p.rect_stroke(rr, 1, Stroke::new(1_f32, BLUE), StrokeKind::Inside);
            }
        }
        let graphic_index = self
            .ui
            .graphic
            .as_ref()
            .map(|g| g.index)
            .filter(|&i| i < view.graphics.len());
        let mix = &self.ui.mix;
        let multi_bounds = |items: &[Element]| {
            items
                .iter()
                .filter_map(|e| view.element_rect(e, &canvas))
                .reduce(Rect::union)
        };
        let signature = self.ui.signature_widget.and_then(|i| {
            view.fields
                .get(i)
                .filter(|f| f.movable_signature())
                .map(|f| (i, canvas.screen(f.rect)))
        });
        let sel = self
            .selected
            .as_ref()
            .map(|sel| object_bounds(sel, view, &canvas))
            .or_else(|| graphic_index.map(|i| canvas.screen(view.graphics[i].bounds)))
            .or_else(|| multi_bounds(mix))
            .or_else(|| signature.map(|(_, r)| r));
        // Le maniglie conservano sempre la forma della selezione. Lo sblocco
        // delle misure nel pannello agisce solo sui valori inseriti lì.
        // Anche un singolo tracciato o un gruppo di soli tracciati conserva
        // le proporzioni. Un cerchio non deve deformarsi in un'ellisse.
        let keep_ratio = graphic_index.is_some() || self.selected.is_some();
        // Il riquadro di copia può sfiorare anche oggetti non racchiusi.
        // Disegna il contorno, ma non offrire maniglie o trascinamento collettivo.
        let partial = mix.is_empty()
            && !self.ui.explicit_multi
            && self
                .selected
                .as_ref()
                .is_some_and(|s| s.count() > 1 && !s.is_group());
        let size_locked = self.selected.as_ref().is_some_and(|s| {
            s.indices().iter().any(|&i| {
                matches!(view.items[i].kind, Kind::Image)
                    && (self
                        .ui
                        .image_edit
                        .as_ref()
                        .is_some_and(|e| e.object == i && e.locked)
                        || self
                            .ui
                            .image_editors
                            .get(&(self.current().id, self.current().page, i))
                            .is_some_and(|e| e.locked))
            })
        });
        let selected_image = self
            .selected
            .as_ref()
            .filter(|s| s.count() == 1)
            .map(|s| s.indices()[0])
            .filter(|&i| matches!(view.items[i].kind, Kind::Image));
        let grip_element = selected_image
            .map(Element::Item)
            .or_else(|| graphic_index.map(|i| view.graphics[i].element()))
            .filter(|_| {
                editable && !size_locked && !partial && mix.is_empty() && self.ui.dialog.is_none()
            });
        let grips = sel.zip(grip_element.as_ref()).map(|(r, _)| {
            rotation_ui::Grips::new(
                r,
                selected_image.and_then(|i| view.photo_frames.get(&i)),
                &canvas,
            )
        });
        let grab = |r: Rect, pos: Pos2| {
            grips.map_or_else(|| handle_at(r, pos), |f| handle_at(f.rect, f.local(pos)))
        };
        if let (Some(mut f), Some(element)) = (grips, grip_element) {
            let painter = p.with_clip_rect(work);
            let (_, knob) = f.knob(work);
            let zone = Rect::from_center_size(knob, Vec2::splat(21.)).intersect(work);
            let (origin, pointer, cancel, snap) = ui.input(|i| {
                (
                    i.pointer.press_origin(),
                    i.pointer.latest_pos(),
                    i.key_pressed(Key::Escape),
                    i.modifiers.shift,
                )
            });
            let hit = |pos: Pos2| {
                zone.contains(pos)
                    && knob.distance(pos) <= 10.5
                    && ui.ctx().layer_id_at(pos) == Some(ui.layer_id())
            };
            let hot = pointer.is_some_and(hit) && !Popup::is_any_open(ui.ctx());
            #[cfg(test)]
            interaction::record(ui, "Ruota foto", zone);
            if hot {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            let pressed = ui.input(|i| i.pointer.primary_pressed())
                && origin
                    .or_else(|| {
                        ui.input(|i| {
                            i.raw.events.iter().find_map(|e| match e {
                                Event::PointerButton {
                                    pressed: true,
                                    button: PointerButton::Primary,
                                    pos,
                                    ..
                                } => Some(*pos),
                                _ => None,
                            })
                        })
                    })
                    .is_some_and(hit);
            if pressed || self.drag_start.as_ref().is_some_and(PagePress::turning) {
                let doc = &self.docs[self.active];
                let end = primary_release(ui, zone, &mut self.drag_start, |start| {
                    let mut press = PagePress::area(start, rect, "");
                    let layers = rotation_ui::Layers::start(
                        ui.ctx(),
                        doc,
                        vec![element.clone()],
                        canvas.pdf(sel.unwrap()),
                        true,
                    );
                    press.target = DragTarget::Turn(element.clone(), Box::new(layers));
                    press
                });
                let Some(press) = self
                    .drag_start
                    .as_ref()
                    .filter(|s| s.sheet == rect && !cancel)
                else {
                    self.drag_start = None;
                    return;
                };
                let DragTarget::Turn(id, layers) = &press.target else {
                    self.drag_start = None;
                    return;
                };
                if id != &element {
                    self.drag_start = None;
                    return;
                }
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                if let Some(cursor) = end.or(pointer) {
                    let degrees = rotation_ui::turn_delta(
                        f.rect.center(),
                        press.point,
                        cursor,
                        f.angle.to_degrees(),
                        snap,
                    );
                    if degrees.is_finite() && degrees.abs() > 0.01 {
                        layers.paint(&painter, &canvas, turn, degrees);
                        f.angle += degrees.to_radians();
                        if end.is_some() && action.is_none() {
                            *action = Some(Action::RotateSelection(degrees));
                        }
                        let chip = Rect::from_center_size(cursor + vec2(0., -27.), vec2(64., 22.));
                        painter.rect_filled(chip, 9, Color32::from_black_alpha(190));
                        painter.text(
                            chip.center(),
                            Align2::CENTER_CENTER,
                            format!("{degrees:.1}°"),
                            FontId::proportional(12.),
                            WHITE,
                        );
                    }
                }
                f.paint(&painter, hot, true);
                if end.is_some() || !ui.input(|i| i.pointer.primary_down()) {
                    self.drag_start = None;
                }
                return;
            }
            f.paint(&painter, hot, false);
        } else if let Some(r) = sel {
            // Una sola cornice per i caratteri selezionati della stessa riga.
            // Non estendere il rettangolo alle lettere rimaste fuori dalla selezione.
            let mut rows = std::collections::BTreeMap::<usize, Rect>::new();
            let mut outline = |e: &Element| {
                let Some(bounds) = view.element_rect(e, &canvas) else {
                    return;
                };
                if let Element::Item(i) = e {
                    if let Some(line) = view.fragment(*i) {
                        rows.entry(line.indices[0])
                            .and_modify(|r| *r = r.union(bounds))
                            .or_insert(bounds);
                        return;
                    }
                }
                p.rect_stroke(bounds, 0, Stroke::new(1_f32, SLATE), StrokeKind::Inside);
            };
            if let Some(group) = self
                .selected
                .as_ref()
                .filter(|s| (2..=MAX_INNER_OUTLINES).contains(&s.count()) && !view.text_row(s))
            {
                for &i in group.indices() {
                    outline(&Element::Item(i));
                }
            }
            if mix.len() <= MAX_INNER_OUTLINES {
                for e in mix {
                    outline(e);
                }
            }
            for bounds in rows.values() {
                p.rect_stroke(*bounds, 0, Stroke::new(1_f32, SLATE), StrokeKind::Inside);
            }
            let border = r;
            p.rect_stroke(border, 0, Stroke::new(1_f32, BLUE), StrokeKind::Inside);
            if !size_locked && mix.is_empty() && !partial {
                for xy in handles(border) {
                    p.circle(xy, 3., WHITE, Stroke::new(1_f32, BLUE));
                }
            }
        }
        if self.ui.dialog.is_some() {
            self.drag_start = None;
            return;
        }
        if self.drag_start.as_ref().is_some_and(PagePress::turning) {
            self.drag_start = None;
        }
        let mut target = rect.expand(6.).union(outside);
        if let Some(r) = sel.filter(|_| editable) {
            target = target.union(r.expand(10.).intersect(work));
        }
        let res = ui.interact(
            target,
            ui.id().with(("foglio", self.current().page)),
            Sense::click_and_drag(),
        );
        let tool = self.ui.draw;
        if tool == "select" {
            let Some(selected) = &mut self.ui.selected_text else {
                return;
            };
            let mut start = self
                .drag_start
                .take()
                .filter(|s| s.sheet == rect && s.tool == tool);
            let release = primary_release(ui, rect.intersect(ui.clip_rect()), &mut start, |a| {
                PagePress::area(a, rect, tool)
            });
            if res.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Text);
            }
            if let Some(a) = start.as_ref().map(|s| s.point) {
                if let Some(z) = release.or_else(|| ui.input(|i| i.pointer.latest_pos())) {
                    let threshold = ui.ctx().options(|o| o.input_options.max_click_dist);
                    if (res.dragged_by(PointerButton::Primary) || release.is_some())
                        && a.distance(z) > threshold
                    {
                        selected.drag(canvas.point(a), canvas.point(z));
                    } else if res.double_clicked_by(PointerButton::Primary)
                        || res.triple_clicked_by(PointerButton::Primary)
                    {
                        selected.word(canvas.point(a));
                    } else if res.clicked_by(PointerButton::Primary) {
                        selected.clear();
                    }
                }
            }
            if release.is_none() && ui.input(|i| i.pointer.primary_down()) {
                self.drag_start = start;
            }
            let tint = Color32::from_rgba_unmultiplied(44, 119, 215, 72);
            let painter = p.with_clip_rect(p.clip_rect().intersect(rect));
            for &bounds in selected.spans() {
                painter.rect_filled(canvas.screen(bounds), 1, tint);
            }
            #[cfg(target_os = "macos")]
            if context_click(&res) && !cfg!(test) {
                native_menu::popup_at_cursor(&[
                    native_menu::MenuEntry::item(
                        crate::language::tr("Copia"),
                        "copy",
                        selected.has_selection(),
                    ),
                    native_menu::MenuEntry::item(
                        crate::language::tr("Seleziona tutto"),
                        "selectall",
                        true,
                    ),
                    native_menu::MenuEntry::Separator,
                    native_menu::MenuEntry::item(
                        crate::language::tr("Deseleziona"),
                        "cancel",
                        true,
                    ),
                ]);
            }
            if !cfg!(target_os = "macos") || cfg!(test) {
                res.context_menu(|ui| {
                    for (title, ok, next) in [
                        (
                            crate::language::tr("Copia"),
                            selected.has_selection(),
                            Action::Copy,
                        ),
                        (
                            crate::language::tr("Seleziona tutto"),
                            true,
                            Action::Cmd("select-all-text"),
                        ),
                        (crate::language::tr("Deseleziona"), true, Action::Clear),
                    ] {
                        if ui.add_enabled(ok, Button::new(title)).clicked() {
                            *action = Some(next);
                            ui.close();
                        }
                    }
                });
            }
            return;
        }
        let stamp = self
            .ui
            .signature
            .as_ref()
            .filter(|_| matches!(tool, "quick-place" | "esignplace"));
        let stamp_rect = |pos: Pos2| {
            let at = rect.clamp(pos);
            let area = Rect::from_min_size(at, (vec2(180., 50.) * scale).min(rect.size()));
            area.translate((rect.max - area.max).min(Vec2::ZERO))
        };
        if let (Some(profile), Some(pos)) = (stamp, res.hover_pos().filter(|_| !res.dragged())) {
            signature_ui::placement(
                &p,
                stamp_rect(pos),
                scale,
                profile,
                self.ui.signature_preview.as_ref(),
            );
        }
        if tool.starts_with("measure_") {
            if tool == "measure_distance" && self.ui.points.len() == 1 && context_click(&res) {
                if let Some(pos) = res.interact_pointer_pos() {
                    self.ui.points.push(canvas.point(pos));
                }
            }
            if res.clicked() && !context_click(&res) {
                if let Some(pos) = res.interact_pointer_pos() {
                    let point = canvas.point(pos);
                    if self
                        .ui
                        .points
                        .last()
                        .is_none_or(|p| (p[0] - point[0]).abs() + (p[1] - point[1]).abs() > 0.1)
                    {
                        self.ui.points.push(point);
                    }
                }
            }
            let points: Vec<_> = self.ui.points.iter().map(|q| canvas.project(*q)).collect();
            if points.len() > 1 {
                p.add(Shape::line(points, Stroke::new(1.5_f32, BLUE)));
            }
            if (tool == "measure_distance" && self.ui.points.len() == 3) || res.double_clicked() {
                *action = Some(Action::Paint(tool, [0.; 4]));
            }
            #[cfg(target_os = "macos")]
            if context_click(&res) && !cfg!(test) {
                let ready = self.ui.points.len() >= if tool == "measure_area" { 3 } else { 2 };
                native_menu::popup_at_cursor(&[
                    native_menu::MenuEntry::item(
                        crate::language::tr("Completa"),
                        "complete-measure",
                        ready,
                    ),
                    native_menu::MenuEntry::item(crate::language::tr("Annulla"), "cancel", true),
                ]);
            }
            if !cfg!(target_os = "macos") || cfg!(test) {
                res.context_menu(|ui| {
                    let ready = self.ui.points.len() >= if tool == "measure_area" { 3 } else { 2 };
                    if ui
                        .add_enabled(ready, Button::new(crate::language::tr("Completa")))
                        .clicked()
                    {
                        *action = Some(Action::Paint(tool, [0.; 4]));
                        ui.close();
                    }
                    if ui.button(crate::language::tr("Annulla")).clicked() {
                        *action = Some(Action::Clear);
                        ui.close();
                    }
                });
            }
            return;
        }
        let hit_with_margin = |pos: Pos2, margin: f32| view.item_at(&canvas, pos, margin);
        let hit = |pos| {
            hit_with_margin(pos, 3.).or_else(|| {
                if !canvas.rect.contains(pos) {
                    return None;
                }
                let point = canvas.point(pos);
                view.group_targets
                    .iter()
                    .find(|g| g.hit_test(point, 2. / canvas.scale))
                    .map(|g| g.indices[0])
            })
        };
        // Una didascalia inclusa nell’icona è parte dell’icona. Una foto
        // sopra il fondino conserva la priorità, salvo selezione esplicita.
        let graphic_at = |pos: Pos2| {
            if !canvas.rect.contains(pos) && !editable {
                return None;
            }
            let foreground = hit(pos);
            let on_text = foreground.is_some_and(|i| matches!(view.items[i].kind, Kind::Text(_)));
            let point = canvas.unproject(pos);
            view.graphics
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    g.indices.last().copied() >= foreground
                        && (g.kind != GraphicKind::Shape
                            || (!on_text && canvas.screen(g.bounds).area() <= 0.75 * rect.area()))
                        && g.hit_test(point, 2. / canvas.scale)
                })
                .max_by_key(|(_, g)| g.indices.last().copied())
                .map(|(i, _)| i)
        };
        let element_at = |pos: Pos2| {
            graphic_at(pos)
                .map(|i| {
                    let g = &view.graphics[i];
                    if g.kind == GraphicKind::Shape
                        && g.indices.len() == 1
                        && self
                            .selected
                            .as_ref()
                            .is_some_and(|s| s.indices().contains(&g.indices[0]))
                    {
                        Element::Item(g.indices[0])
                    } else {
                        g.element()
                    }
                })
                .or_else(|| hit(pos).map(Element::Item))
        };
        let (additive, free_drag) = ui.input(|i| {
            let modifiers = i
                .events
                .iter()
                .rev()
                .find_map(|e| match e {
                    Event::PointerButton {
                        button: PointerButton::Primary,
                        modifiers,
                        ..
                    } => Some(*modifiers),
                    _ => None,
                })
                .unwrap_or(i.modifiers);
            (
                modifiers.shift || modifiers.command || modifiers.mac_cmd,
                modifiers.alt || i.modifiers.alt,
            )
        });
        let explicit = if !mix.is_empty()
            || self.ui.explicit_multi
            || self.selected.as_ref().is_some_and(Selection::is_group)
        {
            self.elements()
        } else {
            vec![]
        };
        let together_at = |pos: Pos2| {
            let e = element_at(pos)?;
            if let Element::Item(i) = &e {
                if let Some(line) = view.fragment(*i).filter(|_| explicit.len() <= 1) {
                    let mut items: Vec<_> =
                        line.indices.iter().copied().map(Element::Item).collect();
                    items.sort_unstable();
                    return Some(items);
                }
            }
            if explicit.len() > 1 && explicit.contains(&e) {
                Some(explicit.clone())
            } else {
                view.group_of(&e).cloned()
            }
        };
        let under = |pos: Pos2| {
            // In Modulistica si può compilare anche sotto il margine vuoto di un tratto.
            if self.ui.tab == 7 && signature.is_none() {
                if let Some(i) = view
                    .fields
                    .iter()
                    .rposition(|f| !f.ink_signature && canvas.screen(f.rect).contains(pos))
                {
                    return Some(i);
                }
            }
            view.fields.iter().rposition(|f| {
                (!f.ink_signature || self.modify) && canvas.screen(f.rect).contains(pos)
            })
        };
        if let Some(pos) = res.hover_pos() {
            if !tool.is_empty() {
                ui.ctx().set_cursor_icon(if tool == "text" {
                    CursorIcon::Text
                } else {
                    CursorIcon::Crosshair
                });
            } else if let Some(j) = sel
                .filter(|_| {
                    mix.is_empty() && !partial && (signature.is_some() || under(pos).is_none())
                })
                .and_then(|r| grab(r, pos))
            {
                ui.ctx().set_cursor_icon(if size_locked {
                    CursorIcon::NotAllowed
                } else {
                    match j {
                        1 | 5 => CursorIcon::ResizeVertical,
                        3 | 7 => CursorIcon::ResizeHorizontal,
                        0 | 4 => CursorIcon::ResizeNwSe,
                        _ => CursorIcon::ResizeNeSw,
                    }
                });
            } else if let Some(i) = under(pos) {
                ui.ctx()
                    .set_cursor_icon(if self.modify && view.fields[i].movable_signature() {
                        CursorIcon::Grab
                    } else {
                        CursorIcon::PointingHand
                    });
            } else if self.modify && (hit(pos).is_some() || graphic_at(pos).is_some()) {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
        }
        if res.clicked() && !context_click(&res) {
            if let Some(pos) = res.interact_pointer_pos() {
                let [x, y] = canvas.point(pos);
                let default_rect = |w: f32, h: f32| {
                    [
                        x,
                        (y - h).max(view.origin.y),
                        (x + w).min(view.logical_max().x),
                        y,
                    ]
                };
                *action = match tool {
                    "text" => Some(Action::AddText([x, y])),
                    "note" | "check" => Some(Action::Paint(tool, default_rect(20., 20.))),
                    "esignplace" | "quick-place" => {
                        Some(Action::Paint(tool, canvas.pdf(stamp_rect(pos))))
                    }
                    "quick-text-place" => Some(Action::Paint(tool, default_rect(180., 22.))),
                    "quick-symbol" => Some(Action::Paint(tool, default_rect(16., 16.))),
                    "radio" => Some(Action::Paint(tool, default_rect(190., 66.))),
                    "field" | "stamp" | "free" | "sigfield" | "button" | "list" | "combo" => {
                        Some(Action::Paint(tool, default_rect(155., 25.)))
                    }
                    "image" => self.ui.img.as_ref().map(|img| {
                        let info = self.ui.img_info.unwrap_or_else(|| {
                            studio_pdf::image_layout::ImageInfo::from_image(img)
                        });
                        Action::Paint(
                            tool,
                            view.image_placement(info, Some([x, y])).unwrap_or([0.; 4]),
                        )
                    }),
                    "" => {
                        if let Some(i) = under(pos) {
                            // egui rileva il doppio clic sul foglio intero. Il primo
                            // clic deve aver selezionato proprio lo stesso elemento.
                            if self.modify
                                && view.fields[i].empty_signature
                                && self.ui.signature_widget == Some(i)
                                && res.double_clicked()
                            {
                                Some(Action::SignatureRename(i))
                            } else {
                                Some(Action::Form(i))
                            }
                        } else if self.modify && !view.read_only {
                            if additive {
                                element_at(pos).map(Action::ToggleElement)
                            } else if let Some(i) = graphic_at(pos) {
                                Some(Action::GraphicPick(
                                    i,
                                    graphic_index == Some(i) && res.double_clicked(),
                                ))
                            } else {
                                Some(hit(pos).map_or(Action::Clear, |i| {
                                    let same = self
                                        .selected
                                        .as_ref()
                                        .is_some_and(|s| s.indices().contains(&i));
                                    Action::Pick(i, same && res.double_clicked())
                                }))
                            }
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
            }
        }
        if (self.modify && !view.read_only) || matches!(tool, "snapshot" | "ocrarea") {
            let mut start = self
                .drag_start
                .take()
                .filter(|s| s.sheet == rect && s.tool == tool);
            let release = primary_release(ui, target.intersect(work), &mut start, |a| {
                let mut press = PagePress::area(a, rect, tool);
                if !tool.is_empty() {
                    return press;
                }
                if let Some((i, r)) = signature.filter(|(_, r)| handle_at(*r, a).is_some()) {
                    press.target = DragTarget::Signature(i, r, true);
                    return press;
                }
                if let Some(i) = under(a) {
                    if view.fields[i].movable_signature() {
                        press.target =
                            DragTarget::Signature(i, canvas.screen(view.fields[i].rect), false);
                    }
                    return press;
                }
                // Solo le maniglie già visibili possono iniziare un ridimensionamento.
                if !partial && mix.is_empty() && sel.is_some_and(|r| grab(r, a).is_some()) {
                    press.target = DragTarget::Selected;
                    return press;
                }
                if let Some(elements) = together_at(a) {
                    if let Some(bounds) = multi_bounds(&elements) {
                        press.target = DragTarget::Together(elements, bounds);
                        return press;
                    }
                }
                // Il riquadro di una forma vuota o inclinata può includere
                // altre forme o testo anche quando è già selezionata.
                let direct = graphic_at(a);
                if graphic_index.is_some_and(|i| {
                    if view.graphics[i].kind == GraphicKind::Shape {
                        direct == Some(i)
                    } else {
                        sel.is_some_and(|r| r.contains(a))
                    }
                }) {
                    press.target = DragTarget::Selected;
                    return press;
                }
                if let Some(i) = direct {
                    press.target = DragTarget::Graphic(i);
                    return press;
                }
                let front = hit_with_margin(a, 0.);
                let selected = self.selected.as_ref().filter(|_| !partial);
                // Una didascalia sovrapposta resta modificabile con un clic.
                // Un trascinamento diretto sulla foto non deve invece aprire
                // un riquadro di selezione che cattura anche la didascalia.
                let photo = front.and_then(|i| {
                    if matches!(view.items[i].kind, Kind::Image) {
                        return Some(i);
                    }
                    if selected.is_some_and(|s| {
                        s.indices().contains(&i) && (s.count() == 1 || s.is_group())
                    }) {
                        return None;
                    }
                    let caption = canvas.screen(view.items[i].bounds);
                    view.items[..i].iter().rposition(|item| {
                        if !matches!(item.kind, Kind::Image) {
                            return false;
                        }
                        let r = canvas.screen(item.bounds);
                        r.contains_rect(caption) && !r.contains_rect(rect.shrink(1.))
                    })
                });
                if let Some(i) = photo {
                    // Un riquadro accidentale non equivale a Raggruppa.
                    let already = selected.is_some_and(|s| {
                        (s.count() == 1 || s.is_group()) && s.indices().contains(&i)
                    });
                    press.target = if already {
                        DragTarget::Selected
                    } else {
                        DragTarget::Photo(i)
                    };
                } else if selected.is_some_and(|s| {
                    front.map_or_else(
                        || {
                            s.indices().iter().any(|&i| {
                                (!s.is_group() || !matches!(view.items[i].kind, Kind::Path))
                                    && canvas.screen(view.items[i].bounds).contains(a)
                            })
                        },
                        |i| s.indices().contains(&i),
                    )
                }) {
                    press.target = DragTarget::Selected;
                }
                press
            });
            self.drag_start = start;
            if ui.input(|input| input.pointer.primary_pressed()) {
                self.ui.points.clear();
                if let Some(s) = &self.drag_start {
                    self.ui.points.push(canvas.point(s.point));
                }
            }
            let threshold = ui
                .ctx()
                .options(|options| options.input_options.max_click_dist);
            let quick_release = self
                .drag_start
                .as_ref()
                .zip(release)
                .is_some_and(|(a, b)| a.point.distance(b) > threshold);
            let done = res.drag_stopped_by(PointerButton::Primary) || quick_release;
            if done || res.dragged_by(PointerButton::Primary) {
                if let (Some(press), Some(z)) = (
                    self.drag_start.as_mut(),
                    release.or_else(|| ui.input(|i| i.pointer.latest_pos())),
                ) {
                    let a = press.point;
                    let end = if tool.is_empty()
                        && !matches!(press.target, DragTarget::Area | DragTarget::Signature(..))
                    {
                        z
                    } else {
                        rect.clamp(z)
                    };
                    // Risolvi i gruppi una sola volta e solo dopo la soglia del clic.
                    if let DragTarget::Photo(i) = press.target {
                        let doc = &self.docs[self.active];
                        match view.pick_item(&self.engine, doc.history.current(), doc.page, i) {
                            Ok(s) => {
                                let bounds = object_bounds(&s, view, &canvas);
                                press.target = DragTarget::Moving(s, bounds);
                            }
                            Err(e) => {
                                self.error = true;
                                self.status = e.to_string();
                                self.drag_start = None;
                                return;
                            }
                        }
                    }
                    // Un'unica traslazione per anteprima e rilascio, anche
                    // nelle selezioni miste. Niente aggancio sulle maniglie.
                    let moving = match &press.target {
                        DragTarget::Together(_, r) | DragTarget::Moving(_, r) => Some(*r),
                        DragTarget::Graphic(i) => Some(canvas.screen(view.graphics[*i].bounds)),
                        DragTarget::Signature(_, r, false) => Some(*r),
                        DragTarget::Selected => sel.filter(|r| grab(*r, a).is_none()),
                        _ => None,
                    };
                    let moving = moving.filter(|_| a.distance(end) > threshold);
                    let photo = match &press.target {
                        DragTarget::Moving(s, _) => Some(s),
                        DragTarget::Selected if graphic_index.is_none() => self.selected.as_ref(),
                        _ => None,
                    }
                    .filter(|s| !s.is_group() && s.count() == 1)
                    .map(|s| s.indices()[0]);
                    let paint_photo = |to: Rect| {
                        if let (Some(i), Some(from)) = (photo, moving) {
                            view.request_photo(
                                ui.ctx(),
                                &self.docs[self.active],
                                &self.ui.page_cache.reader,
                                i,
                            );
                            view.paint_photo(&p, rect, turn, i, from, to);
                        }
                    };
                    let lift = if moving.is_some() && (!done || press.lifted_at.is_some()) {
                        press.lift(ui.ctx())
                    } else {
                        None
                    };
                    // A true drop is determined by the pointer, not by an
                    // overlapping bounding box. Keep grey margins editable
                    // and never send a move to a comparison document.
                    let destination = moving.and_then(|bounds| {
                        if self.ui.compare
                            || !ui.clip_rect().contains(z)
                            || ui.ctx().layer_id_at(z) != Some(ui.layer_id())
                        {
                            return None;
                        }
                        neighbours
                            .iter()
                            .find(|(_, other)| other.contains(z))
                            .map(|&(page, other)| (page, other, bounds))
                    });
                    if let Some((page, other, bounds)) = destination {
                        p.rect_stroke(
                            other,
                            0,
                            Stroke::new(1.5_f32, appearance::accent(ui.ctx())),
                            StrokeKind::Inside,
                        );
                        let placed = bounds.translate(z - a);
                        paint_photo(placed);
                        drag_outline(&p, placed, lift);
                        if done {
                            let items = |s: &Selection| {
                                DropItems::Objects(
                                    s.indices().iter().copied().map(Element::Item).collect(),
                                )
                            };
                            let payload = match &press.target {
                                DragTarget::Signature(i, _, false) => {
                                    Some(DropItems::Signature(*i, placed))
                                }
                                DragTarget::Moving(s, _) => Some(items(s)),
                                DragTarget::Graphic(i) => {
                                    Some(DropItems::Objects(vec![view.graphics[*i].element()]))
                                }
                                DragTarget::Together(v, _) => Some(DropItems::Objects(v.clone())),
                                DragTarget::Selected => {
                                    if let Some(i) = graphic_index {
                                        Some(DropItems::Objects(vec![view.graphics[i].element()]))
                                    } else {
                                        self.selected.as_ref().map(items)
                                    }
                                }
                                _ => None,
                            };
                            *action = payload.map(|payload| {
                                Action::DropOnPage(PageDrop {
                                    page,
                                    sheet: other,
                                    payload,
                                    pointer: z,
                                    anchor: canvas.unproject(a),
                                    rotation: canvas.rotation,
                                    scale: canvas.scale,
                                })
                            });
                            self.drag_start = None;
                        }
                        return;
                    }
                    let end = if let Some(bounds) = moving.filter(|_| !free_drag) {
                        let refs = press.guides.get_or_insert_with(|| {
                            let items = |s: &Selection| {
                                s.indices()
                                    .iter()
                                    .copied()
                                    .map(Element::Item)
                                    .collect::<Vec<_>>()
                            };
                            let elements = match &press.target {
                                DragTarget::Together(group, _) => group.clone(),
                                DragTarget::Moving(s, _) => items(s),
                                DragTarget::Graphic(i) => vec![view.graphics[*i].element()],
                                _ => match graphic_index {
                                    Some(i) => vec![view.graphics[i].element()],
                                    None => self.selected.as_ref().map_or_else(Vec::new, items),
                                },
                            };
                            guides::Guides::capture(view, &canvas, elements)
                        });
                        a + refs.snap(&p, rect, bounds, end - a, !done)
                    } else {
                        end
                    };
                    if let DragTarget::Signature(i, r, resize) = press.target {
                        let to = if resize {
                            let ratio =
                                view.fields[i].ink_signature.then(|| r.width() / r.height());
                            drag_to(r, a, end, ratio, false).unwrap_or(r)
                        } else {
                            r.translate(end - a)
                        };
                        if to.is_positive() {
                            drag_outline(&p, to, lift);
                            if done && to != r && rect.expand(0.01).contains_rect(to) {
                                *action =
                                    Some(Action::SignaturePlace(i, canvas.pdf(to.intersect(rect))));
                            }
                        }
                    } else if let DragTarget::Together(elements, bounds) = &press.target {
                        let shift = end - a;
                        let to = bounds.translate(shift);
                        if elements.len() <= MAX_INNER_OUTLINES {
                            for element in elements {
                                if let Some(r) = view.element_rect(element, &canvas) {
                                    p.rect_stroke(
                                        r.translate(shift),
                                        0,
                                        Stroke::new(1_f32, SLATE),
                                        StrokeKind::Inside,
                                    );
                                }
                            }
                        }
                        drag_outline(&p, to, lift);
                        if done && to != *bounds {
                            *action = Some(Action::MoveTogether(
                                elements.clone(),
                                Canvas::delta(
                                    canvas.rotation,
                                    [shift.x / canvas.scale, -shift.y / canvas.scale],
                                ),
                            ));
                        }
                    } else if let DragTarget::Graphic(i) = press.target {
                        let r = canvas.screen(view.graphics[i].bounds);
                        let to = r.translate(end - a);
                        drag_outline(&p, to, lift);
                        if done && to != r {
                            *action = Some(Action::GraphicMove(i, canvas.pdf(to)));
                        }
                    } else if let DragTarget::Moving(target, r) = &press.target {
                        let to = r.translate(end - a);
                        paint_photo(to);
                        drag_outline(&p, to, lift);
                        if done && to != *r {
                            *action = Some(Action::MovePhoto(
                                target.clone(),
                                canvas.pdf(*r),
                                canvas.pdf(to),
                            ));
                        }
                    } else if let Some((r, to)) = sel
                        .filter(|_| matches!(press.target, DragTarget::Selected))
                        .and_then(|r| {
                            {
                                let ratio = keep_ratio.then(|| {
                                    self.selected
                                        .as_ref()
                                        .filter(|s| {
                                            s.count() == 1
                                                && matches!(
                                                    view.items[s.indices()[0]].kind,
                                                    Kind::Image
                                                )
                                        })
                                        .and_then(|s| {
                                            self.ui.image_edit.as_ref().filter(|e| {
                                                e.object == s.indices()[0] && e.proportions
                                            })
                                        })
                                        .map_or_else(
                                            || r.width() / r.height(),
                                            |e| e.original_ratio(),
                                        )
                                });
                                if let Some(f) =
                                    grips.filter(|f| f.angle != 0. && grab(r, a).is_some())
                                {
                                    let ratio = f.rect.width() / f.rect.height();
                                    drag_to(
                                        f.rect,
                                        f.local(a),
                                        f.local(end),
                                        Some(ratio),
                                        size_locked,
                                    )
                                    .map(|d| {
                                        Rect::from_center_size(
                                            f.world(d.center()),
                                            r.size() * (d.width() / f.rect.width()),
                                        )
                                    })
                                } else {
                                    drag_to(r, a, end, ratio, size_locked)
                                }
                            }
                            .map(|d| (r, d))
                        })
                    {
                        if to.is_positive() {
                            paint_photo(to);
                            drag_outline(&p, to, lift);
                            if done && to != r {
                                *action = Some(if let Some(i) = graphic_index {
                                    Action::GraphicMove(i, canvas.pdf(to))
                                } else {
                                    Action::Transform(canvas.pdf(r), canvas.pdf(to))
                                });
                            }
                        }
                    } else {
                        let mut area = Rect::from_two_pos(a, end).intersect(rect);
                        if matches!(tool, "ink" | "signature" | "line") {
                            self.ui.points.push(canvas.point(end));
                            let mut pts: Vec<_> = self
                                .ui
                                .points
                                .iter()
                                .map(|&[x, y]| canvas.project([x, y]))
                                .collect();
                            if tool == "line" {
                                pts = vec![a, end];
                            }
                            area = pts
                                .iter()
                                .fold(Rect::NOTHING, |r, &q| r.union(Rect::from_pos(q)))
                                .expand(3.)
                                .intersect(rect);
                            p.add(Shape::line(pts, Stroke::new(2_f32, RED)));
                        } else if let Some(profile) = stamp {
                            signature_ui::placement(
                                &p,
                                area,
                                scale,
                                profile,
                                self.ui.signature_preview.as_ref(),
                            );
                        } else {
                            p.rect_filled(
                                area,
                                0,
                                Color32::from_rgba_unmultiplied(56, 112, 190, 32),
                            );
                            p.rect_stroke(area, 0, Stroke::new(1_f32, BLUE), StrokeKind::Inside);
                        }
                        if done && area.width() > 1. && area.height() > 1. {
                            let region = canvas.pdf(area);
                            *action = Some(match tool {
                                "" => {
                                    let mut enclosed = view.enclosed(area.expand(0.5), &canvas);
                                    if additive {
                                        enclosed.extend(self.elements());
                                    }
                                    // Copia parziale solo per pagine di testo e foto.
                                    // In una tavola vettoriale non selezionare mai
                                    // gli oggetti sfiorati o quello sotto il centro.
                                    if !additive
                                        && view.graphics.is_empty()
                                        && view.items.iter().all(|item| {
                                            !item.photo_form
                                                && matches!(item.kind, Kind::Text(_) | Kind::Image)
                                        })
                                        && view
                                            .items
                                            .iter()
                                            .any(|item| canvas.screen(item.bounds).intersects(area))
                                    {
                                        Action::Box(region)
                                    } else if !enclosed.is_empty() {
                                        Action::SelectElements(enclosed)
                                    } else {
                                        Action::Clear
                                    }
                                }
                                "text" => Action::AddText([region[0], region[1]]),
                                _ => Action::Paint(tool, region),
                            });
                        }
                    }
                }
                if done {
                    self.drag_start = None;
                }
            }
            // A plain click, cancelled press or lost focus cannot leave a future
            // click holding an old origin. Page changes also reset this state.
            if release.is_some() || !ui.input(|i| i.pointer.primary_down()) {
                self.drag_start = None;
            }
        } else {
            self.drag_start = None;
        }
        #[cfg(target_os = "macos")]
        if context_click(&res) && !cfg!(test) {
            if self.edit.is_none() && self.modify && !view.read_only {
                if let Some(i) = res
                    .interact_pointer_pos()
                    .and_then(under)
                    .filter(|&i| view.fields[i].movable_signature())
                {
                    let ink = view.fields[i].ink_signature;
                    if self.select_signature_field(i).is_ok() {
                        if ink {
                            native_menu::popup_at_cursor(&[
                                native_menu::MenuEntry::item(
                                    crate::language::tr("Ingrandisci firma"),
                                    "ink-grow",
                                    true,
                                ),
                                native_menu::MenuEntry::item(
                                    crate::language::tr("Riduci firma"),
                                    "ink-shrink",
                                    true,
                                ),
                                native_menu::MenuEntry::item(
                                    crate::language::tr("Elimina firma grafica"),
                                    "delete",
                                    true,
                                ),
                            ]);
                            return;
                        }
                        native_menu::popup_at_cursor(&[
                            native_menu::MenuEntry::item(
                                crate::language::tr("Rinomina campo firma…"),
                                "rename-sigfield",
                                true,
                            ),
                            native_menu::MenuEntry::item(
                                crate::language::tr("Elimina campo firma"),
                                "delete",
                                true,
                            ),
                        ]);
                    }
                    return;
                }
                self.ui.signature_widget = None;
                if let Some(elements) = res.interact_pointer_pos().and_then(together_at) {
                    if let Err(e) = self.select_elements(ui.ctx(), elements) {
                        self.status = e.to_string();
                        return;
                    }
                    self.native_object_menu();
                    return;
                }
                if let Some(i) = res.interact_pointer_pos().and_then(graphic_at) {
                    if let Err(e) = self.pick_graphic(ui.ctx(), i, false) {
                        self.status = e.to_string();
                        return;
                    }
                    self.native_object_menu();
                    return;
                }
                self.ui.graphic = None;
                if let Some(index) = res.interact_pointer_pos().and_then(hit) {
                    self.ui.mix.clear();
                    if self
                        .selected
                        .as_ref()
                        .is_none_or(|s| !s.indices().contains(&index))
                    {
                        self.selected = view
                            .pick_item(
                                &self.engine,
                                self.current().history.current(),
                                self.current().page,
                                index,
                            )
                            .ok();
                    }
                }
            }
            self.native_object_menu();
        }
        if !cfg!(target_os = "macos") || cfg!(test) {
            res.context_menu(|ui| {
                if self.modify && !view.read_only && !self.elements().is_empty() {
                    ui.add_enabled_ui(!self.rotation_locked(), |ui| rotation_ui::menu(ui, action));
                }
                if !self.ui.mix.is_empty() {
                    self.group_button(ui, action);
                    if ui.button(crate::language::tr("Deseleziona")).clicked() {
                        *action = Some(Action::Clear);
                        ui.close();
                    }
                    return;
                }
                let selected = self.selected.is_some();
                for (txt, ok, cmd) in [
                    (crate::language::tr("Taglia"), selected, Action::Cmd("cut")),
                    (crate::language::tr("Copia"), selected, Action::Copy),
                    (
                        crate::language::tr("Incolla"),
                        self.clip.is_some(),
                        Action::Paste,
                    ),
                    (
                        crate::language::tr("Stampa selezione"),
                        false,
                        Action::Clear,
                    ),
                    (
                        crate::language::tr("Elimina"),
                        selected,
                        Action::Cmd("delete"),
                    ),
                ] {
                    if ui.add_enabled(ok, Button::new(txt)).clicked() {
                        *action = Some(cmd);
                        ui.close();
                    }
                }
                ui.separator();
                let editable = selected && self.modify && !view.read_only;
                ui.add_enabled_ui(editable, |ui| {
                    ui.menu_button(crate::language::tr("Ordina oggetti"), |ui| {
                        for (title, cmd) in [
                            (crate::language::tr("Porta in primo piano"), "order-front"),
                            (crate::language::tr("Porta avanti"), "order-forward"),
                            (crate::language::tr("Porta indietro"), "order-backward"),
                            (crate::language::tr("Porta in secondo piano"), "order-back"),
                        ] {
                            if ui.button(title).clicked() {
                                *action = Some(Action::Cmd(cmd));
                                ui.close();
                            }
                        }
                    });
                    let (title, cmd) = if self.selected.as_ref().is_some_and(|s| s.is_group()) {
                        (crate::language::tr("Separa oggetti"), "ungroup-objects")
                    } else {
                        (crate::language::tr("Raggruppare oggetti"), "group-objects")
                    };
                    if ui
                        .add_enabled(
                            self.selected.as_ref().is_some_and(|s| s.count() > 1),
                            Button::new(title),
                        )
                        .clicked()
                    {
                        *action = Some(Action::Cmd(cmd));
                        ui.close();
                    }
                });
                for s in [
                    crate::language::tr("Allinea oggetti"),
                    crate::language::tr("Capovolgi"),
                ] {
                    ui.add_enabled(false, Button::new(s))
                        .on_hover_text(crate::language::tr("Funzione da sviluppare"));
                }
            });
        }
    }
}

#[test]
fn il_sollevamento_cambia_solo_la_sagoma_e_rispetta_riduci_movimento() {
    let ctx = Context::default();
    let to = Rect::from_min_size(pos2(40., 70.), vec2(160., 45.));
    let mut press = PagePress::area(to.center(), to, "");
    let mut sample = |time, mode, motion| {
        let mut lift = None;
        let output = ctx.run(
            RawInput {
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                appearance::apply(ctx, mode, &Visuals::light(), false);
                appearance::motion(ctx, motion);
                lift = press.lift(ctx);
                drag_outline(&ctx.layer_painter(LayerId::background()), to, lift);
            },
        );
        assert!(output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect == to && r.stroke_kind==StrokeKind::Inside && r.stroke.width>0.)));
        for s in &output.shapes {
            if let Shape::Rect(r) = &s.shape {
                assert_eq!(r.rect, to);
                assert_eq!(r.corner_radius, CornerRadius::ZERO);
                assert_eq!(r.blur_width, 0.);
            }
        }
        assert!(!output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Mesh(_))));
        lift
    };
    use appearance::ThemeMode::{Classic, Glass};
    assert_eq!(sample(0., Classic, false), None);
    assert_eq!(sample(0.1, Glass, false), None);
    assert_eq!(sample(0.2, Glass, true), Some(0.));
    assert!((sample(0.265, Glass, true).unwrap() - 0.875).abs() < 0.001);
    assert_eq!(sample(0.4, Classic, true), Some(1.));
}

#[test]
fn il_centro_di_un_simbolo_piccolo_resta_trascinabile() {
    for size in [4., 8., 12., 16., 24.] {
        let r = Rect::from_min_size(pos2(40., 70.), vec2(size, size));
        let press = r.center() + vec2(size * 0.125, 0.);
        let delta = vec2(23., -11.);
        assert_eq!(handle_at(r, press), None);
        assert_eq!(
            drag_to(r, press, press + delta, Some(1.), false),
            Some(r.translate(delta))
        );
        for (i, pos) in handles(r).iter().enumerate() {
            assert_eq!(handle_at(r, *pos), Some(i));
        }
    }
}

#[test]
fn maniglie_di_una_riga_lunga_conservano_forma_e_ancoraggio() {
    let row = Rect::from_min_size(pos2(40., 70.), vec2(360., 12.));
    for (i, start) in handles(row.expand(3.)).into_iter().enumerate() {
        let dx = if start.x < row.center().x { -51. } else { 51. };
        let dy = if start.y < row.center().y { -8. } else { 8. };
        let to = drag_to(row, start, start + vec2(dx, dy), Some(30.), false).unwrap();
        assert!(to.width() > row.width() && to.height() > row.height());
        assert!((to.width() / to.height() - 30.).abs() < 0.0001);
        let fixed = (i + 4) % 8;
        assert!(handles(to)[fixed].distance(handles(row)[fixed]) < 0.001);
    }
}

#[test]
fn foglio_e_colori_originali_in_entrambe_le_modalita() {
    let ctx = Context::default();
    let original =
        ColorImage::from_rgba_unmultiplied([2, 1], &[218, 72, 81, 255, 36, 174, 88, 255]);
    let texture = ctx.load_texture("Pagina di prova", original.clone(), TextureOptions::LINEAR);
    let bounds = Rect::from_min_size(pos2(10., 10.), vec2(80., 40.));
    let mut uploaded = false;
    for mode in [appearance::ThemeMode::Classic, appearance::ThemeMode::Glass] {
        for dark in [false, true] {
            let frame = ctx.run(Default::default(), |ctx| {
                appearance::apply_theme(ctx, mode, &Visuals::light(), false, dark);
                paper(
                    &ctx.layer_painter(LayerId::background()),
                    bounds,
                    &texture,
                    0,
                );
            });
            for (id, delta) in frame.textures_delta.set {
                if id == texture.id() {
                    let ImageData::Color(bitmap) = delta.image;
                    assert_eq!(*bitmap, original);
                    uploaded = true;
                }
            }
            assert!(frame
                .shapes
                .iter()
                .any(|s| matches!(&s.shape,Shape::Rect(r) if r.rect==bounds && r.fill==WHITE)));
            let mesh = frame
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Mesh(mesh) if mesh.texture_id == texture.id() => Some(mesh),
                    _ => None,
                })
                .expect("texture della pagina");
            assert_eq!(mesh.vertices.len(), 4);
            assert!(mesh.vertices.iter().all(|v| v.color == WHITE));
        }
    }
    assert!(uploaded);
}

#[derive(Clone)]
enum DropItems {
    Objects(Vec<Element>),
    Signature(usize, Rect),
}
#[derive(Clone)]
pub(super) struct PageDrop {
    page: i32,
    sheet: Rect,
    payload: DropItems,
    pointer: Pos2,
    anchor: [f32; 2],
    rotation: u8,
    scale: f32,
}

impl PageDrop {
    pub(super) fn object_destination(&self) -> Option<i32> {
        matches!(self.payload, DropItems::Objects(_)).then_some(self.page)
    }

    pub(super) fn single_photo(&self) -> Option<(usize, i32)> {
        let DropItems::Objects(elements) = &self.payload else {
            return None;
        };
        let [Element::Item(i)] = elements.as_slice() else {
            return None;
        };
        self.sheet.contains(self.pointer).then_some((*i, self.page))
    }

    pub(super) fn photo(
        source: &Canvas,
        index: usize,
        page: i32,
        sheet: Rect,
        pointer: Pos2,
        translation: Vec2,
    ) -> Self {
        Self {
            page,
            sheet,
            payload: DropItems::Objects(vec![Element::Item(index)]),
            pointer,
            anchor: source.unproject(pointer - translation),
            rotation: source.rotation,
            scale: source.scale,
        }
    }

    pub(super) fn reindex_photo(&mut self, index: usize) {
        self.payload = DropItems::Objects(vec![Element::Item(index)]);
    }

    pub(super) fn nudge_photo(&mut self, [x, y]: [f32; 2]) {
        let [dx, dy] = Canvas::delta((4 - self.rotation) % 4, [x, y]);
        self.pointer += vec2(dx, -dy) * self.scale;
    }

    pub(super) fn preview_at(&self, source: &Canvas, target: Rect, image: Rect) -> Rect {
        let pos = target.min + (self.pointer - self.sheet.min) / self.sheet.size() * target.size();
        image.translate(pos - source.project(self.anchor))
    }

    fn target(&self, upright: bool, origin: [f32; 2], points: [f32; 2], rotation: u8) -> Canvas {
        let swap = upright && rotation % 2 == 1;
        Canvas {
            origin: origin.into(),
            rotation: if upright { 0 } else { rotation },
            rect: self.sheet,
            scale: self.sheet.width() / points[usize::from(swap)],
        }
    }

    pub(super) fn transfer(
        &self,
        engine: &Engine,
        data: &Snapshot,
        src: i32,
        upright: bool,
        warm: Option<studio_pdf::worker::PhotoSource<'_>>,
    ) -> Result<(Snapshot, Vec<Element>)> {
        let DropItems::Objects(elements) = &self.payload else {
            return Err("Selezione assente.".into());
        };
        engine.transfer_prepared(
            data,
            src,
            self.page,
            elements,
            warm,
            |origin, points, rotation| self.matrix(&self.target(upright, origin, points, rotation)),
        )
    }

    fn matrix(&self, target: &Canvas) -> [f64; 6] {
        let [x, y] = self.anchor.map(f64::from);
        let [u, v] = target.unproject(self.pointer).map(f64::from);
        let scale = f64::from(self.scale) / f64::from(target.scale);
        let [a, b] = match (target.rotation + 4 - self.rotation) % 4 {
            1 => [0., scale],
            2 => [-scale, 0.],
            3 => [0., -scale],
            _ => [scale, 0.],
        };
        [a, b, -b, a, u - a * x + b * y, v - b * x - a * y]
    }
}

impl Studio {
    pub(super) fn drop_on_page(&mut self, ctx: &Context, drop: PageDrop) -> Result<()> {
        let current = self.current();
        let snapshot = current.history.current();
        let src = current.page;
        let dest = drop.page;
        if self.ui.compare || src == dest || !drop.sheet.contains(drop.pointer) {
            return Ok(());
        }
        let (next, moved, widget) = match &drop.payload {
            DropItems::Objects(_) => {
                let (data, moved) =
                    drop.transfer(&self.engine, snapshot, src, self.ui.upright, None)?;
                (data, moved, None)
            }
            DropItems::Signature(index, rect) => {
                let canvas = |origin, points, rotation| {
                    drop.target(self.ui.upright, origin, points, rotation)
                };
                let cache = &self.ui.page_cache;
                let target = match cache.view(current, dest) {
                    Some(v) if !v.read_only => canvas(v.origin.into(), v.points.into(), v.rotation),
                    Some(_) => return Err("Pagina in sola lettura.".into()),
                    None => {
                        let p = cache.reader.preview(&self.engine, snapshot, dest)?;
                        if p.read_only {
                            return Err("Pagina in sola lettura.".into());
                        }
                        canvas(p.origin, p.points, p.rotation)
                    }
                };
                let field = self
                    .view
                    .as_ref()
                    .and_then(|v| v.fields.get(*index))
                    .ok_or("Pagina assente.")?;
                let data = self.engine.transfer_signature(
                    snapshot,
                    src,
                    dest,
                    field,
                    target.pdf(*rect),
                )?;
                (data, vec![], Some(field.id))
            }
        };
        self.change_at(ctx, next, dest, crate::language::tr("Selezione spostata."))?;
        self.ui.continuous.focus_without_scroll(dest);
        if let Some(id) = widget {
            self.ui.signature_widget = self.view.as_ref().and_then(|v| {
                v.fields
                    .iter()
                    .position(|f| f.id == id && f.movable_signature())
            });
        } else {
            self.note_placement(&moved);
            // Reselection is optional. A new combination of paths may be
            // recognized as one graphic after the move.
            let selectable = self.view.as_ref().is_some_and(|v| {
                moved.iter().all(|e| match e {
                    Element::Item(i) => *i < v.items.len(),
                    _ => v.graphic_index(e).is_some(),
                })
            });
            if selectable && self.select_elements(ctx, moved).is_err() {
                self.selected = None;
                self.ui.mix.clear();
                self.ui.graphic = None;
            }
        }
        ctx.request_repaint();
        Ok(())
    }
}
