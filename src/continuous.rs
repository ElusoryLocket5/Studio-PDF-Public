//! Lettura continua. Le dimensioni sono in punti PDF, i bitmap esistono solo
//! per le pagine visibili. L'editor continua a usare una sola pagina attiva.
use super::*;
use std::collections::BTreeMap;

const GAP: f32 = 20.;
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Flow {
    Vertical,
    Horizontal,
}

#[derive(Default)]
pub(super) struct Reader {
    pub(super) flow: Option<Flow>,
    source: Option<std::sync::Weak<[u8]>>,
    pages: Vec<PageBox>,
    largest: Vec2,
    expected: Option<usize>,
    last_scale: f32,
    visible: BTreeMap<usize, Option<TextureHandle>>,
}

struct PageBox {
    index: usize,
    turn: u8,
    points: Vec2,
    offset: f32,
}

impl Reader {
    pub(super) fn new(
        engine: &Engine,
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
            ..Default::default()
        };
        let mut offset = 0.;
        let axis = usize::from(flow == Flow::Vertical);
        let turns = if upright {
            engine.page_rotations(bytes)?
        } else {
            Vec::new()
        };
        for (index, mut size) in engine.page_sizes(bytes)?.into_iter().enumerate() {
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

    pub(super) fn reset(&mut self, source: Option<&Snapshot>) {
        if self.flow.is_some()
            && !self
                .source
                .as_ref()
                .zip(source)
                .is_some_and(|(old, new)| old.ptr_eq(&Arc::downgrade(new)))
        {
            *self = Self::default();
        }
    }
}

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
        let avail = ui.available_size();
        // La rotella a un solo asse avanza nel verso della lettura.
        // Il gesto a due assi del trackpad rimane libero.
        if axis == 0
            && ui.rect_contains_pointer(ui.available_rect_before_wrap())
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
        if reader.expected != Some(active)
            || (reader.last_scale != scale && self.ui.zoom_anchor.is_none())
        {
            let rect = layout.bounds(reader.pages.get(active)?);
            let mut offset = rect.center().to_vec2() - avail * 0.5;
            if rect.size()[axis] > avail[axis] {
                offset[axis] = rect.min[axis] - 24.;
            }
            if rect.height() > avail.y {
                offset.y = rect.min.y - 24.;
            }
            layout.jump = Some(offset.clamp(Vec2::ZERO, (layout.size - avail).max(Vec2::ZERO)));
        }
        reader.last_scale = scale;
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
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let active = self.current().page as usize;
        let bytes = self.current().history.current().clone();
        let reader = &mut self.ui.continuous;
        let axis = layout.axis;
        let origin = ui
            .allocate_exact_size(layout.size, Sense::hover())
            .0
            .min
            .to_vec2();
        self.ui.sheet_rect = Some(layout.bounds(&reader.pages[active]).translate(origin));
        let first = reader
            .pages
            .partition_point(|p| layout.end(p) < viewport.min[axis]);
        let limit = reader
            .pages
            .partition_point(|p| layout.start(p) <= viewport.max[axis]);
        let current = reader
            .pages
            .partition_point(|p| layout.end(p) + GAP * 0.5 < viewport.center()[axis])
            .min(reader.pages.len() - 1);
        // Keep the scroll ID unchanged when the current page follows the wheel.
        if current != active
            && action.is_none()
            && self.ui.zoom_anchor.is_none()
            && layout.jump.is_none()
            && !self.ui.settings_open
            && self.ui.dialog.is_none()
        {
            reader.expected = Some(current);
            *action = Some(Action::Page(current as i32));
        }
        let per_page = MAX_BYTES / (limit - first).max(1);
        reader.visible.retain(|i, t| {
            *i != active
                && (first..limit).contains(i)
                && t.as_ref().is_none_or(|t| t.byte_size() <= per_page)
        });
        let mut loaded = false;
        for page in &reader.pages[first..limit] {
            let rect = layout.bounds(page).translate(origin);
            if !ui.is_rect_visible(rect) {
                continue;
            }
            if page.index == active {
                sheet::paper(ui.painter(), rect, &view.texture, page.turn);
                let canvas = Canvas {
                    origin: view.origin,
                    rotation: (view.rotation + page.turn) % 4,
                    rect,
                    scale: layout.scale * view.user_unit,
                };
                Canvas {
                    scale: layout.scale,
                    ..canvas
                }
                .guides(ui.painter(), self.ui.grid, self.ui.rulers);
                if let Some(r) = self
                    .ui
                    .hit_index
                    .and_then(|i| self.ui.hits.get(i))
                    .and_then(|f| f.rect)
                {
                    ui.painter().rect_filled(
                        canvas.screen(r).expand(2.),
                        1,
                        Color32::from_rgba_unmultiplied(255, 201, 15, 104),
                    );
                }
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(slot) =
                reader.visible.entry(page.index)
            {
                if !loaded {
                    // PDFium limits height to three times the requested width.
                    let budget = ((per_page / 12) as f32).sqrt().clamp(16., 1400.);
                    let width = (if page.turn % 2 == 1 {
                        rect.height()
                    } else {
                        rect.width()
                    } * ui.ctx().pixels_per_point())
                    .clamp(16., budget) as i32;
                    let image = self
                        .engine
                        .render_page(&bytes, page.index as i32, width)
                        .ok();
                    let texture = image.map(|img| {
                        let size = [img.width() as usize, img.height() as usize];
                        ui.ctx().load_texture(
                            "Pagina continua",
                            ColorImage::from_rgba_unmultiplied(size, img.as_raw()),
                            TextureOptions::LINEAR,
                        )
                    });
                    slot.insert(texture);
                    loaded = true;
                } else {
                    ui.ctx().request_repaint();
                }
            }
            if let Some(Some(texture)) = reader.visible.get(&page.index) {
                sheet::paper(ui.painter(), rect, texture, page.turn);
                Canvas {
                    origin: Vec2::ZERO,
                    rotation: 0,
                    rect,
                    scale: layout.scale,
                }
                .guides(ui.painter(), self.ui.grid, self.ui.rulers);
            } else {
                ui.painter().rect_filled(rect, 0, WHITE);
                if reader.visible.contains_key(&page.index) {
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "Pagina non disponibile",
                        FontId::proportional(14.),
                        Color32::DARK_GRAY,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            assert!(!app.modify && !app.ui.facing);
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
            for _ in 0..12 {
                frame(&mut app, vec![]);
            }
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
            for _ in 0..8 {
                frame(&mut app, vec![]);
            }
            assert_eq!(app.current().page, 2);
            assert_eq!(app.ui.continuous.visible.values().flatten().count(), 4);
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
            app.action(&ctx, Action::Tab(3))?;
            assert!(app.modify && app.ui.continuous.flow.is_none());
            assert!(app.ui.continuous.visible.is_empty());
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
