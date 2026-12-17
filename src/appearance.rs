//! Aspetto della sola interfaccia: nessuna modifica a misure, ordine o contenuti PDF.
use eframe::egui::{
    self, epaint, pos2, Color32, Context, CornerRadius, Id, Painter, Rect, Stroke, StrokeKind,
    Visuals,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use studio_pdf::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ThemeMode {
    #[default]
    Classic,
    Glass,
}

impl ThemeMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Classic => crate::language::tr("Classico"),
            Self::Glass => "Liquid Glass",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: u8,
    theme: ThemeMode,
    #[serde(default)]
    dark: bool,
}

pub(super) struct Preferences {
    mode: ThemeMode,
    dark: bool,
    path: Option<PathBuf>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self::load(false, true)
    }
}

fn regions_id() -> Id {
    Id::new("studio-pdf-glass-regions")
}

pub(super) fn begin_frame(ctx: &Context) {
    ctx.data_mut(|data| data.insert_temp(regions_id(), Vec::<super::glass::Region>::new()));
    #[cfg(test)]
    ctx.data_mut(|data| data.insert_temp(layout_id(), Vec::<(String, egui::Rect)>::new()));
}

pub(super) fn record_region(
    ctx: &Context,
    rect: egui::Rect,
    radius: f32,
    role: super::glass::Role,
) {
    if rect.is_positive() {
        ctx.data_mut(|data| {
            data.get_temp_mut_or_default::<Vec<super::glass::Region>>(regions_id())
                .push(super::glass::Region { rect, radius, role });
        });
    }
}

pub(super) fn regions(ctx: &Context) -> Vec<super::glass::Region> {
    ctx.data(|data| data.get_temp(regions_id()).unwrap_or_default())
}

#[cfg(test)]
fn layout_id() -> Id {
    Id::new("studio-pdf-layout-proof")
}

#[cfg(test)]
pub(super) fn record_layout(ctx: &Context, label: &str, rect: egui::Rect) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Vec<(String, egui::Rect)>>(layout_id())
            .push((label.to_owned(), rect));
    });
}

#[cfg(test)]
pub(super) fn layout(ctx: &Context) -> Vec<(String, egui::Rect)> {
    ctx.data(|data| data.get_temp(layout_id()).unwrap_or_default())
}

impl Preferences {
    /// La disponibilità del vero materiale è determinata dal livello AppKit.
    /// Test e acquisizioni automatiche non leggono né scrivono le preferenze utente.
    pub(super) fn load(glass_available: bool, isolated: bool) -> Self {
        let default = if glass_available {
            ThemeMode::Glass
        } else {
            ThemeMode::Classic
        };
        let path = if isolated || cfg!(test) || env::var_os("STUDIO_TEST_SCREENSHOTS").is_some() {
            None
        } else {
            preference_path()
        };
        let (mode, dark) = path
            .as_deref()
            .and_then(read_mode)
            .unwrap_or((default, false));
        Self { mode, dark, path }
    }

    pub(super) fn mode(&self) -> ThemeMode {
        self.mode
    }

    pub(super) fn dark(&self) -> bool {
        self.dark
    }

    pub(super) fn set_mode(&mut self, mode: ThemeMode) -> Result<()> {
        self.set_appearance(mode, self.dark)
    }

    /// Il cambio diventa corrente soltanto dopo un salvataggio riuscito.
    pub(super) fn set_appearance(&mut self, mode: ThemeMode, dark: bool) -> Result<()> {
        if self.mode == mode && self.dark == dark {
            return Ok(());
        }
        if let Some(path) = &self.path {
            save_mode(path, mode, dark)?;
        }
        self.mode = mode;
        self.dark = dark;
        Ok(())
    }
}

pub(super) fn preference_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let directory =
        PathBuf::from(env::var_os("HOME")?).join("Library/Application Support/Studio PDF");
    #[cfg(target_os = "windows")]
    let directory = PathBuf::from(env::var_os("APPDATA")?).join("Studio PDF");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let directory = PathBuf::from(env::var_os("HOME")?).join(".config/studio-pdf");
    Some(directory.join("appearance.json"))
}

fn read_mode(path: &Path) -> Option<(ThemeMode, bool)> {
    if fs::metadata(path).ok()?.len() > 4096 {
        return None;
    }
    let saved: Saved = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (saved.schema == 1).then_some((saved.theme, saved.dark))
}

fn save_mode(path: &Path, mode: ThemeMode, dark: bool) -> Result<()> {
    let directory = path.parent().ok_or("Cartella delle preferenze assente.")?;
    fs::create_dir_all(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = directory.join(format!(".appearance-{}-{stamp}.tmp", std::process::id()));
    let write = || -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let saved = Saved {
            schema: 1,
            theme: mode,
            dark,
        };
        file.write_all(&serde_json::to_vec_pretty(&saved)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        Ok(())
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub(super) toolbar: Color32,
    pub(super) ribbon: Color32,
    pub(super) panel: Color32,
    pub(super) sidebar: Color32,
    pub(super) status: Color32,
    pub(super) input: Color32,
    pub(super) hover: Color32,
    pub(super) selected: Color32,
    pub(super) text: Color32,
    pub(super) secondary_text: Color32,
    pub(super) edge: Color32,
    pub(super) canvas: Color32,
}

impl Palette {
    pub(super) fn for_appearance(mode: ThemeMode, opaque: bool, dark: bool) -> Self {
        if !dark {
            return Self::for_mode(mode, opaque);
        }
        if mode == ThemeMode::Glass {
            return Self {
                toolbar: Color32::from_rgb(36, 35, 38),
                ribbon: Color32::from_rgb(46, 45, 49),
                panel: Color32::from_rgb(49, 48, 50),
                sidebar: Color32::from_rgb(43, 43, 46),
                status: Color32::from_rgb(50, 49, 52),
                input: Color32::from_rgb(62, 61, 65),
                hover: Color32::from_rgb(82, 71, 63),
                selected: Color32::from_rgb(105, 60, 39),
                text: Color32::from_rgb(253, 251, 249),
                secondary_text: Color32::from_rgb(226, 223, 220),
                edge: Color32::from_rgb(174, 167, 163),
                canvas: Color32::from_rgb(34, 35, 38),
            };
        }
        let surface = match (mode, opaque) {
            (ThemeMode::Classic, _) => Color32::from_rgb(39, 40, 44),
            (ThemeMode::Glass, true) => Color32::from_rgb(39, 44, 52),
            (ThemeMode::Glass, false) => Color32::from_rgb(40, 47, 57),
        };
        Self {
            toolbar: surface,
            ribbon: surface,
            panel: surface,
            sidebar: surface,
            status: surface,
            input: Color32::from_rgb(53, 59, 69),
            hover: Color32::from_rgb(59, 76, 96),
            selected: Color32::from_rgb(32, 79, 128),
            text: Color32::from_rgb(245, 248, 253),
            secondary_text: Color32::from_rgb(210, 221, 233),
            edge: Color32::from_rgb(147, 166, 188),
            canvas: Color32::from_rgb(22, 24, 29),
        }
    }

    /// Le basi sono sempre opache. `opaque` riduce i riflessi per l'accessibilità
    /// o in assenza del materiale nativo, senza mostrare il desktop in alcun caso.
    pub(super) fn for_mode(mode: ThemeMode, opaque: bool) -> Self {
        if mode == ThemeMode::Classic {
            return Self {
                toolbar: if cfg!(target_os = "macos") {
                    Color32::from_rgb(245, 245, 247)
                } else {
                    Color32::from_rgb(10, 14, 19)
                },
                ribbon: Color32::WHITE,
                panel: Color32::WHITE,
                sidebar: Color32::WHITE,
                status: Color32::WHITE,
                input: Color32::WHITE,
                hover: Color32::from_rgb(224, 233, 244),
                selected: Color32::from_rgb(231, 239, 250),
                text: Color32::from_rgb(27, 35, 43),
                secondary_text: Color32::from_rgb(76, 86, 101),
                edge: Color32::from_rgb(214, 218, 224),
                canvas: Color32::from_rgb(239, 241, 244),
            };
        }
        let panel = if opaque {
            Color32::from_rgb(248, 247, 246)
        } else {
            Color32::from_rgb(250, 249, 247)
        };
        Self {
            toolbar: Color32::from_rgb(237, 234, 231),
            ribbon: Color32::from_rgb(238, 236, 234),
            panel,
            sidebar: Color32::from_rgb(243, 242, 240),
            status: panel,
            input: Color32::from_rgb(248, 247, 246),
            hover: Color32::from_rgb(255, 235, 219),
            selected: Color32::from_rgb(255, 219, 192),
            text: Color32::from_rgb(40, 38, 37),
            secondary_text: Color32::from_rgb(67, 63, 60),
            edge: Color32::from_rgb(190, 185, 180),
            canvas: Color32::from_rgb(222, 223, 226),
        }
    }
}

pub(super) fn display(ctx: &Context, material: super::glass::Capabilities, animate: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::new("studio-contrast"), material.increase_contrast));
    motion(ctx, animate && !material.reduce_motion);
}

pub(super) fn motion(ctx: &Context, enabled: bool) {
    let motion = Id::new("studio-motion");
    if ctx.data(|d| d.get_temp::<bool>(motion)) == Some(enabled) {
        return;
    }
    let id = motion.with("baseline");
    let style = ctx.style();
    let (time, scroll) = ctx.data_mut(|d| {
        d.insert_temp(motion, enabled);
        *d.get_temp_mut_or_insert_with(id, || (style.animation_time, style.scroll_animation))
    });
    ctx.style_mut(|s| {
        s.animation_time = if enabled { time } else { 0. };
        s.scroll_animation = if enabled {
            scroll
        } else {
            egui::style::ScrollAnimation::none()
        };
    });
}

pub(super) fn can_animate(ctx: &Context) -> bool {
    // Both materials follow the same motion and accessibility settings.
    ctx.data(|d| {
        d.get_temp::<bool>(Id::new("studio-motion"))
            .unwrap_or(false)
    })
}

#[derive(Clone, Copy)]
struct Transition {
    key: usize,
    began: f64,
}

fn ease(t: f32) -> f32 {
    let v = t.clamp(0., 1.);
    v * v * (3. - 2. * v)
}

// Animate paint only. Geometry, keyboard focus, clicks and scroll offsets
// already belong to the destination on the first frame.
pub(super) fn transition(ctx: &Context, slot: &'static str, key: usize) -> f32 {
    let id = Id::new(("studio-panel", slot));
    let now = ctx.input(|i| i.time);
    let enabled = can_animate(ctx);
    let began = ctx.data_mut(|d| {
        let old = d.get_temp::<Transition>(id);
        let began = match old {
            None => now - 1.,
            _ if !enabled => now - 1.,
            Some(previous) if previous.key == key => previous.began,
            Some(_) => now,
        };
        d.insert_temp(id, Transition { key, began });
        began
    });
    let duration = if slot == "ribbon" { 0.22 } else { 0.19 };
    let progress = ease(((now - began) / duration) as f32);
    if progress < 1. {
        ctx.request_repaint();
    }
    progress
}

pub(super) fn hover(ctx: &Context, id: Id, over: bool) -> f32 {
    // Snap the stored animation too when Reduce Motion changes mid-hover.
    let duration = if can_animate(ctx) { 0.12 } else { 0. };
    ctx.animate_bool_with_time(id.with("hover"), over, duration)
}

fn state_id() -> Id {
    Id::new("studio-pdf-appearance")
}

#[derive(Clone, Copy)]
struct State {
    high_contrast: bool,
    mode: ThemeMode,
    opaque: bool,
    dark: bool,
    colors: Palette,
}

fn state(ctx: &Context) -> State {
    ctx.data(|data| data.get_temp(state_id()))
        .unwrap_or_else(|| State {
            high_contrast: false,
            mode: ThemeMode::Classic,
            opaque: true,
            dark: false,
            colors: Palette::for_mode(ThemeMode::Classic, true),
        })
}

pub(super) fn current(ctx: &Context) -> ThemeMode {
    state(ctx).mode
}

pub(super) fn optical(ctx: &Context) -> bool {
    let s = state(ctx);
    s.mode == ThemeMode::Glass && !s.opaque
}
pub(super) fn dark(ctx: &Context) -> bool {
    state(ctx).dark
}

pub(super) fn palette(ctx: &Context) -> Palette {
    state(ctx).colors
}

/// Colori convenzionali dei soli comandi, mai dei contenuti o delle texture.
fn night_color(c: Color32, colors: Palette) -> Color32 {
    match c {
        super::INK => colors.text,
        super::SLATE => colors.secondary_text,
        super::FADE => Color32::from_rgb(151, 161, 173),
        super::EDGE => colors.edge,
        super::BLUE => Color32::from_rgb(115, 192, 255),
        super::RED => Color32::from_rgb(255, 144, 141),
        super::TINT => colors.hover,
        super::PAPER => colors.selected,
        _ => c,
    }
}

pub(super) fn primary(ctx: &Context) -> Color32 {
    super::optics::current(ctx).accent.ink(false)
}

// Keep hit testing at the destination, including when a second click redirects a slide.
#[derive(Clone, Copy)]
struct Glide {
    from: Rect,
    to: Rect,
    began: f64,
}

impl Glide {
    fn sample(self, now: f64) -> Rect {
        let t = ease(((now - self.began) / 0.21) as f32);
        if t >= 1. || self.from == self.to {
            return self.to;
        }
        let delta = self.to.center() - self.from.center();
        let flex = (delta.x.abs() * 0.06).min(9.) * (4. * t * (1. - t));
        Rect::from_center_size(
            self.from.center() + delta * t,
            self.from.size() + (self.to.size() - self.from.size()) * t + egui::vec2(flex, 0.),
        )
    }
}

pub(super) fn travel(ctx: &Context, slot: &'static str, target: Rect) -> Rect {
    let now = ctx.input(|i| i.time);
    let id = Id::new(("studio-glide", slot));
    let enabled = can_animate(ctx);
    let rect = ctx.data_mut(|d| {
        let next = match d.get_temp::<Glide>(id) {
            Some(g) if enabled && g.to == target => g,
            Some(g) if enabled => Glide {
                from: g.sample(now),
                to: target,
                began: now,
            },
            _ => Glide {
                from: target,
                to: target,
                began: now,
            },
        };
        d.insert_temp(id, next);
        next.sample(now)
    });
    if rect != target {
        ctx.request_repaint();
    }
    rect
}

// Translate only the shapes painted inside the guard, never a sibling panel.
pub(super) struct Slide {
    ctx: Context,
    layer: egui::LayerId,
    start: egui::layers::ShapeIdx,
    offset: egui::Vec2,
}

pub(super) fn slide(ui: &egui::Ui, progress: f32, offset: egui::Vec2) -> Option<Slide> {
    if progress >= 1. || !can_animate(ui.ctx()) {
        return None;
    }
    let layer = ui.layer_id();
    let start = ui.ctx().graphics_mut(|g| g.entry(layer).next_idx());
    Some(Slide {
        ctx: ui.ctx().clone(),
        layer,
        start,
        offset: offset * (1. - progress),
    })
}

impl Drop for Slide {
    fn drop(&mut self) {
        self.ctx.graphics_mut(|g| {
            let list = g.entry(self.layer);
            let end = list.next_idx();
            list.transform_range(
                self.start,
                end,
                egui::emath::TSTransform::from_translation(self.offset),
            );
        });
    }
}

pub(super) fn accent(ctx: &Context) -> Color32 {
    super::optics::current(ctx).accent.ink(dark(ctx))
}

/// Same margins and hit areas in both themes. Floating controls use an opaque
/// background even if the pointer passes over a dark photograph.
pub(super) fn popup(ui: &egui::Ui) -> egui::Frame {
    let frame = egui::Frame::popup(ui.style());
    if current(ui.ctx()) == ThemeMode::Classic {
        return frame;
    }
    frame
        .fill(palette(ui.ctx()).panel)
        .corner_radius(16)
        .stroke(Stroke::new(
            1_f32,
            palette(ui.ctx()).edge.gamma_multiply(0.78),
        ))
}

/// The inset stays within the panel margins; controls and scroll areas keep
/// their original coordinates, including when switching between both themes.
pub(super) fn inspector(ui: &egui::Ui) {
    if current(ui.ctx()) == ThemeMode::Glass {
        let r = ui
            .max_rect()
            .expand(5.)
            .intersect(ui.clip_rect().shrink(1.));
        if r.is_finite() && r.is_positive() {
            glass_surface(ui.painter(), r, 14., palette(ui.ctx()).panel);
        }
    }
}

pub(super) fn ui_color(ctx: &Context, light: Color32) -> Color32 {
    let state = state(ctx);
    if light == super::BLUE {
        return accent(ctx);
    }
    if state.mode == ThemeMode::Glass || state.high_contrast {
        match light {
            super::INK => return state.colors.text,
            super::SLATE => return state.colors.secondary_text,
            super::EDGE => return state.colors.edge,
            super::TINT => return state.colors.hover,
            super::FADE if state.high_contrast => return state.colors.secondary_text,
            super::FADE => {
                return if state.dark {
                    Color32::from_rgb(170, 165, 161)
                } else {
                    Color32::from_rgb(111, 107, 103)
                }
            }
            super::PAPER => return state.colors.selected,
            _ => {}
        }
    }
    if state.dark {
        night_color(light, state.colors)
    } else {
        light
    }
}

pub(super) fn color(ctx: &Context, classic: Color32, glass: Color32) -> Color32 {
    let state = state(ctx);
    if (state.mode == ThemeMode::Glass || classic == super::BLUE) && glass == super::BLUE {
        return accent(ctx);
    }
    if state.high_contrast {
        return match classic {
            super::EDGE => state.colors.edge,
            _ if glass == super::FADE => Color32::from_gray(if state.dark { 165 } else { 99 }),
            _ => glass,
        };
    }
    if state.dark {
        if classic == super::EDGE {
            state.colors.edge
        } else {
            night_color(glass, state.colors)
        }
    } else if state.mode == ThemeMode::Glass {
        glass
    } else {
        classic
    }
}

/// Paint-only optical edge. It never allocates space or creates a hit target.
/// Classico emits no extra shapes; accessibility's opaque fallback has no sheen.
pub(super) fn glass_edge(p: &Painter, rect: Rect, radius: f32) {
    if current(p.ctx()) != ThemeMode::Glass || !rect.is_positive() {
        return;
    }
    let State {
        opaque,
        dark,
        high_contrast,
        colors,
        ..
    } = state(p.ctx());
    let radius = radius
        .min(rect.height() * 0.5)
        .min(rect.width() * 0.5)
        .max(0.);
    let corner = CornerRadius::same(radius.round() as u8);
    if opaque {
        p.rect_stroke(
            rect,
            corner,
            Stroke::new(
                1_f32,
                if dark || high_contrast {
                    colors.edge
                } else {
                    Color32::from_rgb(146, 141, 135)
                },
            ),
            StrokeKind::Inside,
        );
        return;
    }
    // The lower refracted rim and bright inner lip stay inside the supplied
    // rectangle, so the existing command geometry and neighbouring text stay put.
    p.rect_stroke(
        rect,
        corner,
        Stroke::new(1_f32, Color32::from_rgba_unmultiplied(72, 59, 49, 42)),
        StrokeKind::Inside,
    );
    if rect.width() > 1.6 && rect.height() > 1.6 {
        p.rect_stroke(
            rect.shrink(0.8),
            corner,
            Stroke::new(
                0.9_f32,
                Color32::from_white_alpha(if dark { 47 } else { 192 }),
            ),
            StrokeKind::Inside,
        );
    }
    let inset = radius.max(3.).min(rect.width() * 0.5);
    if rect.width() > inset * 2. + 2. {
        p.line_segment(
            [
                pos2(rect.left() + inset, rect.top() + 1.3),
                pos2(rect.right() - inset, rect.top() + 1.3),
            ],
            Stroke::new(
                1.1_f32,
                Color32::from_white_alpha(if dark { 71 } else { 230 }),
            ),
        );
        p.line_segment(
            [
                pos2(rect.left() + inset, rect.bottom() - 1.2),
                pos2(rect.right() - inset, rect.bottom() - 1.2),
            ],
            Stroke::new(
                0.8_f32,
                Color32::from_white_alpha(if dark { 30 } else { 147 }),
            ),
        );
    }
}

// A continuous highlight follows the curvature of each control. Its source
// is the local opaque material; no window below the app is sampled.
fn frost(p: &Painter, r: Rect, radius: f32, dark: bool) {
    if r.width() < 6. || r.height() < 6. {
        return;
    }
    let mut mesh = epaint::Mesh::default();
    let mut row = 0;
    for step in 0..=12 {
        let t = step as f32 / 12.;
        let y = r.height() * t;
        let inside = (radius - y.min(r.height() - y)).max(0.);
        let inset = radius - (radius * radius - inside * inside).max(0.).sqrt();
        let shade = (t * std::f32::consts::PI).sin();
        let glow = if dark { 21. } else { 105. };
        let alpha = if t <= 0.25 { glow * (1. - t * 4.) } else { 0. };
        let tint = if alpha > 0. {
            Color32::from_white_alpha(alpha as u8)
        } else {
            Color32::from_rgba_unmultiplied(
                55,
                43,
                33,
                (shade * if dark { 25. } else { 10. }) as u8,
            )
        };
        mesh.colored_vertex(pos2(r.left() + inset, r.top() + y), tint);
        mesh.colored_vertex(pos2(r.right() - inset, r.top() + y), tint);
        if step != 0 {
            mesh.add_triangle(row - 2, row - 1, row);
            mesh.add_triangle(row, row - 1, row + 1);
        }
        row += 2;
    }
    p.add(egui::Shape::mesh(mesh));
}

/// A lens inside an existing control rectangle, without layout/style mutations.
pub(super) fn glass_surface(p: &Painter, rect: Rect, radius: f32, fill: Color32) -> bool {
    if current(p.ctx()) != ThemeMode::Glass {
        return false;
    }
    if !rect.is_positive() {
        return true;
    }
    let radius = radius
        .min(rect.height() * 0.5)
        .min(rect.width() * 0.5)
        .max(0.);
    let state = state(p.ctx());
    let corner = CornerRadius::same(radius.round() as u8);
    if super::lens::paint(p, rect, radius, fill) {
        // The shader already integrates the rounded edge in device pixels.
        // A second tessellated outline can disagree on the corner radius.
        return true;
    }
    if !state.opaque {
        p.rect_filled(
            rect.translate(egui::vec2(0., 1.4)),
            corner,
            Color32::from_black_alpha(if state.dark { 36 } else { 12 }),
        );
    }
    p.rect_filled(rect, corner, fill);
    if !state.opaque {
        frost(p, rect, radius, state.dark);
    }
    glass_edge(p, rect, radius);
    true
}

#[cfg(test)]
pub(super) fn apply(ctx: &Context, mode: ThemeMode, classic: &Visuals, opaque: bool) {
    apply_theme(ctx, mode, classic, opaque, false);
}

pub(super) fn apply_theme(
    ctx: &Context,
    mode: ThemeMode,
    classic: &Visuals,
    opaque: bool,
    dark: bool,
) {
    let high_contrast = ctx
        .data(|d| d.get_temp::<bool>(Id::new("studio-contrast")))
        .unwrap_or(false);
    let opaque = opaque || high_contrast;
    let mut colors = Palette::for_appearance(mode, opaque, dark);
    let accent = super::optics::current(ctx).accent;
    (colors.hover, colors.selected) = accent.tints(dark);
    let mut visuals = classic.clone();
    if mode == ThemeMode::Glass {
        // Optical white rims belong to the decorative glass, not to form
        // controls: on a light opaque surface they hide fields and checkboxes.
        let control_edge = Color32::from_rgb(128, 122, 116);
        let focus = accent.ink(false);
        let hover_edge = focus;
        visuals.panel_fill = colors.panel;
        // Finestre e menu mantengono un fondo leggibile anche fuori dalle regioni native.
        visuals.window_fill = colors.panel;
        visuals.extreme_bg_color = colors.input;
        visuals.text_edit_bg_color = Some(colors.input);
        visuals.faint_bg_color = Color32::from_rgb(233, 231, 229);
        visuals.weak_text_color = Some(colors.secondary_text);
        visuals.disabled_alpha = 0.65;
        // TextEdit uses selection.stroke for its focused border; the app's
        // Classic selection has white ink, which disappears around a field.
        visuals.selection.bg_fill = colors.selected;
        visuals.selection.stroke.color = focus;
        visuals.text_cursor.stroke.color = focus;
        visuals.window_corner_radius = CornerRadius::same(21);
        visuals.menu_corner_radius = CornerRadius::same(16);
        visuals.hyperlink_color = focus;
        visuals.window_stroke.color = colors.edge;
        visuals.window_shadow = epaint::Shadow {
            offset: [0, 8],
            blur: 30,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(53, 38, 29, 42),
        };
        visuals.popup_shadow = epaint::Shadow {
            offset: [0, 5],
            blur: 20,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(44, 37, 30, 39),
        };
        for widget in [
            &mut visuals.widgets.noninteractive,
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
            &mut visuals.widgets.open,
        ] {
            widget.fg_stroke.color = colors.text;
            widget.bg_stroke.color = control_edge;
            // egui's inactive light style has a zero-width frame. These frames
            // are painted Inside and do not change widget allocation or hits.
            widget.bg_stroke.width = widget.bg_stroke.width.max(1.);
            // Compact controls, including checkbox boxes, retain distinct corners.
            // The decorative toolbar capsules use glass_surface separately.
            widget.corner_radius = CornerRadius::same(8);
        }
        visuals.widgets.noninteractive.bg_stroke.color = Color32::from_rgb(158, 152, 146);
        visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(235, 233, 231);
        visuals.widgets.hovered.bg_stroke.color = hover_edge;
        visuals.widgets.active.bg_stroke.color = focus;
        visuals.widgets.open.bg_stroke.color = focus;
        visuals.widgets.inactive.bg_fill = colors.input;
        visuals.widgets.inactive.weak_bg_fill = colors.input;
        visuals.widgets.hovered.bg_fill = colors.hover;
        visuals.widgets.hovered.weak_bg_fill = colors.hover;
        visuals.widgets.active.bg_fill = colors.selected;
        visuals.widgets.active.weak_bg_fill = colors.selected;
        visuals.widgets.open.bg_fill = colors.selected;
        visuals.widgets.open.weak_bg_fill = colors.selected;
    }
    if dark {
        let focus = accent.ink(true);
        visuals.dark_mode = true;
        visuals.override_text_color = None;
        visuals.panel_fill = colors.panel;
        visuals.window_fill = colors.panel;
        visuals.extreme_bg_color = colors.input;
        visuals.text_edit_bg_color = Some(colors.input);
        visuals.faint_bg_color = colors.input;
        visuals.weak_text_color = Some(colors.secondary_text);
        visuals.disabled_alpha = 0.68;
        visuals.selection.bg_fill = colors.selected;
        visuals.selection.stroke.color = colors.text;
        visuals.text_cursor.stroke.color = focus;
        visuals.hyperlink_color = focus;
        visuals.error_fg_color = night_color(super::RED, colors);
        visuals.warn_fg_color = Color32::from_rgb(255, 201, 101);
        visuals.code_bg_color = colors.input;
        visuals.window_stroke.color = colors.edge;
        visuals.window_shadow.color = Color32::from_black_alpha(106);
        visuals.popup_shadow.color = visuals.window_shadow.color;
        let widgets = &mut visuals.widgets;
        for (widget, fill, edge) in [
            (&mut widgets.noninteractive, colors.panel, colors.edge),
            (&mut widgets.inactive, colors.input, colors.edge),
            (&mut widgets.hovered, colors.hover, focus),
            (&mut widgets.active, colors.selected, focus),
            (&mut widgets.open, colors.selected, focus),
        ] {
            widget.fg_stroke.color = colors.text;
            widget.bg_fill = fill;
            widget.weak_bg_fill = fill;
            widget.bg_stroke.color = edge;
            widget.bg_stroke.width = widget.bg_stroke.width.max(1.);
        }
    }
    if mode == ThemeMode::Glass && !opaque {
        visuals.window_stroke.color = colors.edge.gamma_multiply(if dark { 0.40 } else { 0.75 });
    }
    if high_contrast {
        enhance_contrast(&mut colors, &mut visuals, accent.ink(dark), dark);
    }
    // Non usare Style::default(): cambierebbe font, spaziature e dimensioni dei comandi.
    ctx.style_mut(|style| style.visuals = visuals);
    ctx.data_mut(|data| {
        data.insert_temp(
            state_id(),
            State {
                high_contrast,
                mode,
                opaque,
                dark,
                colors,
            },
        )
    });
}

// Aumenta contrasto è un adattamento temporaneo della sola interfaccia.
// Il tema, l’accento e le impostazioni del materiale si ripristinano appena
// cambia la preferenza di sistema, senza toccare la geometria dei comandi.
fn enhance_contrast(colors: &mut Palette, v: &mut Visuals, focus: Color32, dark: bool) {
    let surface = Color32::from_gray(if dark { 18 } else { 255 });
    colors.panel = surface;
    colors.sidebar = surface;
    colors.toolbar = surface;
    colors.ribbon = surface;
    colors.status = surface;
    colors.input = Color32::from_gray(if dark { 30 } else { 255 });
    colors.text = if dark { Color32::WHITE } else { Color32::BLACK };
    colors.secondary_text = Color32::from_gray(if dark { 238 } else { 32 });
    colors.edge = Color32::from_gray(if dark { 210 } else { 68 });
    v.panel_fill = surface;
    v.window_fill = surface;
    v.extreme_bg_color = colors.input;
    v.text_edit_bg_color = Some(colors.input);
    v.faint_bg_color = colors.hover;
    v.weak_text_color = Some(colors.secondary_text);
    v.disabled_alpha = 0.76;
    v.selection.bg_fill = colors.selected;
    v.selection.stroke = Stroke::new(2_f32, colors.text);
    v.text_cursor.stroke = Stroke::new(2_f32, focus);
    v.hyperlink_color = focus;
    v.window_stroke.color = colors.edge;
    let w = &mut v.widgets;
    for (widget, fill, edge, width) in [
        (&mut w.noninteractive, surface, colors.edge, 1_f32),
        (&mut w.inactive, colors.input, colors.edge, 1.5),
        (&mut w.hovered, colors.hover, focus, 2.),
        (&mut w.active, colors.selected, focus, 2.),
        (&mut w.open, colors.selected, focus, 2.),
    ] {
        widget.fg_stroke.color = colors.text;
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(width, edge);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferenze_di_sistema_leggibili_e_reversibili_per_ogni_tema() {
        let ctx = Context::default();
        let classic = Visuals::light();
        let initial = ctx.style();
        let mut material = super::super::glass::availability();
        material.kind = super::super::glass::MaterialKind::LiquidGlass;
        for mode in [ThemeMode::Classic, ThemeMode::Glass] {
            for dark in [false, true] {
                for step in 0..3 {
                    super::super::optics::capture_accent(&ctx, step);
                    material.increase_contrast = true;
                    material.reduce_motion = true;
                    display(&ctx, material, true);
                    apply_theme(&ctx, mode, &classic, false, dark);
                    let style = ctx.style();
                    let v = &style.visuals;
                    let p = palette(&ctx);
                    assert_eq!(style.animation_time, 0.);
                    assert_eq!(style.scroll_animation, egui::style::ScrollAnimation::none());
                    assert!(!optical(&ctx));
                    assert_eq!(style.spacing, initial.spacing);
                    for surface in [p.toolbar, p.sidebar, p.panel, p.input, p.hover, p.selected] {
                        assert!(contrast(p.text, surface) >= 7.);
                        assert!(contrast(p.secondary_text, surface) >= 7.);
                        assert!(contrast(p.edge, surface) >= 4.5);
                    }
                    for widget in [
                        &v.widgets.inactive,
                        &v.widgets.hovered,
                        &v.widgets.active,
                        &v.widgets.open,
                    ] {
                        assert!(contrast(widget.fg_stroke.color, widget.bg_fill) >= 7.);
                        assert!(contrast(widget.bg_stroke.color, widget.bg_fill) >= 3.);
                    }
                    material.increase_contrast = false;
                    material.reduce_motion = false;
                    display(&ctx, material, true);
                    apply_theme(&ctx, mode, &classic, false, dark);
                    assert_eq!(ctx.style().animation_time, initial.animation_time);
                    assert_eq!(ctx.style().scroll_animation, initial.scroll_animation);
                    assert_eq!(optical(&ctx), mode == ThemeMode::Glass);
                    assert_eq!(
                        palette(&ctx).edge,
                        Palette::for_appearance(mode, false, dark).edge
                    );
                }
            }
        }
    }

    #[test]
    fn accent_contrast_for_control_states() {
        use super::super::optics::Accent;
        for accent in [Accent::Amber, Accent::Blue, Accent::Teal] {
            assert!(contrast(accent.ink(false), Color32::WHITE) >= 4.5);
            for dark in [true, false] {
                let (hover, selected) = accent.tints(dark);
                let colors = Palette::for_appearance(ThemeMode::Glass, false, dark);
                for surface in [hover, selected, colors.panel, colors.input] {
                    assert!(contrast(colors.text, surface) >= 4.5);
                    assert!(contrast(accent.ink(dark), surface) >= 4.5);
                }
            }
        }
    }

    fn luminance(color: Color32) -> f64 {
        [color.r(), color.g(), color.b()]
            .into_iter()
            .zip([0.2126, 0.7152, 0.0722])
            .map(|(channel, weight)| {
                let value = f64::from(channel) / 255.;
                weight
                    * if value <= 0.04045 {
                        value / 12.92
                    } else {
                        ((value + 0.055) / 1.055).powf(2.4)
                    }
            })
            .sum()
    }

    fn contrast(first: Color32, second: Color32) -> f64 {
        let (first, second) = (luminance(first), luminance(second));
        (first.max(second) + 0.05) / (first.min(second) + 0.05)
    }

    fn over_opaque(foreground: Color32, background: Color32) -> Color32 {
        assert_eq!(background.a(), 255);
        // Color32 stores premultiplied sRGB: include the underlying opaque
        // surface when testing hover/pressed fills and disabled controls.
        let remaining = 255 - u16::from(foreground.a());
        let channel =
            |fg, bg| (u16::from(fg) + (u16::from(bg) * remaining + 127) / 255).min(255) as u8;
        Color32::from_rgb(
            channel(foreground.r(), background.r()),
            channel(foreground.g(), background.g()),
            channel(foreground.b(), background.b()),
        )
    }

    #[test]
    fn tab_glide_redirects_from_visible_position_and_stops_for_reduced_motion() {
        let ctx = Context::default();
        apply(&ctx, ThemeMode::Glass, &Visuals::light(), false);
        motion(&ctx, true);
        let sample = |time, x| {
            let mut out = Rect::NOTHING;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    out = travel(
                        ctx,
                        "tabs",
                        Rect::from_center_size(pos2(x, 10.), egui::vec2(80., 18.)),
                    );
                },
            );
            out
        };
        assert_eq!(sample(0., 100.).center().x, 100.);
        assert_eq!(sample(0.1, 300.).center().x, 100.);
        let mid = sample(0.205, 300.);
        assert!((mid.center().x - 200.).abs() < 0.01 && mid.width() > 80.);
        assert_eq!(sample(0.205, 10.), mid);
        assert_eq!(sample(0.45, 10.).center().x, 10.);
        motion(&ctx, false);
        assert_eq!(sample(0.46, 200.).center().x, 200.);
    }

    #[test]
    fn motion_respects_accessibility_and_never_plays_on_first_layout() {
        let ctx = Context::default();
        apply(&ctx, ThemeMode::Glass, &Visuals::light(), false);
        motion(&ctx, true);
        let sample = |time, key| {
            let mut out = 0.;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| out = transition(ctx, "test", key),
            );
            out
        };
        assert_eq!(sample(0., 0), 1.);
        assert_eq!(sample(0.1, 1), 0.);
        assert!((sample(0.195, 1) - 0.5).abs() < 0.01);
        assert_eq!(sample(0.33, 1), 1.);
        assert_eq!(sample(0.34, 2), 0.);
        motion(&ctx, false);
        assert_eq!(sample(0.35, 2), 1.);
        assert_eq!(sample(0.36, 3), 1.);
        motion(&ctx, true);
        apply(&ctx, ThemeMode::Classic, &Visuals::light(), false);
        assert_eq!(sample(0.37, 4), 0.);
        assert!((sample(0.465, 4) - 0.5).abs() < 0.01);
        assert_eq!(sample(0.57, 4), 1.);
    }

    #[test]
    fn both_materials_share_ribbon_glide_and_hover_timing() {
        let sequence = |mode| {
            let ctx = Context::default();
            apply(&ctx, mode, &Visuals::light(), false);
            let sample = |time, active, enabled| {
                motion(&ctx, enabled);
                let mut out = (0., Rect::NOTHING, 0.);
                let _ = ctx.run(
                    egui::RawInput {
                        time: Some(time),
                        ..Default::default()
                    },
                    |ctx| {
                        let x = if active { 300. } else { 100. };
                        let target = Rect::from_center_size(pos2(x, 14.), egui::vec2(80., 28.));
                        out = (
                            transition(ctx, "ribbon", usize::from(active)),
                            travel(ctx, "modules", target),
                            hover(ctx, Id::new("command"), active),
                        );
                    },
                );
                out
            };
            sample(0., false, true);
            let start = sample(0.016, true, true);
            let mid = sample(0.126, true, true);
            let reduced = sample(0.13, false, false);
            assert!(start.2 > 0. && start.2 < 1.);
            assert!((mid.0 - 0.5).abs() < 0.001);
            assert!(mid.1.center().x > 100. && mid.1.center().x < 300.);
            assert_eq!(reduced.0, 1.);
            assert_eq!(reduced.1.center().x, 100.);
            assert_eq!(reduced.2, 0.);
            assert_eq!(sample(0.14, false, true), reduced);
            (start, mid, reduced)
        };
        assert_eq!(sequence(ThemeMode::Glass), sequence(ThemeMode::Classic));
    }

    #[test]
    fn glass_form_boundaries_and_focus_are_visible_without_changing_classic() {
        let ctx = Context::default();
        let mut classic = Visuals::light();
        // Match the real application: white selection ink and borderless idle
        // egui widgets were the two independent causes of invisible fields.
        classic.selection.stroke.color = Color32::WHITE;
        classic.widgets.inactive.bg_stroke.width = 0.;
        for opaque in [false, true] {
            apply(&ctx, ThemeMode::Glass, &classic, opaque);
            let style = ctx.style();
            let visuals = &style.visuals;
            let background = visuals.text_edit_bg_color.unwrap();
            assert_eq!(background.a(), 255);
            for widget in [
                visuals.widgets.inactive,
                visuals.widgets.hovered,
                visuals.widgets.active,
                visuals.widgets.open,
            ] {
                assert!(widget.bg_stroke.width >= 1.);
                assert!(contrast(widget.bg_stroke.color, background) >= 3.);
                assert!(contrast(widget.bg_stroke.color, visuals.panel_fill) >= 3.);
                let checkbox_surface = over_opaque(widget.bg_fill, visuals.panel_fill);
                assert!(contrast(widget.bg_stroke.color, checkbox_surface) >= 3.);
                assert!(contrast(widget.fg_stroke.color, checkbox_surface) >= 4.5);
            }
            assert!(contrast(visuals.selection.stroke.color, background) >= 3.);
            assert!(contrast(visuals.selection.stroke.color, visuals.selection.bg_fill) >= 4.5);
            assert!(
                contrast(
                    visuals.widgets.noninteractive.bg_stroke.color,
                    visuals.panel_fill
                ) >= 2.
            );
            assert!(contrast(visuals.text_cursor.stroke.color, background) >= 3.);
            assert!((0.65..1.).contains(&visuals.disabled_alpha));
            let disabled = &visuals.widgets.noninteractive;
            let disabled_ink = over_opaque(
                visuals.disable(disabled.fg_stroke.color),
                visuals.panel_fill,
            );
            let disabled_edge = over_opaque(
                visuals.disable(disabled.bg_stroke.color),
                visuals.panel_fill,
            );
            assert!(contrast(disabled_ink, visuals.panel_fill) >= 4.5);
            assert!(contrast(disabled_edge, visuals.panel_fill) >= 1.5);
        }
        apply(&ctx, ThemeMode::Classic, &classic, true);
        assert_eq!(ctx.style().visuals, classic);
    }

    #[test]
    fn glass_surfaces_hide_the_desktop_and_classic_adds_no_glass() {
        for opaque in [false, true] {
            let colors = Palette::for_mode(ThemeMode::Glass, opaque);
            for background in [
                colors.toolbar,
                colors.ribbon,
                colors.panel,
                colors.sidebar,
                colors.status,
                colors.input,
                colors.canvas,
            ] {
                // Zero contribution from any wallpaper or window behind the app.
                assert_eq!(background.a(), 255);
                for ink in [colors.text, colors.secondary_text] {
                    assert!((luminance(background) + 0.05) / (luminance(ink) + 0.05) >= 4.5);
                }
            }
            let ctx = Context::default();
            apply(&ctx, ThemeMode::Glass, &Visuals::light(), opaque);
            let style = ctx.style();
            let visuals = &style.visuals;
            assert_eq!(visuals.panel_fill.a(), 255);
            assert_eq!(visuals.window_fill.a(), 255);
            assert_eq!(visuals.extreme_bg_color.a(), 255);
            assert_eq!(visuals.text_edit_bg_color.unwrap().a(), 255);
        }
        let ctx = Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            apply(ctx, ThemeMode::Classic, &Visuals::light(), true);
            let painter = ctx.layer_painter(egui::LayerId::background());
            let rect = Rect::from_min_size(pos2(0., 0.), egui::vec2(80., 32.));
            assert!(!glass_surface(&painter, rect, 16., Color32::WHITE));
            glass_edge(&painter, rect, 16.);
        });
        assert!(output.shapes.is_empty());
    }

    #[test]
    fn dark_surfaces_stay_opaque_and_controls_readable_in_both_modes() {
        let ctx = Context::default();
        let classic = Visuals::light();
        for mode in [ThemeMode::Classic, ThemeMode::Glass] {
            for opaque in [false, true] {
                apply_theme(&ctx, mode, &classic, opaque, false);
                let before = ctx.style().as_ref().clone();
                apply_theme(&ctx, mode, &classic, opaque, true);
                let colors = palette(&ctx);
                assert!(dark(&ctx));
                let mut after = ctx.style().as_ref().clone();
                let v = &after.visuals;
                assert!(v.dark_mode);
                for surface in [
                    colors.toolbar,
                    colors.ribbon,
                    colors.sidebar,
                    colors.panel,
                    colors.canvas,
                    colors.status,
                    colors.input,
                    colors.hover,
                    colors.selected,
                    v.panel_fill,
                    v.window_fill,
                    v.extreme_bg_color,
                ] {
                    assert_eq!(surface.a(), 255);
                    assert!(luminance(surface) < 0.10);
                    assert!(contrast(surface, colors.text) >= 4.5);
                    assert!(contrast(surface, colors.secondary_text) >= 4.5);
                }
                for widget in [
                    v.widgets.noninteractive,
                    v.widgets.inactive,
                    v.widgets.hovered,
                    v.widgets.active,
                    v.widgets.open,
                ] {
                    assert!(contrast(widget.bg_fill, widget.fg_stroke.color) >= 4.5);
                    assert!(contrast(widget.bg_fill, widget.bg_stroke.color) >= 3.);
                }
                assert!(contrast(v.error_fg_color, colors.panel) >= 4.5);
                assert!(contrast(v.hyperlink_color, colors.panel) >= 4.5);
                after.visuals = before.visuals.clone();
                assert_eq!(before, after);
                apply_theme(&ctx, mode, &classic, opaque, false);
                assert_eq!(ctx.style().as_ref(), &before);
            }
        }
    }

    #[test]
    fn preference_store_is_private_and_capture_is_isolated() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            env::temp_dir().join(format!("studio-appearance-{}-{stamp}", std::process::id()));
        let path = directory.join("appearance.json");
        save_mode(&path, ThemeMode::Glass, false).unwrap();
        assert_eq!(read_mode(&path), Some((ThemeMode::Glass, false)));
        let mut preferences = Preferences {
            mode: ThemeMode::Glass,
            dark: false,
            path: Some(path.clone()),
        };
        fs::write(&path, br#"{"schema":1,"theme":"glass"}"#).unwrap();
        assert_eq!(read_mode(&path), Some((ThemeMode::Glass, false)));
        preferences.set_appearance(ThemeMode::Glass, true).unwrap();
        assert_eq!(read_mode(&path), Some((ThemeMode::Glass, true)));
        preferences.set_mode(ThemeMode::Classic).unwrap();
        assert_eq!(read_mode(&path), Some((ThemeMode::Classic, true)));
        preferences
            .set_appearance(ThemeMode::Classic, false)
            .unwrap();
        assert_eq!(read_mode(&path), Some((ThemeMode::Classic, false)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        fs::write(&path, br#"{"schema":99,"theme":"glass"}"#).unwrap();
        assert_eq!(read_mode(&path), None);
        fs::write(&path, b"corrotto").unwrap();
        assert_eq!(read_mode(&path), None);
        let mut isolated = Preferences::load(true, true);
        assert_eq!(isolated.mode(), ThemeMode::Glass);
        isolated.set_mode(ThemeMode::Classic).unwrap();
        assert!(isolated.path.is_none());
        assert_eq!(Preferences::load(false, true).mode(), ThemeMode::Classic);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn themes_keep_spacing_fonts_and_widget_geometry_exactly() {
        let ctx = Context::default();
        ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(13., 7.);
            style.spacing.button_padding = egui::vec2(8., 5.);
            style.visuals.widgets.hovered.expansion = 2.;
            style.visuals.widgets.active.bg_stroke.width = 3.;
        });
        let before = ctx.style().as_ref().clone();
        for opaque in [false, true] {
            apply(&ctx, ThemeMode::Glass, &before.visuals, opaque);
            let mut after = ctx.style().as_ref().clone();
            assert_eq!(
                after.visuals.resize_corner_size,
                before.visuals.resize_corner_size
            );
            assert_eq!(
                after.visuals.clip_rect_margin,
                before.visuals.clip_rect_margin
            );
            assert_eq!(after.visuals.widgets.hovered.expansion, 2.);
            assert_eq!(after.visuals.widgets.active.bg_stroke.width, 3.);
            assert_eq!(palette(&ctx).canvas.a(), 255);
            assert_eq!(palette(&ctx).panel.a(), 255);
            after.visuals = before.visuals.clone();
            assert_eq!(after, before);
        }
        apply(&ctx, ThemeMode::Classic, &before.visuals, true);
        assert_eq!(ctx.style().as_ref(), &before);
        assert_eq!(current(&ctx), ThemeMode::Classic);
    }
}
