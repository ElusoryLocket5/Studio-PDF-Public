use super::*;
use crate::language::tr;
use catalog::BARS;
pub(super) fn box_at(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub(super) fn label(p: &Painter, pos: Pos2, s: &str, size: f32, color: Color32) {
    let colors = appearance::palette(p.ctx());
    let color = if color == INK {
        appearance::color(p.ctx(), color, colors.text)
    } else if color == SLATE {
        appearance::color(p.ctx(), color, colors.secondary_text)
    } else {
        appearance::ui_color(p.ctx(), color)
    };
    let s = tr(s);
    let count = s.lines().count() as f32;
    for (i, line) in s.lines().enumerate() {
        let rect = p.text(
            pos + vec2(0., (i as f32 - (count - 1.) * 0.5) * (size + 5.)),
            Align2::CENTER_CENTER,
            line,
            FontId::proportional(size),
            color,
        );
        #[cfg(test)]
        appearance::record_layout(p.ctx(), line, rect);
        #[cfg(not(test))]
        let _ = rect;
    }
}
pub(super) fn outline(p: &Painter, r: Rect, k: u8, fill: Color32) {
    let colors = appearance::palette(p.ctx());
    let fill = if fill == WHITE {
        appearance::color(p.ctx(), fill, colors.input)
    } else {
        appearance::ui_color(p.ctx(), fill)
    };
    if appearance::glass_surface(p, r, f32::from(k).max(12.), fill) {
        if r.top() >= 0. && r.bottom() <= 138. {
            appearance::record_region(p.ctx(), r, f32::from(k).max(12.), glass::Role::Toolbar);
        }
        return;
    }
    p.rect(
        r,
        k,
        fill,
        Stroke::new(1_f32, appearance::color(p.ctx(), EDGE, colors.edge)),
        StrokeKind::Inside,
    );
}

// A circle is inscribed at the centre of each unchanged hit box. In
// particular, the last two quick actions have a step of only 32 points.
fn quick_lens(r: Rect) -> Rect {
    let diameter =
        (r.width().min(r.height()) - 4.).clamp(1., if r.height() == 39. { 32. } else { 28. });
    Rect::from_center_size(r.center(), Vec2::splat(diameter))
}

const DOCUMENT_BAR_BOTTOM: f32 = 178.;
const TAB_LEFT: f32 = 10.;
const TAB_RIGHT: f32 = 28.;

// Keep the close hit target stationary. Only a visible close button
// should offset the caption. The pill itself never moves on hover.
fn document_tab_parts(r: Rect) -> (Rect, Rect) {
    let title = Rect::from_min_max(r.min + vec2(TAB_LEFT, 0.), r.max - vec2(TAB_RIGHT, 0.));
    let close = Rect::from_center_size(r.right_center() - vec2(17., 0.), vec2(20., 22.));
    (title, close)
}

fn tab_caption_bounds(r: Rect, show_close: bool) -> Rect {
    if show_close {
        document_tab_parts(r).0
    } else {
        r.shrink2(vec2(TAB_LEFT, 0.))
    }
}

fn tab_caption_origin(bounds: Rect, caption: &text::Galley, mark: Option<&text::Galley>) -> Pos2 {
    let line_width = caption.size().x + mark.map_or(0., |g| g.size().x);
    bounds.center() - vec2(line_width * 0.5, 0.)
}

fn document_title(
    p: &Painter,
    name: &str,
    dirty: bool,
    width: f32,
    color: Color32,
) -> (Arc<text::Galley>, Option<Arc<text::Galley>>) {
    let font = FontId::proportional(12.5);
    // The dirty marker is laid out separately so the ellipsis can never hide it.
    let mark = dirty.then(|| p.layout_no_wrap("*".into(), font.clone(), color));
    let available = width - mark.as_ref().map_or(0., |g| g.size().x);
    let mut job = text::LayoutJob::simple_singleline(name.into(), font, color);
    job.wrap = text::TextWrapping::truncate_at_width(available);
    (p.layout_job(job), mark)
}

const RAIL_TOP: f32 = DOCUMENT_BAR_BOTTOM + 4.;
fn rail_origin(index: usize, width: f32) -> Pos2 {
    pos2(if index == 0 { 0. } else { width - 41. }, RAIL_TOP)
}
const RIBBON_ICON_Y: f32 = 103.;
const RIBBON_CAPTION_Y: f32 = 123.;
const RIBBON_ICON_SIZE: f32 = 16.;

// Indici finali esclusi dei gruppi contigui. Il catalogo resta l'unica
// sorgente per nomi, icone, coordinate, azioni e scorciatoie.
const ISLAND_ENDS: [&[usize]; 10] = [
    &[3, 6, 9],      // Leggi
    &[4, 7, 11, 12], // Creazione e Conversione
    &[2, 4, 5],      // Compila e Firma
    &[3, 5, 10, 13], // Modifica
    &[3, 5, 9, 11],  // Pagina
    &[4, 8, 12, 14], // Commento
    &[2, 5, 7],      // Protezione
    &[3, 7, 10],     // Modulistica
    &[2, 3, 5],      // E-Sign
    &[3, 4],         // OCR
];

fn islands(tab: usize, rects: &[(Rect, Rect)], display: Rect) -> Vec<Rect> {
    let mut groups = Vec::with_capacity(ISLAND_ENDS[tab].len());
    let mut first = 0;
    for &end in ISLAND_ENDS[tab] {
        // Only fully visible tools take part. Each sheet of glass stops at
        // the scroll arrows and never crosses into the next hit target.
        let visible = rects[first..end]
            .iter()
            .filter(|(_, rim)| display.contains_rect(*rim))
            .map(|(_, rim)| *rim)
            .reduce(Rect::union);
        if let Some(r) = visible {
            groups.push(r);
        }
        first = end;
    }
    groups
}

fn island_highlight(p: &Painter, r: Rect, active: bool, hover: f32, pressed: bool) {
    if active || pressed || hover > 0. {
        let colors = appearance::palette(p.ctx());
        let fill = if active || pressed {
            colors.selected
        } else {
            colors.hover.gamma_multiply(hover * 0.88)
        };
        p.rect_filled(r, 12, fill);
        if active {
            p.rect_stroke(
                r,
                12,
                Stroke::new(
                    0.9_f32,
                    appearance::ui_color(p.ctx(), BLUE).gamma_multiply(0.53),
                ),
                StrokeKind::Inside,
            );
        }
    }
}

/// Keep each command centred on its catalogue position. A boundary halfway
/// between icon centres can cut through a long caption, so partition the empty
/// space between the actual contents instead. Both themes share the hit areas.
fn ribbon_content(p: &Painter, entry: &catalog::Entry, dx: f32) -> Rect {
    let x = entry.center + dx;
    let text_x = x - if entry.arrow { 5. } else { 0. };
    let size = p
        .layout_no_wrap(tr(entry.label).to_owned(), FontId::proportional(12.4), INK)
        .size();
    let mut content = Rect::from_center_size(pos2(text_x, RIBBON_CAPTION_Y), size).union(
        Rect::from_center_size(pos2(x, RIBBON_ICON_Y), vec2(20., 20.)),
    );
    if entry.arrow {
        content = content.union(Rect::from_center_size(
            pos2(text_x + size.x / 2. + 8., RIBBON_CAPTION_Y),
            vec2(12., 12.),
        ));
    }
    content
}

fn ribbon_rects(p: &Painter, entries: &[catalog::Entry], dx: f32, end: f32) -> Vec<(Rect, Rect)> {
    let contents: Vec<_> = entries.iter().map(|e| ribbon_content(p, e, dx)).collect();
    contents
        .iter()
        .enumerate()
        .map(|(i, content)| {
            let left = if i == 0 {
                dx.min(content.left() - 7.)
            } else {
                (contents[i - 1].right() + content.left()) * 0.5
            };
            let right = if i + 1 == contents.len() {
                (end + dx).max(content.right() + 7.)
            } else {
                (content.right() + contents[i + 1].left()) * 0.5
            };
            let hit = box_at(left + 1., 90., right - left - 2., 44.);
            let lens = Rect::from_min_max(
                pos2((content.left() - 9.).max(left + 3.), 90.),
                pos2((content.right() + 9.).min(right - 3.), 135.),
            );
            (hit, lens)
        })
        .collect()
}

// Inscribe a generous, continuous corner around the two lines. Reserve
// the lower corners for long labels rather than clipping their first glyph.
fn ribbon_radius(r: Rect) -> f32 {
    16_f32.min(r.width() * 0.5)
}

// Layout, interaction and motion are shared. Only the surface material changes.
fn toolbar_surface(
    p: &Painter,
    r: Rect,
    radius: f32,
    enabled: bool,
    selected: bool,
    hover: f32,
    pressed: bool,
) {
    let radius = radius.min(r.width() * 0.5).min(r.height() * 0.5).max(0.);
    let colors = appearance::palette(p.ctx());
    if appearance::current(p.ctx()) == appearance::ThemeMode::Classic {
        let corner = CornerRadius::same(radius.round() as u8);
        let active = enabled && (selected || pressed);
        p.rect(
            r,
            corner,
            if active {
                colors.selected
            } else {
                colors.input
            },
            Stroke::new(
                1_f32,
                if active {
                    appearance::ui_color(p.ctx(), BLUE)
                } else {
                    colors.edge
                },
            ),
            StrokeKind::Inside,
        );
        if enabled && hover > 0. && !active {
            p.rect_filled(r.shrink(1.), corner, colors.hover.gamma_multiply(hover));
        }
        return;
    }
    let base = if enabled {
        colors.input
    } else if appearance::dark(p.ctx()) {
        colors.panel
    } else {
        Color32::from_rgb(232, 230, 228)
    };
    let tinted = enabled && (selected || pressed);
    let optical = lens::button(p, r, radius, if tinted { colors.selected } else { base });
    if !optical {
        appearance::glass_surface(p, r, radius, base);
    }
    if enabled && (selected || pressed || hover > 0.) && !optical {
        let overlay = if selected || pressed {
            colors.selected
        } else {
            colors.hover.gamma_multiply(hover)
        };
        p.rect_filled(r, CornerRadius::same(radius.round() as u8), overlay);
        appearance::glass_edge(p, r, radius);
    }
    if enabled && optical && hover > 0. && !tinted {
        p.rect_filled(
            r,
            CornerRadius::same(radius.round() as u8),
            colors.hover.gamma_multiply(hover * 0.31),
        );
    }
    if enabled && hover > 0. && radius >= 6. && r.width() > 14. {
        let span = (r.width() * 0.24).clamp(5., 29.);
        let x = r.center().x + (hover - 1.) * r.width() * 0.16;
        let y = r.top() + 1.5;
        let light = Color32::WHITE.gamma_multiply(0.42 * hover);
        p.rect_filled(
            Rect::from_center_size(pos2(x, y), vec2(span, 1.1)),
            1,
            light,
        );
    }
    if !enabled && !optical {
        p.rect_stroke(
            r,
            CornerRadius::same(radius.round() as u8),
            Stroke::new(
                0.8_f32,
                if appearance::dark(p.ctx()) {
                    colors.hover
                } else {
                    Color32::from_rgb(197, 193, 188)
                },
            ),
            StrokeKind::Inside,
        );
    } else if (selected || pressed) && !optical {
        p.rect_stroke(
            r.shrink(0.8),
            CornerRadius::same(radius.round() as u8),
            Stroke::new(
                1.0_f32,
                appearance::ui_color(p.ctx(), BLUE).gamma_multiply(0.55),
            ),
            StrokeKind::Inside,
        );
    }
    appearance::record_region(
        p.ctx(),
        r.intersect(p.clip_rect()),
        radius,
        glass::Role::Toolbar,
    );
}

fn control(ui: &mut Ui, r: Rect, name: &str, tip: &str, ok: bool, dark: bool) -> bool {
    selectable_control(ui, r, name, tip, ok, dark, false)
}

fn selectable_control(
    ui: &mut Ui,
    r: Rect,
    name: &str,
    tip: &str,
    ok: bool,
    dark: bool,
    selected: bool,
) -> bool {
    let tip = tr(tip);
    #[cfg(test)]
    appearance::record_layout(ui.ctx(), tip, r);
    let res = ui.interact(
        r,
        ui.id()
            .with(("controllo", r.min.x as i32, r.min.y as i32, tip)),
        if ok { Sense::click() } else { Sense::hover() },
    );
    res.widget_info(|| WidgetInfo::selected(WidgetType::Button, ok, selected, tip));
    let hover = appearance::hover(ui.ctx(), res.id, ok && res.hovered());
    let side_button = r.top() >= RAIL_TOP
        && r.width() == 39.
        && r.height() == 39.
        && matches!(name, "panel" | "bookmark" | "search" | "open" | "sliders");
    let quick_action = r.top() == 4. && r.height() == 40.;
    let navigation = matches!(name, "menu" | "home");
    let individual = navigation || side_button || quick_action || matches!(name, "prev" | "next");
    let flat = !individual && r.top() >= 0. && r.bottom() <= 138.;
    let lens = quick_lens(r);
    if flat {
        island_highlight(
            ui.painter(),
            lens,
            false,
            hover,
            res.is_pointer_button_down_on(),
        );
    } else if individual {
        toolbar_surface(
            ui.painter(),
            lens,
            lens.width() * 0.5,
            ok || selected,
            selected,
            hover,
            res.is_pointer_button_down_on(),
        );
    } else if selected {
        ui.painter()
            .rect_filled(r, 4, appearance::ui_color(ui.ctx(), TINT));
    } else if hover > 0. {
        if appearance::current(ui.ctx()) == appearance::ThemeMode::Glass {
            let fill = if dark && name == "close" {
                RED.gamma_multiply(hover)
            } else {
                appearance::palette(ui.ctx()).hover.gamma_multiply(hover)
            };
            appearance::glass_surface(ui.painter(), r, 13., fill);
        } else {
            ui.painter().rect_filled(
                r,
                3,
                if dark {
                    if name == "close" {
                        RED
                    } else {
                        Color32::from_gray(57)
                    }
                } else {
                    appearance::ui_color(ui.ctx(), TINT)
                }
                .gamma_multiply(hover),
            );
        }
    }
    if ok && res.has_focus() {
        ui.painter().rect_stroke(
            if individual || flat {
                lens.shrink(1.)
            } else {
                r.shrink(1.)
            },
            if individual || flat {
                (lens.width() * 0.5 - 1.).round() as u8
            } else {
                5
            },
            Stroke::new(2.0_f32, appearance::ui_color(ui.ctx(), BLUE)),
            StrokeKind::Inside,
        );
    }
    let classic_col = match (dark, ok || selected) {
        (true, true) => WHITE,
        (true, false) => Color32::from_gray(107),
        (false, true) => SLATE,
        _ => FADE,
    };
    let col = appearance::color(
        ui.ctx(),
        classic_col,
        if ok || selected {
            appearance::palette(ui.ctx()).secondary_text
        } else {
            FADE
        },
    );
    let size = if name == "down" {
        15.
    } else if individual || flat {
        (lens.width() * 0.61).min(18.)
    } else {
        20.
    };
    #[cfg(test)]
    appearance::record_layout(
        ui.ctx(),
        name,
        Rect::from_center_size(r.center(), Vec2::splat(size)),
    );
    icon(ui.painter(), name, r.center(), size, col);
    let clicked = res.clicked() && ok;
    if ok || selected {
        res.on_hover_text(tip);
    } else {
        res.on_hover_text(
            studio_pdf::localized!("{tip} · non disponibile" => "{tip} · unavailable"),
        );
    }
    clicked
}
/// Use the otherwise inactive account slot. The whole hit target remains
/// clickable even though only its centre is painted as a badge.
fn update_slot(ui: &mut Ui, rect: Rect, available: bool) -> Option<Action> {
    if !available {
        control(
            ui,
            rect,
            "user",
            "Account",
            false,
            !cfg!(target_os = "macos"),
        );
        return None;
    }
    const TITLE: &str = "Aggiornamento disponibile";
    #[cfg(test)]
    appearance::record_layout(ui.ctx(), TITLE, rect);
    let response = ui.interact(rect, ui.id().with("update-available"), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), TITLE));
    let hover = appearance::hover(ui.ctx(), response.id, response.hovered());
    let p = ui.painter_at(rect);
    let centre = rect.center();
    let radius = if response.is_pointer_button_down_on() {
        11.
    } else {
        12. + hover
    };
    if response.has_focus() {
        p.circle_stroke(centre, 16., (2., appearance::ui_color(ui.ctx(), BLUE)));
    }
    p.circle(
        centre,
        radius,
        Color32::from_rgb(201, 34, 41),
        (1.35, WHITE),
    );
    // Draw the mark as geometry so it never depends on the selected PDF font.
    p.rect_filled(
        Rect::from_center_size(centre - vec2(0., 2.5), vec2(2.8, 8.5)),
        2,
        WHITE,
    );
    p.circle_filled(centre + vec2(0., 5.), 1.6, WHITE);
    let response = response.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tr("È disponibile una nuova versione di Studio PDF. Fai clic per vedere le novità e scegliere se installarla."));
    response.clicked().then_some(Action::Cmd("updates"))
}

// Keep the white signature readable against the same strong colour as the
// Open button. The rear sheet uses the corresponding light or dark tint.
fn home_accents(ctx: &Context) -> (Color32, Color32) {
    (
        optics::current(ctx)
            .accent
            .reflection(appearance::dark(ctx)),
        appearance::primary(ctx),
    )
}

fn action_button(ui: &mut Ui, name: &str, cmd: Action, act: &mut Option<Action>) {
    let name = tr(name);
    let width = if name.ends_with('%') { 85. } else { 215. };
    let response = ui.add_sized([width, 25.], Button::selectable(false, name));
    #[cfg(test)]
    appearance::record_layout(ui.ctx(), name, response.rect);
    if response.clicked() {
        *act = Some(cmd);
        ui.close();
    }
}
impl Studio {
    pub(super) fn header(&mut self, ctx: &Context, act: &mut Option<Action>) {
        use Action::*;
        let colors = appearance::palette(ctx);
        let is_glass = appearance::current(ctx) == appearance::ThemeMode::Glass;
        let home = self.ui.home || self.ui.empty;
        if home {
            appearance::transition(ctx, "ribbon", usize::MAX);
        }
        let locked = self.edit.is_some() || self.ui.dialog.is_some();
        let has_doc = !self.ui.empty && !home;
        let height = if home { 88. } else { DOCUMENT_BAR_BOTTOM };
        let mac = cfg!(target_os = "macos");
        TopBottomPanel::top("barra")
            .exact_height(height)
            .frame(Frame::new().fill(appearance::color(ctx, WHITE, colors.ribbon)))
            .show(ctx, |ui| {
                if !is_glass {
                    appearance::record_region(ctx, ui.max_rect(), 0., glass::Role::Toolbar);
                }
                // Mentre si scrive, solo il comando già attivo può confermare
                // la casella e uscire. Gli altri comandi restano bloccati.
                let toggle = (self.ui.draw == "text"
                    && self.edit.as_ref().is_some_and(|e| !e.is_paragraph())
                    && self.ui.dialog.is_none())
                .then(|| ui.new_child(UiBuilder::new().id_salt("fine-inserimento")));
                if locked {
                    ui.visuals_mut().disabled_alpha = 1.;
                    ui.disable();
                }
                let p = ui.painter().clone();
                let w = ui.max_rect().width();
                let mut x = if mac { 82. } else { 7. };
                if is_glass {
                    p.rect_filled(box_at(0., 48., w, height - 48.), 0, colors.ribbon);
                }
                p.rect_filled(
                    box_at(0., 0., w, 48.),
                    0,
                    appearance::color(ctx, TOPBAR, colors.toolbar),
                );
                if is_glass {
                    lens::toolbar(&p, box_at(0., 0., w, height));
                }
                let logo = box_at(x, 7., 34., 34.);
                let brand = self.ui.brand.get_or_insert_with(|| {
                    let icon = app_icon();
                    ctx.load_texture(
                        "Studio PDF",
                        ColorImage::from_rgba_unmultiplied(
                            [icon.width as usize, icon.height as usize],
                            &icon.rgba,
                        ),
                        TextureOptions::LINEAR,
                    )
                });
                p.image(
                    brand.id(),
                    logo,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    WHITE,
                );
                x += 52.;
                for (ico, txt, ok, cmd) in [
                    (
                        "undo",
                        "Annulla",
                        has_doc && self.current().history.can_undo(),
                        Undo,
                    ),
                    (
                        "redo",
                        "Ripeti",
                        has_doc && self.current().history.can_redo(),
                        Redo,
                    ),
                    ("open", "Apri", true, Open),
                    ("save", "Salva", has_doc, Save),
                    ("print", "Stampa", mac && has_doc, Cmd("print")),
                    (
                        "mail",
                        "Invia per email",
                        mac && has_doc
                            && !locked
                            && !self.current().locked
                            && self.current().pending_edit.is_none(),
                        Cmd("sharepicker"),
                    ),
                    ("add", "Nuovo", true, Cmd("new")),
                    ("down", "Menu File", true, Cmd("menu")),
                ] {
                    if matches!(ico, "open" | "add") {
                        p.vline(x - 4., 16.0..=32., (1., colors.edge.gamma_multiply(0.42)));
                    }
                    let mut hit = box_at(x, 4., 40., 40.);
                    // Plus and its disclosure arrow share a 32 pt step.
                    if ico == "add" {
                        hit.max.x -= 4.;
                    }
                    if ico == "down" {
                        hit.min.x += 4.;
                    }
                    if control(ui, hit, ico, txt, ok, !mac) {
                        if ico == "down" {
                            self.ui.menu = !self.ui.menu;
                        } else {
                            *act = Some(cmd);
                        }
                    }
                    x += if ico == "add" { 32. } else { 48. };
                }
                let custom = cfg!(target_os = "windows");
                let right = w - if custom { 192. } else { 48. };
                let drag = box_at(x, 0., (right - x).max(0.), 48.);
                let resp = ui.interact(drag, ui.id().with("sposta"), Sense::click_and_drag());
                let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                if resp.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                if resp.double_clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed));
                }
                let title = if has_doc {
                    format!("{}.pdf   -   {APP_NAME}", self.current().name)
                } else {
                    APP_NAME.to_owned()
                };
                label(
                    &p.with_clip_rect(drag),
                    drag.center(),
                    &title,
                    13.,
                    appearance::color(ctx, if mac { INK } else { WHITE }, colors.text),
                );
                #[cfg(target_os = "macos")]
                let available = self.ui.capture.is_none() && updates::available();
                #[cfg(not(target_os = "macos"))]
                let available = false;
                if let Some(check) = update_slot(ui, box_at(right, 4., 42., 40.), available) {
                    *act = Some(check);
                }
                if custom {
                    if control(
                        ui,
                        box_at(w - 144., 0., 48., 48.),
                        "minus",
                        "Riduci",
                        true,
                        true,
                    ) {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    if control(
                        ui,
                        box_at(w - 96., 0., 48., 48.),
                        "max",
                        "Ingrandisci o ripristina",
                        true,
                        true,
                    ) {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed));
                    }
                    if control(
                        ui,
                        box_at(w - 48., 0., 48., 48.),
                        "close",
                        "Chiudi",
                        true,
                        true,
                    ) {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                let edge =
                    appearance::color(ctx, EDGE, Color32::from_rgba_unmultiplied(85, 76, 65, 38));
                if !is_glass {
                    p.hline(0.0..=w, 48., (1_f32, edge));
                    p.hline(0.0..=w, 87., (1_f32, edge));
                }
                if control(ui, box_at(9., 52., 32., 32.), "menu", "File", true, false) {
                    self.ui.menu = !self.ui.menu;
                }
                if selectable_control(
                    ui,
                    box_at(41., 52., 32., 32.),
                    "home",
                    "Home",
                    !self.ui.empty,
                    false,
                    home,
                ) {
                    *act = Some(Home);
                }
                p.vline(85., 58.0..=78., (1_f32, edge));
                let tools = if home {
                    0.
                } else if w > 1330. {
                    456.
                } else if w > 1080. {
                    156.
                } else {
                    44.
                };
                let avail = (w - tools - 90.).min(815.);
                let compact = avail < 775.;
                let mut x = 90.;
                let font = FontId::proportional(if compact { 11. } else { 12.5 });
                let modules = MODULES.map(tr);
                let widths: Vec<_> = modules
                    .iter()
                    .map(|s| p.layout_no_wrap(s.to_string(), font.clone(), INK).size().x)
                    .collect();
                // Identical positions for all active categories. Paint the
                // moving selection before *any* labels, even on a reverse jump.
                let remaining =
                    ((avail - widths.iter().sum::<f32>()) / widths.len() as f32).clamp(4., 25.);
                let tabs = widths
                    .iter()
                    .map(|width| {
                        let r = box_at(x, 53., width + remaining, 29.);
                        x = r.right();
                        r
                    })
                    .collect::<Vec<_>>();
                if !home {
                    let active = appearance::travel(
                        ctx,
                        "modules",
                        tabs[self.ui.tab].shrink2(vec2(1., 0.5)),
                    );
                    toolbar_surface(&p, active, 14., true, true, 0., false);
                }
                for (n, title) in modules.iter().enumerate() {
                    let active = !home && self.ui.tab == n;
                    let r = tabs[n];
                    #[cfg(test)]
                    appearance::record_layout(ctx, title, r);
                    if self.ui.empty {
                        label(
                            &p,
                            r.center(),
                            title,
                            font.size,
                            colors.secondary_text.gamma_multiply(0.7),
                        );
                        ui.interact(r, ui.id().with(("tab", n)), Sense::hover())
                            .on_hover_text(tr("Apri o crea un PDF per usare questa scheda."));
                        continue;
                    }
                    let hit = ui.interact(r, ui.id().with(("tab", n)), Sense::click());
                    hit.widget_info(|| {
                        WidgetInfo::selected(WidgetType::SelectableLabel, true, active, title)
                    });
                    let hover = appearance::hover(ctx, hit.id, hit.hovered() && !active);
                    if !active {
                        island_highlight(
                            &p,
                            r.shrink2(vec2(1.5, 1.)),
                            false,
                            hover,
                            hit.is_pointer_button_down_on(),
                        );
                    }
                    if hit.has_focus() {
                        p.rect_stroke(
                            r.shrink2(vec2(2.5, 2.)),
                            11,
                            Stroke::new(2.0_f32, appearance::ui_color(ctx, BLUE)),
                            StrokeKind::Inside,
                        );
                    }
                    label(
                        &p,
                        r.center(),
                        title,
                        font.size,
                        if active {
                            appearance::ui_color(ctx, BLUE)
                        } else {
                            INK
                        },
                    );
                    if hit.clicked() {
                        *act = Some(Tab(n));
                    }
                }
                if !home {
                    if tools > 44. {
                        let r = box_at(w - tools + 8., 57., 78., 22.);
                        toolbar_surface(&p, r, 11., true, false, 0., false);
                        let caption = if self.modify { "Modifica" } else { "Leggi" };
                        let center = pos2(
                            if self.modify {
                                r.right() - 11.
                            } else {
                                r.left() + 11.
                            },
                            68.,
                        );
                        let knob = Rect::from_center_size(center, vec2(15., 15.));
                        let visible = appearance::travel(ctx, "edit-toggle", knob);
                        let color = appearance::ui_color(ctx, SLATE);
                        let alpha =
                            1. - 0.82 * ((visible.center().x - center.x).abs() / 14.).min(1.);
                        p.rect_filled(visible, 8, color.gamma_multiply(alpha));
                        label(
                            &p,
                            r.center() + vec2(if self.modify { -7. } else { 8. }, 0.),
                            caption,
                            10.,
                            INK,
                        );
                        if ui
                            .interact(r, ui.id().with("modalita"), Sense::click())
                            .clicked()
                        {
                            *act = Some(Tab(if self.modify { 0 } else { 3 }));
                        }
                    }
                    if control(
                        ui,
                        box_at(if w > 1330. { w - 344. } else { w - 40. }, 51., 34., 33.),
                        "search",
                        "Cerca",
                        has_doc,
                        false,
                    ) {
                        *act = Some(Cmd("search"));
                    }
                    if w > 1330. {
                        let r = box_at(w - 309., 56., 187., 24.);
                        toolbar_surface(&p, r, r.height() * 0.5, true, false, 0., false);
                        let input = ui.put(
                            r.shrink2(vec2(6., 2.)),
                            TextEdit::singleline(&mut self.ui.query)
                                .id_salt("ricerca")
                                .hint_text(tr("Digita qui per cercare"))
                                .font(FontId::proportional(12.))
                                .frame(false),
                        );
                        if self.ui.focus_search {
                            input.request_focus();
                            self.ui.focus_search = false;
                        }
                        if input.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                            *act = Some(Search);
                        }
                        for (n, (ico, txt, c)) in [
                            ("export", "Esporta pagina PNG", "png"),
                            ("help", "Guida", "help"),
                            ("info", "Proprietà del documento", "properties"),
                        ]
                        .iter()
                        .enumerate()
                        {
                            if control(
                                ui,
                                box_at(w - 106. + n as f32 * 32., 52., 32., 32.),
                                ico,
                                txt,
                                true,
                                false,
                            ) {
                                *act = Some(Cmd(c));
                            }
                        }
                    }
                    self.ribbon(ui, w, act, toggle.as_ref());
                    self.document_tabs(ui, w, act);
                }
            });
        #[cfg(target_os = "macos")]
        if self.ui.menu && !cfg!(test) {
            self.native_file_menu();
            self.ui.menu = false;
        }
        if self.ui.menu {
            let res = Area::new("file-menu".into())
                .order(Order::Foreground)
                .fixed_pos(pos2(7., 87.))
                .show(ctx, |ui| {
                    lens::menu_area(ui, |ui| {
                        ui.set_min_width(215.);
                        ui.vertical(|ui| {
                            action_button(ui, "Apri PDF…", Open, act);
                            action_button(ui, "Nuovo documento", Cmd("new"), act);
                            action_button(ui, "Apri i due esempi", Cmd("examples"), act);
                            if !self.ui.empty {
                                action_button(ui, "Salva", Save, act);
                                action_button(ui, "Salva con nome…", SaveAs, act);
                                action_button(ui, "Salva una copia…", SaveCopy, act);
                                if mac {
                                    action_button(ui, "Stampa…", Cmd("print"), act);
                                }
                                action_button(ui, "Chiudi documento", Close, act);
                                ui.separator();
                                for (title, c) in [
                                    ("Taglia", "cut"),
                                    ("Copia", "copy"),
                                    ("Incolla", "paste"),
                                    ("Elimina", "delete"),
                                    ("Ruota pagina", "rotpage"),
                                    ("Elimina pagina…", "deletepage"),
                                ] {
                                    action_button(
                                        ui,
                                        title,
                                        match c {
                                            "copy" => Copy,
                                            "paste" => Paste,
                                            _ => Cmd(c),
                                        },
                                        act,
                                    );
                                }
                            }
                            ui.separator();
                            action_button(ui, "Guida rapida", Cmd("help"), act);
                        });
                    });
                });
            if res.response.clicked_elsewhere()
                && !ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y < 87.))
                || act.is_some()
            {
                self.ui.menu = false;
            }
        }
        if self.ui.zoom_menu {
            let res = Area::new("zoom-menu".into())
                .order(Order::Foreground)
                .fixed_pos(pos2(ctx.content_rect().right() - 122., 136.))
                .show(ctx, |ui| {
                    lens::menu_area(ui, |ui| {
                        ui.vertical(|ui| {
                            for z in [25, 50, 75, 100, 125, 150, 200, 300, 400, 500] {
                                action_button(ui, &format!("{z} %"), Zoom(z as f32 / 100.), act);
                            }
                        });
                    });
                });
            if res.response.clicked_elsewhere()
                && ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| p.y >= 138.))
                || act.is_some()
            {
                self.ui.zoom_menu = false;
            }
        }
    }
    fn ribbon(&mut self, ui: &mut Ui, w: f32, act: &mut Option<Action>, toggle: Option<&Ui>) {
        let colors = appearance::palette(ui.ctx());
        let n = self.ui.tab;
        let entries = BARS[n];
        let p = ui.painter().clone();
        let right = w - 158.;
        let band = box_at(0., 88., right, 49.);
        // Measure the icon, caption and any menu arrow. At either scroll limit
        // the end command must fit *between* both chevrons, including its lens.
        let first = ribbon_content(&p, &entries[0], 0.);
        let last = entries.last().unwrap();
        let end = last.center + tr(last.label).chars().count() as f32 * 3.4 + 30.;
        let content_end = ribbon_content(&p, last, 0.).right() + 10.;
        let start = (10. - first.left()).max(0.);
        let buttons = content_end + start > band.width();
        let display = if buttons {
            band.shrink2(vec2(25., 0.))
        } else {
            band
        };
        let overflow = (content_end + start - display.width()).max(0.);
        let mut painter = p.with_clip_rect(display);
        let reveal = appearance::transition(ui.ctx(), "ribbon", n);
        painter.multiply_opacity(0.55 + 0.45 * reveal);
        let mut scroll = self.ui.ribbon_scroll[n].min(overflow);
        if buttons {
            if control(
                ui,
                box_at(0., 89., 24., 47.),
                "prev",
                "Comandi precedenti",
                scroll > 0.,
                false,
            ) {
                scroll = (scroll - 420.).max(0.);
            }
            if control(
                ui,
                box_at(right - 24., 89., 24., 47.),
                "next",
                "Altri comandi",
                scroll < overflow,
                false,
            ) {
                scroll = (scroll + 420.).min(overflow);
            }
            if ui.rect_contains_pointer(band) {
                let delta = ui.input(|i| i.smooth_scroll_delta);
                scroll = (scroll - delta.x - delta.y).clamp(0., overflow);
            }
        }
        self.ui.ribbon_scroll[n] = scroll;
        let dx = display.left() + start - scroll;
        let rects = ribbon_rects(&painter, entries, dx, end);
        let ro = self.view.as_ref().is_none_or(|v| v.read_only);
        let ribbon_slide = appearance::slide(ui, reveal, vec2(0., -3.));
        for island in islands(n, &rects, display) {
            #[cfg(test)]
            appearance::record_layout(ui.ctx(), "Gruppo comandi", island);
            toolbar_surface(&painter, island, 16., true, false, 0., false);
        }
        for (i, e) in entries.iter().enumerate() {
            let x = e.center + dx;
            let (r, lens) = rects[i];
            if !display.contains_rect(lens) {
                continue;
            }
            let cmd = e.command;
            let mac_only = matches!(
                cmd,
                "read" | "ocr" | "ocrimage" | "ocrsettings" | "spell" | "scan" | "scanocr"
            ) && !cfg!(target_os = "macos");
            let ok = !mac_only
                && !cmd.is_empty()
                && (!self.ui.empty
                    || matches!(
                        cmd,
                        "new"
                            | "convert"
                            | "clipboard"
                            | "scan"
                            | "scanocr"
                            | "ocrimage"
                            | "ocrsettings"
                            | "my_signature"
                            | "signers"
                            | "inbox"
                    ))
                && match cmd {
                    "format" => self.selected.is_some(),
                    "clipboard" => self.clip.is_some(),
                    "split" | "reverse" | "move" | "spread" => self
                        .view
                        .as_ref()
                        .is_some_and(|v| v.pages > 1 && (cmd == "spread" || v.pages_editable)),
                    "extract" | "rotpage" | "insert" | "deletepage" | "merge" => {
                        self.view.as_ref().is_some_and(|v| v.pages_editable)
                    }
                    "compare" => self.docs.len() > 1,
                    "reset" => self
                        .view
                        .as_ref()
                        .is_some_and(|v| v.fields.iter().any(|f| f.editable)),
                    "restore" => true,
                    _ => {
                        !ro || !matches!(n, 2 | 3 | 5 | 7)
                            || matches!(
                                cmd,
                                "fields" | "data" | "comments" | "grid" | "ruler" | "select"
                            )
                    }
                };
            let armed = self.ui.draw == cmd
                || (cmd == "signature" && self.ui.draw == "quick-symbol")
                || (cmd == "advanced_comment" && self.ui.draw.starts_with("measure_"));
            let on = ok
                && (armed
                    || match cmd {
                        "grid" => self.ui.grid,
                        "ruler" => self.ui.rulers,
                        "fields" => self.ui.fields,
                        "actual" => self.zoom == 1.,
                        "width" => self.ui.width_fit,
                        "fit" => self.zoom == 0. && !self.ui.width_fit,
                        "spread" => self.ui.facing,
                        "single" => {
                            !self.ui.facing && !self.ui.compare && self.ui.continuous.flow.is_none()
                        }
                        _ => false,
                    });
            #[cfg(test)]
            appearance::record_layout(ui.ctx(), e.label, r.intersect(display));
            let target = toggle.filter(|_| armed).unwrap_or(ui);
            let hit = target.interact(
                r.intersect(display),
                ui.id().with(("strumento", n, i)),
                if ok { Sense::click() } else { Sense::hover() },
            );
            hit.widget_info(|| WidgetInfo::selected(WidgetType::Button, ok, on, tr(e.label)));
            let hover = appearance::hover(ui.ctx(), hit.id, ok && hit.hovered());
            island_highlight(
                &painter,
                lens.shrink(2.),
                on,
                hover,
                ok && hit.is_pointer_button_down_on(),
            );
            if ok && hit.has_focus() {
                painter.rect_stroke(
                    lens.shrink(1.),
                    (ribbon_radius(lens) - 1.).round() as u8,
                    Stroke::new(2.0_f32, appearance::ui_color(ui.ctx(), BLUE)),
                    StrokeKind::Inside,
                );
            }
            let col = if !ok {
                appearance::ui_color(ui.ctx(), FADE)
            } else if on {
                appearance::color(ui.ctx(), BLUE, BLUE)
            } else {
                appearance::color(ui.ctx(), SLATE, colors.secondary_text)
            };
            // Vector strokes have a nonzero width, including at the nominal
            // edge of the 20-point icon grid. Leave room for focus and rim.
            let icon_box = Rect::from_center_size(pos2(x, RIBBON_ICON_Y), Vec2::splat(20.));
            let shift = if e.icon == "attach" {
                vec2(-0.8, 0.4)
            } else {
                Vec2::ZERO
            };
            icon(
                &painter.with_clip_rect(icon_box),
                e.icon,
                icon_box.center() + shift,
                RIBBON_ICON_SIZE,
                col,
            );
            #[cfg(test)]
            appearance::record_layout(
                ui.ctx(),
                e.icon,
                Rect::from_center_size(icon_box.center() + shift, Vec2::splat(RIBBON_ICON_SIZE)),
            );
            let text_width = painter
                .layout_no_wrap(tr(e.label).to_owned(), FontId::proportional(12.4), col)
                .size()
                .x;
            let text_x = x - if e.arrow { 5. } else { 0. };
            label(
                &painter,
                pos2(text_x, RIBBON_CAPTION_Y),
                e.label,
                12.4,
                if ok && !on {
                    appearance::color(ui.ctx(), Color32::from_rgb(51, 67, 86), colors.text)
                } else {
                    col
                },
            );
            if e.arrow {
                icon(
                    &painter,
                    "down",
                    pos2(text_x + text_width / 2. + 8., RIBBON_CAPTION_Y),
                    12.,
                    col,
                );
            }
            if cmd == "highlight" && ok {
                let rgb = self.ui.highlight_rgb;
                let mark = Rect::from_center_size(pos2(x, RIBBON_ICON_Y + 9.), vec2(15., 3.));
                painter.rect_filled(mark, 1, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                let arrow = Rect::from_min_max(pos2(text_x + text_width / 2. - 2., r.top()), r.max)
                    .intersect(display);
                if arrow.is_positive() {
                    let pick = ui
                        .interact(arrow, hit.id.with("colore"), Sense::click())
                        .on_hover_text(tr("Colore evidenziatore"));
                    #[cfg(test)]
                    interaction::record(ui, "comment-color", pick.rect);
                    if let Some(rgb) = formatting::highlight_menu(ui, &pick, rgb) {
                        self.ui.highlight_rgb = rgb;
                        if self.ui.draw != "highlight" {
                            *act = Some(Action::Cmd("highlight"));
                        }
                    }
                }
            }
            if hit.clicked() && ok {
                *act = Some(if armed && self.edit.is_none() {
                    Action::Clear
                } else {
                    Action::Cmd(cmd)
                });
            }
            let hint = if mac_only {
                "Disponibile solo nella build per macOS"
            } else if cmd.is_empty() {
                "Funzione da sviluppare"
            } else if !ok {
                "Non disponibile in questo stato"
            } else {
                catalog::HELP
                    .iter()
                    .find(|(k, _)| *k == cmd)
                    .map_or(e.label, |(_, s)| s)
            };
            hit.on_hover_text(tr(hint));
        }
        drop(ribbon_slide);
        let zoom = if self.zoom == 0. {
            self.ui
                .sheet_rect
                .zip(self.view.as_ref())
                .map_or(1., |(r, v)| {
                    r.width()
                        / (if v.turn(self.ui.upright, self.ui.angle) % 2 == 1 {
                            v.points.y
                        } else {
                            v.points.x
                        })
                        * 0.75
                        / v.user_unit
                })
        } else {
            self.zoom
        };
        toolbar_surface(
            &p,
            box_at(w - 154., 96., 147., 33.),
            16.5,
            true,
            false,
            0.,
            false,
        );
        if control(
            ui,
            box_at(w - 153., 92., 36., 41.),
            "minus",
            "Riduci zoom",
            true,
            false,
        ) {
            *act = Some(Action::Zoom((zoom - 0.125).max(0.125)));
        }
        let r = box_at(w - 116., 96., 72., 32.);
        let zoom_hit = ui.interact(r, ui.id().with("zoom"), Sense::click());
        {
            let hover = appearance::hover(ui.ctx(), zoom_hit.id, zoom_hit.hovered());
            island_highlight(
                &p,
                r.shrink(2.),
                false,
                hover,
                zoom_hit.is_pointer_button_down_on(),
            );
            if zoom_hit.has_focus() {
                p.rect_stroke(
                    r.shrink(2.),
                    12,
                    Stroke::new(1.5_f32, appearance::ui_color(ui.ctx(), BLUE)),
                    StrokeKind::Inside,
                );
            }
        }
        label(
            &p,
            r.center() - vec2(10., 0.),
            &format!("{:.0}%", zoom * 100.),
            12.,
            INK,
        );
        icon(&p, "down", r.center() + vec2(21., 0.), 17., INK);
        if zoom_hit.clicked() {
            self.ui.zoom_menu = !self.ui.zoom_menu;
        }
        #[cfg(target_os = "macos")]
        if self.ui.zoom_menu && !cfg!(test) {
            self.native_zoom_menu(ui, zoom_hit.rect);
            self.ui.zoom_menu = false;
        }
        if control(
            ui,
            box_at(w - 43., 92., 36., 41.),
            "add",
            "Aumenta zoom",
            true,
            false,
        ) {
            *act = Some(Action::Zoom(zoom + 0.125));
        }
        p.hline(
            0.0..=w,
            137.,
            (
                1_f32,
                appearance::color(
                    ui.ctx(),
                    EDGE,
                    Color32::from_rgba_unmultiplied(85, 76, 65, 38),
                ),
            ),
        );
    }
    fn document_tabs(&mut self, ui: &mut Ui, w: f32, act: &mut Option<Action>) {
        let p = ui.painter().clone();
        let colors = appearance::palette(ui.ctx());
        let edge = appearance::color(
            ui.ctx(),
            EDGE,
            Color32::from_rgba_unmultiplied(85, 76, 65, 38),
        );
        p.hline(0.0..=w, 177., (1_f32, edge));
        if self.ui.empty {
            return;
        }
        let mut x = 41.;
        let visible = (((w - 134.) / 95.).floor() as usize).max(1);
        let many = self.docs.len() > visible;
        let tw = ((w - 134.) / self.docs.len().min(visible) as f32).max(85.);
        self.ui.tab_start = self
            .ui
            .tab_start
            .min(self.docs.len().saturating_sub(visible));
        if many {
            if control(
                ui,
                box_at(w - 109., 141., 32., 32.),
                "prev",
                "Documenti precedenti",
                self.ui.tab_start > 0,
                false,
            ) {
                self.ui.tab_start -= 1;
            }
            if control(
                ui,
                box_at(w - 77., 141., 32., 32.),
                "next",
                "Altri documenti",
                self.ui.tab_start + visible < self.docs.len(),
                false,
            ) {
                self.ui.tab_start += 1;
            }
        }
        let tabs: Vec<_> = self
            .docs
            .iter()
            .enumerate()
            .skip(self.ui.tab_start)
            .take(visible)
            .map(|(i, d)| {
                let dirty = d.dirty();
                let text = format!("{}{}", d.name, if dirty { "*" } else { "" });
                let width = (p
                    .layout_no_wrap(text.clone(), FontId::proportional(12.5), INK)
                    .size()
                    .x
                    + TAB_LEFT
                    + TAB_RIGHT)
                    .clamp(93., 220.)
                    .min(tw);
                let r = box_at(x, 138., width, 40.);
                x = r.right();
                (i, d, dirty, text, r)
            })
            .collect();
        for (_, _, _, _, r) in &tabs {
            toolbar_surface(&p, r.shrink2(vec2(3., 4.)), 16., true, false, 0., false);
        }
        if let Some((_, _, _, _, r)) = tabs.iter().find(|t| t.0 == self.active) {
            let bounds = r.shrink2(vec2(3., 4.));
            let lens = appearance::travel(ui.ctx(), "document-tabs", bounds);
            let clip = box_at(41., 138., (x - 41.).max(0.), 40.);
            let active = p.with_clip_rect(clip);
            if !appearance::glass_surface(&active, lens, 16., colors.selected) {
                active.rect_filled(lens, 16, colors.selected);
                active.rect_stroke(
                    lens,
                    16,
                    (1., appearance::ui_color(ui.ctx(), BLUE)),
                    StrokeKind::Inside,
                );
            }
        }
        for (i, d, dirty, text, r) in tabs {
            let (title, close) = document_tab_parts(r);
            let mut body = r;
            if self.active == i {
                body.max.x = title.right();
            }
            let hit = ui.interact(body, ui.id().with(("document", d.id)), Sense::click());
            hit.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, true, self.active == i, &text)
            });
            #[cfg(test)]
            appearance::record_layout(ui.ctx(), &text, r);
            let hover = appearance::hover(ui.ctx(), hit.id, self.active != i && hit.hovered());
            if self.active != i && hover > 0. {
                p.rect_filled(
                    r.shrink2(vec2(4., 5.)),
                    15,
                    colors.hover.gamma_multiply(hover),
                );
            }
            if hit.clicked() {
                *act = Some(Action::Switch(i));
            }
            if hit.has_focus() {
                p.rect_stroke(
                    r.shrink2(vec2(5., 6.)),
                    14,
                    Stroke::new(2_f32, appearance::accent(ui.ctx())),
                    StrokeKind::Inside,
                );
            }
            let color = appearance::color(ui.ctx(), INK, colors.text);
            let mut show_close = false;
            if i == self.active {
                let button = ui.interact(
                    close,
                    ui.id().with(("document-close", d.id)),
                    Sense::click(),
                );
                #[cfg(test)]
                appearance::record_layout(ui.ctx(), "Chiudi documento", close);
                button.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, true, "Chiudi documento")
                });
                let hover = appearance::hover(ui.ctx(), button.id, button.hovered());
                let center = close.center();
                show_close = ui.rect_contains_pointer(r) || button.has_focus() || hover > 0.;
                if show_close {
                    if hover > 0. {
                        let alpha = if button.is_pointer_button_down_on() {
                            0.24
                        } else {
                            0.13
                        };
                        p.circle_filled(center, 8.5, color.gamma_multiply(hover * alpha));
                    }
                    if button.has_focus() {
                        p.circle_stroke(center, 9., (1.5, appearance::ui_color(ui.ctx(), BLUE)));
                    }
                    icon(&p, "close", center, 15., color);
                }
                if button.clicked() {
                    *act = Some(Action::Close);
                }
                button.on_hover_text(tr("Chiudi documento"));
            }
            let bounds = tab_caption_bounds(r, show_close);
            let (caption, mark) = document_title(&p, &d.name, dirty, bounds.width(), color);
            let clipped = p.with_clip_rect(bounds);
            let mut left = tab_caption_origin(bounds, &caption, mark.as_deref());
            for galley in [Some(caption), mark].into_iter().flatten() {
                let area = Align2::LEFT_CENTER.anchor_size(left, galley.size());
                left.x = area.right();
                clipped.galley(area.min, galley, color);
            }
            hit.on_hover_text(text);
        }
    }
    pub(super) fn home_ui(&mut self, ui: &mut Ui, act: &mut Option<Action>) {
        let avail = ui.available_size();
        let w = avail.x;
        let h = avail.y;
        let s = ((h - 76.) / 788.).clamp(0.60, 1.);
        let x = (w * 0.065).clamp(28., 160.);
        let y = ui.min_rect().top() + ((h - 788. * s) * 0.5).clamp(16., 49.);
        let p = ui.painter().clone();
        for (i, (caption, id, c)) in [
            ("Apri PDF", "tile-open", "open"),
            ("Converti in PDF", "tile-file", "convert"),
            ("Unisci file in PDF", "tile-combine", "mergehome"),
            ("Crea da vuoto", "tile-new", "new"),
            ("PDF a Word", "tile-word", "docx"),
            ("PDF a Excel", "tile-excel", "xlsx"),
            ("Aggiungi\ncommento", "tile-comment", "comment"),
            ("Proteggi il tuo\nPDF", "tile-lock", "protect"),
            ("In lotto", "tile-batch", "batch"),
            ("Personalizza", "tile-settings", "settings"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = box_at(
                x + (i % 2) as f32 * 160. * s,
                y + (i / 2) as f32 * 160. * s,
                148. * s,
                148. * s,
            );
            let res = ui.interact(r, ui.id().with(("tile", i)), Sense::click());
            let glass = appearance::current(ui.ctx()) == appearance::ThemeMode::Glass;
            let hover = appearance::hover(ui.ctx(), res.id, res.hovered() || res.has_focus());
            let mut glyph = SLATE;
            if glass {
                let radius = (s * 24.).clamp(14., 24.);
                let colors = appearance::palette(ui.ctx());
                let pressed = res.is_pointer_button_down_on();
                let corner = CornerRadius::same(radius.round() as u8);
                if appearance::optical(ui.ctx()) {
                    let shadow = epaint::Shadow {
                        offset: [0, (2. + hover * 2.) as i8],
                        blur: 10,
                        spread: 0,
                        color: Color32::from_black_alpha(if appearance::dark(ui.ctx()) {
                            50
                        } else {
                            16
                        }),
                    };
                    p.add(shadow.as_shape(r, corner));
                }
                appearance::glass_surface(
                    &p,
                    r,
                    radius,
                    if pressed {
                        colors.selected
                    } else {
                        colors.panel
                    },
                );
                if hover > 0. {
                    p.rect_filled(r, corner, colors.hover.gamma_multiply(hover * 0.62));
                    p.rect_stroke(
                        r,
                        corner,
                        (
                            1.,
                            appearance::accent(ui.ctx()).gamma_multiply(hover * 0.68),
                        ),
                        StrokeKind::Inside,
                    );
                    glyph = BLUE;
                }
            } else {
                let radius = (s * 24.).clamp(14., 24.).round() as u8;
                outline(&p, r, radius, WHITE);
                if hover > 0. {
                    p.rect_filled(
                        r,
                        radius,
                        appearance::ui_color(ui.ctx(), TINT).gamma_multiply(hover),
                    );
                    p.rect_stroke(
                        r,
                        radius,
                        (
                            1.,
                            appearance::ui_color(ui.ctx(), BLUE).gamma_multiply(hover),
                        ),
                        StrokeKind::Inside,
                    );
                    glyph = BLUE;
                }
            }
            if !id.is_empty() {
                let lift = if appearance::can_animate(ui.ctx()) {
                    hover * 1.6
                } else {
                    0.
                };
                icon(
                    &p.with_clip_rect(p.clip_rect().intersect(r)),
                    id,
                    r.center() - vec2(0., 19. * s + lift),
                    32. * s,
                    glyph,
                );
            }
            label(
                &p,
                r.center() + vec2(0., if id.is_empty() { 0. } else { 27. * s }),
                caption,
                (14. * s).max(11.),
                INK,
            );
            if res.clicked() {
                match c {
                    "open" => *act = Some(Action::Open),
                    "comment" | "protect" => {
                        self.ui.tab = if c == "comment" { 5 } else { 6 };
                        self.modify = true;
                        *act = Some(if self.ui.empty {
                            Action::Open
                        } else {
                            Action::Tab(self.ui.tab)
                        });
                    }
                    "" => {
                        self.error = true;
                        self.status = "Funzione da sviluppare.".into();
                        self.ui.tip = Some(ui.input(|i| i.time) + 3.);
                    }
                    _ => *act = Some(Action::Cmd(c)),
                }
            }
            if c.is_empty() {
                res.on_hover_text(tr("Funzione da sviluppare"));
            }
        }
        let center = pos2((w + x + 308. * s) * 0.5, ui.min_rect().top() + h * 0.36);
        if self.ui.recent.is_empty() {
            for n in -5i32..=5 {
                let color = Color32::from_black_alpha((16 - 2 * n.abs()) as u8);
                let d = n as f32 * 25.;
                p.line_segment(
                    [center + vec2(d, -90.), center + vec2(d, 90.)],
                    (1_f32, color),
                );
                if n.abs() < 4 {
                    p.line_segment(
                        [center + vec2(-140., d), center + vec2(140., d)],
                        (1_f32, color),
                    );
                }
            }
            let (paper, signature) = home_accents(ui.ctx());
            for (dx, dy, size, color) in [
                (-32., 35., 60., paper),
                (-34., -22., 81., WHITE),
                (26., 0., 85., signature),
                (-25., 4., 43., INK),
            ] {
                p.rect_filled(
                    Rect::from_center_size(center + vec2(dx, dy), Vec2::splat(size)),
                    12,
                    color,
                );
            }
            label(&p, center + vec2(-25., 4.), "A", 28., WHITE);
            icon(&p, "sign", center + vec2(27., 0.), 38., WHITE);
            label(
                &p,
                center + vec2(0., 130.),
                "Nessun documento recente",
                18.,
                INK,
            );
            label(
                &p,
                center + vec2(0., 187.),
                "Tutti i documenti aperti di recente vengono\nvisualizzati qui.",
                15.,
                INK,
            );
        } else {
            label(&p, center - vec2(0., 150.), "Documenti recenti", 20., INK);
            for (i, path) in self.ui.recent.iter().take(7).enumerate() {
                let r = Rect::from_center_size(
                    center + vec2(0., -92. + i as f32 * 42.),
                    vec2(350., 38.),
                );
                if ui
                    .put(
                        r,
                        Button::new(path.file_name().unwrap_or_default().to_string_lossy()),
                    )
                    .clicked()
                {
                    *act = Some(Action::Choose(i));
                }
            }
        }
        let btn = Rect::from_center_size(center + vec2(0., (h * 0.48).min(251.)), vec2(200., 40.));
        if ui
            .put(
                btn,
                Button::new(RichText::new(tr("Apri un file")).color(WHITE).size(14.))
                    .fill(appearance::primary(ui.ctx())),
            )
            .clicked()
        {
            *act = Some(Action::Open);
        }
    }

    pub(super) fn panels(&mut self, ctx: &Context, act: &mut Option<Action>) {
        self.prepare_text_dimensions();
        #[cfg(target_os = "macos")]
        let can_turn = self.can_rotate_page();
        let Some(v) = &self.view else { return };
        let (page, n) = (self.current().page, v.pages);
        if v.encrypted {
            workflows::encrypted_banner(ctx, act);
        }
        let left_reveal = appearance::transition(
            ctx,
            "pages",
            if self.ui.bookmarks_open {
                2
            } else {
                self.ui.sidebar as usize
            },
        );
        let right_reveal = appearance::transition(
            ctx,
            "details",
            if self.ui.search_open {
                2
            } else {
                self.ui.properties as usize
            },
        );
        if self.ui.sidebar || self.ui.bookmarks_open {
            let bytes = self.current().history.current().clone();
            SidePanel::left("miniature")
                .resizable(true)
                .default_width(199.)
                .width_range(148.0..=325.)
                .frame(
                    Frame::new()
                        .fill(appearance::color(
                            ctx,
                            WHITE,
                            appearance::palette(ctx).sidebar,
                        ))
                        .inner_margin(Margin {
                            left: 40,
                            right: 8,
                            top: 8,
                            bottom: 0,
                        }),
                )
                .show(ctx, |ui| {
                    appearance::inspector(ui);
                    appearance::record_region(
                        ctx,
                        ui.max_rect().expand2(vec2(8., 8.)),
                        0.,
                        glass::Role::Sidebar,
                    );
                    let _slide = appearance::slide(ui, left_reveal, vec2(-9., 0.));
                    ui.multiply_opacity(0.60 + 0.40 * left_reveal);
                    if self.ui.bookmarks_open {
                        ui.heading(tr("Segnalibri"));
                        ui.add_space(6.);
                        if ui
                            .add_enabled(v.pages_editable, Button::new(tr("+ Aggiungi")).wrap())
                            .on_hover_text(tr("Aggiungi un segnalibro alla pagina corrente"))
                            .clicked()
                        {
                            *act = Some(Action::Cmd("bookmark-add"));
                        }
                        ui.separator();
                        let files=self.ui.attachments.get_or_insert_with(||self.engine.attachments(&bytes).map_err(|e|e.to_string()));
                        let bookmark_height=if files.as_ref().is_ok_and(|list|list.is_empty()) {(ui.available_height()-56.).max(40.)}else{(ui.available_height()*0.52).max(40.)};
                        let rows = self.ui.bookmarks.get_or_insert_with(|| {
                            self.engine.bookmarks(&bytes).map_err(|e| e.to_string())
                        });
                        match rows {
                            Err(error) => {
                                ui.label(tr(error.as_str()));
                            }
                            Ok(rows) if rows.is_empty() => {
                                ui.small(tr("Nessun segnalibro."));
                            }
                            Ok(rows) => {
                                ScrollArea::vertical()
                                    .id_salt("segnalibri-pdf")
                                    .max_height(bookmark_height)
                                    .show(ui, |ui| {
                                        for (i, entry) in rows.iter().enumerate() {
                                            ui.push_id(i, |ui| {
                                                ui.horizontal_top(|ui| {
                                                    ui.add_space(6. * entry.depth.min(5) as f32);
                                                    let edit=ui.add_enabled(v.pages_editable,Button::new("").min_size(vec2(22.,22.))).on_hover_text(tr("Rinomina segnalibro…"));
                                                    crate::icons::icon(ui.painter(), "pen",edit.rect.center(),14.,appearance::ui_color(ui.ctx(),SLATE));
                                                    if edit.clicked(){
                                                        *act=Some(Action::RenameBookmark(i));
                                                    }
                                                    let title = match entry.page {
                                                        Some(target) => format!(
                                                            "{}   {}",
                                                            target + 1,
                                                            entry.title
                                                        ),
                                                        None => entry.title.clone(),
                                                    };
                                                    if ui
                                                        .add_enabled(
                                                            entry.page.is_some(),
                                                            Button::selectable(
                                                                entry.page == Some(page),
                                                                title,
                                                            )
                                                            .wrap(),
                                                        )
                                                        .clicked()
                                                    {
                                                        *act = entry.page.map(Action::Page);
                                                    }
                                                });
                                            });
                                        }
                                    });
                            }
                        }
                        ui.separator();
                        ui.heading(tr("Allegati"));
                        match files {
                            Err(error)=>{ui.small(tr(error.as_str()));}
                            Ok(items) if items.is_empty()=>{ui.small(tr("Nessun allegato."));}
                            Ok(items)=> {
                                ScrollArea::vertical().id_salt("allegati-pdf").show(ui,|ui|{
                                    for (i,item) in items.iter().enumerate(){
                                        ui.push_id(i,|ui|{
                                            ui.label(RichText::new(&item.name).strong());
                                            ui.horizontal_wrapped(|ui|{
                                                if ui.small_button("Estrai…").on_hover_text(tr("Salva una copia senza aprirla")).clicked(){
                                                    *act=Some(Action::ExtractAttachment(i));
                                                }
                                                if ui.add_enabled(v.pages_editable,Button::new(tr("Sostituisci…")).small()).on_hover_text(tr("Mantiene il nome dell’allegato nel PDF")).clicked(){
                                                    *act=Some(Action::ReplaceAttachment(i));
                                                }
                                            });
                                            ui.separator();
                                        });
                                    }
                                });
                            }
                        }
                        return;
                    }
                    ui.heading(tr("Pagine"));
                    ScrollArea::vertical().show_rows(ui, 165., n as usize, |ui, range| {
                        self.ui
                            .thumbs
                            .prepare(ctx, &self.engine, &bytes, page, range.clone());
                        for k in range {
                            let i = k as i32;
                            let (r, hit) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 164.),
                                Sense::click(),
                            );
                            hit.widget_info(|| {
                                WidgetInfo::selected(
                                    WidgetType::SelectableLabel,
                                    true,
                                    page == i,
                                    studio_pdf::localized!("Pagina {} di {n}" => "Page {} of {n}", i + 1),
                                )
                            });
                            if page == i || hit.hovered() {
                                let colors = appearance::palette(ctx);
                                if !appearance::glass_surface(
                                    ui.painter(),
                                    r,
                                    16.,
                                    if page == i {
                                        colors.selected
                                    } else {
                                        colors.hover
                                    },
                                ) {
                                    ui.painter()
                                        .rect_filled(r, 4, appearance::ui_color(ctx, TINT));
                                }
                            }
                            if hit.has_focus() {
                                ui.painter().rect_stroke(
                                    r.shrink(2.),
                                    12,
                                    Stroke::new(2_f32, appearance::accent(ctx)),
                                    StrokeKind::Inside,
                                );
                            }
                            if let Some(tex) = self.ui.thumbs.texture(i) {
                                let size = tex.size_vec2();
                                let scale = ((r.width() - 16.) / size.x).min(124. / size.y);
                                let rr = Rect::from_center_size(
                                    r.center() - vec2(0., 10.),
                                    size * scale,
                                );
                                ui.painter().image(
                                    tex.id(),
                                    rr,
                                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                                    WHITE,
                                );
                                ui.painter().rect_stroke(
                                    rr,
                                    1,
                                    Stroke::new(1_f32, EDGE),
                                    StrokeKind::Outside,
                                );
                            }
                            label(
                                ui.painter(),
                                r.center() + vec2(0., 66.),
                                &(i + 1).to_string(),
                                13.,
                                INK,
                            );
                            if hit.clicked() && !context_click(&hit) {
                                *act = Some(Action::Page(i));
                            }
                            #[cfg(target_os = "macos")]
                            if context_click(&hit) && !cfg!(test) {
                                use native_menu::MenuEntry;
                                self.ui.native_thumbnail = Some(i);
                                if page == i {
                                    let editable =
                                        self.view.as_ref().is_some_and(|v| v.pages_editable);
                                    native_menu::popup_at_cursor(&[
                                        MenuEntry::item("Inserimento…", "insert", editable),
                                        MenuEntry::item("Estrai…", "extract", editable),
                                        MenuEntry::item("Muovi…", "move", editable),
                                        MenuEntry::Submenu {
                                            title: "Ruota pagina",
                                            items: &native_menu::page_rotation_entries(can_turn),
                                        },
                                        MenuEntry::Separator,
                                        MenuEntry::item("Elimina pagina…", "deletepage", editable),
                                    ]);
                                } else {
                                    native_menu::popup_at_cursor(&[MenuEntry::item(
                                        "Vai alla pagina",
                                        "thumbnail-go",
                                        true,
                                    )]);
                                }
                            }
                            if !cfg!(target_os = "macos") || cfg!(test) {
                                hit.context_menu(|ui| {
                                    if page == i {
                                        for (txt, cmd) in [
                                            ("Inserimento", "insert"),
                                            ("Estrai", "extract"),
                                            ("Muovi", "move"),
                                            ("Ruota a sinistra di 90°", "rotpage-left"),
                                            ("Ruota a destra di 90°", "rotpage"),
                                            ("Ruota di 180°", "rotpage-half"),
                                            ("Elimina pagina", "deletepage"),
                                        ] {
                                            action_button(ui, txt, Action::Cmd(cmd), act);
                                        }
                                    } else if ui.button(tr("Vai alla pagina")).clicked() {
                                        *act = Some(Action::Page(i));
                                        ui.close();
                                    }
                                });
                            }
                        }
                    });
                });
        }
        if self.ui.properties || self.ui.search_open {
            let can_rotate = !self.rotation_locked();
            let filename = self.current().name.clone();
            let size = self.current().history.current().len();
            SidePanel::right("destra")
                .resizable(false)
                .exact_width(290.)
                .frame(
                    Frame::new()
                        .fill(appearance::color(
                            ctx,
                            WHITE,
                            appearance::palette(ctx).panel,
                        ))
                        .inner_margin(Margin {
                            left: 12,
                            right: 45,
                            top: 12,
                            bottom: 8,
                        }),
                )
                .show(ctx, |ui| {
                    appearance::inspector(ui);
                    appearance::record_region(ctx, ui.max_rect(), 0., glass::Role::Sidebar);
                    let _slide=appearance::slide(ui,right_reveal,vec2(9.,0.));
                    ui.multiply_opacity(0.60 + 0.40 * right_reveal);
                    if self.ui.search_open {
                        ui.horizontal(|ui| {
                            ui.heading(tr("Cerca"));
                            if ui.small_button("×").clicked() {
                                self.ui.search_open = false;
                                self.ui.hit_index = None;
                            }
                        });
                        let resp = ui.text_edit_singleline(&mut self.ui.query);
                        if self.ui.focus_search {
                            resp.request_focus();
                            self.ui.focus_search = false;
                        }
                        ui.horizontal(|ui| {
                            if ui.button(tr("Cerca")).clicked()
                                || resp.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter))
                            {
                                *act = Some(Action::Search);
                            }
                            if ui.button("‹").clicked() {
                                *act = Some(Action::ScrollHit(-1));
                            }
                            if ui.button("›").clicked() {
                                *act = Some(Action::ScrollHit(1));
                            }
                        });
                        if ui.add_enabled(
                            self.modify && self.view.as_ref().is_some_and(|v| !v.read_only),
                            Button::new(tr("Trova e sostituisci…")),
                        ).on_disabled_hover_text(tr("Attiva Modifica su un PDF modificabile.")).clicked() {
                            *act = Some(Action::Cmd("find-replace"));
                        }
                        ui.label(studio_pdf::localized!("{} risultati" => "{} results", self.ui.hits.len()));
                        let result_height = if self.ui.properties {
                            (ui.available_height() - 260.).clamp(35., 380.)
                        } else {
                            380.
                        };
                        ScrollArea::vertical().max_height(result_height).show(ui, |ui| {
                            for (i, hit) in self.ui.hits.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        self.ui.hit_index == Some(i),
                                        format!("{}   {}", hit.page + 1, hit.text),
                                    )
                                    .clicked()
                                {
                                    self.ui.hit_index = Some(i);
                                    *act = Some(Action::ScrollHit(0));
                                }
                            }
                        });
                    }
                    if self.ui.properties {
                        ui.heading(tr("Proprietà"));
                        ui.separator();
                        ScrollArea::vertical()
                            .id_salt(("proprieta-documento", self.ui.text_dimensions.is_some()))
                            .show(ui, |ui| {
                                if self.modify && !v.read_only && self.edit.is_none()
                                    && (self.selected.is_some() || !self.ui.mix.is_empty())
                                    && self.ui.image_edit.as_ref().is_none_or(|editor| !editor.open)
                                {
                                    ui.add_enabled_ui(can_rotate,|ui|{
                                        rotation_ui::controls(ui, &mut self.ui.rotation_degrees, act);
                                    });
                                    ui.separator();
                                }
                                if let Some(dimensions) = &mut self.ui.text_dimensions {
                                    dimensions.show(ui, v.logical_points(), act);
                                    ui.add_space(6.);
                                    ui.separator();
                                    ui.strong(tr("Documento"));
                                }
                                ui.label(format!("{filename}.pdf"));
                                ui.label(studio_pdf::localized!("{size} byte" => "{size} bytes"));
                                ui.label(studio_pdf::localized!("Pagina {} di {n}" => "Page {} of {n}", page + 1));
                                ui.label(format!("{:.1} × {:.1} pt", v.points.x * v.user_unit, v.points.y * v.user_unit));
                                ui.label(studio_pdf::localized!("{} campi" => "{} fields", v.fields.iter().filter(|f| !f.ink_signature).count()));
                                if self.modify && !v.read_only && !v.graphics.is_empty() {
                                    ui.collapsing(studio_pdf::localized!("Elementi grafici ({})" => "Graphics ({})",v.graphics.len()),|ui|{
                                        ui.small(tr("Scegli dall’elenco anche le forme sovrapposte e gli sfondi a tutta pagina."));
                                        ScrollArea::vertical().id_salt(("elenco-grafiche",page)).max_height(232.).show_rows(ui,22.,v.graphics.len(),|ui,range|{
                                            for i in range {
                                                let g=&v.graphics[i];
                                                let [l,b,r,t]=g.bounds;
                                                let name=if (r-l)*(t-b)>0.75*v.points.x*v.points.y {"Sfondo"} else if g.indices.len()>1 {"Gruppo"} else {"Forma"};
                                                let text=format!("{} · {}  {:.0} × {:.0} pt",i+1,name,r-l,t-b);
                                                if ui.add_sized([ui.available_width(),22.], Button::selectable(self.ui.graphic.as_ref().is_some_and(|s|s.index==i),text).truncate()).on_hover_text(studio_pdf::localized!("Posizione sulla pagina in punti ({l:.1}, {b:.1})" => "Position on page in points ({l:.1}, {b:.1})")).clicked(){
                                                    *act=Some(Action::GraphicPick(i,false));
                                                }
                                            }
                                        });
                                    });
                                }
                                if v.read_only {
                                    ui.label(if v.pages_editable {
                                        tr("Geometria della pagina non supportata. Restano disponibili le operazioni sulle pagine e i segnalibri.")
                                    } else {
                                        "Pagina in sola lettura"
                                    });
                                }
                                for (i, f) in v.fields.iter().enumerate().filter(|(_,field)| !field.ink_signature) {
                                    if ui.button(format!("{}   {}", f.name, f.value)).clicked() {
                                        *act = Some(Action::Form(i));
                                    }
                                }
                            });
                    }
                });
        }
    }
    pub(super) fn overlays(&mut self, ctx: &Context, act: &mut Option<Action>) {
        let w = ctx.content_rect().width();
        let h = ctx.content_rect().height();
        if !self.ui.home && !self.ui.empty {
            let properties_tip = if self.text_size_target().is_some() {
                "Proprietà · Dimensioni testo"
            } else {
                "Proprietà"
            };
            for (i, buttons) in [
                vec![
                    ("panel", "Pagine", "sidebar"),
                    ("bookmark", "Segnalibri", "bookmarks"),
                ],
                vec![
                    ("search", "Cerca", "search"),
                    ("open", "Apri file", "open"),
                    ("sliders", properties_tip, "properties"),
                ],
            ]
            .iter()
            .enumerate()
            {
                Area::new(Id::new(("laterale", i)))
                    .fixed_pos(rail_origin(i, w))
                    .movable(false)
                    .order(Order::Middle)
                    .show(ctx, |ui| {
                        let r = ui
                            .allocate_exact_size(
                                vec2(41., 40. * buttons.len() as f32),
                                Sense::hover(),
                            )
                            .0;
                        ui.painter()
                            .rect_filled(r, 0, appearance::palette(ctx).canvas);
                        for (j, &(ic, tip, cmd)) in buttons.iter().enumerate() {
                            if control(
                                ui,
                                box_at(r.left() + 1., r.top() + j as f32 * 40., 39., 39.),
                                ic,
                                tip,
                                !cmd.is_empty(),
                                false,
                            ) {
                                *act = Some(if cmd == "open" {
                                    Action::Open
                                } else {
                                    Action::Cmd(cmd)
                                });
                            }
                        }
                    });
            }
            if self.ui.continuous.flow.is_none() {
                let page = self.current().page;
                let pages = self.view.as_ref().map_or(1, |v| v.pages);
                let x = (w - 186. - (w * 0.062).max(46.))
                    - if self.ui.properties || self.ui.search_open {
                        270.
                    } else {
                        0.
                    };
                Area::new("indicatore".into())
                    .fixed_pos(pos2(x, h - 36. - (h * 0.05).clamp(16., 71.)))
                    .movable(false)
                    .show(ctx, |ui| {
                        let r = ui.allocate_exact_size(vec2(186., 36.), Sense::hover()).0;
                        let classic_col = if ui.rect_contains_pointer(r) {
                            INK
                        } else {
                            Color32::from_gray(128)
                        };
                        let colors = appearance::palette(ctx);
                        let col = appearance::color(ctx, classic_col, colors.secondary_text);
                        appearance::record_region(ctx, r, 18., glass::Role::Floating);
                        if !appearance::glass_surface(ui.painter(), r, 18., colors.status) {
                            ui.painter().rect(
                                r,
                                18,
                                colors.status,
                                (1., colors.edge),
                                StrokeKind::Inside,
                            );
                        }
                        if control(
                            ui,
                            box_at(r.left() + 2., r.top() + 2., 32., 32.),
                            "prev",
                            "Pagina precedente",
                            self.page_step(-1).is_some(),
                            false,
                        ) {
                            *act = self.page_step(-1);
                        }
                        let edit = ui.put(
                            box_at(r.left() + 48., r.top() + 7., 34., 24.),
                            TextEdit::singleline(&mut self.ui.goto)
                                .font(FontId::proportional(15.))
                                .text_color(col)
                                .frame(false),
                        );
                        if edit.lost_focus() {
                            if let Ok(k) = self.ui.goto.parse::<i32>() {
                                if k > 0 && k <= pages {
                                    *act = Some(Action::Page(k - 1));
                                }
                            }
                            self.ui.goto = (page + 1).to_string();
                        }
                        label(
                            ui.painter(),
                            r.center() + vec2(6., 0.),
                            &format!("/  {pages}"),
                            15.,
                            col,
                        );
                        if control(
                            ui,
                            box_at(r.right() - 34., r.top() + 2., 32., 32.),
                            "next",
                            "Pagina successiva",
                            self.page_step(1).is_some(),
                            false,
                        ) {
                            *act = self.page_step(1);
                        }
                    });
            }
            let mixed = !self.ui.mix.is_empty();
            let signature = self.ui.signature_widget.is_some();
            let prepare_text = !mixed
                && !signature
                && self.ui.graphic.is_none()
                && self.ui.tab == 3
                && self.modify
                && self.selected.is_none()
                && matches!(self.ui.draw, "" | "text")
                && self.view.as_ref().is_some_and(|v| !v.read_only);
            if signature || mixed || self.selected.is_some() || self.edit.is_some() || prepare_text
            {
                let text_selected = self.selected.as_ref().is_some_and(|selection| {
                    self.view.as_ref().is_some_and(|v| v.text_row(selection))
                });
                let formatting = self.edit.is_some() || text_selected || prepare_text;
                let multi = self.selected.as_ref().is_some_and(|s| s.count() > 1);
                let image = self.selected.as_ref().is_some_and(|s| {
                    s.count() == 1
                        && self
                            .view
                            .as_ref()
                            .is_some_and(|v| matches!(v.items[s.indices()[0]].kind, Kind::Image))
                });
                let width = if formatting {
                    700.
                } else if mixed {
                    310.
                } else if multi {
                    702.
                } else if image {
                    535.
                } else {
                    344.
                };
                Area::new("azioni-oggetto".into())
                    .fixed_pos(pos2((w - width) * 0.5, 179.))
                    .movable(false)
                    .show(ctx, |ui| {
                        let is_glass = appearance::current(ctx) == appearance::ThemeMode::Glass;
                        let lens_slot = lens::available(ctx).then(|| ui.painter().add(Shape::Noop));
                        let panel = appearance::palette(ctx).panel;
                        let toolbar = Frame::new()
                            .fill(if lens_slot.is_some() {
                                Color32::TRANSPARENT
                            } else {
                                appearance::color(ctx, WHITE, panel)
                            })
                            .stroke((
                                1_f32,
                                appearance::color(ctx, EDGE, appearance::palette(ctx).edge),
                            ))
                            .inner_margin(7)
                            .corner_radius(18)
                            .shadow(if is_glass {
                                epaint::Shadow {
                                    offset: [0, 7],
                                    blur: 24,
                                    spread: 0,
                                    color: Color32::from_rgba_unmultiplied(57, 48, 41, 38),
                                }
                            } else {
                                epaint::Shadow {
                                    offset: [0, 3],
                                    blur: 12,
                                    spread: 0,
                                    color: Color32::from_black_alpha(20),
                                }
                            })
                            .show(ui, |ui| {
                                ui.set_min_width((width - 14.).min(ui.available_width()));
                                ui.horizontal(|ui| {
                                    if formatting {
                                        self.formatting_bar(ui, act);
                                    } else if signature {
                                        let ink = self
                                            .ui
                                            .signature_widget
                                            .and_then(|i| self.view.as_ref()?.fields.get(i))
                                            .is_some_and(|f| f.ink_signature);
                                        ui.label(if ink {
                                            "Firma grafica"
                                        } else {
                                            "Campo firma vuoto"
                                        });
                                        ui.separator();
                                        if ink {
                                            for (label, cmd) in [
                                                ("Riduci", "ink-shrink"),
                                                ("Ingrandisci", "ink-grow"),
                                            ] {
                                                if ui.button(label).clicked() {
                                                    *act = Some(Action::Cmd(cmd));
                                                }
                                            }
                                        } else if ui.button(tr("Rinomina…")).clicked() {
                                            *act = Some(Action::Cmd("rename-sigfield"));
                                        }
                                        if ui.button(tr("Elimina")).clicked() {
                                            *act = Some(Action::Cmd("delete"));
                                        }
                                    } else if mixed {
                                        ui.label(studio_pdf::localized!("{} elementi" => "{} items", self.ui.mix.len()));
                                        ui.separator();
                                        self.group_button(ui, act);
                                        ui.weak("Trascina per spostare");
                                    } else if multi {
                                        self.group_button(ui, act);
                                        ui.separator();
                                        use studio_pdf::Arrangement::*;
                                        let count = self.selected.as_ref().unwrap().count();
                                        for (glyph, name, how) in [
                                            ("bottom", "Allinea in basso", Bottom),
                                            ("middle", "Centra in verticale", Middle),
                                            ("top", "Allinea in alto", Top),
                                            ("left", "Allinea a sinistra", Left),
                                            ("center", "Centra in orizzontale", Center),
                                            ("right", "Allinea a destra", Right),
                                            ("spacex", "Distribuisci in orizzontale", SpaceX),
                                            ("spacey", "Distribuisci in verticale", SpaceY),
                                            ("flipx", "Capovolgi orizzontalmente", FlipX),
                                            ("flipy", "Capovolgi verticalmente", FlipY),
                                        ] {
                                            if matches!(how, SpaceX | FlipX) {
                                                ui.separator();
                                            }
                                            let (r, _) = ui.allocate_exact_size(
                                                vec2(26., 26.),
                                                Sense::hover(),
                                            );
                                            if control(
                                                ui,
                                                r,
                                                glyph,
                                                name,
                                                count >= 3 || !matches!(how, SpaceX | SpaceY),
                                                false,
                                            ) {
                                                *act = Some(Action::Arrange(how));
                                            }
                                        }
                                        ui.separator();
                                        if ui.button(tr("Copia")).clicked() {
                                            *act = Some(Action::Copy);
                                        }
                                        if ui.button(tr("Taglia")).clicked() {
                                            *act = Some(Action::Cmd("cut"));
                                        }
                                        if ui.button(tr("Elimina")).clicked() {
                                            *act = Some(Action::Cmd("delete"));
                                        }
                                    } else if image {
                                        let form = self.selected.as_ref().is_some_and(|s| {
                                            self.view
                                                .as_ref()
                                                .is_some_and(|v| v.items[s.indices()[0]].photo_form)
                                        });
                                        if ui.button(tr("Modifica immagine")).clicked() {
                                            *act = Some(Action::Cmd("imageproperties"));
                                        }
                                        for (glyph, name, cmd) in [
                                            ("crop", "Ritaglia", "cropimage"),
                                            ("photo", "Tagliare", "cut"),
                                            ("ocr", "Automatico OCR", "ocrselected"),
                                            ("sliders", "Opzioni OCR", "ocrsettings"),
                                        ] {
                                            if cmd == "ocrselected" {
                                                ui.separator();
                                            }
                                            let ok = (cfg!(target_os = "macos")
                                                || !cmd.starts_with("ocr"))
                                                && !(form && cmd == "ocrselected");
                                            let (r, _) = ui.allocate_exact_size(
                                                vec2(24., 26.),
                                                Sense::hover(),
                                            );
                                            let pressed = control(ui, r, glyph, name, ok, false);
                                            if ui
                                                .add_enabled(ok, Button::new(tr(name)).frame(false))
                                                .clicked()
                                                || pressed
                                            {
                                                *act = Some(Action::Cmd(cmd));
                                            }
                                        }
                                        ui.separator();
                                        if ui.button(tr("Copia")).clicked() {
                                            *act = Some(Action::Copy);
                                        }
                                    } else {
                                        for (name, command) in [
                                            ("Taglia", Action::Cmd("cut")),
                                            ("Copia", Action::Copy),
                                            ("Elimina", Action::Cmd("delete")),
                                        ] {
                                            if ui.button(tr(name)).clicked() {
                                                *act = Some(command);
                                            }
                                        }
                                        if ui
                                            .add_enabled(
                                                self.clip.is_some(),
                                                Button::new(tr("Incolla")),
                                            )
                                            .clicked()
                                        {
                                            *act = Some(Action::Paste);
                                        }
                                    }
                                    if (signature
                                        || mixed
                                        || self.selected.is_some()
                                        || self.edit.is_some())
                                        && ui.button("×").on_hover_text(tr("Annulla (Esc)")).clicked()
                                    {
                                        *act = Some(Action::Clear);
                                    }
                                    if self.edit.is_some() || text_selected {
                                        let active =
                                            self.edit.as_ref().is_some_and(Edit::is_paragraph);
                                        let response = ui
                                            .selectable_label(active, RichText::new("¶").size(17.))
                                            .on_hover_text(
                                                tr("Paragrafo · più righe, larghezza e interlinea"),
                                            );
                                        #[cfg(test)]
                                        interaction::record(ui, "paragrafo", response.rect);
                                        if response.clicked() {
                                            *act = Some(Action::Cmd("paragraph"));
                                        }
                                    }
                                });
                            });
                        if let Some(slot) = lens_slot {
                            ui.painter().set(
                                slot,
                                lens::underlay(ui.painter(), toolbar.response.rect, 18., panel),
                            );
                        } else {
                            appearance::glass_edge(ui.painter(), toolbar.response.rect, 18.);
                        }
                        appearance::record_region(
                            ctx,
                            toolbar.response.rect,
                            18.,
                            glass::Role::Floating,
                        );
                    });
            }
        }
        let problem = self.edit.as_ref().and_then(Edit::problem);
        let substitute = self
            .edit
            .as_ref()
            .and_then(Edit::substitute)
            .filter(|_| !self.error)
            .map(|f| {
                studio_pdf::localized!("Anteprima con {} come font sostitutivo. Esc per annullare." => "Preview using {} as the substitute font. Press Esc to cancel.",
                    f.label()
                )
            });
        let message = tr(problem.or(substitute.as_deref()).unwrap_or(&self.status));
        if self.ui.dialog.is_none()
            && !message.is_empty()
            && (problem.is_some()
                || substitute.is_some()
                || self.ui.tip.is_some_and(|t| ctx.input(|i| i.time) < t)
                || self.pending_placement())
        {
            // Nel primo fotogramma egui riserva altrimenti un'area alta quanto
            // una finestra. Un avviso passivo lascia passare i clic sul foglio.
            let has_link = self.error && self.ui.diagnostics.can_preview();
            let has_font = self.edit.as_ref().and_then(Edit::alternative).is_some();
            Area::new("messaggio".into())
                .default_height(0.)
                .interactable(has_link || has_font)
                .anchor(Align2::LEFT_BOTTOM, vec2(54., -16.))
                .order(Order::Foreground)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(if problem.is_some() || self.error {
                            RED
                        } else {
                            NAVY
                        })
                        .corner_radius(14)
                        .inner_margin(9)
                        .show(ui, |ui| {
                            ui.set_max_width((w - 410.).max(250.));
                            ui.label(RichText::new(message).color(WHITE));
                            if self.error {
                                self.ui.diagnostics.link(ui);
                            }
                            if let Some(face) = self.edit.as_ref().and_then(Edit::alternative) {
                                let change =
                                    ui.button(studio_pdf::localized!("Usa {} e mostra l’anteprima" => "Use {} and preview", face.label()));
                                #[cfg(test)]
                                interaction::record(ui, "font-alternativo", change.rect);
                                if change.clicked() {
                                    self.ui.style.face = face;
                                    ctx.request_repaint();
                                }
                            }
                        });
                });
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        let dialog_key = self
            .ui
            .dialog
            .as_ref()
            .map_or(0, |d| Id::new(d.cmd).value() as usize);
        let reveal = appearance::transition(ctx, "dialog", dialog_key);
        if let Some(d) = &mut self.ui.dialog {
            let mut cancel = false;
            let mut sheet =
                lens::Sheet::new(ctx, preferences::frame(ctx, Frame::popup(&ctx.style())));
            let modal = Modal::new(Id::new("dialogo")).frame(sheet.frame).show(ctx, |ui| {
                sheet.begin(ui);
                let _slide=appearance::slide(ui,reveal,vec2(0.,5.));
                ui.multiply_opacity(0.65+0.35*reveal);
                let width=if matches!(d.cmd,"review_compare"|"review_comments"){(ctx.content_rect().width()-90.).clamp(534.,790.)}else{554.};
                ui.set_width(width);
                preferences::heading(ui,&d.title,false);
                preferences::inset(ui).show(ui,|ui|{
                ui.set_width(width-34.);
                ScrollArea::vertical().id_salt(("contenuto-dialogo",d.cmd)).auto_shrink([false,true]).max_height((ctx.content_rect().height()-190.).max(210.)).show(ui, |ui| {
                    ui.set_min_width(width-50.);
                    match d.cmd {
                        "find-replace"=>if let Some(panel)=d.extra.replace.as_mut(){panel.show(ui,act);},
                        "review_compare"=>if let Some(panel)=d.extra.comparison.as_mut(){panel.show(ui,&self.engine,act);},
                        "review_comments"=>if let Some(panel)=d.extra.comments.as_mut(){panel.show(ui,act);},
                        _ if workflows::is_dialog(d.cmd) => workflows::draw_dialog(ui, d, act),
                        #[cfg(target_os = "macos")]
                        "ocrsettings" | "ocr" | "ocrselected" | "ocrimage" => {
                            d.extra.recognition.draw(ui,d.cmd);
                        }
                        #[cfg(target_os = "macos")]
                        "ocrprogress" => {
                            if let Some(job)=d.extra.ocr.as_mut(){job.draw(ui,&self.engine)}
                        }
                        "batch"=>commands::batch::draw(ui,d),
                        "pptxformat"=>{
                            workflows::section_title(ui,tr("Come vuoi usare la presentazione?"));
                            crate::preferences::radio(ui,&mut d.extra.choice,0,tr("Modificare il testo"));
                            ui.small(tr("Le scritte orizzontali compatibili diventano caselle di testo. I caratteri e gli spazi possono variare. Scansioni e contenuti complessi restano immagini."));
                            crate::preferences::radio(ui,&mut d.extra.choice,1,tr("Conservare l’aspetto delle pagine"));
                            ui.small(tr("Crea una diapositiva per pagina come immagine, con le proporzioni originali."));
                        }
                        "wordformat" => {
                            workflows::section_title(ui,tr("Come vuoi usare il documento Word?"));
                            crate::preferences::radio(ui,&mut d.extra.choice,0,tr("Modificare testo e immagini"));
                            ui.small(tr("Mantiene paragrafi, caratteri e immagini compatibili. Word può modificare la disposizione."));
                            ui.add_enabled_ui(d.extra.choice == 0, |ui| {
                                ui.indent("word-tabelle", |ui| {
                                    crate::preferences::check(ui,&mut d.extra.flags[0], tr("Riconosci le tabelle modificabili"));
                                });
                            });
                            crate::preferences::radio(ui,&mut d.extra.choice,1,tr("Conservare l’aspetto delle pagine"));
                            ui.small(tr("Crea un’immagine per pagina con le proporzioni originali. Il testo in questa modalità non è modificabile."));
                        }
                        "help" => {
                            workflows::section_title(ui, tr("Modifica sul foglio"));
                            ui.label(tr("In Modifica, fai doppio clic su una riga di testo. Trascina un riquadro per copiare più oggetti. Seleziona un oggetto e trascinalo o usa le maniglie."));
                            ui.separator();
                            workflows::section_title(ui, tr("Scorciatoie"));
                            ui.label(tr("Ctrl su Windows e ⌘ su Mac. O apre, C copia, V incolla, Z annulla, S salva. Esc esce dallo strumento."));
                            ui.label(tr("Senza selezione, Home e Fine passano alla prima e all’ultima pagina. Su Mac puoi anche usare ⌘↑ e ⌘↓."));
                            ui.label(tr("Le icone in grigio indicano funzioni non disponibili."));
                        }
                        "insert" => {
                            workflows::section_title(ui, tr("Origine delle pagine"));
                            for (label, command) in [(tr("Pagina A4 vuota"), "addblank"), (tr("Pagine da un PDF…"), "fromfile")] {
                                if ui.add_sized([260., 30.], Button::new(label)).clicked() {
                                    *act = Some(Action::Cmd(command));
                                    cancel = true;
                                }
                            }
                        }
                        #[cfg(target_os = "macos")]
                        "spell" => {
                            workflows::section_title(ui, tr("Ortografia"));
                            if d.spelling.is_empty() {
                                ui.label(tr("Nessuna parola da correggere fra le righe modificabili."));
                            } else {
                                ui.label(tr("Scegli una proposta o apri la riga per correggerla. Conferma con Invio sulla pagina."));
                                if d.spelling.len() == 100 { ui.small(tr("Sono mostrate le prime 100 segnalazioni.")); }
                                for item in &d.spelling {
                                    ui.separator();
                                    ui.strong(&item.word);
                                    ui.small(&item.line);
                                    ui.horizontal_wrapped(|ui| {
                                        if ui.button(tr("Apri riga")).clicked() { *act = Some(Action::Spelling(item.index, item.line.clone())); }
                                        for (word, line) in &item.suggestions {
                                            if ui.button(word).clicked() { *act = Some(Action::Spelling(item.index, line.clone())); }
                                        }
                                    });
                                }
                            }
                        }
                        "fill" =>fill_sign::field_ui(ui,d,act),
                        "metadata" => { ui.label(catalog::help(d.cmd)); }
                        "unmark" => {
                            workflows::section_title(ui, tr("Contrassegni da rimuovere"));
                            ui.label(tr("La rimozione riguarda tutte le pagine e solo i contrassegni di Studio PDF ancora riconoscibili."));
                            for (value, title) in [("all", tr("Tutti")), ("0", tr("Numeri di pagina, Bates e piè di pagina")), ("1", tr("Intestazioni")), ("2", tr("Filigrane"))] {
                                crate::preferences::radio(ui,&mut d.text, value.to_owned(), title);
                            }
                        }
                        "bookmark-add" | "bookmark-rename" => {
                            workflows::section_title(ui,if d.cmd=="bookmark-add" {tr("Pagina corrente")} else {tr("Segnalibro selezionato")});
                            workflows::focused_field(ui,tr("Titolo"),&mut d.text,&mut d.focus);
                        }
                        "extract" => {
                            workflows::section_title(ui, tr("Pagine da estrarre"));
                            ui.horizontal(|ui|{
                                crate::preferences::radio(ui,&mut d.extra.choice, 0, tr("Intervallo"));
                                crate::preferences::radio(ui,&mut d.extra.choice, 1, tr("Elenco di pagine"));
                            });
                            ui.add_space(8.);
                            if d.extra.choice==0 {
                                workflows::focused_field(ui,tr("Da pagina"),&mut d.text,&mut d.focus);
                                workflows::field(ui,tr("A pagina"),&mut d.text2,false);
                            } else {
                                workflows::focused_field(ui,tr("Pagine"),&mut d.text,&mut d.focus);
                                ui.small(tr("Esempio  1, 3-5, 8. Le pagine manterranno l’ordine indicato."));
                            }
                        }
                        "split" => workflows::split_dialog(ui,d,self.view.as_ref().map_or(0,|v| v.pages)),
                        "sigfield" | "rename-sigfield" => {
                            workflows::section_title(ui,tr("Campo firma vuoto"));
                            workflows::focused_field(ui,tr("Etichetta visibile"),&mut d.text,&mut d.focus);
                            ui.small(tr("L’etichetta identifica il riquadro sul PDF. Il campo resta vuoto finché non viene firmato con uno strumento compatibile."));
                        }
                        "deletepage" => { ui.label(tr("Potrai annullare la modifica prima del salvataggio.")); }
                        "background" => {
                            workflows::section_title(ui, tr("Colore della pagina"));
                            formatting::color_field(ui, &mut d.color, tr("Colore della pagina"));
                        }
                        _ => {
                            workflows::section_title(ui, tr("Impostazioni"));
                            let label = match d.cmd {
                                "size" => tr("Larghezza"), "footer" => tr("Intestazione"),
                                "number" | "bates" => tr("Formato"), "margin" => tr("Margine (pt)"),
                                "watermark" => tr("Testo"), "url" => tr("Indirizzo"), _ => tr("Valore"),
                            };
                            workflows::focused_field(ui, label, &mut d.text, &mut d.focus);
                            if matches!(d.cmd, "size" | "footer") {
                                let label = match d.cmd { "size" => tr("Altezza"), _ => tr("Piè di pagina") };
                                workflows::field(ui, label, &mut d.text2, false);
                            }
                            if d.cmd=="field"{
                                crate::preferences::check(ui,&mut d.extra.flags[0],tr("Consenti testo su più righe"));
                            }
                            if matches!(d.cmd, "combo" | "list" | "radio" | "button") {
                                workflows::field(ui, if d.cmd == "button" { tr("Indirizzo web o mailto") } else { tr("Voci separate da |") }, &mut d.text2, false);
                                if d.cmd != "button" { ui.small(tr("Da 2 a 20 voci.")); }
                            }
                            if matches!(d.cmd, "footer" | "number" | "bates") { ui.small(tr("Variabili disponibili   {pagina}   {totale}   {bates}")); }
                            if d.cmd == "size" { ui.small(tr("Il contenuto mantiene la scala originale.")); }
                            if d.cmd == "margin" { ui.small(tr("Riduce l’area visibile senza spostare gli oggetti.")); }
                        }
                    }
                });
                });
                if self.error {
                    ui.colored_label(appearance::ui_color(ui.ctx(),RED), tr(&self.status));
                }
                if self.error || (matches!(d.cmd, "quick-signature" | "my_signature") && !d.extra.signature.notice.is_empty()) {
                    self.ui.diagnostics.link(ui);
                }
                cancel |= workflows::dialog_footer(ui, d, act);
            });
            sheet.finish(modal.response.rect);
            if cancel
                || (modal.should_close() && !d.extra.comments.as_ref().is_some_and(|c| c.dirty()))
            {
                self.ui.dialog = None;
                self.ui.draw = "";
                self.ui.diagnostics.discard();
                self.status.clear();
            }
        }
    }
}

#[cfg(test)]
mod separate_capsule_tests {
    use super::*;

    #[test]
    fn home_artwork_and_open_button_share_the_chosen_accent() {
        let ctx = Context::default();
        for (index, choice) in [
            optics::Accent::Amber,
            optics::Accent::Blue,
            optics::Accent::Teal,
        ]
        .into_iter()
        .enumerate()
        {
            optics::capture_accent(&ctx, index);
            for mode in [appearance::ThemeMode::Glass, appearance::ThemeMode::Classic] {
                for dark in [false, true] {
                    appearance::apply_theme(&ctx, mode, &Visuals::light(), true, dark);
                    assert_eq!(
                        home_accents(&ctx),
                        (choice.reflection(dark), choice.ink(false))
                    );
                    assert_eq!(appearance::ui_color(&ctx, BLUE), choice.ink(dark));
                    assert_eq!(appearance::palette(&ctx).selected, choice.tints(dark).1);
                }
            }
        }
    }

    #[test]
    fn update_badge_reuses_account_hit_without_opening_the_updater_while_drawing() {
        for mode in [appearance::ThemeMode::Classic, appearance::ThemeMode::Glass] {
            for dark in [false, true] {
                let ctx = Context::default();
                let slot = box_at(752., 4., 42., 40.);
                let draw = |available: bool, events| {
                    let mut action = None;
                    let _ = ctx.run(
                        RawInput {
                            screen_rect: Some(box_at(0., 0., 800., 600.)),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            appearance::apply_theme(ctx, mode, &Visuals::light(), false, dark);
                            appearance::begin_frame(ctx);
                            TopBottomPanel::top("test-update")
                                .exact_height(48.)
                                .frame(Frame::NONE)
                                .show(ctx, |ui| {
                                    action = update_slot(ui, slot, available);
                                });
                        },
                    );
                    let label = if available {
                        "Aggiornamento disponibile"
                    } else {
                        "Account"
                    };
                    assert!(appearance::layout(&ctx)
                        .iter()
                        .any(|(s, r)| s == label && *r == slot));
                    action
                };
                for available in [false, true, false] {
                    assert!(draw(available, vec![]).is_none());
                    for (pos, inside) in [
                        (slot.center(), true),
                        (slot.left_center() + vec2(2., 0.), true),
                        (slot.left_center() - vec2(6., 0.), false),
                    ] {
                        let events = |pressed| {
                            vec![
                                Event::PointerMoved(pos),
                                Event::PointerButton {
                                    pos,
                                    button: PointerButton::Primary,
                                    pressed,
                                    modifiers: Modifiers::NONE,
                                },
                            ]
                        };
                        assert!(draw(available, events(true)).is_none());
                        let action = draw(available, events(false));
                        if available && inside {
                            assert!(matches!(action, Some(Action::Cmd("updates"))));
                        } else {
                            assert!(action.is_none());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn tab_names_and_unsaved_marks_share_the_pill_centre_until_close_appears() {
        let ctx = Context::default();
        setup_fonts(&ctx);
        for scale in [1., 1.5, 2.] {
            ctx.set_pixels_per_point(scale);
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    for width in [85., 93., 95.25, 137., 220.] {
                        let tab = box_at(41., 138., width, 40.);
                        let (_, close) = document_tab_parts(tab);
                        for visible in [false, true] {
                            let bounds = tab_caption_bounds(tab, visible);
                            for name in [
                                "A-origine",
                                "B-prova-segni",
                                "Documento di prova con un titolo molto lungo e accenti èé",
                            ] {
                                for dirty in [false, true] {
                                    let (label, mark) = document_title(
                                        ui.painter(),
                                        name,
                                        dirty,
                                        bounds.width(),
                                        INK,
                                    );
                                    let left =
                                        tab_caption_origin(bounds, &label, mark.as_deref()).x;
                                    let right = left
                                        + label.size().x
                                        + mark.as_ref().map_or(0., |g| g.size().x);
                                    assert!(
                                        left >= bounds.left() - 0.01
                                            && right <= bounds.right() + 0.01
                                    );
                                    if visible {
                                        assert!(right < close.left());
                                    } else {
                                        assert!(
                                            ((left - tab.left()) - (tab.right() - right)).abs()
                                                < 0.01
                                        );
                                    }
                                    assert_eq!(dirty, mark.is_some());
                                }
                            }
                        }
                    }
                });
            });
        }
    }

    #[test]
    fn document_tabs_leave_room_for_the_marker_and_the_close_button() {
        let ctx = Context::default();
        setup_fonts(&ctx);
        for scale in [1., 1.5, 2.] {
            ctx.set_pixels_per_point(scale);
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    for width in [85., 93., 95.25, 137., 220.] {
                        let r = box_at(41., 138., width, 40.);
                        let (title, close) = document_tab_parts(r);
                        assert!(title.right() < close.left());
                        assert!(r.shrink2(vec2(3., 4.)).contains_rect(close));
                        assert_eq!(close.center().y, r.center().y);
                        // 9 pt focus ring inside the rounded 16 pt cap.
                        let cap_center = r.right_center() - vec2(19., 0.);
                        assert!(close.center().distance(cap_center) + 9. <= 12.);
                        for dirty in [false, true] {
                            let name = "Scheda di attività e descrizione molto lunga · recuperata";
                            let (caption, mark) =
                                document_title(ui.painter(), name, dirty, title.width(), INK);
                            assert_eq!(caption.rows.len(), 1);
                            assert!(caption.rows[0].text().ends_with('…'));
                            assert_eq!(mark.as_ref().map(|g| g.text()), dirty.then_some("*"));
                            let occupied = caption.size().x + mark.map_or(0., |g| g.size().x);
                            assert!(
                                occupied <= title.width() + 0.01,
                                "{occupied} > {}",
                                title.width()
                            );
                        }
                    }
                });
            });
        }
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn document_tabs_distinguish_close_from_switch() -> Result<()> {
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        studio.active = 0;
        studio.docs[0].name = "Documento di prova con un titolo molto lungo · recuperata".into();
        studio.docs[0].needs_save = true;
        for mode in [appearance::ThemeMode::Classic, appearance::ThemeMode::Glass] {
            let ctx = Context::default();
            setup_fonts(&ctx);
            let mut draw = |events| {
                let mut action = None;
                let _ = ctx.run(
                    RawInput {
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        appearance::apply(ctx, mode, &Visuals::light(), false);
                        appearance::motion(ctx, false);
                        CentralPanel::default()
                            .show(ctx, |ui| studio.document_tabs(ui, 850., &mut action));
                    },
                );
                action
            };
            draw(vec![]);
            let mut click = |pos| {
                let events = |pressed| {
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ]
                };
                draw(events(true));
                draw(events(false))
            };
            let (title, close) = document_tab_parts(box_at(41., 138., 220., 40.));
            assert!(matches!(
                click(title.right_center() - vec2(2., 0.)),
                Some(Action::Switch(0))
            ));
            assert!(matches!(click(close.center()), Some(Action::Close)));
            assert!(matches!(click(pos2(278., 158.)), Some(Action::Switch(1))));
        }
        Ok(())
    }

    #[test]
    fn isole_preserve_every_caption_and_action_across_scroll_limits() {
        let ctx = Context::default();
        setup_fonts(&ctx);
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                for (n, entries) in BARS.iter().enumerate() {
                    let ends = ISLAND_ENDS[n];
                    assert_eq!(ends.last(), Some(&entries.len()));
                    assert!(ends.windows(2).all(|pair| pair[0] < pair[1]));
                    let first = ribbon_content(p, &entries[0], 0.);
                    let last = entries.last().unwrap();
                    let start = (10. - first.left()).max(0.);
                    let end = last.center + tr(last.label).chars().count() as f32 * 3.4 + 30.;
                    let extent = ribbon_content(p, last, 0.).right() + 10. + start;
                    for width in [850., 1024., 1280., 1440., 1920., 2560.] {
                        let band = box_at(0., 88., width - 158., 49.);
                        let display = if extent > band.width() {
                            band.shrink2(vec2(25., 0.))
                        } else {
                            band
                        };
                        let max = (extent - display.width()).max(0.);
                        let mut seen = vec![false; entries.len()];
                        for k in 0..=(max / 420.).ceil() as i32 {
                            let dx = display.left() + start - max.min(k as f32 * 420.);
                            let rects = ribbon_rects(p, entries, dx, end);
                            let groups = islands(n, &rects, display);
                            if max == 0. {
                                assert_eq!(groups.len(), ends.len());
                            }
                            assert!(groups
                                .windows(2)
                                .all(|pair| pair[0].right() + 5. <= pair[1].left()));
                            for (i, (hit, rim)) in rects.iter().enumerate() {
                                if display.contains_rect(*rim) {
                                    let content = ribbon_content(p, &entries[i], dx);
                                    assert!(hit.contains_rect(content));
                                    assert_eq!(
                                        groups.iter().filter(|g| g.contains_rect(content)).count(),
                                        1
                                    );
                                    seen[i] = true;
                                }
                            }
                        }
                        assert!(
                            seen.iter().all(|v| *v),
                            "Comando irraggiungibile nella scheda {n} a {width}"
                        );
                    }
                }
            });
        });
    }

    #[test]
    fn page_tools_have_even_icon_pitch_and_legible_captions() {
        let ctx = Context::default();
        setup_fonts(&ctx);
        let tools = &BARS[4][6..9];
        assert_eq!(
            tools.iter().map(|e| e.command).collect::<Vec<_>>(),
            ["size", "margin", "images"]
        );
        assert_eq!(
            tools[1].center - tools[0].center,
            tools[2].center - tools[1].center
        );
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                for pair in tools.windows(2) {
                    let before = ribbon_content(ui.painter(), &pair[0], 0.);
                    let after = ribbon_content(ui.painter(), &pair[1], 0.);
                    assert!(after.left() - before.right() >= 12.);
                }
            });
        });
    }

    #[test]
    fn ribbon_capsules_contain_the_full_caption_and_stay_separate() {
        let ctx = Context::default();
        setup_fonts(&ctx);
        for _ in 0..3 {
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    for entries in BARS {
                        let last = entries.last().unwrap();
                        let end = last.center + tr(last.label).chars().count() as f32 * 3.4 + 30.;
                        for dx in [0., 25., -420.] {
                            let rects = ribbon_rects(ui.painter(), entries, dx, end);
                            for (entry, (hit, lens)) in entries.iter().zip(&rects) {
                                let content = ribbon_content(ui.painter(), entry, dx);
                                assert!(hit.contains_rect(content), "Hit taglia {}", entry.label);
                                assert!(
                                    lens.contains_rect(content),
                                    "Bordo taglia {}",
                                    entry.label
                                );
                                assert!(lens.left() - hit.left() >= 1.);
                                assert!(hit.right() - lens.right() >= 1.);
                            }
                            for pair in rects.windows(2) {
                                assert!(pair[0].1.right() < pair[1].1.left());
                            }
                        }
                    }
                });
            });
        }
    }

    #[test]
    fn circles_preserve_centres_and_leave_room_for_their_icons() {
        for hit in [
            box_at(9., 52., 32., 32.),
            box_at(40., 4., 40., 40.),
            box_at(1., RAIL_TOP, 39., 39.),
            box_at(1096., 51., 34., 33.),
            box_at(0., 89., 24., 47.),
            box_at(1287., 92., 36., 41.),
        ] {
            let lens = quick_lens(hit);
            assert_eq!(lens.width(), lens.height());
            assert_eq!(hit.center(), lens.center());
            assert!(hit.shrink(2.).contains_rect(lens));
        }
    }

    #[test]
    fn two_line_buttons_leave_a_clear_rim_for_icons_and_labels() {
        let ctx = Context::default();
        setup_fonts(&ctx);
        let _ = ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                for entries in BARS {
                    let p = ui.painter();
                    let rects = ribbon_rects(p, entries, 0., entries.last().unwrap().center + 150.);
                    for (entry, (_, r)) in entries.iter().zip(rects) {
                        let radius = ribbon_radius(r);
                        let inset = |y: f32| {
                            let dy = (y - r.center().y).abs() - (r.height() * 0.5 - radius);
                            radius - (radius * radius - dy.max(0.).powi(2)).max(0.).sqrt()
                        };
                        let bounds = ribbon_content(p, entry, 0.);
                        let label_margin =
                            (bounds.left() - r.left()).min(r.right() - bounds.right());
                        assert!(
                            label_margin >= inset(RIBBON_CAPTION_Y + 5.) + 1.,
                            "{} testo: {}",
                            entry.label,
                            label_margin
                        );
                        let top = RIBBON_ICON_Y - RIBBON_ICON_SIZE * 0.5 - 1.;
                        let width = (entry.center - r.left()).min(r.right() - entry.center);
                        assert!(
                            top - r.top() >= 3.
                                && width >= inset(top) + RIBBON_ICON_SIZE * 0.5 + 1.,
                            "{} icona",
                            entry.label
                        );
                    }
                }
            });
        });
    }

    #[test]
    fn rails_start_below_the_tabs_on_both_sides() {
        for width in [820., 1438., 2560.] {
            let left = rail_origin(0, width);
            let right = rail_origin(1, width);
            assert_eq!(left.y, DOCUMENT_BAR_BOTTOM + 4.);
            assert_eq!(left.y, right.y);
            assert_eq!(right.x + 41., width);
            assert_eq!(left.x, 0.);
        }
    }

    #[test]
    fn side_buttons_have_individual_inset_glass_regions() {
        let ctx = Context::default();
        let original = ctx.style().visuals.clone();
        let _ = ctx.run(RawInput::default(), |ctx| {
            appearance::apply(ctx, appearance::ThemeMode::Glass, &original, false);
            appearance::begin_frame(ctx);
            CentralPanel::default().show(ctx, |ui| {
                for (j, (name, tip)) in [("panel", "Pagine"), ("bookmark", "Segnalibri")]
                    .iter()
                    .enumerate()
                {
                    control(
                        ui,
                        box_at(1., RAIL_TOP + j as f32 * 40., 39., 39.),
                        name,
                        tip,
                        j == 0,
                        false,
                    );
                }
            });
        });
        let regions = appearance::regions(&ctx);
        assert_eq!(regions.len(), 2);
        assert!(regions.iter().all(|region| region.rect.left() >= 3.));
        assert!(regions[0].rect.bottom() < regions[1].rect.top());
    }

    #[test]
    fn file_home_and_quick_actions_use_matching_round_glass_in_both_home_states() {
        let ctx = Context::default();
        let classic = ctx.style().visuals.clone();
        for selected in [true, false] {
            let _ = ctx.run(RawInput::default(), |ctx| {
                appearance::apply(ctx, appearance::ThemeMode::Glass, &classic, false);
                appearance::begin_frame(ctx);
                CentralPanel::default().show(ctx, |ui| {
                    control(
                        ui,
                        box_at(134., 4., 40., 40.),
                        "undo",
                        "Annulla",
                        false,
                        false,
                    );
                    control(ui, box_at(9., 52., 32., 32.), "menu", "File", true, false);
                    selectable_control(
                        ui,
                        box_at(41., 52., 32., 32.),
                        "home",
                        "Home",
                        !selected,
                        false,
                        selected,
                    );
                });
            });
            let regions = appearance::regions(&ctx);
            assert_eq!(regions.len(), 3);
            assert!(regions.iter().all(|r| r.rect.size() == Vec2::splat(28.)));
            assert_eq!(regions[1].rect.center(), pos2(25., 68.));
            assert_eq!(regions[2].rect.center(), pos2(57., 68.));
        }
    }

    #[test]
    fn quick_commands_and_page_arrows_have_distinct_circular_lenses_even_when_disabled() {
        let ctx = Context::default();
        let classic_visuals = ctx.style().visuals.clone();
        let hits = [
            ("Annulla", "undo", false, box_at(134., 4., 40., 40.)),
            ("Ripeti", "redo", false, box_at(182., 4., 40., 40.)),
            ("Apri", "open", true, box_at(230., 4., 40., 40.)),
            ("Salva", "save", true, box_at(278., 4., 40., 40.)),
            ("Stampa", "print", true, box_at(326., 4., 40., 40.)),
            ("Invia per email", "mail", false, box_at(374., 4., 40., 40.)),
            ("Nuovo", "add", true, box_at(422., 4., 36., 40.)),
            ("Menu File", "down", true, box_at(458., 4., 36., 40.)),
            (
                "Pagina precedente",
                "prev",
                false,
                box_at(602., 712., 32., 32.),
            ),
            (
                "Pagina successiva",
                "next",
                true,
                box_at(752., 712., 32., 32.),
            ),
        ];
        let mut original = Vec::new();
        for mode in [appearance::ThemeMode::Classic, appearance::ThemeMode::Glass] {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                    ..Default::default()
                },
                |ctx| {
                    appearance::apply(ctx, mode, &classic_visuals, false);
                    appearance::begin_frame(ctx);
                    CentralPanel::default().show(ctx, |ui| {
                        for &(tip, name, enabled, rect) in &hits {
                            assert!(!control(ui, rect, name, tip, enabled, false));
                        }
                    });
                },
            );
            let layout = appearance::layout(&ctx);
            let regions = appearance::regions(&ctx);
            if mode == appearance::ThemeMode::Classic {
                original = layout;
                assert!(regions.is_empty());
            } else {
                assert_eq!(layout, original);
                assert_eq!(regions.len(), hits.len());
                for (region, (_, _, _, hit)) in regions.iter().zip(hits) {
                    assert!(hit.contains_rect(region.rect));
                    assert_eq!(region.rect.center(), hit.center());
                    assert_eq!(region.rect.size(), Vec2::splat(28.));
                }
                for pair in hits.windows(2) {
                    assert!(pair[0].3.right() <= pair[1].3.left());
                }
            }
        }
    }
}
