//! Allow successive drags against the positions on screen. Every target stays
//! relative to the last checked PDF, never to an unverified PDF object index.
use super::*;

/// Keep a location on a sheet, never a PDF object index across revisions.
/// The same conversion handles rotation, user units and different page sizes.
pub(super) struct Tap {
    pub(super) page: i32,
    point: Pos2,
    rect: Rect,
    scale: f32,
}

impl Tap {
    fn canvas(&self, view: &View, upright: bool) -> Canvas {
        Canvas {
            origin: view.origin,
            rect: self.rect,
            scale: self.scale * view.user_unit,
            rotation: (view.rotation + view.turn(upright, 0)) % 4,
        }
    }

    pub(super) fn finish(self, studio: &mut Studio, ctx: &Context) -> Result<()> {
        if studio.current().page != self.page {
            let partner = studio
                .ui
                .facing
                .then(|| {
                    let v = studio.view.as_ref()?;
                    let turn = v.turn(studio.ui.upright, 0);
                    let mut size = v.points * v.user_unit;
                    if turn % 2 == 1 {
                        size = vec2(size.y, size.x);
                    }
                    Some((v.texture.clone(), size, turn))
                })
                .flatten();
            studio.ui.continuous.focus_without_scroll(self.page);
            studio.refresh(ctx, studio.active, self.page)?;
            studio.ui.partner = partner;
        }
        if let Some(v) = studio
            .view
            .as_ref()
            .filter(|v| !v.read_only && !v.encrypted)
        {
            let sheet = self.canvas(v, studio.ui.upright);
            if let Some(i) = v.item_at(&sheet, self.point, 1.) {
                studio.action(ctx, Action::Pick(i, false))?;
            }
        }
        Ok(())
    }
}

impl Plan {
    fn projected(&self, canvas: &Canvas, neighbours: &[(i32, Rect)], from: Rect) -> Option<Rect> {
        match &self.target {
            Target::Here(_, _, to) => Some(canvas.screen(*to)),
            Target::Across(drop) => neighbours
                .iter()
                .find(|(page, _)| *page == self.dest)
                .map(|(_, rect)| drop.preview_at(canvas, *rect, from)),
        }
    }
}

impl Job {
    pub(super) fn motions(&self) -> impl DoubleEndedIterator<Item = &Plan> {
        std::iter::once(&self.plan).chain(&self.queue)
    }

    pub(crate) fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    pub(crate) fn end_gesture(&mut self) {
        self.grab = None;
    }

    fn place(&mut self, ctx: &Context, index: usize, dest: i32, target: Target) {
        self.focus = index;
        self.tap = None;
        if index == self.plan.index {
            // Coalesce mouse releases and key repeats. Drain the obsolete worker
            // before starting another copy of a potentially very large PDF.
            self.plan.dest = dest;
            self.plan.target = target;
            if let Some(work) = self.work.as_ref() {
                work.cancel.store(true, Ordering::Release);
            }
            self.ready_at = Instant::now() + QUIET_TIME;
        } else if let Some(p) = self.queue.iter_mut().find(|p| p.index == index) {
            p.dest = dest;
            p.target = target;
        } else {
            self.queue.push_back(Plan {
                index,
                dest,
                target,
                ..self.plan.clone()
            });
        }
        self.queue.retain(|p| !p.back_at_origin());
        ctx.request_repaint();
    }

    pub(super) fn nudge(&mut self, ctx: &Context, delta: [f32; 2], view: &View) {
        let index = self.focus;
        let (dest, mut target) = self
            .motions()
            .find(|p| p.index == index)
            .map(|p| (p.dest, p.target.clone()))
            .unwrap_or_else(|| {
                let b = view.items[index].bounds;
                (self.plan.source, Target::Here(None, b, b))
            });
        match &mut target {
            Target::Here(_, _, to) => {
                for (i, v) in to.iter_mut().enumerate() {
                    *v += delta[i % 2];
                }
            }
            Target::Across(drop) => drop.nudge_photo(delta),
        }
        self.place(ctx, index, dest, target);
    }

    fn hit(
        &self,
        pos: Pos2,
        view: &View,
        canvas: &Canvas,
        neighbours: &[(i32, Rect)],
    ) -> Option<(usize, Rect)> {
        let contains = |i, from: Rect, to: Rect| {
            to.contains(pos)
                && view.photo_frames.get(&i).is_none_or(|quad| {
                    let sample = pos - (to.min - from.min);
                    quad.intersects(canvas.pdf(Rect::from_center_size(sample, Vec2::splat(2.))))
                })
        };
        // Hit-test the displayed pictures first. Their old locations are empty.
        for p in self.motions().rev() {
            let from = canvas.screen(view.items.get(p.index)?.bounds);
            if let Some(to) = p.projected(canvas, neighbours, from) {
                if contains(p.index, from, to) {
                    return Some((p.index, to));
                }
            }
        }
        if !canvas.rect.contains(pos) {
            return None;
        }
        for (i, item) in view.items.iter().enumerate().rev() {
            let rect = canvas.screen(item.bounds);
            if !matches!(item.kind, Kind::Image | Kind::Text(_))
                || !contains(i, rect, rect)
                || self.motions().any(|p| p.index == i)
            {
                continue;
            }
            return (matches!(item.kind, Kind::Image)
                && view.group_of(&Element::Item(i)).is_none())
            .then_some((i, rect));
        }
        None
    }

    pub(crate) fn interact(
        &mut self,
        ui: &Ui,
        view: &View,
        canvas: &Canvas,
        neighbours: &[(i32, Rect)],
        doc: &Document,
        reader: &PageReader,
    ) {
        if !self.plan.matches(doc) {
            self.end_gesture();
            return;
        }
        ui.interact(
            canvas.rect.expand(6.),
            ui.id().with(("foglio", doc.page)),
            Sense::click_and_drag(),
        );
        let ctx = ui.ctx();
        let over =
            |pos| ui.clip_rect().contains(pos) && ctx.layer_id_at(pos) == Some(ui.layer_id());
        let (press, release, pointer, down, free_drag) = ui.input(|input| {
            let mut free_drag = input.modifiers.alt;
            let mut press = None;
            let mut release = None;
            for e in &input.raw.events {
                if let Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                } = e
                {
                    free_drag |= modifiers.alt;
                    if *pressed {
                        if !modifiers.ctrl && !modifiers.command && !modifiers.shift {
                            press = Some(*pos);
                        }
                    } else {
                        release = Some(*pos);
                    }
                }
            }
            (
                press,
                release,
                input.pointer.interact_pos(),
                input.pointer.primary_down(),
                free_drag,
            )
        });
        if let Some(origin) = press.filter(|&pos| over(pos)) {
            if let Some((index, rect)) = self.hit(origin, view, canvas, neighbours) {
                // A queued transform is attached to the original selection.
                if self.follow.adjusting() && index != self.plan.index {
                    return;
                }
                self.tap = None;
                view.request_photo(ctx, doc, reader, index);
                self.grab = Some(Grab {
                    index,
                    origin,
                    rect,
                    sheet: canvas.rect,
                    translated: None,
                    guides: None,
                });
            } else if self.follow.can_focus() {
                if let Some(&(page, rect)) =
                    neighbours.iter().find(|(_, rect)| rect.contains(origin))
                {
                    self.tap = Some(Tap {
                        page,
                        point: origin,
                        rect,
                        scale: canvas.scale / view.user_unit,
                    });
                    ctx.request_repaint();
                }
            }
        }
        let Some(mut grab) = self.grab.take() else {
            return;
        };
        let Some(pos) = release.or(pointer) else {
            return;
        };
        if !ctx.input(|i| i.focused)
            || (!down && release.is_none())
            || canvas.rect.size() != grab.sheet.size()
        {
            return;
        }
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let index = grab.index;
        let from = view.items[index].bounds;
        let destination = neighbours
            .iter()
            .find(|(_, r)| r.contains(pos) && over(pos));
        if grab.translated.is_some()
            || pos.distance(grab.origin) > ctx.options(|o| o.input_options.max_click_dist)
        {
            let mut shift = pos - grab.origin;
            // Keep the usual alignment guides, including the Option override.
            // A drop on another sheet never snaps to objects on the source.
            if destination.is_none() && !free_drag && canvas.rect.contains(grab.origin) {
                let refs = grab.guides.get_or_insert_with(|| {
                    let moving = self
                        .motions()
                        .map(|plan| Element::Item(plan.index))
                        .chain(std::iter::once(Element::Item(index)))
                        .collect();
                    let mut refs = guides::Guides::capture(view, canvas, moving);
                    refs.include_placements(
                        canvas,
                        self.motions()
                            .filter(|plan| plan.index != index)
                            .filter_map(|plan| {
                                if let Target::Here(_, _, bounds) = &plan.target {
                                    Some(canvas.screen(*bounds))
                                } else {
                                    None
                                }
                            }),
                    );
                    refs
                });
                shift = refs.snap(
                    ui.painter(),
                    canvas.rect,
                    grab.rect,
                    shift,
                    release.is_none(),
                );
            }
            grab.translated = Some(grab.rect.translate(shift));
        }
        if release.is_none() {
            self.grab = Some(grab);
            return;
        }
        let Some(rect) = grab.translated else {
            if self.follow.can_focus() {
                self.focus = index;
                if !self.motions().any(|plan| plan.index == index) {
                    self.tap = Some(Tap {
                        page: doc.page,
                        point: grab.origin,
                        rect: canvas.rect,
                        scale: canvas.scale / view.user_unit,
                    });
                }
                ctx.request_repaint();
            }
            return;
        };
        if let Some(&(page, sheet)) = destination {
            let offset = rect.min - canvas.screen(from).min;
            let drop = sheet::PageDrop::photo(canvas, index, page, sheet, pos, offset);
            self.place(ctx, index, page, Target::Across(drop));
        } else {
            self.place(
                ctx,
                index,
                self.plan.source,
                Target::Here(None, from, canvas.pdf(rect)),
            );
        }
    }

    pub(crate) fn paint(
        &self,
        p: &Painter,
        view: &View,
        canvas: &Canvas,
        turn: u8,
        neighbours: &[(i32, Rect)],
    ) {
        let live = self
            .grab
            .as_ref()
            .and_then(|g| g.translated.map(|r| (g.index, r)));
        let selected = live.map_or(self.focus, |(index, _)| index);
        let mut placements = Vec::with_capacity(self.queue.len() + 2);
        for plan in self.motions() {
            if live.is_some_and(|(i, _)| i == plan.index) {
                continue;
            }
            let from = canvas.screen(view.items[plan.index].bounds);
            placements.push((plan.index, from, plan.projected(canvas, neighbours, from)));
        }
        if let Some((i, to)) = live {
            placements.push((i, canvas.screen(view.items[i].bounds), Some(to)));
        }
        // Erase all source regions before drawing any destination, including
        // when a picture has been dragged across a second picture's old spot.
        let mut patches = vec![];
        for (i, from, to) in placements {
            let layers = view.photo_layers(i);
            if let Some((layer, src, crop)) = layers.as_ref().and_then(|l| {
                l.region(canvas.rect, from)
                    .map(|(src, crop)| (l, src, crop))
            }) {
                Layers::patch(p, &layer.below, canvas.rect, src, src, turn);
                if let Some(to) = to {
                    let mapped = emath::RectTransform::from_to(from, to).transform_rect(crop);
                    patches.push((layer.photos.clone(), crop, mapped));
                }
            }
            if let Some(to) = to {
                if i == selected || layers.is_none() {
                    p.rect_stroke(
                        to,
                        1,
                        Stroke::new(1.5_f32, appearance::accent(p.ctx())),
                        StrokeKind::Outside,
                    );
                }
            }
        }
        for (texture, crop, mapped) in patches {
            Layers::patch(p, &texture, canvas.rect, crop, mapped, turn);
        }
        if let Some(tap) = self.tap.as_ref() {
            let rect = if tap.page == self.plan.source {
                view.items
                    .get(self.focus)
                    .map(|item| canvas.screen(item.bounds))
            } else {
                neighbours
                    .iter()
                    .find(|(page, _)| *page == tap.page)
                    .map(|(_, r)| *r)
            };
            if let Some(rect) = rect {
                p.rect_stroke(
                    rect,
                    1,
                    Stroke::new(1.5_f32, appearance::accent(p.ctx())),
                    StrokeKind::Inside,
                );
            }
        }
    }
}
