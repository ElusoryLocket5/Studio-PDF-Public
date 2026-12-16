//! Copia fotografica isolata: soltanto Applica modifica il PDF, con un solo Undo.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use studio_pdf::photo::Editor;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    document: u64,
    revision: u64,
    page: i32,
    object: usize,
}
impl Target {
    fn matches(self, studio: &Studio) -> bool {
        studio.current().id == self.document
            && studio.current().revision == self.revision
            && studio.current().page == self.page
            && studio
                .selected
                .as_ref()
                .is_some_and(|s| s.count() == 1 && s.indices()[0] == self.object)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Crop,
    Clone,
    Erase,
    Restore,
}
enum Operation {
    Preview,
    Crop([u32; 4]),
    Rotate,
    Stroke {
        tool: Tool,
        source: [f32; 2],
        points: Vec<[f32; 2]>,
        radius: f32,
        opacity: f32,
    },
    Background,
    Undo,
    Redo,
}
enum Input {
    Open(::image::RgbaImage),
    Edit(Editor, Operation),
}
struct Completion {
    target: Target,
    generation: u64,
    editor: Option<Editor>,
    preview: Option<ColorImage>,
    error: Option<String>,
}
enum Gesture {
    Crop([f32; 2], [f32; 2]),
    Stroke(Vec<[f32; 2]>),
}

pub(super) struct PhotoEditor {
    target: Target,
    selection: Selection,
    locked: bool,
    working: Option<Editor>,
    receiver: Option<mpsc::Receiver<Completion>>,
    cancelled: Arc<AtomicBool>,
    generation: u64,
    texture: Option<TextureHandle>,
    pixels: [u32; 2],
    tool: Tool,
    radius: f32,
    opacity: f32,
    clone_source: Option<[f32; 2]>,
    choosing_source: bool,
    crop: Option<[f32; 4]>,
    gesture: Option<Gesture>,
    error: Option<String>,
}

impl Drop for PhotoEditor {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

fn preview(image: &::image::RgbaImage) -> ColorImage {
    let thumb = ::image::imageops::thumbnail(image, 1600, 1600);
    ColorImage::from_rgba_unmultiplied(
        [thumb.width() as usize, thumb.height() as usize],
        thumb.as_raw(),
    )
}

fn perform(editor: &mut Editor, operation: Operation) -> Result<()> {
    match operation {
        Operation::Preview => Ok(()),
        Operation::Crop(area) => editor.crop(area),
        Operation::Rotate => editor.rotate_clockwise(),
        Operation::Stroke {
            tool,
            source,
            points,
            radius,
            opacity,
        } => match tool {
            Tool::Clone => editor.clone_stroke(source, &points, radius, opacity),
            Tool::Erase => editor.erase_stroke(&points, radius, opacity),
            Tool::Restore => editor.restore_stroke(&points, radius, opacity),
            Tool::Crop => Ok(()),
        },
        Operation::Background => {
            let mask = photo_background::remove_background(editor.image())?;
            editor.apply_mask(&mask)
        }
        Operation::Undo => {
            editor.undo();
            Ok(())
        }
        Operation::Redo => {
            editor.redo();
            Ok(())
        }
    }
}

impl PhotoEditor {
    fn open(
        ctx: &Context,
        target: Target,
        selection: Selection,
        locked: bool,
        image: ::image::RgbaImage,
    ) -> Self {
        let pixels = [image.width(), image.height()];
        let mut state = Self {
            target,
            selection,
            locked,
            working: None,
            receiver: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            generation: 0,
            texture: None,
            pixels,
            tool: if locked { Tool::Erase } else { Tool::Crop },
            radius: 20.,
            opacity: 1.,
            clone_source: None,
            choosing_source: false,
            crop: None,
            gesture: None,
            error: None,
        };
        state.launch(ctx, Input::Open(image));
        state
    }

    pub(super) fn busy(&self) -> bool {
        self.receiver.is_some()
    }

    fn launch(&mut self, ctx: &Context, input: Input) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let target = self.target;
        let cancelled = self.cancelled.clone();
        let repaint = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        self.error = None;
        std::thread::spawn(move || {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let (mut editor, operation) = match input {
                Input::Open(image) => match Editor::new(image) {
                    Ok(editor) => (editor, Operation::Preview),
                    Err(error) => {
                        let _ = sender.send(Completion {
                            target,
                            generation,
                            editor: None,
                            preview: None,
                            error: Some(error.to_string()),
                        });
                        repaint.request_repaint();
                        return;
                    }
                },
                Input::Edit(editor, operation) => (editor, operation),
            };
            let error = perform(&mut editor, operation)
                .err()
                .map(|error| error.to_string());
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let bitmap = preview(editor.image());
            let _ = sender.send(Completion {
                target,
                generation,
                editor: Some(editor),
                preview: Some(bitmap),
                error,
            });
            repaint.request_repaint();
        });
    }

    fn queue(&mut self, ctx: &Context, operation: Operation) {
        if self.busy() {
            return;
        }
        if let Some(editor) = self.working.take() {
            if matches!(
                operation,
                Operation::Crop(_) | Operation::Rotate | Operation::Undo | Operation::Redo
            ) {
                self.clone_source = None;
                self.choosing_source = self.tool == Tool::Clone;
            }
            self.gesture = None;
            self.crop = None;
            self.launch(ctx, Input::Edit(editor, operation));
        }
    }

    fn poll(&mut self, ctx: &Context) {
        let result = self.receiver.as_ref().map(|receiver| receiver.try_recv());
        match result {
            Some(Ok(completed)) => self.accept_completion(ctx, completed),
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.receiver = None;
                self.error = Some("L’elaborazione non è terminata. Annulla e riapri l’editor; il PDF è conservato.".into());
            }
            _ => {}
        }
    }

    fn accept_completion(&mut self, ctx: &Context, completed: Completion) {
        if completed.target != self.target || completed.generation != self.generation {
            return;
        }
        self.receiver = None;
        if let Some(editor) = &completed.editor {
            if self.pixels != editor.pixels() {
                self.clone_source = None;
            }
            self.pixels = editor.pixels();
        }
        self.working = completed.editor;
        self.error = completed.error;
        if let Some(bitmap) = completed.preview {
            self.texture =
                Some(ctx.load_texture("Anteprima editor foto", bitmap, TextureOptions::LINEAR));
        }
    }

    fn pixel(&self, image: Rect, position: Pos2) -> [f32; 2] {
        let uv = (position - image.min) / image.size();
        [
            uv.x.clamp(0., 1.) * self.pixels[0] as f32,
            uv.y.clamp(0., 1.) * self.pixels[1] as f32,
        ]
    }

    fn crop_pixels(&self) -> Option<[u32; 4]> {
        let [x1, y1, x2, y2] = self.crop?;
        let left = x1.min(x2).floor().clamp(0., self.pixels[0] as f32) as u32;
        let top = y1.min(y2).floor().clamp(0., self.pixels[1] as f32) as u32;
        let right = x1.max(x2).ceil().clamp(0., self.pixels[0] as f32) as u32;
        let bottom = y1.max(y2).ceil().clamp(0., self.pixels[1] as f32) as u32;
        (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
    }

    fn input(&mut self, ctx: &Context, rect: Rect) {
        if self.busy() || self.working.is_none() {
            return;
        }
        for event in ctx.input(|input| input.raw.events.clone()) {
            match event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers,
                } if rect.contains(pos) => {
                    let point = self.pixel(rect, pos);
                    if self.tool == Tool::Clone
                        && (modifiers.alt || self.choosing_source || self.clone_source.is_none())
                    {
                        self.clone_source = Some([
                            point[0].min(self.pixels[0].saturating_sub(1) as f32),
                            point[1].min(self.pixels[1].saturating_sub(1) as f32),
                        ]);
                        self.error = None;
                        self.choosing_source = false;
                    } else if self.tool == Tool::Crop && !self.locked {
                        self.crop = None;
                        self.gesture = Some(Gesture::Crop(point, point));
                    } else if self.tool != Tool::Crop {
                        if self.tool == Tool::Clone && self.clone_source.is_none() {
                            self.error =
                                Some("Scegli prima l’origine con ⌥ clic (Alt clic).".into());
                        } else {
                            self.gesture = Some(Gesture::Stroke(vec![point]));
                        }
                    }
                }
                Event::PointerMoved(pos) => {
                    let point = self.pixel(rect, pos);
                    match &mut self.gesture {
                        Some(Gesture::Crop(_, end)) => *end = point,
                        Some(Gesture::Stroke(points))
                            if points.last().is_none_or(|last| {
                                (last[0] - point[0]).hypot(last[1] - point[1]) >= 0.5
                            }) =>
                        {
                            points.push(point)
                        }
                        _ => {}
                    }
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    let point = self.pixel(rect, pos);
                    match self.gesture.take() {
                        Some(Gesture::Crop(start, _)) => {
                            self.crop = Some([start[0], start[1], point[0], point[1]])
                        }
                        Some(Gesture::Stroke(mut points)) => {
                            points.push(point);
                            self.queue(
                                ctx,
                                Operation::Stroke {
                                    tool: self.tool,
                                    source: self.clone_source.unwrap_or(point),
                                    points,
                                    radius: self.radius,
                                    opacity: self.opacity,
                                },
                            );
                        }
                        _ => {}
                    }
                }
                Event::PointerGone => self.gesture = None,
                _ => {}
            }
        }
    }

    fn canvas(&mut self, ui: &mut Ui, size: Vec2) {
        let (outer, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter()
            .rect_filled(outer, 9., Color32::from_rgb(223, 227, 233));
        let available = outer.shrink(14.);
        let pixels = vec2(self.pixels[0] as f32, self.pixels[1] as f32).max(Vec2::splat(1.));
        let scale = (available.width() / pixels.x).min(available.height() / pixels.y);
        let rect = Rect::from_center_size(available.center(), pixels * scale);
        let response = ui.interact(rect, Id::new("foto-canvas"), Sense::click_and_drag());
        #[cfg(test)]
        interaction::record(ui, "Anteprima foto", rect);
        let tile = 14.;
        let columns = (rect.width() / tile).ceil() as i32;
        let rows = (rect.height() / tile).ceil() as i32;
        for y in 0..rows {
            for x in 0..columns {
                let cell = Rect::from_min_size(
                    rect.min + vec2(x as f32, y as f32) * tile,
                    vec2(tile, tile),
                )
                .intersect(rect);
                ui.painter().rect_filled(
                    cell,
                    0.,
                    if (x + y) % 2 == 0 {
                        Color32::from_gray(250)
                    } else {
                        Color32::from_gray(224)
                    },
                );
            }
        }
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                WHITE,
            );
        }
        self.input(ui.ctx(), rect);
        let to_screen = |point: [f32; 2]| rect.min + vec2(point[0], point[1]) * scale;
        let crop = match self.gesture.as_ref() {
            Some(Gesture::Crop(start, end)) => Some([start[0], start[1], end[0], end[1]]),
            _ => self.crop,
        };
        if let Some(area) = crop {
            let selected =
                Rect::from_two_pos(to_screen([area[0], area[1]]), to_screen([area[2], area[3]]))
                    .intersect(rect);
            for shade in [
                Rect::from_min_max(rect.min, pos2(rect.right(), selected.top())),
                Rect::from_min_max(pos2(rect.left(), selected.bottom()), rect.max),
                Rect::from_min_max(pos2(rect.left(), selected.top()), selected.left_bottom()),
                Rect::from_min_max(selected.right_top(), pos2(rect.right(), selected.bottom())),
            ] {
                ui.painter()
                    .rect_filled(shade, 0., Color32::from_black_alpha(100));
            }
            ui.painter().rect_stroke(
                selected,
                0.,
                Stroke::new(2.0_f32, WHITE),
                StrokeKind::Inside,
            );
            ui.painter().rect_stroke(
                selected.shrink(2.),
                0.,
                Stroke::new(1.0_f32, BLUE),
                StrokeKind::Inside,
            );
        }
        if let Some(source) = self.clone_source.filter(|_| self.tool == Tool::Clone) {
            ui.painter()
                .circle_stroke(to_screen(source), 7., Stroke::new(2.0_f32, BLUE));
        }
        if let Some(Gesture::Stroke(points)) = &self.gesture {
            for point in points {
                ui.painter().circle_filled(
                    to_screen(*point),
                    (self.radius * scale).max(1.),
                    Color32::from_rgba_unmultiplied(35, 122, 224, 55),
                );
            }
        }
        if response.hovered() && self.tool != Tool::Crop {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if let Some(position) = response.hover_pos() {
                ui.painter().circle_stroke(
                    position,
                    (self.radius * scale).max(2.),
                    Stroke::new(1.0_f32, BLUE),
                );
            }
        }
        if self.busy() {
            ui.painter()
                .rect_filled(outer, 9., Color32::from_white_alpha(120));
            ui.painter().text(
                outer.center(),
                Align2::CENTER_CENTER,
                "Elaborazione…",
                FontId::proportional(17.),
                INK,
            );
        }
    }
}

enum Outcome {
    Keep,
    Cancel,
    Apply,
}

fn button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let response = ui.add_enabled(enabled, Button::new(label).wrap());
    #[cfg(test)]
    interaction::record(ui, label, response.rect);
    response.clicked()
}

impl Studio {
    pub(super) fn open_photo_editor(&mut self, ctx: &Context) -> Result<()> {
        if self.edit.is_some() || self.ui.dialog.is_some() || self.ui.settings_open {
            return Err("Completa la modifica aperta prima di aprire l’editor foto.".into());
        }
        self.prepare_image_editor()?;
        if let Some(panel) = &self.ui.image_edit {
            let bounds = self
                .view
                .as_ref()
                .and_then(|view| view.items.get(panel.object))
                .map(|item| item.bounds);
            if bounds.is_some_and(|bounds| {
                panel.draft_points().is_none_or(|points| {
                    (points[0] - (bounds[2] - bounds[0])).abs() > 0.001
                        || (points[1] - (bounds[3] - bounds[1])).abs() > 0.001
                })
            }) {
                return Err(
                    "Applica o ripristina le misure nel pannello prima di aprire l’editor foto."
                        .into(),
                );
            }
        }
        let selection = self
            .selected
            .as_ref()
            .filter(|s| s.count() == 1)
            .ok_or("Seleziona una sola immagine.")?
            .clone();
        let object = selection.indices()[0];
        let image = self.engine.photo_image(&selection)?;
        let target = Target {
            document: self.current().id,
            revision: self.current().revision,
            page: self.current().page,
            object,
        };
        let locked = self
            .ui
            .image_edit
            .as_ref()
            .is_some_and(|state| state.object == object && state.locked);
        self.pause_update_installation();
        self.ui.photo_editor = Some(PhotoEditor::open(ctx, target, selection, locked, image));
        self.status =
            "Editor foto aperto: Applica conferma la copia, Annulla conserva il PDF.".into();
        Ok(())
    }

    fn apply_photo_editor(&mut self, ctx: &Context, state: &PhotoEditor) -> Result<()> {
        if !state.target.matches(self) {
            return Err(
                "Il documento è cambiato: questa copia non può sostituire l’immagine.".into(),
            );
        }
        let editor = state
            .working
            .as_ref()
            .ok_or("Attendi l’elaborazione prima di applicare.")?;
        if !editor.changed() {
            return Ok(());
        }
        let locked = self
            .ui
            .image_edit
            .as_ref()
            .is_some_and(|e| e.object == state.target.object && e.locked);
        if locked && editor.geometry_changed() {
            return Err("Dimensioni bloccate: annulla l’editor e sblocca il pannello per ritagliare o ruotare.".into());
        }
        let data = self.current().history.current().clone();
        let next = self.engine.replace_photo(&data, &state.selection, editor)?;
        if next.as_ref() == data.as_ref() {
            return Ok(());
        }
        let panel = self.ui.image_edit.clone();
        let selection = self
            .engine
            .select_item(&next, state.target.page, state.target.object)?;
        self.change(
            ctx,
            next,
            "Foto modificata. Annulla ripristina la foto precedente.",
        )?;
        self.selected = Some(selection);
        if let Some(item) = self
            .view
            .as_ref()
            .and_then(|view| view.items.get(state.target.object))
        {
            let dpi = panel.as_ref().map_or(72., |old| old.dpi);
            let mut current =
                image_edit::ImageEdit::new(state.target.object, item.bounds, editor.pixels(), dpi);
            if let Some(panel) = panel {
                current.locked = panel.locked;
                current.proportions = panel.proportions;
                current.units = panel.units;
                current.sync_bounds(item.bounds);
            }
            self.ui.image_edit = Some(current);
        }
        Ok(())
    }

    pub(super) fn photo_editor_ui(&mut self, ctx: &Context, action: &mut Option<Action>) {
        let Some(mut state) = self.ui.photo_editor.take() else {
            return;
        };
        if !state.target.matches(self) {
            self.status =
                "Editor foto chiuso: destinazione cambiata, nessuna modifica applicata.".into();
            return;
        }
        state.poll(ctx);
        match action.take() {
            Some(Action::Undo)
                if !state.busy() && state.working.as_ref().is_some_and(Editor::can_undo) =>
            {
                state.queue(ctx, Operation::Undo)
            }
            Some(Action::Redo)
                if !state.busy() && state.working.as_ref().is_some_and(Editor::can_redo) =>
            {
                state.queue(ctx, Operation::Redo)
            }
            _ => {}
        }
        let mut outcome = Outcome::Keep;
        ctx.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::Escape) {
                outcome = Outcome::Cancel;
            }
            let redo = input.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || input.consume_key(Modifiers::COMMAND, Key::Y);
            if redo && !state.busy() && state.working.as_ref().is_some_and(Editor::can_redo) {
                state.queue(ctx, Operation::Redo);
            } else if !redo
                && input.consume_key(Modifiers::COMMAND, Key::Z)
                && !state.busy()
                && state.working.as_ref().is_some_and(Editor::can_undo)
            {
                state.queue(ctx, Operation::Undo);
            }
        });
        let available = ctx.content_rect().size();
        let width = (available.x - 48.).clamp(660., 1220.);
        let height = (available.y - 64.).clamp(450., 860.);
        let modal = Modal::new(Id::new("editor-fotografia")).frame(Frame::window(&ctx.style()).fill(appearance::palette(ctx).panel).inner_margin(16.)).show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.heading("Editor foto");
                ui.label(format!("{} × {} pixel", state.pixels[0], state.pixels[1]));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Chiudi editor foto", true) { outcome = Outcome::Cancel; }
                });
            });
            ui.label("Le modifiche restano in questa copia fino ad Applica. Prima di aggiornare o cambiare documento, scegli Applica o Annulla.");
            ui.separator();
            ui.horizontal_top(|ui| {
                state.canvas(ui, vec2(width - 248., height - 157.));
                ui.allocate_ui_with_layout(vec2(232., height - 157.), Layout::top_down(Align::Min), |ui| {
                    ScrollArea::vertical().max_height(height - 157.).show(ui, |ui| {
                        ui.set_width(220.);
                        ui.label(RichText::new("Strumenti").strong());
                        for (tool, label) in [(Tool::Crop, "Ritaglia"), (Tool::Clone, "Clona una zona"), (Tool::Erase, "Gomma sfondo"), (Tool::Restore, "Ripristina bordi")] {
                            let response = ui.add_enabled(!state.busy() && (tool != Tool::Crop || !state.locked), Button::selectable(state.tool == tool, label)).on_hover_text(match tool {
                                Tool::Crop => "Conserva una parte della foto senza allungarla.",
                                Tool::Clone => "Copia da una zona vicina per coprire piccoli difetti.",
                                Tool::Erase => "Dipingi a mano per rendere trasparente lo sfondo.",
                                Tool::Restore => "Dipingi per recuperare i bordi e la maschera originali.",
                            });
                            #[cfg(test)] interaction::record(ui, label, response.rect);
                            if response.clicked() { state.tool = tool; state.gesture = None; state.choosing_source = tool == Tool::Clone && state.clone_source.is_none(); }
                        }
                        ui.add_space(6.);
                        if state.tool == Tool::Crop {
                            ui.label("Trascina sulla foto per scegliere l’area da conservare.");
                            if let Some(area) = state.crop_pixels() { ui.label(format!("{} × {} pixel", area[2], area[3])); }
                            if button(ui, "Conferma ritaglio", !state.busy() && !state.locked && state.crop_pixels().is_some()) {
                                if let Some(area) = state.crop_pixels() { state.queue(ctx, Operation::Crop(area)); }
                            }
                            if button(ui, "Annulla selezione", state.crop.is_some()) { state.crop = None; }
                        } else {
                            if state.tool == Tool::Clone {
                                if button(ui, "Scegli area da copiare", !state.busy()) { state.choosing_source = true; }
                                ui.label(if state.choosing_source { RichText::new("Fai clic sulla zona da copiare.").color(BLUE) } else { RichText::new("Dipingi sulla zona da ritoccare. Puoi scegliere un’altra origine con il pulsante o con ⌥ clic.") });
                            }
                            ui.label("Dimensione pennello (pixel)");
                            let mut diameter = state.radius * 2.;
                            let brush = ui.add(Slider::new(&mut diameter, 2.0..=400.0).logarithmic(true));
                            #[cfg(test)] interaction::record(ui, "Dimensione pennello", brush.rect);
                            #[cfg(not(test))] let _ = brush;
                            state.radius = diameter / 2.;
                            ui.label("Intensità");
                            let mut percent = state.opacity * 100.;
                            ui.add(Slider::new(&mut percent, 5.0..=100.0).suffix(" %"));
                            state.opacity = percent / 100.;
                        }
                        ui.separator();
                        if button(ui, "Ruota a destra", !state.busy() && !state.locked) { state.queue(ctx, Operation::Rotate); }
                        if state.locked { ui.label(RichText::new("Dimensioni bloccate. Per ritagliare o ruotare, chiudi l’editor e sbloccale nel pannello.").small()); }
                        ui.add_space(6.);
                        if button(ui, "Rimuovi sfondo automaticamente", !state.busy() && state.working.is_some()) { state.queue(ctx, Operation::Background); }
                        ui.label(RichText::new("Ripristina bordi recupera le parti cancellate dalla maschera.").small());
                        ui.separator();
                        let undo = !state.busy() && state.working.as_ref().is_some_and(Editor::can_undo);
                        let redo = !state.busy() && state.working.as_ref().is_some_and(Editor::can_redo);
                        if button(ui, "Annulla ritocco", undo) { state.queue(ctx, Operation::Undo); }
                        if button(ui, "Ripeti ritocco", redo) { state.queue(ctx, Operation::Redo); }
                    });
                });
            });
            if let Some(error) = &state.error { ui.label(RichText::new(error).color(RED)); }
            ui.separator();
            ui.horizontal(|ui| { ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = !state.busy() && state.working.is_some() && state.gesture.is_none() && state.crop.is_none();
                if button(ui, "Applica foto", ready) { outcome = Outcome::Apply; }
                if button(ui, "Annulla foto", true) { outcome = Outcome::Cancel; }
            }); });
        });
        appearance::record_region(ctx, modal.response.rect, 12., glass::Role::Floating);
        match outcome {
            Outcome::Cancel => {
                self.status = "Editor foto annullato. Il PDF è conservato.".into();
            }
            Outcome::Apply => match self.apply_photo_editor(ctx, &state) {
                Ok(()) => {}
                Err(error) => {
                    state.error = Some(error.to_string());
                    self.ui.photo_editor = Some(state);
                }
            },
            Outcome::Keep => self.ui.photo_editor = Some(state),
        }
        if self.ui.photo_editor.is_none()
            && self
                .ui
                .update_error
                .as_ref()
                .is_some_and(|message| message.contains("editor foto"))
        {
            self.ui.update_error = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pilot {
        ctx: Context,
        studio: Studio,
        time: f64,
        size: Vec2,
    }
    impl Pilot {
        fn new() -> Result<Self> {
            let ctx = Context::default();
            let engine = Engine::load(&library()?)?;
            let blank = engine.blank()?;
            let mut studio = Studio::new(engine, false, None);
            studio.open_doc(&ctx, "Foto sintetica", blank)?;
            let image = DynamicImage::ImageRgba8(::image::RgbaImage::from_fn(160, 80, |x, y| {
                ::image::Rgba([(x % 251) as u8, (y * 3) as u8, 120, 255])
            }));
            studio.insert_image(
                &ctx,
                &image,
                studio_pdf::image_layout::ImageInfo::from_image(&image),
            )?;
            let mut pilot = Self {
                ctx,
                studio,
                time: 1.,
                size: vec2(1440., 930.),
            };
            pilot.frame(vec![]);
            pilot.frame(vec![]);
            Ok(pilot)
        }
        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.035;
            let _ = self.ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                    time: Some(self.time),
                    events,
                    ..Default::default()
                },
                |ctx| self.studio.draw(ctx),
            );
        }
        fn click(&mut self, label: &str) {
            let position = self
                .ctx
                .data(|data| data.get_temp::<Pos2>(Id::new(("comando-testo", label))))
                .unwrap_or_else(|| panic!("Controllo assente: {label}"));
            assert!(
                self.ctx.content_rect().contains(position),
                "Controllo fuori finestra: {label} {position:?} {:?}",
                self.ctx.content_rect()
            );
            for pressed in [true, false] {
                self.frame(vec![
                    Event::PointerMoved(position),
                    Event::PointerButton {
                        pos: position,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            self.frame(vec![]);
        }
        #[track_caller]
        fn ready(&mut self) {
            self.frame(vec![]);
            let state = self
                .studio
                .ui
                .photo_editor
                .as_mut()
                .unwrap_or_else(|| panic!("Editor foto assente: {}", self.studio.status));
            if let Some(receiver) = &state.receiver {
                // Await the actual worker event without rendering hundreds of
                // busy frames or competing with it for CPU under parallel tests.
                // No egui lock is held, and the worker never requires the UI.
                let completed = receiver
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap_or_else(|error| {
                        panic!(
                            "Completamento foto assente: {error}; generazione={}",
                            state.generation
                        )
                    });
                state.accept_completion(&self.ctx, completed);
            }
            assert!(
                !state.busy() && state.working.is_some(),
                "Worker foto fallito: {:?}",
                state.error
            );
            self.frame(vec![]);
        }
        fn key(&mut self, key: Key, modifiers: Modifiers) {
            for pressed in [true, false] {
                self.frame(vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers,
                }]);
            }
        }
        fn canvas(&self) -> Rect {
            appearance::layout(&self.ctx)
                .into_iter()
                .find(|(label, _)| label == "Anteprima foto")
                .unwrap()
                .1
        }
        fn drag(&mut self, start: Pos2, end: Pos2) {
            // Press/move/release in one RawInput exercises coalesced gestures.
            self.frame(vec![
                Event::PointerMoved(start),
                Event::PointerButton {
                    pos: start,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerMoved(end),
                Event::PointerButton {
                    pos: end,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ]);
            self.frame(vec![]);
        }
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn modal_crop_local_undo_and_apply_create_exactly_one_pdf_undo() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let inserted = pilot.studio.current().history.current().clone();
        pilot.click("Apri editor foto");
        pilot.ready();
        let rect = pilot.canvas();
        pilot.drag(rect.min + rect.size() * 0.25, rect.min + rect.size() * 0.75);
        assert_eq!(
            pilot.studio.ui.photo_editor.as_ref().unwrap().crop_pixels(),
            Some([40, 20, 80, 40])
        );
        pilot.click("Conferma ritaglio");
        pilot.ready();
        assert_eq!(
            pilot.studio.ui.photo_editor.as_ref().unwrap().pixels,
            [80, 40]
        );
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        pilot.key(Key::Z, Modifiers::COMMAND);
        pilot.ready();
        assert_eq!(
            pilot.studio.ui.photo_editor.as_ref().unwrap().pixels,
            [160, 80]
        );
        pilot.key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        pilot.ready();
        assert_eq!(
            pilot.studio.ui.photo_editor.as_ref().unwrap().pixels,
            [80, 40]
        );
        pilot.click("Applica foto");
        assert!(pilot.studio.ui.photo_editor.is_none());
        assert_eq!(
            pilot
                .studio
                .engine
                .selected_image_pixels(pilot.studio.selected.as_ref().unwrap())?,
            [80, 40]
        );
        pilot.studio.action(&pilot.ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn cancel_noop_and_stale_worker_never_change_pdf() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let inserted = pilot.studio.current().history.current().clone();
        pilot.studio.ui.image_edit.as_mut().unwrap().width = "123".into();
        assert!(pilot.studio.action(&pilot.ctx, Action::PhotoOpen).is_err());
        assert_eq!(pilot.studio.ui.image_edit.as_ref().unwrap().width, "123");
        let object = pilot.studio.selected.as_ref().unwrap().indices()[0];
        let bounds = pilot.studio.view.as_ref().unwrap().items[object].bounds;
        pilot
            .studio
            .ui
            .image_edit
            .as_mut()
            .unwrap()
            .sync_bounds(bounds);
        pilot.click("Apri editor foto");
        pilot.ready();
        {
            let state = pilot.studio.ui.photo_editor.as_mut().unwrap();
            state.queue(&pilot.ctx, Operation::Preview);
            state.accept_completion(
                &pilot.ctx,
                Completion {
                    target: state.target,
                    generation: state.generation.wrapping_sub(1),
                    editor: None,
                    preview: None,
                    error: Some("Evento obsoleto".into()),
                },
            );
            assert!(
                state.busy(),
                "An old completion must not disconnect the current job"
            );
        }
        pilot.ready();
        assert!(pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .error
            .is_none());
        pilot.click("Applica foto");
        assert!(pilot.studio.ui.photo_editor.is_none());
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Ruota a destra");
        pilot.key(Key::Escape, Modifiers::NONE);
        assert!(pilot.studio.ui.photo_editor.is_none());
        pilot.frame(vec![]);
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        pilot.click("Apri editor foto");
        pilot.studio.docs[pilot.studio.active].revision += 1;
        pilot.frame(vec![]);
        assert!(pilot.studio.ui.photo_editor.is_none());
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn locked_photo_allows_alpha_retouch_and_blocks_update_checkpoint_until_closed() -> Result<()> {
        let mut pilot = Pilot::new()?;
        pilot.studio.ui.image_edit.as_mut().unwrap().locked = true;
        let inserted = pilot.studio.current().history.current().clone();
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Ruota a destra");
        assert!(!pilot.studio.ui.photo_editor.as_ref().unwrap().busy());
        let rect = pilot.canvas();
        pilot.drag(rect.center(), rect.center() + vec2(12., 0.));
        pilot.ready();
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.working.as_ref().unwrap().changed());
        assert!(!state.working.as_ref().unwrap().geometry_changed());
        assert_eq!(state.pixels, [160, 80]);
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
            "target/photo-checkpoint-{}-{}",
            std::process::id(),
            pilot.studio.current().id
        ));
        let mut store = session::Store::open(path.clone())?;
        assert!(store.checkpoint(&pilot.studio, true).is_err());
        assert!(!path.join("resume.json").exists());
        assert!(!pilot.studio.ready_for_update());
        pilot.click("Annulla foto");
        assert!(pilot.studio.ui.photo_editor.is_none());
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        drop(store);
        fs::remove_dir_all(path)?;
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn clone_uses_basic_click_source_and_footer_stays_reachable_at_minimum_window() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let inserted = pilot.studio.current().history.current().clone();
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Clona una zona");
        pilot.click("Scegli area da copiare");
        let rect = pilot.canvas();
        let source = rect.min + rect.size() * 0.2;
        pilot.drag(source, source);
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.clone_source.is_some() && !state.choosing_source);
        assert!(!state.working.as_ref().unwrap().changed());
        pilot.drag(rect.center(), rect.center() + vec2(20., 0.));
        pilot.ready();
        assert!(pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .working
            .as_ref()
            .unwrap()
            .changed());
        assert!(Arc::ptr_eq(
            &inserted,
            pilot.studio.current().history.current()
        ));
        for size in [vec2(850., 600.), vec2(1100., 760.), vec2(1440., 930.)] {
            pilot.size = size;
            for _ in 0..4 {
                pilot.frame(vec![]);
            }
            for label in [
                "Applica foto",
                "Annulla foto",
                "Chiudi editor foto",
                "Anteprima foto",
            ] {
                let rect = appearance::layout(&pilot.ctx)
                    .into_iter()
                    .find(|(name, _)| name == label)
                    .unwrap()
                    .1;
                assert!(
                    pilot.ctx.content_rect().contains_rect(rect),
                    "{label} {rect:?} fuori {size:?}"
                );
            }
        }
        pilot.click("Annulla foto");
        Ok(())
    }
}
