//! Firma grafica. I tratti e la foto sono bozze del dialogo fino alla conferma.
use super::*;
use ::image::{DynamicImage, ImageFormat, RgbaImage};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use studio_pdf::esign::{Profile, Store};

static SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Options {
    paper: bool,
    trim: bool,
    tint: bool,
    turns: u8,
}

pub(super) struct State {
    pub session: u64,
    pub notice: String,
    source: Option<DynamicImage>,
    options: Options,
    redo: Vec<Vec<[f32; 2]>>,
    drawing: bool,
    forget: bool,
    saved: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            session: SESSION.fetch_add(1, Ordering::Relaxed),
            notice: String::new(),
            source: None,
            options: Options::default(),
            redo: Vec::new(),
            drawing: false,
            forget: false,
            saved: false,
        }
    }
}
impl State {
    fn invalidate(&mut self) {
        self.session = SESSION.fetch_add(1, Ordering::Relaxed);
        self.notice.clear();
        self.drawing = false;
        self.forget = false;
    }
}

pub(super) fn restore(d: &mut Dialog, ctx: &Context) -> Result<()> {
    let p = &d.extra.store.profile;
    d.extra.signature.saved = !p.name.is_empty() || !p.image.is_empty() || !p.strokes.is_empty();
    if p.mode == 2 && !p.image.is_empty() {
        d.extra.preview = Some(workflows::signature_texture(ctx, &p.image)?);
    }
    Ok(())
}

pub(super) fn save(d: &Dialog, directory: &Path) -> Result<()> {
    let mut store = d.extra.store.clone();
    let p = &mut store.profile;
    if p.mode != 0 && p.name.trim().is_empty() {
        return Err(
            crate::language::tr("Indica il nome per conservare la firma su questo Mac.").into(),
        );
    }
    p.validate()?;
    // Non archiviare una foto provvisoria o tratti scartati cambiando metodo.
    if p.mode != 2 {
        p.image.clear();
    }
    if p.mode != 1 {
        p.strokes.clear();
        p.aspect = 0.;
        p.pen_width = 0.;
    }
    store.save(directory)
}

fn source_for_preview(image: DynamicImage) -> Result<DynamicImage> {
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 80_000_000 {
        return Err(crate::language::tr("Dimensioni della firma non supportate.").into());
    }
    Ok(if w.max(h) > 1800 {
        image.thumbnail(1800, 1800)
    } else {
        image
    })
}

// Stima il bianco della carta dal bordo, scartando i tratti che lo attraversano.
// Si lavora sulla copia in memoria, così ogni modifica parte dagli stessi pixel.
fn paper_tone(img: &RgbaImage) -> u8 {
    let (w, h) = img.dimensions();
    let mut values = Vec::new();
    for x in 0..w {
        for y in [0, h - 1] {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            if a > 128 {
                values.push(r.min(g).min(b));
            }
        }
    }
    for y in 0..h {
        for x in [0, w - 1] {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            if a > 128 {
                values.push(r.min(g).min(b));
            }
        }
    }
    if values.is_empty() {
        return 255;
    }
    let i = values.len() / 2;
    (*values.select_nth_unstable(i).1).clamp(155, 255)
}

fn processed(source: &DynamicImage, options: Options, color: [u8; 3]) -> Result<DynamicImage> {
    let mut img = source.to_rgba8();
    let (w, h) = img.dimensions();
    let paper = if options.paper {
        paper_tone(&img).saturating_sub(12)
    } else {
        255
    };
    let (mut l, mut b, mut r, mut t) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let [red, green, blue, a] = p.0;
        if options.paper {
            let ink = red.min(green).min(blue);
            let coverage = (paper.saturating_sub(ink) as f32 / (paper - 32) as f32).min(1.);
            p.0[3] = (a as f32 * coverage).round() as u8;
            // Rimuovi la componente di carta dai bordi antialias.
            if coverage > 0. && coverage < 1. {
                for c in &mut p.0[..3] {
                    *c = (((*c as f32) - 255. * (1. - coverage)) / coverage).round() as u8;
                }
            }
        }
        if options.tint {
            p.0[..3].copy_from_slice(&color);
        }
        if p.0[3] > 8 {
            l = l.min(x);
            b = b.min(y);
            r = r.max(x + 1);
            t = t.max(y + 1);
        }
    }
    if r <= l || t <= b {
        return Err(crate::language::tr(
            "Nessun tratto visibile. Prova con più contrasto o conserva lo sfondo.",
        )
        .into());
    }
    let mut result = DynamicImage::ImageRgba8(img);
    if options.trim {
        let margin = ((r - l).max(t - b) / 60).max(2);
        let x = l.saturating_sub(margin);
        let y = b.saturating_sub(margin);
        result = result.crop_imm(x, y, (r + margin).min(w) - x, (t + margin).min(h) - y);
    }
    Ok(match options.turns % 4 {
        1 => result.rotate90(),
        2 => result.rotate180(),
        3 => result.rotate270(),
        _ => result,
    })
}

fn encode(mut image: DynamicImage) -> Result<Vec<u8>> {
    loop {
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png)?;
        if bytes.get_ref().len() <= 4 * 1024 * 1024 {
            return Ok(bytes.into_inner());
        }
        let side = image.width().max(image.height()) * 3 / 4;
        if side < 256 {
            return Err(crate::language::tr("Immagine di firma troppo grande.").into());
        }
        image = image.thumbnail(side, side);
    }
}

fn prepare_image(
    source: &DynamicImage,
    options: Options,
    color: [u8; 3],
    ctx: &Context,
) -> Result<(Vec<u8>, TextureHandle)> {
    let bytes = encode(processed(source, options, color)?)?;
    let texture = workflows::signature_texture(ctx, &bytes)?;
    Ok((bytes, texture))
}

pub(super) fn received(d: &mut Dialog, ctx: &Context, image: DynamicImage) -> Result<()> {
    if !matches!(d.cmd, "quick-signature" | "my_signature") {
        return Err(crate::language::tr("Finestra Firma non disponibile.").into());
    }
    let source = source_for_preview(image)?;
    let color = d.extra.store.profile.color;
    let mut options = Options {
        paper: true,
        trim: true,
        ..Default::default()
    };
    let (bytes, texture) = prepare_image(&source, options, color, ctx)
        .or_else(|_| {
            options = Options::default();
            prepare_image(&source, options, color, ctx)
        })
        .map_err(|e| studio_pdf::Incident::SignatureCapture.classify(e))?;
    let state = &mut d.extra.signature;
    state.invalidate();
    state.source = Some(source);
    state.options = options;
    d.extra.store.profile.mode = 2;
    d.extra.store.profile.image = bytes;
    d.extra.preview = Some(texture);
    Ok(())
}

pub(super) fn command(d: &mut Dialog, ctx: &Context, cmd: &str, directory: &Path) -> Result<()> {
    if !matches!(d.cmd, "quick-signature" | "my_signature") {
        return Err(crate::language::tr("Apri prima la finestra Firma.").into());
    }
    let state = &mut d.extra.signature;
    match cmd {
        "signature_forget" if d.cmd == "my_signature" && state.forget => {
            let mut store = Store::load(directory)?;
            store.profile = Profile::default();
            store.save(directory)?;
            d.extra.store = store;
            d.extra.preview = None;
            d.extra.signature = State::default();
            d.extra.signature.notice =
                crate::language::tr("Profilo rimosso da questo Mac. I PDF restano invariati.")
                    .into();
        }
        "signature_image" => {
            state.invalidate();
            if let Some((image, _)) = commands::image_source()? {
                received(d, ctx, image)?;
            }
        }
        #[cfg(target_os = "macos")]
        "signature_trackpad" => {
            state.invalidate();
            let p = &mut d.extra.store.profile;
            if let Some(strokes) = sign_trackpad::capture(p.color, pen(p))? {
                set_ink(p, state, strokes)
                    .map_err(|e| studio_pdf::Incident::SignatureCapture.classify(e))?;
            }
        }
        _ => return Err(crate::language::tr("Comando di firma non disponibile.").into()),
    }
    Ok(())
}

fn pen(p: &Profile) -> f32 {
    if (0.5..=6.).contains(&p.pen_width) {
        p.pen_width
    } else {
        2.
    }
}

#[cfg(any(test, target_os = "macos"))]
fn set_ink(p: &mut Profile, state: &mut State, strokes: Vec<Vec<[f32; 2]>>) -> Result<()> {
    let capture = Profile {
        name: crate::language::tr("Anteprima").into(),
        strokes,
        mode: 1,
        aspect: 3.,
        pen_width: pen(p),
        ..Default::default()
    };
    capture.validate()?;
    state.redo.clear();
    p.mode = 1;
    p.aspect = 3.;
    p.strokes = capture.strokes;
    Ok(())
}

fn fit(r: Rect, aspect: f32) -> Rect {
    if aspect <= 0. || !aspect.is_finite() {
        return r;
    }
    let w = r.width().min(r.height() * aspect);
    Rect::from_center_size(r.center(), vec2(w, w / aspect))
}
fn ink_preview(painter: &Painter, area: Rect, p: &Profile, width: f32) {
    let area = fit(area, p.aspect);
    let [red, green, blue] = p.color;
    let stroke = Stroke::new(width, Color32::from_rgb(red, green, blue));
    for line in &p.strokes {
        if line.len() > 1 {
            painter.add(Shape::line(
                line.iter()
                    .map(|pt| {
                        pos2(
                            area.left() + area.width() * pt[0],
                            area.bottom() - area.height() * pt[1],
                        )
                    })
                    .collect(),
                stroke,
            ));
        }
    }
}
fn image_preview(painter: &Painter, area: Rect, texture: &TextureHandle) {
    let size = texture.size_vec2();
    painter.image(
        texture.id(),
        fit(area, size.x / size.y),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        WHITE,
    );
}
fn typed_preview(painter: &Painter, area: Rect, p: &Profile) {
    let [r, g, b] = p.color;
    let name = p.name.trim();
    let font = FontId::proportional(27.);
    let galley = painter.layout_no_wrap(name.into(), font.clone(), WHITE);
    let scale = (area.width() / galley.size().x.max(1.))
        .min(area.height() / galley.size().y.max(1.))
        .min(1.5);
    painter.text(
        area.center(),
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(font.size * scale),
        Color32::from_rgb(r, g, b),
    );
}

pub(super) fn placement(
    painter: &Painter,
    rect: Rect,
    scale: f32,
    p: &Profile,
    image: Option<&TextureHandle>,
) {
    if rect.width() < 2. || rect.height() < 2. {
        return;
    }
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.rect_stroke(rect, 3, Stroke::new(1_f32, BLUE), StrokeKind::Inside);
    match p.mode {
        1 => {
            let width = pen(p) * scale;
            let area = if p.aspect > 0. {
                rect.shrink(width / 2.)
            } else {
                rect
            };
            if area.is_positive() {
                ink_preview(&painter, area, p, width);
            }
        }
        2 => {
            if let Some(texture) = image {
                image_preview(&painter, rect, texture);
            }
        }
        _ => typed_preview(&painter, rect, p),
    }
}

fn button(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let r = ui.add_enabled(
        enabled,
        Button::new(label).min_size(vec2(0., 25.)).corner_radius(6),
    );
    #[cfg(test)]
    interaction::record(ui, label, r.rect);
    r.clicked()
}
fn line_point(rect: Rect, q: Pos2) -> [f32; 2] {
    let q = rect.clamp(q);
    [
        (q.x - rect.left()) / rect.width(),
        (rect.bottom() - q.y) / rect.height(),
    ]
}

fn smooth(line: &mut [[f32; 2]]) {
    if line.len() < 3 {
        return;
    }
    let mut prev = line[0];
    for i in 1..line.len() - 1 {
        let cur = line[i];
        let next = line[i + 1];
        // Non smussare i cambi di direzione netti se i campioni sono distanti.
        let dx = (prev[0] + next[0] - 2. * cur[0]) * 0.2;
        let dy = (prev[1] + next[1] - 2. * cur[1]) * 0.2;
        let factor = 1. / (dx * 360.).hypot(dy * 120.).max(1.);
        line[i] = [cur[0] + dx * factor, cur[1] + dy * factor];
        prev = cur;
    }
}

fn draw_pad(ui: &mut Ui, p: &mut Profile, state: &mut State) {
    let (frame, response) = ui.allocate_exact_size(vec2(ui.available_width(), 136.), Sense::drag());
    let r = fit(frame.shrink(5.), 3.);
    let painter = ui.painter().with_clip_rect(frame.intersect(ui.clip_rect()));
    let [red, green, blue] = p.color.map(|v| f32::from(v) / 255.);
    let light = 0.2126 * red + 0.7152 * green + 0.0722 * blue > 0.72;
    let paper = if light { Color32::from_gray(33) } else { WHITE };
    painter.rect(frame, 8, paper, (1., EDGE), StrokeKind::Inside);
    painter.hline(
        r.x_range(),
        r.top() + r.height() * 0.72,
        Stroke::new(
            1_f32,
            if light {
                Color32::from_gray(88)
            } else {
                Color32::from_rgb(221, 227, 233)
            },
        ),
    );
    #[cfg(test)]
    interaction::record(ui, "Riquadro della firma", r);
    if response.drag_started() {
        if let Some(at) = ui
            .input(|i| i.pointer.press_origin())
            .filter(|q| r.contains(*q))
        {
            state.invalidate();
            state.drawing = true;
            state.redo.clear();
            p.strokes.push(vec![line_point(r, at)]);
            p.aspect = 3.;
        }
    }
    if state.drawing {
        let mut count = p.strokes.iter().map(Vec::len).sum::<usize>();
        if let Some(line) = p.strokes.last_mut() {
            ui.input(|input|{
                for event in &input.events {
                    let at=match event {
                        Event::PointerMoved(q) | Event::PointerButton{pos:q,pressed:false,..}=>*q,
                        _=>continue
                    };
                    let pt=line_point(r,at);
                    if !r.contains(at) {
                        if count<20_000 && line.last()!=Some(&pt){line.push(pt);}
                        state.drawing=false;
                        break;
                    }
                    if count>=20_000 {
                        state.notice=crate::language::tr("Hai raggiunto il limite del disegno. Annulla l’ultimo tratto per continuare.").into();
                        state.drawing=false; break;
                    }
                    if line.last()!=Some(&pt) {line.push(pt);count+=1;}
                }
            });
            if response.drag_stopped() || !state.drawing || !ui.input(|i| i.pointer.primary_down())
            {
                state.drawing = false;
                if line.len() < 2 {
                    p.strokes.pop();
                } else {
                    smooth(line);
                }
            }
        }
    }
    if p.strokes.is_empty() {
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            crate::language::tr("Disegna qui con il mouse"),
            FontId::proportional(14.),
            SLATE,
        );
    }
    ink_preview(&painter, r, p, pen(p));
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    ui.horizontal_wrapped(|ui| {
        if button(
            ui,
            crate::language::tr("Annulla tratto"),
            !p.strokes.is_empty(),
        ) {
            state.invalidate();
            if let Some(last) = p.strokes.pop() {
                state.redo.push(last);
            }
        }
        if button(
            ui,
            crate::language::tr("Ripeti tratto"),
            !state.redo.is_empty(),
        ) {
            state.invalidate();
            if let Some(last) = state.redo.pop() {
                p.strokes.push(last);
            }
        }
        if button(
            ui,
            crate::language::tr("Cancella disegno"),
            !p.strokes.is_empty(),
        ) {
            state.invalidate();
            state.redo.extend(p.strokes.drain(..).rev());
        }
    });
}

fn image_controls(ui: &mut Ui, d: &mut Dialog, action: &mut Option<Action>) {
    let p = &mut d.extra.store.profile;
    let state = &mut d.extra.signature;
    let mut opt = state.options;
    let old_color = p.color;
    ui.horizontal_wrapped(|ui| {
        if button(ui, crate::language::tr("Carica immagine…"), true) {
            *action = Some(Action::Cmd("signature_image"));
        }
        if !p.image.is_empty() {
            if button(ui, crate::language::tr("Ruota"), true) {
                opt.turns = (opt.turns + 1) % 4;
            }
            if button(
                ui,
                crate::language::tr("Originale"),
                state.options != Options::default(),
            ) {
                opt = Options::default();
            }
        } else {
            preferences::hint(
                ui,
                if cfg!(target_os = "macos") {
                    crate::language::tr("PNG, JPEG o HEIC")
                } else {
                    crate::language::tr("PNG o JPEG")
                },
            );
        }
    });
    if !p.image.is_empty() {
        ui.horizontal_wrapped(|ui| {
            preferences::check(ui, &mut opt.paper, crate::language::tr("Rimuovi carta"));
            preferences::check(ui, &mut opt.trim, crate::language::tr("Ritaglia margini"));
            preferences::check(ui, &mut opt.tint, crate::language::tr("Usa colore"));
            if opt.tint {
                if !opt.paper {
                    opt.paper = true;
                }
                formatting::color_field(
                    ui,
                    &mut p.color,
                    crate::language::tr("Colore della firma"),
                );
            }
        });
        if opt != state.options || p.color != old_color {
            let result = (|| -> Result<_> {
                if state.source.is_none() {
                    state.source = Some(source_for_preview(::image::load_from_memory(&p.image)?)?);
                }
                prepare_image(
                    state
                        .source
                        .as_ref()
                        .ok_or(crate::language::tr("Immagine assente."))?,
                    opt,
                    p.color,
                    ui.ctx(),
                )
            })();
            state.invalidate();
            match result {
                Ok((bytes, texture)) => {
                    d.extra.preview = Some(texture);
                    p.image = bytes;
                    state.options = opt;
                }
                Err(e) => {
                    p.color = old_color;
                    state.notice = e.to_string();
                }
            }
        }
    }
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 112.), Sense::hover());
    let painter = ui.painter();
    painter.rect(r, 8, WHITE, (1., EDGE), StrokeKind::Inside);
    if let Some(texture) = &d.extra.preview {
        painter.hline(
            r.shrink(9.).x_range(),
            r.bottom() - 32.,
            Stroke::new(1_f32, EDGE),
        );
        image_preview(painter, r.shrink(7.), texture);
    } else {
        painter.text(
            r.center(),
            Align2::CENTER_CENTER,
            crate::language::tr("Anteprima della firma"),
            FontId::proportional(14.),
            SLATE,
        );
    }
}

pub(super) fn draw(ui: &mut Ui, d: &mut Dialog, action: &mut Option<Action>) {
    let quick = d.cmd == "quick-signature";
    ui.spacing_mut().item_spacing.y = 6.;
    if quick {
        fill_sign::signature_actions(ui, action);
    }
    workflows::section_title(ui, crate::language::tr("Identità"));
    let p = &mut d.extra.store.profile;
    workflows::field(ui, crate::language::tr("Nome"), &mut p.name, false);
    ui.horizontal(|ui| {
        ui.add_sized(
            [144., 28.],
            Label::new(crate::language::tr("Iniziali")).halign(Align::RIGHT),
        );
        ui.add_sized([66., 26.], TextEdit::singleline(&mut p.initials));
        ui.label("Email");
        ui.add_sized([186., 26.], TextEdit::singleline(&mut p.email));
    });
    ui.separator();
    workflows::section_title(ui, crate::language::tr("Aspetto della firma"));
    let old = p.mode;
    ui.horizontal_wrapped(|ui| {
        preferences::segments(
            ui,
            "firma-metodo",
            &[
                crate::language::tr("Digita"),
                crate::language::tr("Disegna"),
                crate::language::tr("Immagine"),
            ],
            &mut p.mode,
            false,
        );
        #[cfg(target_os = "macos")]
        {
            if button(ui, "Trackpad…", true) {
                *action = Some(Action::Cmd("signature_trackpad"));
            }
            if button(ui, crate::language::tr("iPhone o iPad…"), true) {
                *action = Some(Action::Cmd("signature_device"));
            }
        }
    });
    if p.mode != old {
        d.extra.signature.invalidate();
    }
    #[cfg(target_os="macos")]
    preferences::hint(ui,crate::language::tr("Su iPhone o iPad scegli «Aggiungi disegno». Firma con il dito o con Apple Pencil su iPad, poi tocca Fine."));
    if p.mode != 2 {
        ui.horizontal(|ui| {
            ui.label(crate::language::tr("Colore"));
            formatting::color_field(ui, &mut p.color, crate::language::tr("Colore della firma"));
            if p.mode == 1 {
                ui.add_space(12.);
                ui.label(crate::language::tr("Spessore"));
                let mut width = pen(p);
                if ui
                    .add(
                        Slider::new(&mut width, 0.5..=6.)
                            .step_by(0.25)
                            .suffix(" pt"),
                    )
                    .changed()
                {
                    p.pen_width = width;
                }
            }
        });
    }
    match p.mode {
        1 => draw_pad(ui, p, &mut d.extra.signature),
        2 => image_controls(ui, d, action),
        _ => {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.), Sense::hover());
            ui.painter()
                .rect(r, 8, WHITE, (1., EDGE), StrokeKind::Inside);
            if p.name.trim().is_empty() {
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    crate::language::tr("Inserisci il nome per vedere la firma"),
                    FontId::proportional(14.),
                    SLATE,
                );
            } else {
                typed_preview(ui.painter(), r.shrink(8.), p);
            }
        }
    }
    let state = &mut d.extra.signature;
    if !state.notice.is_empty() {
        ui.label(RichText::new(&state.notice).strong());
    }
    ui.separator();
    if quick {
        preferences::check(
            ui,
            &mut d.extra.flags[0],
            crate::language::tr("Aggiorna anche il profilo E-Sign su questo Mac"),
        );
        preferences::hint(
            ui,
            crate::language::tr(
                "Scegli Posiziona, poi fai clic o trascina sul PDF. Esc annulla l’inserimento.",
            ),
        );
    } else {
        preferences::hint(ui,crate::language::tr("Salva il profilo solo su questo Mac. Per firmare con certificato usa Protezione → Firma digitale."));
        if state.saved {
            ui.horizontal_wrapped(|ui| {
                if state.forget {
                    ui.label(crate::language::tr("Rimuovere il profilo dal Mac?"));
                    if button(ui, crate::language::tr("Mantieni"), true) {
                        state.forget = false;
                    }
                    if button(ui, crate::language::tr("Rimuovi profilo"), true) {
                        *action = Some(Action::Cmd("signature_forget"));
                    }
                } else if button(ui, crate::language::tr("Rimuovi profilo dal Mac…"), true) {
                    state.forget = true;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::image::Rgba;
    #[test]
    fn firma_carta_trasparente_con_colore_rotazione_e_ripristino() -> Result<()> {
        let mut img = RgbaImage::from_pixel(100, 50, Rgba([232, 235, 236, 255]));
        for x in 20..80 {
            img.put_pixel(x, 23, Rgba([0, 5, 45, 255]));
        }
        let image = DynamicImage::ImageRgba8(img);
        let mut d = Dialog::new("quick-signature", "Firma", "");
        let ctx = Context::default();
        let session = d.extra.signature.session;
        received(&mut d, &ctx, image.clone())?;
        assert_ne!(session, d.extra.signature.session);
        let sig = ::image::load_from_memory(&d.extra.store.profile.image)?.to_rgba8();
        assert_eq!(sig.dimensions(), (64, 5));
        assert_eq!(sig.get_pixel(0, 0).0[3], 0);
        assert_eq!(sig.get_pixel(30, 2).0, [0, 5, 45, 255]);
        let tint = processed(
            &image,
            Options {
                tint: true,
                turns: 1,
                ..d.extra.signature.options
            },
            [20, 39, 180],
        )?
        .to_rgba8();
        assert_eq!(tint.dimensions(), (5, 64));
        assert_eq!(tint.get_pixel(2, 30).0, [20, 39, 180, 255]);
        assert_eq!(processed(&image, Options::default(), [0; 3])?, image);
        let initial = d.extra.store.profile.image.clone();
        assert!(received(&mut d, &ctx, DynamicImage::new_rgba8(2, 2)).is_err());
        assert_eq!(initial, d.extra.store.profile.image);
        Ok(())
    }
    #[test]
    fn firma_tratti_rifiutati_non_sostituiscono_anteprima() -> Result<()> {
        let mut p = Profile::default();
        let mut s = State::default();
        let ink = vec![vec![[0.1, 0.2], [0.3, 0.6], [0.25, 0.15]]];
        set_ink(&mut p, &mut s, ink.clone())?;
        assert_eq!((p.mode, p.aspect), (1, 3.));
        assert!(set_ink(&mut p, &mut s, vec![vec![[0., 0.], [1.1, 0.]]]).is_err());
        assert_eq!(p.strokes, ink);
        Ok(())
    }
}
