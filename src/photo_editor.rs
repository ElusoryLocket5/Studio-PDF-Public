//! Copia fotografica isolata: soltanto Applica modifica il PDF, con un solo Undo.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use studio_pdf::photo::{
    level_frame, suggested_level, Adjustments, Corners, Edge, Editor, Scan, ScanMode, FRAME,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    document: u64,
    revision: u64,
    page: i32,
    object: usize,
    graphic: bool,
}
impl Target {
    fn matches(self, studio: &Studio) -> bool {
        studio.current().id == self.document
            && studio.current().revision == self.revision
            && studio.current().page == self.page
            && if self.graphic {
                studio
                    .ui
                    .graphic
                    .as_ref()
                    .is_some_and(|s| s.index == self.object)
            } else {
                studio
                    .selected
                    .as_ref()
                    .is_some_and(|s| s.count() == 1 && s.indices()[0] == self.object)
            }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Crop,
    Clone,
    Erase,
    Restore,
    Heal,
    ColorErase,
}
enum Operation {
    Preview,
    Filter(Filter),
    Reset,
    Edge(Edge),
    CleanHalos,
    EraseColor {
        point: [u32; 2],
        tolerance: u8,
        connected: bool,
        soft: bool,
    },
    Crop([u32; 4]),
    Rotate,
    Stroke {
        tool: Tool,
        blend: bool,
        source: [f32; 2],
        points: Vec<[f32; 2]>,
        radius: f32,
        opacity: f32,
    },
    Background,
    UniformBackground,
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
    preview: Option<::image::RgbaImage>,
    error: Option<String>,
}
enum Gesture {
    Crop([f32; 2], [f32; 2]),
    Stroke(Vec<[f32; 2]>, Option<Box<BrushPreview>>),
}

// Relative to the fitted preview. Navigation never changes the source bitmap
// or the dimensions/position of the selected object in the PDF.
struct PhotoView {
    zoom: f32,
    pan: Vec2,
    dragging: Option<Pos2>,
}

impl Default for PhotoView {
    fn default() -> Self {
        Self {
            zoom: 1.,
            pan: Vec2::ZERO,
            dragging: None,
        }
    }
}

impl PhotoView {
    const MAX: f32 = 16.;

    fn zoom_at(&mut self, ratio: f32, anchor: Vec2) {
        if ratio.is_finite() && ratio > 0. {
            let zoom = (self.zoom * ratio).clamp(1., Self::MAX);
            self.pan = anchor + (self.pan - anchor) * (zoom / self.zoom);
            self.zoom = zoom;
        }
    }

    fn image_rect(&mut self, viewport: Rect, fitted: Vec2) -> Rect {
        let size = fitted * self.zoom;
        let limit = (size - viewport.size()).max(Vec2::ZERO) / 2.;
        self.pan = self.pan.clamp(-limit, limit);
        Rect::from_center_size(viewport.center() + self.pan, size)
    }

    // Capture the entire drag, even when Space is released before the button.
    // Returning true keeps the same events out of crop, brush and corner tools.
    fn navigate(&mut self, ctx: &Context, viewport: Rect) -> bool {
        let mut captured = self.dragging.is_some();
        let space = ctx.input(|i| i.key_down(Key::Space));
        if space || captured {
            ctx.input(|i| {
                for event in &i.raw.events {
                    match *event {
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed: true,
                            ..
                        } if space && viewport.contains(pos) => {
                            self.dragging = Some(pos);
                            captured = true;
                        }
                        Event::PointerMoved(pos)
                        | Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed: false,
                            ..
                        } => {
                            if let Some(last) = self.dragging {
                                self.pan += pos - last;
                                self.dragging =
                                    matches!(event, Event::PointerMoved(_)).then_some(pos);
                            }
                        }
                        Event::PointerGone | Event::WindowFocused(false) => self.dragging = None,
                        _ => {}
                    }
                }
            });
        }
        let pointer = ctx.pointer_hover_pos().filter(|p| viewport.contains(*p));
        if captured || (space && pointer.is_some()) {
            ctx.set_cursor_icon(if self.dragging.is_some() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
            return true;
        }
        if let Some(at) = pointer {
            let (ratio, delta) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
            if (ratio - 1.).abs() > 0.00001 {
                self.zoom_at(ratio, at - viewport.center());
            } else if self.zoom > 1. && delta != Vec2::ZERO {
                self.pan += delta;
            } else {
                return false;
            }
            ctx.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            ctx.request_repaint();
            return true;
        }
        false
    }
}

// One alpha plane for the entire drag. Only new segments are rasterised,
// using the same falloff and max coverage as the full-resolution edit.
struct BrushPreview {
    mask: ::image::GrayImage,
    texture: TextureHandle,
    count: usize,
    radius: f32,
    origin: Vec2,
}

impl BrushPreview {
    fn new(ctx: &Context, size: [usize; 2], radius: f32, origin: Vec2) -> Self {
        Self {
            mask: ::image::GrayImage::new(size[0] as u32, size[1] as u32),
            texture: ctx.load_texture(
                "Tratto foto",
                ColorImage::filled(size, Color32::TRANSPARENT),
                TextureOptions::LINEAR,
            ),
            count: 0,
            radius,
            origin,
        }
    }

    fn extend(&mut self, points: &[[f32; 2]], scale: f32) -> Result<()> {
        let mut dirty = Rect::NOTHING;
        let at = |i: usize| pos2(points[i][0] * scale, points[i][1] * scale) - self.origin;
        for i in self.count..points.len() {
            let a = at(i.saturating_sub(1));
            let b = at(i);
            studio_pdf::photo::paint_brush_segment(
                &mut self.mask,
                [a.x, a.y],
                [b.x, b.y],
                self.radius,
                1.,
            )?;
            dirty = dirty.union(Rect::from_two_pos(a, b).expand(self.radius + 1.));
        }
        self.count = points.len();
        let (w, h) = self.mask.dimensions();
        dirty = dirty.intersect(Rect::from_min_max(Pos2::ZERO, pos2(w as f32, h as f32)));
        if dirty.is_positive() {
            let [x, y] = [dirty.left(), dirty.top()].map(|n| n.floor() as usize);
            let [right, bottom] = [dirty.right(), dirty.bottom()].map(|n| n.ceil() as usize);
            let size = [right - x, bottom - y];
            let mut pixels = Vec::with_capacity(size[0] * size[1]);
            for row in y..bottom {
                let offset = row * w as usize;
                pixels.extend(
                    self.mask.as_raw()[offset + x..offset + right]
                        .iter()
                        .copied()
                        .map(Color32::from_white_alpha),
                );
            }
            self.texture.set_partial(
                [x, y],
                ColorImage::new(size, pixels),
                TextureOptions::LINEAR,
            );
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Retouch,
    Adjust,
    Level,
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    Adjust(Adjustments),
    Scan(Scan),
    Rectify(Corners),
}

impl Filter {
    fn apply(self, editor: &mut Editor) -> Result<()> {
        match self {
            Self::Adjust(values) => editor.adjust(values),
            Self::Scan(values) => editor.clean_scan(values),
            Self::Rectify(points) => editor.rectify(points),
        }
    }
}

struct Sample {
    generation: u64,
    filter: Filter,
    result: std::result::Result<ColorImage, String>,
}

#[derive(Default)]
struct Preview {
    source: Option<Arc<::image::RgbaImage>>,
    pending: Option<mpsc::Receiver<Sample>>,
    rendered: Option<(Filter, TextureHandle)>,
    failed: Option<Filter>,
}

impl Preview {
    /// Una sola anteprima in volo. I cursori possono cambiare mentre viene
    /// elaborata. Si scartano risultati relativi a valori o revisioni superati.
    fn show(
        &mut self,
        ctx: &Context,
        generation: u64,
        requested: Option<Filter>,
    ) -> Option<String> {
        let mut failure = None;
        if let Some(result) = self.pending.as_ref().map(|worker| worker.try_recv()) {
            match result {
                Ok(sample) => {
                    self.pending = None;
                    if sample.generation == generation && requested == Some(sample.filter) {
                        match sample.result {
                            Ok(bitmap) => {
                                self.rendered = Some((
                                    sample.filter,
                                    ctx.load_texture(
                                        "Anteprima regolazioni",
                                        bitmap,
                                        TextureOptions::LINEAR,
                                    ),
                                ));
                                self.failed = None;
                            }
                            Err(e) => {
                                self.failed = requested;
                                failure = Some(e);
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.failed = requested;
                    failure = Some(
                        crate::language::tr(
                            "Anteprima interrotta. Azzera le regolazioni e riprova.",
                        )
                        .into(),
                    );
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(filter) = requested else {
            self.rendered = None;
            self.failed = None;
            return failure;
        };
        if self.pending.is_some()
            || self.failed == requested
            || self
                .rendered
                .as_ref()
                .is_some_and(|(key, _)| *key == filter)
        {
            return failure;
        }
        let source = self.source.clone()?;
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<ColorImage> {
                let thumb = scaled(&source, 880);
                let rendered = match filter {
                    Filter::Adjust(settings) => settings.apply(&thumb)?,
                    Filter::Scan(settings) => settings.apply(&thumb)?,
                    Filter::Rectify(points) => {
                        studio_pdf::photo::preview_rectification(&thumb, points)?
                    }
                };
                Ok(bitmap(&rendered))
            })()
            .map_err(|error| error.to_string());
            let _ = sender.send(Sample {
                generation,
                filter,
                result,
            });
            repaint.request_repaint();
        });
        failure
    }
}
pub(super) struct PhotoEditor {
    target: Target,
    selection: Option<Selection>,
    locked: bool,
    working: Option<Editor>,
    receiver: Option<mpsc::Receiver<Completion>>,
    cancelled: Arc<AtomicBool>,
    generation: u64,
    texture: Option<TextureHandle>,
    original: Option<TextureHandle>,
    detail: photo_detail::Detail,
    view: PhotoView,
    comparing: bool,
    panel: Panel,
    preview: Preview,
    values: Adjustments,
    scan: Option<Scan>,
    blend: bool,
    aligned: bool,
    offset: Option<[f32; 2]>,
    tolerance: u8,
    connected: bool,
    soft: bool,
    magnify: bool,
    lens: Option<([u32; 2], TextureHandle)>,
    angle: f32,
    perspective: bool,
    corners: Corners,
    corner_drag: Option<usize>,
    show_correction: bool,
    apply_on_complete: bool,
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

fn scaled(image: &::image::RgbaImage, limit: u32) -> ::image::RgbaImage {
    let (w, h) = image.dimensions();
    let longest = w.max(h);
    if longest <= limit {
        return image.clone();
    }
    let side = |v: u32| ((v * limit + longest / 2) / longest).max(1);
    ::image::imageops::thumbnail(image, side(w), side(h))
}

fn bitmap(thumb: &::image::RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied(
        [thumb.width() as usize, thumb.height() as usize],
        thumb.as_raw(),
    )
}

fn perform(editor: &mut Editor, operation: Operation) -> Result<()> {
    match operation {
        Operation::Preview => Ok(()),
        Operation::Filter(filter) => filter.apply(editor),
        Operation::Reset => {
            editor.reset();
            Ok(())
        }
        Operation::CleanHalos => editor.clean_halos(),
        Operation::EraseColor {
            point,
            tolerance,
            connected,
            soft,
        } => editor.erase_color(point, tolerance, connected, soft),
        Operation::Edge(edge) => {
            editor.refine(edge);
            Ok(())
        }
        Operation::Crop(area) => editor.crop(area),
        Operation::Rotate => editor.rotate_clockwise(),
        Operation::Stroke {
            tool,
            blend,
            source,
            points,
            radius,
            opacity,
        } => match tool {
            Tool::Clone if blend => editor.blend_stroke(source, &points, radius, opacity),
            Tool::Clone => editor.clone_stroke(source, &points, radius, opacity),
            Tool::Erase => editor.erase_stroke(&points, radius, opacity),
            Tool::Restore => editor.restore_stroke(&points, radius, opacity),
            Tool::Heal => editor.heal_stroke(&points, radius, opacity),
            Tool::Crop | Tool::ColorErase => Ok(()),
        },
        Operation::Background => {
            let mask = photo_background::remove_background(editor.image()).map_err(|e| {
                if crate::language::english() {
                    format!(
                        "{detail} For a solid background, try “Solid background”.",
                        detail = crate::language::message(&e)
                    )
                } else {
                    format!("{e} Se lo sfondo è a tinta unita, prova «Sfondo uniforme».")
                }
            })?;
            editor.apply_foreground_mask(&mask)
        }
        Operation::UniformBackground => editor.remove_uniform_background(),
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
        selection: Option<Selection>,
        locked: bool,
        image: ::image::RgbaImage,
    ) -> Self {
        #[cfg(target_os = "macos")]
        studio_pdf::photo::metal::warm_up(image.width(), image.height());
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
            original: None,
            detail: photo_detail::Detail::default(),
            view: PhotoView::default(),
            comparing: false,
            panel: Panel::Retouch,
            preview: Preview::default(),
            values: Adjustments::default(),
            scan: None,
            blend: false,
            aligned: false,
            offset: None,
            tolerance: 32,
            connected: true,
            soft: true,
            magnify: false,
            lens: None,
            angle: 0.,
            perspective: false,
            corners: FRAME,
            corner_drag: None,
            show_correction: false,
            apply_on_complete: false,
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
            let bitmap = scaled(editor.image(), 1600);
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
                Operation::Crop(_)
                    | Operation::Rotate
                    | Operation::Undo
                    | Operation::Redo
                    | Operation::Reset
                    | Operation::Filter(Filter::Rectify(_))
            ) {
                self.clone_source = None;
                self.offset = None;
                self.choosing_source = self.tool == Tool::Clone;
            }
            self.gesture = None;
            self.lens = None;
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
                self.error = Some(crate::language::tr("L’elaborazione non è terminata. Annulla e riapri l’editor; il PDF è conservato.").into());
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
                self.offset = None;
                self.view = PhotoView::default();
            }
            self.pixels = editor.pixels();
        }
        self.working = completed.editor;
        self.error = completed.error;
        if self.error.is_none() {
            self.clear_filter();
        }
        if let Some(thumb) = completed.preview {
            let texture = ctx.load_texture(
                "Anteprima editor foto",
                bitmap(&thumb),
                TextureOptions::LINEAR,
            );
            if self.original.is_none() {
                self.original = Some(texture.clone());
            }
            self.texture = Some(texture);
            self.preview.source = Some(Arc::new(thumb));
            self.preview.rendered = None;
            self.preview.failed = None;
        }
    }

    fn pixel(&self, image: Rect, position: Pos2) -> [f32; 2] {
        let uv = (position - image.min) / image.size();
        [
            uv.x.clamp(0., 1.) * self.pixels[0] as f32,
            uv.y.clamp(0., 1.) * self.pixels[1] as f32,
        ]
    }

    // Keep the true off-image path during a drag. Clamping to the nearest
    // edge would erase a strip while the pointer is over the side panel.
    fn drag_pixel(&self, rect: Rect, pos: Pos2) -> [f32; 2] {
        if matches!(self.gesture, Some(Gesture::Stroke(..))) {
            let p = (pos - rect.min) / rect.size();
            [p.x * self.pixels[0] as f32, p.y * self.pixels[1] as f32]
        } else {
            self.pixel(rect, pos)
        }
    }

    fn crop_pixels(&self) -> Option<[u32; 4]> {
        let [x1, y1, x2, y2] = self.crop?;
        let left = x1.min(x2).floor().clamp(0., self.pixels[0] as f32) as u32;
        let top = y1.min(y2).floor().clamp(0., self.pixels[1] as f32) as u32;
        let right = x1.max(x2).ceil().clamp(0., self.pixels[0] as f32) as u32;
        let bottom = y1.max(y2).ceil().clamp(0., self.pixels[1] as f32) as u32;
        (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
    }

    fn input(&mut self, ctx: &Context, rect: Rect, viewport: Rect) {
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
                } if rect.contains(pos) && viewport.contains(pos) => {
                    let point = self.pixel(rect, pos);
                    if self.tool == Tool::ColorErase {
                        let point = [
                            (point[0] as u32).min(self.pixels[0] - 1),
                            (point[1] as u32).min(self.pixels[1] - 1),
                        ];
                        self.queue(
                            ctx,
                            Operation::EraseColor {
                                point,
                                tolerance: self.tolerance,
                                connected: self.connected,
                                soft: self.soft,
                            },
                        );
                        return;
                    }
                    if self.tool == Tool::Clone
                        && (modifiers.alt || self.choosing_source || self.clone_source.is_none())
                    {
                        self.offset = None;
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
                            self.error = Some(
                                crate::language::tr(
                                    "Scegli prima l’origine con ⌥ clic (Alt clic).",
                                )
                                .into(),
                            );
                        } else {
                            if self.tool == Tool::Clone && self.aligned && self.offset.is_none() {
                                self.offset = self
                                    .clone_source
                                    .map(|s| [s[0] - point[0], s[1] - point[1]]);
                            }
                            self.gesture = Some(Gesture::Stroke(vec![point], None));
                        }
                    }
                }
                Event::PointerMoved(pos) if self.view.zoom == 1. || viewport.contains(pos) => {
                    let point = self.drag_pixel(rect, pos);
                    match &mut self.gesture {
                        Some(Gesture::Crop(_, end)) => *end = point,
                        Some(Gesture::Stroke(points, _))
                            if points.last().is_none_or(|last| {
                                (last[0] - point[0]).hypot(last[1] - point[1]) >= 0.5
                            }) =>
                        {
                            points.push(point)
                        }
                        _ => {}
                    }
                }
                Event::PointerMoved(pos)
                | Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } => {
                    // Finish on exit while magnified. A drag over the sidebar
                    // must not paint an unseen part of the photograph.
                    let pos = if self.view.zoom > 1. {
                        viewport.clamp(pos)
                    } else {
                        pos
                    };
                    let point = self.drag_pixel(rect, pos);
                    match self.gesture.take() {
                        Some(Gesture::Crop(start, _)) => {
                            self.crop = Some([start[0], start[1], point[0], point[1]])
                        }
                        Some(Gesture::Stroke(mut points, _)) => {
                            points.push(point);
                            self.queue(
                                ctx,
                                Operation::Stroke {
                                    tool: self.tool,
                                    blend: self.blend,
                                    source: self.offset.map_or_else(
                                        || self.clone_source.unwrap_or(point),
                                        |v| [points[0][0] + v[0], points[0][1] + v[1]],
                                    ),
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

    fn filter(&self) -> Option<Filter> {
        match self.panel {
            Panel::Adjust if self.scan.is_some() => self.scan.map(Filter::Scan),
            Panel::Adjust if self.values != Adjustments::default() => {
                Some(Filter::Adjust(self.values))
            }
            Panel::Level if self.corners != FRAME => Some(Filter::Rectify(self.corners)),
            Panel::Level if self.angle != 0. => level_frame(self.pixels, self.angle)
                .ok()
                .map(Filter::Rectify),
            _ => None,
        }
    }

    fn clear_filter(&mut self) {
        self.values = Adjustments::default();
        self.scan = None;
        self.angle = 0.;
        self.corners = FRAME;
        self.corner_drag = None;
        self.show_correction = false;
        self.error = None;
    }

    fn corners_overlay(&mut self, ui: &mut Ui, rect: Rect) {
        let screen = |[x, y]: [f32; 2]| rect.min + vec2(x, y) * rect.size();
        // Gestisci anche un trascinamento completo in un solo frame.
        for event in ui.input(|i| i.raw.events.clone()) {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: true,
                    pos,
                    ..
                } if ui.clip_rect().contains(pos) => {
                    self.corner_drag = self
                        .corners
                        .iter()
                        .enumerate()
                        .map(|(i, &point)| (i, screen(point).distance(pos)))
                        .filter(|(_, dist)| *dist <= 14.)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(i, _)| i);
                }
                Event::PointerMoved(pos)
                | Event::PointerButton {
                    button: PointerButton::Primary,
                    pressed: false,
                    pos,
                    ..
                } => {
                    if let Some(i) = self.corner_drag {
                        let p = (ui.clip_rect().clamp(pos) - rect.min) / rect.size();
                        self.corners[i] = [p.x.clamp(0., 1.), p.y.clamp(0., 1.)];
                        self.error = None;
                    }
                    if matches!(event, Event::PointerButton { .. }) {
                        self.corner_drag = None;
                    }
                }
                Event::PointerGone => self.corner_drag = None,
                _ => {}
            }
        }
        if self.corner_drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if ui.input(|i| i.pointer.hover_pos()).is_some_and(|position| {
            ui.clip_rect().contains(position)
                && self
                    .corners
                    .iter()
                    .any(|&p| screen(p).distance(position) <= 14.)
        }) {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        self.paint_corners(ui, rect);
    }

    fn paint_corners(&self, ui: &Ui, rect: Rect) {
        let points = self
            .corners
            .map(|[x, y]| rect.min + vec2(x, y) * rect.size());
        for i in 0..4 {
            ui.painter()
                .line_segment([points[i], points[(i + 1) % 4]], Stroke::new(2_f32, BLUE));
        }
        for point in points {
            ui.painter()
                .circle(point, 7., WHITE, Stroke::new(2_f32, BLUE));
        }
    }

    fn filters(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        ui.spacing_mut().slider_width = 138.;
        if let Some(scan) = &mut self.scan {
            ui.label(RichText::new(crate::language::tr("Ottimizza scansione")).strong());
            ui.small(crate::language::tr(
                "Riduci le ombre della carta. Usa Colore per mantenere timbri e firme colorati.",
            ));
            for (mode, label) in [
                (ScanMode::Color, crate::language::tr("Colore")),
                (ScanMode::Gray, crate::language::tr("Scala di grigi")),
                (ScanMode::Binary, crate::language::tr("Bianco e nero")),
            ] {
                let response = crate::preferences::radio(ui, &mut scan.mode, mode, label);
                #[cfg(test)]
                interaction::record(ui, label, response.rect);
                #[cfg(not(test))]
                let _ = response;
            }
            ui.label(crate::language::tr("Schiarisci carta"));
            ui.add(Slider::new(&mut scan.strength, 0..=100).suffix(" %"));
            if scan.mode == ScanMode::Binary {
                ui.label(crate::language::tr("Soglia testo"));
                ui.add(Slider::new(&mut scan.threshold, 1..=254));
                ui.small(crate::language::tr(
                    "Aumenta la soglia per includere i tratti più chiari.",
                ));
            }
        } else if self.panel == Panel::Adjust {
            if button(
                ui,
                crate::language::tr("Ottimizza scansione…"),
                self.values == Adjustments::default(),
            ) {
                self.scan = Some(Scan::default());
                self.error = None;
            }
            for (name, value, min, max) in [
                (
                    crate::language::tr("Luminosità"),
                    &mut self.values.brightness,
                    -100.,
                    100.,
                ),
                (
                    crate::language::tr("Contrasto"),
                    &mut self.values.contrast,
                    -100.,
                    100.,
                ),
                (
                    crate::language::tr("Saturazione"),
                    &mut self.values.saturation,
                    -100.,
                    100.,
                ),
                (
                    crate::language::tr("Esposizione"),
                    &mut self.values.exposure,
                    -3.,
                    3.,
                ),
                (
                    crate::language::tr("Nitidezza"),
                    &mut self.values.sharpness,
                    0.,
                    100.,
                ),
                (
                    crate::language::tr("Riduzione rumore"),
                    &mut self.values.denoise,
                    0.,
                    100.,
                ),
                (
                    crate::language::tr("Opacità"),
                    &mut self.values.opacity,
                    0.,
                    100.,
                ),
            ] {
                ui.label(name);
                let mut slider = Slider::new(value, min..=max);
                slider = if name == crate::language::tr("Esposizione") {
                    slider.fixed_decimals(1).step_by(0.1).suffix(" EV")
                } else {
                    slider.integer().suffix(" %")
                };
                let response = ui.add(slider);
                #[cfg(test)]
                interaction::record(ui, name, response.rect);
                if response.double_clicked() {
                    *value = if name == crate::language::tr("Opacità") {
                        100.
                    } else {
                        0.
                    };
                }
            }
        } else {
            ui.label(RichText::new(crate::language::tr("Inquadratura")).strong());
            ui.horizontal(|ui| {
                for (value, label) in [
                    (false, crate::language::tr("Raddrizza")),
                    (true, crate::language::tr("Prospettiva")),
                ] {
                    let response = ui.add_enabled(
                        self.filter().is_none() || self.perspective == value,
                        Button::selectable(self.perspective == value, label),
                    );
                    #[cfg(test)]
                    interaction::record(ui, label, response.rect);
                    if response.clicked() {
                        self.perspective = value;
                    }
                }
            });
            ui.separator();
            if self.perspective {
                ui.label(crate::language::tr(
                    "Trascina i quattro punti blu sugli angoli del foglio fotografato.",
                ));
                if button(
                    ui,
                    if self.show_correction {
                        crate::language::tr("Modifica angoli")
                    } else {
                        crate::language::tr("Anteprima correzione")
                    },
                    self.corners != FRAME,
                ) {
                    self.show_correction = !self.show_correction;
                    self.error = None;
                }
                ui.label(RichText::new(crate::language::tr("Il foglio riempirà il riquadro attuale. Le proporzioni del riquadro restano invariate.")).small());
            } else {
                if button(
                    ui,
                    crate::language::tr("Raddrizza automaticamente"),
                    self.preview.source.is_some(),
                ) {
                    if let Some(angle) = self
                        .preview
                        .source
                        .as_ref()
                        .and_then(|src| suggested_level(src))
                    {
                        self.angle = angle;
                        self.error = if angle == 0. {
                            Some(
                                crate::language::tr("Le linee rilevate sono già orizzontali.")
                                    .into(),
                            )
                        } else {
                            None
                        };
                    } else {
                        self.error = Some(
                            crate::language::tr(
                                "Nessuna linea orizzontale netta. Regola l’inclinazione a mano.",
                            )
                            .into(),
                        );
                    }
                }
                ui.label(crate::language::tr("Inclinazione"));
                if ui
                    .add(
                        Slider::new(&mut self.angle, -15.0..=15.0)
                            .fixed_decimals(1)
                            .step_by(0.1)
                            .suffix("°"),
                    )
                    .changed()
                {
                    self.error = None;
                }
                ui.label(RichText::new(crate::language::tr("La correzione ritaglia i margini per evitare angoli vuoti, senza cambiare le dimensioni sul foglio.")).small());
            }
        }
        ui.separator();
        let pending = self.filter();
        if button(
            ui,
            crate::language::tr("Conferma regolazioni"),
            pending.is_some(),
        ) {
            if let Some(filter) = pending {
                self.queue(&ctx, Operation::Filter(filter));
            }
        }
        if button(
            ui,
            crate::language::tr("Azzera regolazioni"),
            pending.is_some() || self.error.is_some(),
        ) {
            self.clear_filter();
        }
        if pending.is_some() {
            ui.label(
                RichText::new(crate::language::tr(
                    "Conferma o azzera prima di passare a un altro strumento.",
                ))
                .small(),
            );
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let previous = self.filter();
        ui.set_width(220.);
        let pending = self.filter().is_some() || self.crop.is_some() || self.gesture.is_some();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.;
            for (panel, label) in [
                (Panel::Retouch, crate::language::tr("Strumenti")),
                (Panel::Adjust, crate::language::tr("Regola")),
                (Panel::Level, crate::language::tr("Geometria")),
            ] {
                let ready = (!pending && !self.busy() && self.working.is_some())
                    && (!self.locked || panel != Panel::Level);
                let r = ui.add_enabled(ready, Button::selectable(self.panel == panel, label));
                #[cfg(test)]
                interaction::record(ui, label, r.rect);
                if r.clicked() {
                    self.panel = panel;
                    self.clear_filter();
                }
            }
        });
        ui.separator();
        ScrollArea::vertical()
            .id_salt(("foto-strumenti", self.panel as usize))
            .max_height(ui.available_height())
            .show(ui, |ui| {
                ui.set_width(215.);
                ui.add_enabled_ui(!self.busy() && self.working.is_some(), |ui| {
                    if self.panel == Panel::Retouch {
                        self.tools(ui);
                    } else {
                        self.filters(ui);
                    }
                });
            });
        if previous != self.filter() {
            ui.ctx().request_repaint();
        }
    }

    fn tools(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        for (tool, label, tip) in [
            (
                Tool::Crop,
                crate::language::tr("Ritaglia"),
                crate::language::tr("Conserva una parte della foto senza allungarla."),
            ),
            (
                Tool::Clone,
                crate::language::tr("Clona una zona"),
                crate::language::tr("Copia da una zona vicina per coprire piccoli difetti."),
            ),
            (
                Tool::Erase,
                crate::language::tr("Gomma sfondo"),
                crate::language::tr("Dipingi a mano per rendere trasparente lo sfondo."),
            ),
            (
                Tool::Restore,
                crate::language::tr("Ripristina bordi"),
                crate::language::tr("Dipingi per recuperare i bordi e la maschera originali."),
            ),
            (
                Tool::Heal,
                crate::language::tr("Rimuovi oggetto"),
                crate::language::tr(
                    "Ricostruisce lo sfondo attorno al tratto, anche se trasparente.",
                ),
            ),
            (
                Tool::ColorErase,
                crate::language::tr("Sfondo per colore"),
                crate::language::tr("Fai clic su uno sfondo uniforme per renderlo trasparente."),
            ),
        ] {
            let enabled =
                (tool != Tool::Crop || !self.locked) && (self.crop.is_none() || tool == Tool::Crop);
            let r = ui
                .add_enabled(enabled, Button::selectable(self.tool == tool, label))
                .on_hover_text(tip);
            #[cfg(test)]
            interaction::record(ui, label, r.rect);
            if r.clicked() {
                self.tool = tool;
                self.gesture = None;
                self.choosing_source = tool == Tool::Clone && self.clone_source.is_none();
                self.error = None;
            }
        }
        ui.add_space(6.);
        if self.tool == Tool::Crop {
            ui.label(crate::language::tr(
                "Trascina sulla foto per scegliere l’area da conservare.",
            ));
            if let Some(area) = self.crop_pixels() {
                ui.label(if crate::language::english() {
                    format!("{} × {} pixels", area[2], area[3])
                } else {
                    format!("{} × {} pixel", area[2], area[3])
                });
            }
            if button(
                ui,
                crate::language::tr("Conferma ritaglio"),
                !self.locked && self.crop_pixels().is_some(),
            ) {
                if let Some(area) = self.crop_pixels() {
                    self.queue(&ctx, Operation::Crop(area));
                }
            }
            if button(
                ui,
                crate::language::tr("Annulla selezione"),
                self.crop.is_some(),
            ) {
                self.crop = None;
            }
        } else if self.tool == Tool::ColorErase {
            ui.label(crate::language::tr("Fai clic sul colore da rimuovere."));
            ui.label(crate::language::tr("Tolleranza colore"));
            ui.add(Slider::new(&mut self.tolerance, 0..=160));
            crate::preferences::check(
                ui,
                &mut self.connected,
                crate::language::tr("Solo zone collegate"),
            );
            crate::preferences::check(ui, &mut self.soft, crate::language::tr("Bordo sfumato"));
            if !self.connected {
                ui.small(crate::language::tr(
                    "Il colore verrà tolto anche dalle zone separate della foto.",
                ));
            }
        } else {
            if self.tool == Tool::Clone {
                if button(ui, crate::language::tr("Scegli area da copiare"), true) {
                    self.choosing_source = true;
                }
                crate::preferences::check(
                    ui,
                    &mut self.blend,
                    crate::language::tr("Adatta colore e luce"),
                )
                .on_hover_text(crate::language::tr(
                    "Mantiene la trama copiata e la adatta al colore dei bordi del ritocco.",
                ));
                if crate::preferences::check(
                    ui,
                    &mut self.aligned,
                    crate::language::tr("Mantieni distanza"),
                )
                .on_hover_text(crate::language::tr(
                    "Continua dal punto di origine relativo anche dopo aver rilasciato il mouse.",
                ))
                .changed()
                {
                    self.offset = None;
                }
                ui.label(if self.choosing_source {
                    RichText::new(crate::language::tr("Fai clic sulla zona da copiare.")).color(appearance::ui_color(ui.ctx(),BLUE))
                } else {
                    RichText::new(crate::language::tr("Dipingi sulla zona da ritoccare. Puoi scegliere un’altra origine con il pulsante o con ⌥ clic."))
                });
            } else if self.tool == Tool::Heal {
                ui.label(crate::language::tr("Copri tutto l’oggetto e un po’ di sfondo. Se lo sfondo è trasparente, resterà trasparente."));
            }
            ui.label(crate::language::tr("Dimensione pennello (pixel)"));
            let mut diameter = self.radius * 2.;
            let brush = ui.add(Slider::new(&mut diameter, 2.0..=400.0).logarithmic(true));
            #[cfg(test)]
            interaction::record(ui, "Dimensione pennello", brush.rect);
            #[cfg(not(test))]
            let _ = brush;
            self.radius = diameter / 2.;
            ui.label(crate::language::tr("Intensità"));
            let mut percent = self.opacity * 100.;
            ui.add(Slider::new(&mut percent, 5.0..=100.0).suffix(" %"));
            self.opacity = percent / 100.;
        }
        if self.tool != Tool::Crop {
            crate::preferences::check(
                ui,
                &mut self.magnify,
                crate::language::tr("Lente di precisione"),
            )
            .on_hover_text(crate::language::tr(
                "Mostra i pixel della foto attorno al puntatore.",
            ));
        }
        ui.separator();
        if button(
            ui,
            crate::language::tr("Ruota a destra"),
            !self.locked && self.crop.is_none(),
        ) {
            self.queue(&ctx, Operation::Rotate);
        }
        if self.locked {
            ui.label(RichText::new(crate::language::tr("Dimensioni bloccate. Per ritagliare o ruotare, chiudi l’editor e sbloccale nel pannello.")).small());
        }
        ui.separator();
        if button(
            ui,
            crate::language::tr("Rimuovi sfondo automaticamente"),
            self.crop.is_none(),
        ) {
            self.queue(&ctx, Operation::Background);
        }
        if button(
            ui,
            crate::language::tr("Sfondo uniforme"),
            self.crop.is_none(),
        ) {
            self.queue(&ctx, Operation::UniformBackground);
        }
        ui.small(crate::language::tr("Elimina la tinta unita a partire dai margini. Usa «Ripristina bordi» per recuperare i dettagli."));
        ui.label(RichText::new(crate::language::tr("Rifinisci il bordo")).strong());
        ui.horizontal_wrapped(|ui| {
            for (edge, label) in [
                (Edge::Shrink, crate::language::tr("Riduci")),
                (Edge::Grow, crate::language::tr("Espandi")),
                (Edge::Soften, crate::language::tr("Sfuma")),
            ] {
                if button(ui, label, self.crop.is_none()) {
                    self.queue(&ctx, Operation::Edge(edge));
                }
            }
        });
        if button(
            ui,
            crate::language::tr("Pulisci aloni"),
            self.crop.is_none(),
        ) {
            self.queue(&ctx, Operation::CleanHalos);
        }
        ui.small(crate::language::tr(
            "Corregge il colore dei margini semitrasparenti senza cambiare la sagoma.",
        ));
    }

    fn footer(&mut self, ui: &mut Ui, outcome: &mut Outcome) {
        let ready = !self.busy()
            && self.working.is_some()
            && self.gesture.is_none()
            && self.crop.is_none()
            && self.corner_drag.is_none();
        let pending = self.filter();
        ui.horizontal(|ui| {
            if button(
                ui,
                crate::language::tr("Annulla ritocco"),
                ready && (pending.is_some() || self.working.as_ref().is_some_and(Editor::can_undo)),
            ) {
                self.undo(ui.ctx());
            }
            if button(
                ui,
                crate::language::tr("Ripeti ritocco"),
                ready && pending.is_none() && self.working.as_ref().is_some_and(Editor::can_redo),
            ) {
                self.queue(ui.ctx(), Operation::Redo);
            }
            if button(
                ui,
                crate::language::tr("Ripristina originale"),
                ready && (pending.is_some() || self.working.as_ref().is_some_and(Editor::changed)),
            ) {
                self.clear_filter();
                self.queue(ui.ctx(), Operation::Reset);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, crate::language::tr("Applica foto"), ready) {
                    if let Some(filter) = pending {
                        self.apply_on_complete = true;
                        self.queue(ui.ctx(), Operation::Filter(filter));
                    } else {
                        *outcome = Outcome::Apply;
                    }
                }
                if button(ui, crate::language::tr("Annulla foto"), true) {
                    *outcome = Outcome::Cancel;
                }
            });
        });
    }

    fn undo(&mut self, ctx: &Context) {
        if self.filter().is_some() || self.crop.is_some() {
            self.clear_filter();
            self.crop = None;
        } else if self.working.as_ref().is_some_and(Editor::can_undo) {
            self.queue(ctx, Operation::Undo);
        }
    }
    fn magnifier(&mut self, ui: &Ui, rect: Rect, outer: Rect, pos: Pos2) {
        let Some(editor) = &self.working else {
            return;
        };
        let [px, py] = self.pixel(rect, pos);
        let x = (px as u32).min(self.pixels[0] - 1);
        let y = (py as u32).min(self.pixels[1] - 1);
        // Use the full-resolution image. On small photos the fitted preview
        // may already exceed 3×, so aim for twice the current scale.
        let scale = rect.width() / self.pixels[0] as f32;
        let side = ((135. / (2. * scale).max(3.)).floor() as u32).max(3) | 1;
        if self
            .lens
            .as_ref()
            .is_none_or(|(last, texture)| *last != [x, y] || texture.size()[0] != side as usize)
        {
            let region = ::image::RgbaImage::from_fn(side, side, |i, j| {
                let sx = (x + i).wrapping_sub(side / 2);
                let sy = (y + j).wrapping_sub(side / 2);
                editor
                    .image()
                    .get_pixel_checked(sx, sy)
                    .copied()
                    .unwrap_or(::image::Rgba([0, 0, 0, 0]))
            });
            let bitmap = bitmap(&region);
            if let Some((point, texture)) = &mut self.lens {
                texture.set(bitmap, TextureOptions::NEAREST);
                *point = [x, y];
            } else {
                self.lens = Some((
                    [x, y],
                    ui.ctx()
                        .load_texture("Lente ritocco foto", bitmap, TextureOptions::NEAREST),
                ));
            }
        }
        let Some((_, texture)) = &self.lens else {
            return;
        };
        let size = 135_f32.min(outer.height() - 8.).min(outer.width() * 0.43);
        if size < 45. {
            return;
        }
        let offset = if pos.x > outer.center().x { -1. } else { 1. } * (size / 2. + 18.);
        let center = outer.shrink(size / 2. + 3.).clamp(pos + vec2(offset, 0.));
        let lens = Rect::from_center_size(center, Vec2::splat(size));
        ui.painter().rect_filled(lens, 0., WHITE);
        let tile = size / 10.;
        for j in 0..10 {
            for i in 0..10 {
                if (i + j) % 2 == 0 {
                    ui.painter().rect_filled(
                        Rect::from_min_size(
                            lens.min + vec2(i as f32, j as f32) * tile,
                            Vec2::splat(tile),
                        ),
                        0.,
                        Color32::from_gray(217),
                    );
                }
            }
        }
        ui.painter().image(
            texture.id(),
            lens,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            WHITE,
        );
        ui.painter()
            .rect_stroke(lens, 0., Stroke::new(2_f32, BLUE), StrokeKind::Inside);
        ui.painter()
            .circle_stroke(center, 4., Stroke::new(2_f32, WHITE));
        ui.painter()
            .circle_stroke(center, 4., Stroke::new(1_f32, BLUE));
    }

    pub(super) fn zoom_preview(&mut self, ratio: f32) {
        self.view.zoom_at(ratio, Vec2::ZERO);
    }

    // Isolated UI capture on the synthetic photo. Large gaps and a second
    // pass over the same segment make any discontinuity easy to spot.
    pub(super) fn capture_zoomed_stroke(&mut self) {
        self.zoom_preview(2.);
        self.tool = Tool::Heal;
        let [w, h] = self.pixels.map(|v| v as f32);
        self.radius = 0.022 * w.min(h);
        self.gesture = Some(Gesture::Stroke(
            [
                (0.32, 0.35),
                (0.32, 0.64),
                (0.47, 0.36),
                (0.47, 0.36),
                (0.53, 0.64),
                (0.67, 0.38),
                (0.53, 0.64),
            ]
            .map(|(x, y)| [w * x, h * y])
            .to_vec(),
            None,
        ));
    }

    fn zoom_controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            let zoom = self.view.zoom;
            let step = 1.25;
            let minus = ui.add_enabled(zoom > 1., Button::new("−").min_size(Vec2::splat(24.)));
            let label = ui.add_sized([48., 22.], Label::new(format!("{:.0}%", zoom * 100.)));
            let plus = ui.add_enabled(
                zoom < PhotoView::MAX,
                Button::new("+").min_size(Vec2::splat(24.)),
            );
            let fit = ui.add_enabled(zoom > 1., Button::new(crate::language::tr("Adatta")));
            #[cfg(test)]
            for (name, r) in [
                (crate::language::tr("Riduci foto"), &minus),
                (crate::language::tr("Ingrandisci foto"), &plus),
                (crate::language::tr("Adatta foto"), &fit),
            ] {
                interaction::record(ui, name, r.rect);
            }
            if minus
                .on_hover_text(crate::language::tr("Riduci anteprima"))
                .clicked()
            {
                self.zoom_preview(1. / step);
            }
            label.on_hover_text(crate::language::tr(
                "Zoom rispetto alla foto intera. Pizzica o usa ⌘/Ctrl e la rotellina.",
            ));
            if plus
                .on_hover_text(crate::language::tr("Ingrandisci anteprima"))
                .clicked()
            {
                self.zoom_preview(step);
            }
            if fit
                .on_hover_text(crate::language::tr("Mostra la foto intera"))
                .clicked()
            {
                self.view = PhotoView::default();
            }
            if zoom != self.view.zoom {
                ui.ctx().request_repaint();
            }
        });
    }

    fn canvas(&mut self, ui: &mut Ui, size: Vec2) {
        let (outer, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter()
            .rect_filled(outer, 9., Color32::from_rgb(223, 227, 233));
        let available = outer.shrink(14.);
        let displayed = if self.comparing {
            self.working
                .as_ref()
                .map(Editor::original_pixels)
                .unwrap_or(self.pixels)
        } else {
            self.pixels
        };
        let pixels = vec2(displayed[0] as f32, displayed[1] as f32).max(Vec2::splat(1.));
        let fit = (available.width() / pixels.x).min(available.height() / pixels.y);
        let navigating = !self.comparing && self.view.navigate(ui.ctx(), available);
        if navigating {
            self.gesture = None;
            self.corner_drag = None;
        }
        let rect = if self.comparing && displayed != self.pixels {
            Rect::from_center_size(available.center(), pixels * fit)
        } else {
            self.view.image_rect(available, pixels * fit)
        };
        let scale = fit * self.view.zoom;
        let visible = rect.intersect(available);
        let mut clipped = ui.new_child(UiBuilder::new().max_rect(outer));
        let ui = &mut clipped;
        ui.shrink_clip_rect(if self.view.zoom > 1. {
            available
        } else {
            outer
        });
        let response = ui.interact(visible, Id::new("foto-canvas"), Sense::click_and_drag());
        #[cfg(test)]
        interaction::record(ui, "Anteprima foto", visible);
        let tile = 14.;
        let columns = (visible.width() / tile).ceil() as i32;
        let rows = (visible.height() / tile).ceil() as i32;
        for y in 0..rows {
            for x in 0..columns {
                let cell = Rect::from_min_size(
                    visible.min + vec2(x as f32, y as f32) * tile,
                    vec2(tile, tile),
                )
                .intersect(visible);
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
        let points = self.panel == Panel::Level && self.perspective && !self.show_correction;
        let requested = if points || self.busy() {
            None
        } else {
            self.filter()
        };
        if let Some(error) = self.preview.show(ui.ctx(), self.generation, requested) {
            self.error = Some(error);
        }
        let texture = if self.comparing {
            self.original.as_ref()
        } else if requested.is_some() && self.preview.failed.is_none() {
            self.preview
                .rendered
                .as_ref()
                .map(|(_, tex)| tex)
                .or(self.texture.as_ref())
        } else {
            self.texture.as_ref()
        };
        let detailed = self.view.zoom > 1.
            && (self.comparing || requested.is_none())
            && self.working.as_ref().is_some_and(|editor| {
                let source = if self.comparing {
                    editor.original_image()
                } else {
                    editor.image()
                };
                self.detail
                    .paint(ui, (self.generation, self.comparing), source, rect, visible)
            });
        if let Some(texture) = texture.filter(|_| !detailed) {
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                WHITE,
            );
        }
        if self.comparing {
            return;
        }
        if !self.busy() && self.panel != Panel::Retouch {
            if points && navigating {
                self.paint_corners(ui, rect);
            } else if points {
                self.corners_overlay(ui, rect);
            } else if self.panel == Panel::Level && !self.perspective {
                for step in 1..4 {
                    let y = rect.top() + rect.height() * step as f32 / 4.;
                    ui.painter().line_segment(
                        [pos2(rect.left(), y), pos2(rect.right(), y)],
                        Stroke::new(1_f32, Color32::from_rgba_unmultiplied(20, 120, 255, 140)),
                    );
                }
            }
            if self.preview.pending.is_some() {
                ui.painter().text(
                    outer.left_bottom() + vec2(8., -5.),
                    Align2::LEFT_BOTTOM,
                    crate::language::tr("Anteprima…"),
                    FontId::proportional(12.),
                    INK,
                );
            }
            return;
        }
        if !navigating {
            self.input(ui.ctx(), rect, available);
        }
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
        let brush_painter = ui.painter().with_clip_rect(visible);
        if let Some(source) = self.clone_source.filter(|_| self.tool == Tool::Clone) {
            let origin = match (&self.gesture, self.offset, response.hover_pos()) {
                (Some(Gesture::Stroke(points, _)), _, _) if !points.is_empty() => {
                    let first = points[0];
                    let last = points[points.len() - 1];
                    let offset = self
                        .offset
                        .unwrap_or([source[0] - first[0], source[1] - first[1]]);
                    [last[0] + offset[0], last[1] + offset[1]]
                }
                (_, Some(offset), Some(at)) if !self.choosing_source => {
                    let point = self.pixel(rect, at);
                    [point[0] + offset[0], point[1] + offset[1]]
                }
                _ => source,
            };
            let anchor = to_screen(origin);
            if rect.contains(anchor) {
                brush_painter.circle_stroke(anchor, 7., Stroke::new(2.0_f32, BLUE));
                brush_painter.line_segment(
                    [anchor - vec2(4., 0.), anchor + vec2(4., 0.)],
                    Stroke::new(1.0_f32, BLUE),
                );
                brush_painter.line_segment(
                    [anchor - vec2(0., 4.), anchor + vec2(0., 4.)],
                    Stroke::new(1.0_f32, BLUE),
                );
            }
        }
        if let Some(Gesture::Stroke(points, preview)) = &mut self.gesture {
            // Bound the temporary texture by screen resolution, even on an
            // 80 MP original. Drop it with the gesture on release or cancel.
            let density = ui
                .ctx()
                .pixels_per_point()
                .min(2048. / visible.size().max_elem());
            let size =
                [visible.width(), visible.height()].map(|x| ((x * density).ceil() as usize).max(1));
            let origin = (visible.min - rect.min) * density;
            let factor = scale * density;
            let radius = (self.radius * factor).max(0.75);
            if preview.as_ref().is_none_or(|v| {
                v.texture.size() != size || v.radius != radius || v.origin != origin
            }) {
                *preview = Some(Box::new(BrushPreview::new(ui.ctx(), size, radius, origin)));
            }
            let overlay = preview.as_mut().unwrap();
            if let Err(error) = overlay.extend(points, factor) {
                self.error = Some(error.to_string());
                self.gesture = None;
            } else {
                let alpha = (self.opacity * 85.).round() as u8;
                brush_painter.image(
                    overlay.texture.id(),
                    visible,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::from_rgba_unmultiplied(35, 122, 224, alpha),
                );
            }
        }
        if !navigating && response.hovered() && self.tool != Tool::Crop {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if let Some(position) = response.hover_pos() {
                brush_painter.circle_stroke(
                    position,
                    if self.tool == Tool::ColorErase {
                        5.
                    } else {
                        (self.radius * scale).max(2.)
                    },
                    Stroke::new(1.0_f32, BLUE),
                );
                if self.magnify && !self.busy() {
                    self.magnifier(ui, rect, outer, position);
                }
            }
        }
        if self.busy() {
            ui.painter()
                .rect_filled(outer, 9., Color32::from_white_alpha(120));
            ui.painter().text(
                outer.center(),
                Align2::CENTER_CENTER,
                crate::language::tr("Elaborazione…"),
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
            return Err(crate::language::tr(
                "Completa la modifica aperta prima di aprire l’editor foto.",
            )
            .into());
        }
        if let Some(panel) = &self.ui.graphic {
            let g = self.graphic(panel.index)?;
            let target = Target {
                document: self.current().id,
                revision: self.current().revision,
                page: self.current().page,
                object: panel.index,
                graphic: true,
            };
            let image =
                self.engine
                    .graphic_image(self.current().history.current(), target.page, g)?;
            self.pause_update_installation();
            self.ui.photo_editor = Some(PhotoEditor::open(ctx, target, None, false, image));
            self.status =
                crate::language::tr("Il ritocco riguarda solo l’elemento selezionato.").into();
            return Ok(());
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
                return Err(crate::language::tr(
                    "Applica o ripristina le misure nel pannello prima di aprire l’editor foto.",
                )
                .into());
            }
        }
        let selection = self
            .selected
            .as_ref()
            .filter(|s| s.count() == 1)
            .ok_or(crate::language::tr("Seleziona una sola immagine."))?
            .clone();
        let object = selection.indices()[0];
        let image = self.engine.photo_image(&selection)?;
        let target = Target {
            document: self.current().id,
            revision: self.current().revision,
            page: self.current().page,
            object,
            graphic: false,
        };
        let locked = self
            .ui
            .image_edit
            .as_ref()
            .is_some_and(|state| state.object == object && state.locked);
        self.pause_update_installation();
        self.ui.photo_editor = Some(PhotoEditor::open(
            ctx,
            target,
            Some(selection),
            locked,
            image,
        ));
        self.status = crate::language::tr(
            "Editor foto aperto: Applica conferma la copia, Annulla conserva il PDF.",
        )
        .into();
        Ok(())
    }

    fn apply_photo_editor(&mut self, ctx: &Context, state: &PhotoEditor) -> Result<()> {
        if !state.target.matches(self) {
            return Err(crate::language::tr(
                "Il documento è cambiato: questa copia non può sostituire l’immagine.",
            )
            .into());
        }
        let editor = state.working.as_ref().ok_or(crate::language::tr(
            "Attendi l’elaborazione prima di applicare.",
        ))?;
        if !editor.changed() {
            return Ok(());
        }
        if state.target.graphic {
            return self.update_graphic(ctx, state.target.object, GraphicEdit::Photo(editor));
        }
        let locked = self
            .ui
            .image_edit
            .as_ref()
            .is_some_and(|e| e.object == state.target.object && e.locked);
        if locked && editor.geometry_changed() {
            return Err(crate::language::tr("Dimensioni bloccate: annulla l’editor e sblocca il pannello per ritagliare o ruotare.").into());
        }
        let data = self.current().history.current().clone();
        let next = self.engine.replace_photo(
            &data,
            state
                .selection
                .as_ref()
                .ok_or(crate::language::tr("Immagine non selezionata."))?,
            editor,
        )?;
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
            crate::language::tr("Foto modificata. Annulla ripristina la foto precedente."),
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
            self.status = crate::language::tr(
                "Editor foto chiuso: destinazione cambiata, nessuna modifica applicata.",
            )
            .into();
            return;
        }
        state.poll(ctx);
        match action.take() {
            Some(Action::Undo) if !state.busy() => state.undo(ctx),
            Some(Action::Redo)
                if !state.busy()
                    && state.filter().is_none()
                    && state.working.as_ref().is_some_and(Editor::can_redo) =>
            {
                state.queue(ctx, Operation::Redo)
            }
            _ => {}
        }
        let mut outcome = Outcome::Keep;
        if !state.busy() && std::mem::take(&mut state.apply_on_complete) && state.error.is_none() {
            outcome = Outcome::Apply;
        }
        ctx.input_mut(|input| {
            if input.consume_key(Modifiers::NONE, Key::Escape) {
                outcome = Outcome::Cancel;
            }
            let redo = input.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                || input.consume_key(Modifiers::COMMAND, Key::Y);
            if redo
                && !state.busy()
                && state.filter().is_none()
                && state.working.as_ref().is_some_and(Editor::can_redo)
            {
                state.queue(ctx, Operation::Redo);
            } else if !redo && input.consume_key(Modifiers::COMMAND, Key::Z) && !state.busy() {
                state.undo(ctx);
            }
        });
        let available = ctx.content_rect().size();
        let width = (available.x - 48.).clamp(660., 1220.);
        let height = (available.y - 64.).clamp(450., 860.);
        let mut sheet = lens::Sheet::new(
            ctx,
            preferences::frame(ctx, Frame::window(&ctx.style())).inner_margin(16.),
        );
        let modal = Modal::new(Id::new("editor-fotografia"))
            .frame(sheet.frame)
            .show(ctx, |ui| {
                sheet.begin(ui);
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::language::tr("Editor foto")).size(14.).strong());
                    ui.label(if crate::language::english() { format!("{} × {} pixels", state.pixels[0], state.pixels[1]) } else { format!("{} × {} pixel", state.pixels[0], state.pixels[1]) });
                    state.zoom_controls(ui);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, crate::language::tr("Chiudi editor foto"), true) { outcome = Outcome::Cancel; }
                        let r=ui.add_enabled(state.original.is_some() && !state.busy(),Button::new(crate::language::tr("Prima / dopo")));
                        #[cfg(test)] interaction::record(ui,"Prima / dopo",r.rect);
                        state.comparing=r.is_pointer_button_down_on();
                        r.on_hover_text(crate::language::tr("Tieni premuto per mostrare la foto originale."));
                    });
                });
                if let Some(error)=&state.error {
                    ui.label(RichText::new(crate::language::tr(error)).color(appearance::ui_color(ui.ctx(),RED)));
                } else if state.comparing {
                    ui.label(RichText::new(crate::language::tr("Foto originale. Rilascia per tornare alla modifica.")).color(appearance::ui_color(ui.ctx(),BLUE)));
                } else if state.filter().is_some() {
                    ui.label(crate::language::tr("Anteprima. Conferma per continuare il ritocco o scegli Applica foto per aggiornare il PDF."));
                } else if state.view.zoom > 1. {
                    ui.label(crate::language::tr("Per spostarti nella foto, scorri con due dita o trascina tenendo premuta la barra spaziatrice."));
                } else {
                    ui.label(crate::language::tr("Le modifiche restano in questa copia fino ad Applica foto."));
                }
                ui.separator();
                ui.horizontal_top(|ui| {
                    state.canvas(ui,vec2(width-248.,height-146.));
                    ui.allocate_ui_with_layout(vec2(232.,height-146.),Layout::top_down(Align::Min),|ui|{
                        state.sidebar(ui);
                    });
                });
                ui.separator();
                state.footer(ui,&mut outcome);
            });
        sheet.finish(modal.response.rect);
        appearance::record_region(ctx, modal.response.rect, 12., glass::Role::Floating);
        match outcome {
            Outcome::Cancel => {
                self.status =
                    crate::language::tr("Editor foto annullato. Il PDF è conservato.").into();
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
            && self.ui.update_error.as_ref().is_some_and(|message| {
                message.contains("editor foto") || message.contains("photo edits")
            })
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
    fn preview_zoom_is_bounded_and_stays_over_the_viewport() {
        let frame = Rect::from_min_size(pos2(40., 20.), vec2(600., 500.));
        let mut view = PhotoView::default();
        let fitted = vec2(600., 300.);
        let initial = view.image_rect(frame, fitted);
        let anchor = frame.center() + vec2(90., 12.);
        let normalized = (anchor - initial.min) / initial.size();
        view.zoom_at(2., anchor - frame.center());
        let zoomed = view.image_rect(frame, fitted);
        assert!(anchor.distance(zoomed.min + normalized * zoomed.size()) < 0.001);
        view.zoom_at(100., Vec2::ZERO);
        view.pan = vec2(100_000., -100_000.);
        assert!(view.image_rect(frame, fitted).contains_rect(frame));
        assert_eq!(view.zoom, PhotoView::MAX);
        view.zoom_at(f32::NAN, Vec2::ZERO);
        assert_eq!(view.zoom, PhotoView::MAX);
        view.zoom_at(0.001, Vec2::ZERO);
        assert_eq!(view.image_rect(frame, fitted), initial);
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_pinch_pan_and_brush_stay_local_and_target_source_pixels() -> Result<()> {
        let mut pilot = Pilot::new()?;
        pilot.ctx.options_mut(|options| {
            options.zoom_with_keyboard = false;
            options.input_options.zoom_modifier = Modifiers::COMMAND | Modifiers::CTRL;
        });
        pilot.click("Apri editor foto");
        pilot.ready();
        let pdf = pilot.studio.current().history.current().clone();
        let pdf_zoom = pilot.studio.document_zoom();
        let area = pilot.canvas();
        let at = area.min + area.size() * vec2(0.6, 0.5);
        let photo = pilot.studio.ui.photo_editor.as_mut().unwrap();
        photo.tool = Tool::Erase;
        photo.radius = 2.;
        pilot.frame(vec![Event::PointerMoved(at), Event::Zoom(2.)]);
        let wheel = |modifiers, delta| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            modifiers,
            delta,
        };
        for modifier in [Modifiers::MAC_CMD, Modifiers::CTRL] {
            let before = pilot.studio.ui.photo_editor.as_ref().unwrap().view.zoom;
            pilot.frame(vec![wheel(modifier, vec2(0., 4.))]);
            assert!(pilot.studio.ui.photo_editor.as_ref().unwrap().view.zoom > before);
        }
        let shift = vec2(2., -4.);
        pilot.frame(vec![wheel(Modifiers::NONE, shift)]);
        let space = |pressed| Event::Key {
            key: Key::Space,
            physical_key: Some(Key::Space),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        pilot.frame(vec![space(true)]);
        let pan = vec2(68., -10.);
        pilot.drag(at, at + pan);
        pilot.frame(vec![space(false)]);
        let photo = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(!photo.working.as_ref().unwrap().changed() && !photo.busy());
        let target = at + pan + shift;
        let press = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        pilot.frame(vec![Event::PointerMoved(target), press(target, true)]);
        let photo = pilot.studio.ui.photo_editor.as_ref().unwrap();
        let Some(Gesture::Stroke(path, Some(mask))) = &photo.gesture else {
            panic!("Anteprima assente")
        };
        assert!((path[0][0] - 96.).abs() < 0.01 && (path[0][1] - 40.).abs() < 0.01);
        let in_mask = target - pilot.canvas().min;
        assert_eq!(
            mask.mask.get_pixel(in_mask.x as u32, in_mask.y as u32)[0],
            255
        );
        pilot.frame(vec![press(target, false)]);
        pilot.ready();
        let image = pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .working
            .as_ref()
            .unwrap()
            .image();
        assert_eq!(image.get_pixel(96, 40)[3], 0);
        assert_eq!(image.get_pixel(80, 40)[3], 255);
        pilot.click("Riduci foto");
        pilot.click("Adatta foto");
        assert_eq!(area, pilot.canvas());
        pilot.click("Ingrandisci foto");
        assert_eq!(
            pilot.studio.ui.photo_editor.as_ref().unwrap().view.zoom,
            1.25
        );
        assert_eq!(pilot.studio.document_zoom(), pdf_zoom);
        assert!(Arc::ptr_eq(&pdf, pilot.studio.current().history.current()));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn magnified_tools_ignore_sidebar_and_stop_on_leaving_the_viewport() -> Result<()> {
        let mut pilot = Pilot::new()?;
        pilot.click("Apri editor foto");
        pilot.ready();
        let photo = pilot.studio.ui.photo_editor.as_mut().unwrap();
        photo.zoom_preview(4.);
        photo.radius = 1.;
        photo.tool = Tool::Erase;
        pilot.frame(vec![]);
        let area = pilot.canvas();
        let beyond = area.right_center() + vec2(120., 0.);
        pilot.drag(area.right_center() - vec2(8., 0.), beyond);
        pilot.ready();
        let photo = pilot.studio.ui.photo_editor.as_ref().unwrap();
        let image = photo.working.as_ref().unwrap().image();
        assert!(image.get_pixel(99, 40)[3] < 255);
        assert_eq!(image.get_pixel(104, 40)[3], 255);
        pilot.click("Ritaglia");
        let photo = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(photo.tool == Tool::Crop && !photo.busy());
        pilot.drag(area.center(), area.center() + vec2(100., 100.));
        let photo = pilot.studio.ui.photo_editor.as_ref().unwrap();
        let region = photo.crop_pixels().unwrap();
        assert_eq!(&region[0..2], &[80, 40]);
        assert_eq!(&region[2..], &[5, 5]);
        pilot.click("Adatta foto");
        assert_eq!(
            pilot.studio.ui.photo_editor.as_ref().unwrap().crop_pixels(),
            Some(region)
        );
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn brush_preview_matches_one_stroke_without_erasing_the_edge_outside_the_photo() -> Result<()> {
        let mut pilot = Pilot::new()?;
        pilot.click("Apri editor foto");
        pilot.ready();
        let area = pilot.canvas();
        let at = |x: f32, y: f32| area.min + vec2(x / 160., y / 80.) * area.size();
        let state = pilot.studio.ui.photo_editor.as_mut().unwrap();
        state.tool = Tool::Erase;
        state.radius = 5.;
        state.opacity = 0.5;
        let original = state.working.as_ref().unwrap().image().clone();
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let start = at(10., 1.);
        pilot.frame(vec![
            Event::PointerMoved(start),
            button(start, true),
            Event::PointerMoved(at(120., 1.)),
        ]);
        let outside = at(170., 64.);
        pilot.frame(vec![
            Event::PointerMoved(start),
            Event::PointerMoved(at(170., 1.)),
            Event::PointerMoved(outside),
        ]);
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        let Some(Gesture::Stroke(_, Some(preview))) = &state.gesture else {
            panic!("Anteprima mancante")
        };
        let (w, h) = preview.mask.dimensions();
        assert!((w / 10..w - 2).all(|x| preview.mask.get_pixel(x, h / 80)[0] == 255));
        assert_eq!(preview.mask.get_pixel(w - 1, h / 2)[0], 0);
        assert_eq!(state.working.as_ref().unwrap().image(), &original);
        let end = at(120., 64.);
        pilot.frame(vec![Event::PointerMoved(end), button(end, false)]);
        pilot.ready();
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.gesture.is_none());
        let edited = state.working.as_ref().unwrap().image();
        assert!((10..159).all(|x| (126..=129).contains(&edited.get_pixel(x, 1)[3])));
        assert_eq!(edited.get_pixel(159, 40), original.get_pixel(159, 40));
        assert!((126..=129).contains(&edited.get_pixel(125, 64)[3]));
        pilot.key(Key::Z, Modifiers::COMMAND);
        pilot.ready();
        assert_eq!(
            pilot
                .studio
                .ui
                .photo_editor
                .as_ref()
                .unwrap()
                .working
                .as_ref()
                .unwrap()
                .image(),
            &original
        );
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn uniform_background_is_previewed_locally_and_cancelled_without_pdf_changes() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let image = DynamicImage::ImageRgba8(::image::RgbaImage::from_fn(160, 80, |x, y| {
            if (30..130).contains(&x) && (20..60).contains(&y) {
                ::image::Rgba([0, 70, 120, 255])
            } else {
                ::image::Rgba([255; 4])
            }
        }));
        pilot.studio.insert_image(
            &pilot.ctx,
            &image,
            studio_pdf::image_layout::ImageInfo::from_image(&image),
        )?;
        let original = pilot.studio.current().history.current().clone();
        pilot.frame(vec![]);
        pilot.frame(vec![]);
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Sfondo uniforme");
        pilot.ready();
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.error.is_none(), "{:?}", state.error);
        let photo = state.working.as_ref().unwrap().image();
        assert_eq!(photo.get_pixel(0, 0)[3], 0);
        assert_eq!(photo.get_pixel(80, 40).0, [0, 70, 120, 255]);
        pilot.key(Key::Z, Modifiers::COMMAND);
        pilot.ready();
        assert_eq!(
            pilot
                .studio
                .ui
                .photo_editor
                .as_ref()
                .unwrap()
                .working
                .as_ref()
                .unwrap()
                .image(),
            &image.to_rgba8()
        );
        pilot.click("Annulla foto");
        assert!(pilot.studio.ui.photo_editor.is_none());
        assert!(Arc::ptr_eq(
            &original,
            pilot.studio.current().history.current()
        ));
        Ok(())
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

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_adjustments_preview_restore_and_commit_exactly_one_pdf_change() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let initial = pilot.studio.current().history.current().clone();
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Regola");
        for _ in 0..3 {
            pilot.frame(vec![]);
        }
        assert!(pilot.studio.ui.photo_editor.as_ref().unwrap().panel == Panel::Adjust);
        pilot.click("Luminosità");
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.values.brightness > 0.);
        assert!(!state.working.as_ref().unwrap().changed());
        assert!(Arc::ptr_eq(
            &initial,
            pilot.studio.current().history.current()
        ));
        pilot.click("Conferma regolazioni");
        pilot.ready();
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.working.as_ref().unwrap().changed());
        assert_eq!(state.values, Adjustments::default());
        let before = appearance::layout(&pilot.ctx)
            .into_iter()
            .find(|(n, _)| n == "Prima / dopo")
            .unwrap()
            .1
            .center();
        for pressed in [true, false] {
            pilot.frame(vec![
                Event::PointerMoved(before),
                Event::PointerButton {
                    pressed,
                    pos: before,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
            assert_eq!(
                pilot.studio.ui.photo_editor.as_ref().unwrap().comparing,
                pressed
            );
        }
        pilot.click("Ripristina originale");
        pilot.ready();
        assert!(!pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .working
            .as_ref()
            .unwrap()
            .changed());
        pilot.click("Annulla ritocco");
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
        pilot.click("Applica foto");
        assert!(
            pilot.studio.ui.photo_editor.is_none(),
            "{}",
            pilot.studio.status
        );
        assert!(!Arc::ptr_eq(
            &initial,
            pilot.studio.current().history.current()
        ));
        pilot.studio.action(&pilot.ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(
            &initial,
            pilot.studio.current().history.current()
        ));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_perspective_respects_corner_drag_and_preserves_original_until_apply() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let initial = pilot.studio.current().history.current().clone();
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Geometria");
        for _ in 0..3 {
            pilot.frame(vec![]);
        }
        pilot.click("Prospettiva");
        let rect = pilot.canvas();
        pilot.drag(rect.min, rect.min + rect.size() * 0.1);
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.corners[0].iter().all(|v| (*v - 0.1).abs() < 0.001));
        pilot.click("Anteprima correzione");
        assert!(
            pilot
                .studio
                .ui
                .photo_editor
                .as_ref()
                .unwrap()
                .show_correction
        );
        pilot.click("Conferma regolazioni");
        pilot.ready();
        let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
        assert!(state.working.as_ref().unwrap().changed());
        assert_eq!(state.pixels, [160, 80]);
        assert_eq!(state.corners, FRAME);
        pilot.click("Annulla foto");
        assert!(Arc::ptr_eq(
            &initial,
            pilot.studio.current().history.current()
        ));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_controls_fit_on_compact_window_and_pending_opacity_applies_once() -> Result<()> {
        let mut pilot = Pilot::new()?;
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.size = vec2(850., 600.);
        for _ in 0..4 {
            pilot.frame(vec![]);
        }
        pilot.click("Rimuovi oggetto");
        assert!(pilot.studio.ui.photo_editor.as_ref().unwrap().tool == Tool::Heal);
        pilot.click("Regola");
        for _ in 0..3 {
            pilot.frame(vec![]);
        }
        for label in [
            "Regola",
            "Geometria",
            "Strumenti",
            "Prima / dopo",
            "Ripristina originale",
            "Ingrandisci foto",
            "Riduci foto",
            "Adatta foto",
            "Applica foto",
            "Annulla foto",
            "Anteprima foto",
            "Luminosità",
        ] {
            let rect = appearance::layout(&pilot.ctx)
                .into_iter()
                .find(|(n, _)| n == label)
                .unwrap()
                .1;
            assert!(
                pilot.ctx.content_rect().contains_rect(rect),
                "{label} oltre il pannello {rect:?}"
            );
        }
        pilot
            .studio
            .ui
            .photo_editor
            .as_mut()
            .unwrap()
            .values
            .opacity = 60.;
        pilot.frame(vec![]);
        pilot.click("Applica foto");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while let Some(state) = pilot.studio.ui.photo_editor.as_ref() {
            assert!(state.error.is_none(), "{:?}", state.error);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
            pilot.frame(vec![]);
        }
        let photo = pilot
            .studio
            .engine
            .photo_image(pilot.studio.selected.as_ref().unwrap())?;
        assert_eq!(photo.get_pixel(4, 4)[3], 153);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn scan_and_color_selection_work_in_the_modal_without_intermediate_pdf_writes() -> Result<()> {
        let mut pilot = Pilot::new()?;
        let before = pilot.studio.current().history.current().clone();
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Sfondo per colore");
        pilot.studio.ui.photo_editor.as_mut().unwrap().magnify = true;
        pilot.frame(vec![]);
        pilot.click("Anteprima foto");
        pilot.ready();
        let working = pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .working
            .as_ref()
            .unwrap();
        assert_eq!(working.image().get_pixel(80, 40)[3], 0);
        assert_eq!(working.image().get_pixel(1, 1)[3], 255);
        pilot.key(Key::Z, Modifiers::COMMAND);
        pilot.ready();
        pilot.click("Regola");
        pilot.frame(vec![]);
        pilot.click("Ottimizza scansione…");
        pilot.frame(vec![]);
        pilot.click("Bianco e nero");
        pilot.frame(vec![]);
        pilot.click("Conferma regolazioni");
        pilot.ready();
        assert!(Arc::ptr_eq(
            &before,
            pilot.studio.current().history.current()
        ));
        let working = pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .working
            .as_ref()
            .unwrap();
        assert!(working
            .image()
            .pixels()
            .all(|p| p[0] == p[1] && p[1] == p[2] && (p[0] == 0 || p[0] == 255)));
        pilot.click("Applica foto");
        assert!(!Arc::ptr_eq(
            &before,
            pilot.studio.current().history.current()
        ));
        pilot.studio.action(&pilot.ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(
            &before,
            pilot.studio.current().history.current()
        ));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn aligned_clone_tracks_multiple_strokes_and_loupe_uses_original_pixels() -> Result<()> {
        let mut pilot = Pilot::new()?;
        pilot.click("Apri editor foto");
        pilot.ready();
        pilot.click("Clona una zona");
        let preview = pilot.canvas();
        let location =
            |x: f32, y: f32| preview.min + vec2((x + 0.5) / 160., (y + 0.5) / 80.) * preview.size();
        let state = pilot.studio.ui.photo_editor.as_mut().unwrap();
        state.aligned = true;
        state.magnify = true;
        state.radius = 3.;
        let original = state.working.as_ref().unwrap().image().clone();
        let source = location(20., 20.);
        pilot.frame(vec![Event::PointerMoved(source)]);
        assert!(pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .lens
            .is_some());
        pilot.drag(source, source);
        for x in [90u32, 120] {
            let at = location(x as f32, 40.);
            pilot.drag(at, at);
            pilot.ready();
            let state = pilot.studio.ui.photo_editor.as_ref().unwrap();
            let image = state.working.as_ref().unwrap().image();
            assert_eq!(image.get_pixel(x, 40), original.get_pixel(x - 70, 20));
        }
        pilot.key(Key::Z, Modifiers::COMMAND);
        pilot.ready();
        assert!(pilot
            .studio
            .ui
            .photo_editor
            .as_ref()
            .unwrap()
            .offset
            .is_none());
        Ok(())
    }

    #[test]
    fn photo_preview_keeps_aspect_ratio_and_drops_stale_worker_result() {
        let img = ::image::RgbaImage::new(700, 300);
        let thumb = scaled(&img, 350);
        assert_eq!(thumb.dimensions(), (350, 150));
        let ctx = Context::default();
        let (sender, receiver) = mpsc::channel();
        let mut pending = Preview {
            pending: Some(receiver),
            ..Default::default()
        };
        let filter = Filter::Adjust(Adjustments::default());
        sender
            .send(Sample {
                generation: 0,
                filter,
                result: Ok(bitmap(&thumb)),
            })
            .unwrap();
        assert!(pending.show(&ctx, 1, Some(filter)).is_none());
        assert!(pending.rendered.is_none());
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn photo_pipeline_roundtrip_retains_geometry_text_and_unselected_objects() -> Result<()> {
        use pdfium_render::prelude::*;
        use studio_pdf::photo::{level_frame, Adjustments, Edge};
        let engine = Engine::load(&library()?)?;
        let source = ::image::RgbaImage::from_fn(160, 84, |x, y| {
            if (60..=66).contains(&x) && (42..=48).contains(&y) {
                ::image::Rgba([255, 0, 0, 255])
            } else {
                ::image::Rgba([x as u8, y as u8, 134, 255])
            }
        });
        let image = DynamicImage::ImageRgba8(source);
        let first = engine.add_image(&engine.blank()?, 0, [24., 160., 184., 244.], &image)?;
        let second = engine.add_image(&first, 0, [280., 300., 360., 342.], &image)?;
        let pdf = engine.insert_text(
            &second,
            0,
            [44., 44.],
            "Scheda di prova",
            TextStylePdf::default(),
        )?;
        let selected = engine.select_item(&pdf, 0, 0)?;
        let other = engine.photo_image(&engine.select_item(&pdf, 0, 1)?)?;
        let mut editor = Editor::new(engine.photo_image(&selected)?)?;
        editor.heal_stroke(&[[60.5, 45.5], [66.5, 45.5]], 9., 1.)?;
        assert_eq!(editor.image().get_pixel(62, 44)[2], 134);
        editor.erase_stroke(&[[18.5, 24.5]], 6., 1.)?;
        editor.refine(Edge::Soften);
        editor.rectify(level_frame(editor.pixels(), 2.)?)?;
        editor.adjust(Adjustments {
            brightness: 2.,
            contrast: 4.,
            saturation: -20.,
            exposure: 0.2,
            denoise: 20.,
            sharpness: 13.,
            opacity: 80.,
        })?;
        let result = engine.replace_photo(&pdf, &selected, &editor)?;
        let changed = engine.photo_image(&engine.select_item(&result, 0, 0)?)?;
        let untouched = engine.photo_image(&engine.select_item(&result, 0, 1)?)?;
        assert_eq!(untouched, other);
        assert_eq!(changed.dimensions(), (160, 84));
        assert_eq!(changed.get_pixel(62, 44)[3], 204);
        let reader = Pdfium::default();
        let reread = reader.load_pdf_from_byte_slice(&result, None)?;
        let page = reread.pages().get(0)?;
        assert_eq!(page.objects().len(), 3);
        assert_eq!(
            page.objects().get(2)?.as_text_object().unwrap().text(),
            "Scheda di prova"
        );
        let m = page.objects().get(0)?.matrix()?;
        assert_eq!(
            [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()],
            [160., 0., 0., 84., 24., 160.]
        );
        Ok(())
    }
}
