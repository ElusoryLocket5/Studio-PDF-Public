//! Regolazioni locali delle lenti. L’anteprima usa solo un campione disegnato
//! dall’app, mai il documento, altre finestre o lo sfondo del desktop.
use super::{appearance, glass};
use eframe::egui::{
    pos2, vec2, Align, Color32, Context, Grid, Id, Layout, Rect, Sense, Slider, Stroke, StrokeKind,
    Ui,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use studio_pdf::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Accent {
    #[default]
    Amber,
    Blue,
    Teal,
}
impl Accent {
    pub(super) fn reflection(self, dark: bool) -> Color32 {
        match (self, dark) {
            (Self::Amber, false) => Color32::from_rgb(255, 203, 159),
            (Self::Amber, true) => Color32::from_rgb(122, 78, 54),
            (Self::Blue, false) => Color32::from_rgb(165, 211, 255),
            (Self::Blue, true) => Color32::from_rgb(43, 83, 133),
            (Self::Teal, false) => Color32::from_rgb(148, 229, 212),
            (Self::Teal, true) => Color32::from_rgb(32, 94, 86),
        }
    }

    pub(super) fn ink(self, dark: bool) -> Color32 {
        match (self, dark) {
            (Self::Amber, false) => Color32::from_rgb(158, 53, 8),
            (Self::Blue, false) => Color32::from_rgb(15, 80, 168),
            (Self::Teal, false) => Color32::from_rgb(0, 98, 91),
            (Self::Amber, true) => Color32::from_rgb(255, 175, 114),
            (Self::Blue, true) => Color32::from_rgb(142, 201, 255),
            (Self::Teal, true) => Color32::from_rgb(105, 220, 202),
        }
    }
    pub(super) fn tints(self, dark: bool) -> (Color32, Color32) {
        let (hover, selected) = match (self, dark) {
            (Self::Amber, false) => ([255, 237, 221], [255, 222, 193]),
            (Self::Blue, false) => ([231, 242, 255], [204, 227, 255]),
            (Self::Teal, false) => ([222, 246, 241], [193, 236, 227]),
            (Self::Amber, true) => ([80, 66, 59], [94, 58, 37]),
            (Self::Blue, true) => ([52, 68, 88], [35, 65, 101]),
            (Self::Teal, true) => ([46, 72, 72], [27, 71, 68]),
        };
        let color = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
        (color(hover), color(selected))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Optics {
    #[serde(default)]
    pub(super) accent: Accent,
    pub(super) light: f32,
    pub(super) refraction: f32,
    pub(super) depth: f32,
    pub(super) dispersion: f32,
    pub(super) frost: f32,
    pub(super) splay: f32,
}

impl Default for Optics {
    fn default() -> Self {
        Self {
            accent: Accent::default(),
            light: 0.67,
            refraction: 0.68,
            depth: 0.52,
            dispersion: 0.55,
            frost: 0.27,
            splay: 0.54,
        }
    }
}

impl Optics {
    fn valid(self) -> bool {
        [
            self.light,
            self.refraction,
            self.depth,
            self.dispersion,
            self.frost,
            self.splay,
        ]
        .into_iter()
        .all(|n| (0.0..=1.0).contains(&n))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema: u8,
    optics: Optics,
}

fn path() -> Option<PathBuf> {
    if cfg!(test) || env::var_os("STUDIO_TEST_SCREENSHOTS").is_some() {
        return None;
    }
    #[cfg(target_os = "macos")]
    let directory =
        PathBuf::from(env::var_os("HOME")?).join("Library/Application Support/Studio PDF");
    #[cfg(target_os = "windows")]
    let directory = PathBuf::from(env::var_os("APPDATA")?).join("Studio PDF");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let directory = PathBuf::from(env::var_os("HOME")?).join(".config/studio-pdf");
    Some(directory.join("optics.json"))
}

fn read(path: &Path) -> Option<Optics> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > 4096 {
        return None;
    }
    let saved: Saved = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    (saved.schema == 1 && saved.optics.valid()).then_some(saved.optics)
}

fn save(path: &Path, optics: Optics) -> Result<()> {
    if !optics.valid() {
        return Err("Regolazioni del vetro fuori intervallo.".into());
    }
    let dir = path.parent().ok_or("Cartella delle preferenze assente.")?;
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let tmp = dir.join(format!(".optics-{}-{stamp}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| -> Result<()> {
        serde_json::to_writer_pretty(&mut file, &Saved { schema: 1, optics })?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn key() -> Id {
    Id::new("studio-pdf-optics")
}

/// Un solo accesso alle preferenze per contesto, anche con molte lenti.
pub(super) fn current(ctx: &Context) -> Optics {
    let id = key();
    if let Some(values) = ctx.data(|d| d.get_temp::<Optics>(id)) {
        return values;
    }
    let values = path().as_deref().and_then(read).unwrap_or_default();
    ctx.data_mut(|d| d.insert_temp(id, values));
    values
}

pub(super) fn capture_accent(ctx: &Context, tab: usize) {
    // The isolated screenshot tour exercises all materials without writing
    // any user preferences. The PDF itself is always left uncoloured.
    let accent = [Accent::Amber, Accent::Blue, Accent::Teal][tab % 3];
    let value = Optics {
        accent,
        ..current(ctx)
    };
    ctx.data_mut(|d| d.insert_temp(key(), value));
}

pub(super) fn proof(ctx: &Context, step: usize) -> bool {
    let mut preset = Optics::default();
    match step {
        1 => preset.refraction = 0.,
        2 => preset.dispersion = 0.,
        3 => preset.frost = 1.,
        4 => preset.splay = 1.,
        5 => preset.light = 0.,
        6 => preset.depth = 1.,
        _ => return false,
    }
    ctx.data_mut(|d| d.insert_temp(key(), preset));
    true
}

fn update(ctx: &Context, value: Optics) {
    let deadline = ctx.input(|i| i.time) + 0.25;
    ctx.data_mut(|d| {
        d.insert_temp(key(), value);
        d.insert_temp(key().with("dirty"), deadline);
    });
    ctx.request_repaint();
}

// Raggruppa anche le regolazioni da tastiera tenendo premute le frecce.
fn flush_if_idle(ctx: &Context) {
    let Some(until) = ctx.data(|d| d.get_temp::<f64>(key().with("dirty"))) else {
        return;
    };
    let (dragging, released, now) =
        ctx.input(|i| (i.pointer.any_down(), i.pointer.any_released(), i.time));
    if dragging {
        return;
    }
    if released || now >= until {
        flush(ctx);
    } else {
        ctx.request_repaint_after(Duration::from_secs_f64((until - now).min(0.25)));
    }
}

/// Il trascinamento aggiorna solo la memoria. Un unico salvataggio al rilascio
/// o quando si chiude il pannello anche se il puntatore è ancora premuto.
pub(super) fn flush(ctx: &Context) {
    let dirty = key().with("dirty");
    if ctx.data_mut(|d| d.remove_temp::<f64>(dirty)).is_none() {
        return;
    }
    let error = key().with("error");
    let result = path().map(|file| save(&file, current(ctx)));
    ctx.data_mut(|d| {
        if let Some(Err(e)) = result {
            d.insert_temp(
                error,
                studio_pdf::localized!("Regolazioni non salvate. {}" => "Settings not saved. {}", crate::language::message(&e)),
            );
        } else {
            d.remove::<String>(error);
        }
    });
}

fn preview(ui: &mut Ui) {
    let colors = appearance::palette(ui.ctx());
    let dark = appearance::dark(ui.ctx());
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
    if !ui.is_rect_visible(area) {
        return;
    }
    let p = ui.painter_at(area);
    let base = if dark {
        Color32::from_rgb(27, 38, 63)
    } else {
        Color32::from_rgb(220, 236, 255)
    };
    p.rect_filled(area, 10., base);
    let at = |x: f32, y: f32| {
        pos2(
            area.left() + area.width() * x,
            area.top() + area.height() * y,
        )
    };
    for (x, y, r, c) in [
        (0.22, 0.78, 35., Color32::from_rgb(43, 125, 248)),
        (0.39, 0.17, 26., Color32::from_rgb(34, 196, 184)),
        (0.64, 0.77, 29., Color32::from_rgb(249, 118, 73)),
        (0.79, 0.26, 34., Color32::from_rgb(146, 97, 238)),
    ] {
        p.circle_filled(at(x, y), r, c);
    }
    let ink = if dark {
        Color32::from_white_alpha(160)
    } else {
        Color32::from_black_alpha(115)
    };
    for n in 0..27 {
        let x = 0.04 + n as f32 * 0.034;
        p.line_segment([at(x, 1.), at(x + 0.045, 0.)], Stroke::new(1.6_f32, ink));
    }
    let lens = Rect::from_center_size(area.center(), vec2(area.width() * 0.64, 50.));
    if !super::lens::sample(&p, lens, 24., colors.input) {
        p.rect_stroke(
            lens,
            24.,
            Stroke::new(1_f32, colors.edge),
            StrokeKind::Inside,
        );
    }
}

fn slider(ui: &mut Ui, label: &str, help: &str, value: &mut f32) {
    let caption = ui.label(label).on_hover_text(help);
    let mut percent = (*value * 100.).round() as i32;
    let response = ui
        .add(
            Slider::new(&mut percent, 0..=100)
                .suffix(" %")
                .trailing_fill(true)
                .handle_shape(eframe::egui::style::HandleShape::Circle),
        )
        .labelled_by(caption.id)
        .on_hover_text(help);
    if response.changed() {
        *value = percent.clamp(0, 100) as f32 / 100.;
    }
    ui.end_row();
}

fn unavailable(material: glass::Capabilities) -> Option<&'static str> {
    if material.reduce_transparency || material.increase_contrast {
        Some(crate::language::tr("macOS ha attivato Riduci trasparenza o Aumenta contrasto. Le regolazioni sono sospese e i valori restano memorizzati."))
    } else if material.kind == glass::MaterialKind::Opaque {
        Some(crate::language::tr(
            "Il materiale traslucido non è disponibile su questo sistema.",
        ))
    } else {
        None
    }
}

fn save_controls(ui: &mut Ui, before: Optics, values: Optics) {
    if values != before {
        update(ui.ctx(), values);
    }
    flush_if_idle(ui.ctx());
    if let Some(error) = ui.ctx().data(|d| d.get_temp::<String>(key().with("error"))) {
        ui.colored_label(ui.visuals().error_fg_color, error);
        if ui
            .button(crate::language::tr("Riprova il salvataggio"))
            .clicked()
        {
            update(ui.ctx(), values);
            flush(ui.ctx());
        }
    }
}

pub(super) fn accent_choice(ui: &mut Ui) {
    let before = current(ui.ctx());
    let mut values = before;
    ui.horizontal(|ui| {
        for (choice, label) in [
            (Accent::Amber, crate::language::tr("Ambra")),
            (Accent::Blue, crate::language::tr("Blu")),
            (Accent::Teal, crate::language::tr("Giada")),
        ] {
            let selected = values.accent == choice;
            let (r, response) =
                ui.allocate_exact_size(vec2(84., 27.), eframe::egui::Sense::click());
            response.widget_info(|| {
                eframe::egui::WidgetInfo::selected(
                    eframe::egui::WidgetType::RadioButton,
                    ui.is_enabled(),
                    selected,
                    label,
                )
            });
            #[cfg(test)]
            super::interaction::record(ui, label, r);
            if response.clicked() {
                values.accent = choice;
            }
            let dark = appearance::dark(ui.ctx());
            let ink = choice.ink(dark);
            let p = ui.painter();
            if selected || response.hovered() || response.has_focus() {
                p.rect_filled(r, 6, choice.tints(dark).0);
                if selected || response.has_focus() {
                    p.rect_stroke(r, 6, Stroke::new(1_f32, ink), StrokeKind::Inside);
                }
            }
            let c = r.left_center() + vec2(16., 0.);
            p.circle_filled(c, 7., choice.ink(false));
            if dark {
                p.circle_stroke(c, 7., Stroke::new(1_f32, ink));
            }
            if selected {
                p.line_segment(
                    [c + vec2(-3., 0.), c + vec2(-1., 2.)],
                    Stroke::new(1.5_f32, Color32::WHITE),
                );
                p.line_segment(
                    [c + vec2(-1., 2.), c + vec2(3., -2.)],
                    Stroke::new(1.5_f32, Color32::WHITE),
                );
            }
            p.text(
                c + vec2(13., 0.),
                eframe::egui::Align2::LEFT_CENTER,
                label,
                eframe::egui::FontId::proportional(13.),
                appearance::palette(ui.ctx()).text,
            );
            response.on_hover_text(crate::language::tr(
                "Cambia il colore dei comandi e della Home in entrambi gli stili.",
            ));
        }
    });
    save_controls(ui, before, values);
}

pub(super) fn controls(ui: &mut Ui) {
    ui.scope(|ui| {
        let mut values = current(ui.ctx());
        let before = values;
        let reason = unavailable(glass::availability()).or_else(|| {
            (!super::lens::available(ui.ctx()) && appearance::current(ui.ctx())==appearance::ThemeMode::Glass)
                .then_some(crate::language::tr("Il filtro grafico non è disponibile. È attivo il vetro satinato senza rifrazione."))
        });
        let enabled = reason.is_none();
        ui.spacing_mut().item_spacing.y = 4.;
        ui.horizontal(|ui| {
            ui.label(crate::language::tr("Aspetto del vetro"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add_enabled(
                        values != Optics::default() && (enabled || values.accent != Accent::default()),
                        eframe::egui::Button::new(crate::language::tr("Ripristina")),
                    )
                    .on_hover_text(crate::language::tr("Ripristina il colore e le sei regolazioni del vetro."))
                    .clicked()
                {
                    values = Optics::default();
                }
            });
        });
        if let Some(reason) = reason {
            ui.label(reason);
        }
        let width = (ui.available_width() - 175.).clamp(88., 280.);
        ui.add_enabled_ui(enabled, |ui| {
            ui.spacing_mut().slider_width = width;
            ui.spacing_mut().slider_rail_height = 5.;
            let dark = appearance::dark(ui.ctx());
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = values.accent.ink(dark);
            visuals.widgets.inactive.bg_fill=if dark {Color32::from_gray(94)} else {Color32::from_rgb(209,204,201)};
            visuals.widgets.inactive.fg_stroke.color=if dark {Color32::from_gray(220)} else {Color32::from_rgb(76,68,61)};
            Grid::new("regolazioni-lenti")
                .num_columns(2)
                .spacing(vec2(12., 3.))
                .show(ui, |ui| {
                    slider(
                        ui,
                        crate::language::tr("Luce"),
                        crate::language::tr("Light · Intensità dei riflessi luminosi."),
                        &mut values.light,
                    );
                    slider(
                        ui,
                        crate::language::tr("Rifrazione"),
                        crate::language::tr("Refraction · Quanto il vetro piega le linee sottostanti."),
                        &mut values.refraction,
                    );
                    slider(
                        ui,
                        crate::language::tr("Profondità"),
                        crate::language::tr("Depth · Spessore apparente della lente."),
                        &mut values.depth,
                    );
                    slider(
                        ui,
                        crate::language::tr("Dispersione"),
                        crate::language::tr("Dispersion · Separazione dei colori lungo i bordi."),
                        &mut values.dispersion,
                    );
                    slider(
                        ui,
                        crate::language::tr("Satinatura"),
                        crate::language::tr("Frost · Sfocatura dei dettagli sotto il vetro."),
                        &mut values.frost,
                    );
                    slider(
                        ui,
                        crate::language::tr("Apertura"),
                        crate::language::tr("Splay · Ampiezza dell’effetto sui bordi."),
                        &mut values.splay,
                    );
                });
        });
        save_controls(ui, before, values);
        if enabled {
            preview(ui);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn toolbar_reflections_track_the_active_accent_in_day_and_night_modes() {
        let ctx = Context::default();
        for dark in [false, true] {
            for (step, accent) in [Accent::Amber, Accent::Blue, Accent::Teal]
                .into_iter()
                .enumerate()
            {
                capture_accent(&ctx, step);
                let c = current(&ctx).accent.reflection(dark);
                assert_eq!(c, accent.reflection(dark));
                assert!(match accent {
                    Accent::Amber => c.r() > c.g() && c.g() > c.b(),
                    Accent::Blue => c.b() > c.g() && c.g() > c.r(),
                    Accent::Teal => c.g() > c.b() && c.b() > c.r(),
                });
            }
        }
    }

    #[test]
    fn migrate_optics_preserving_controls() {
        let mut data = serde_json::to_value(Optics::default()).unwrap();
        data.as_object_mut().unwrap().remove("accent");
        data["light"] = 0.4.into();
        let mut old: Optics = serde_json::from_value(data).unwrap();
        assert_eq!(old.accent, Accent::Amber);
        assert_eq!(old.light, 0.4);
        old.accent = Accent::Teal;
        assert_eq!(
            old,
            serde_json::from_slice::<Optics>(&serde_json::to_vec(&old).unwrap()).unwrap()
        );
    }

    use super::*;
    use eframe::egui::RawInput;

    #[test]
    fn optical_defaults_are_isolated_and_live_until_commit() {
        assert!(path().is_none());
        let ctx = Context::default();
        let initial = current(&ctx);
        assert_eq!(
            [
                initial.light,
                initial.refraction,
                initial.depth,
                initial.dispersion,
                initial.frost,
                initial.splay
            ],
            [0.67, 0.68, 0.52, 0.55, 0.27, 0.54]
        );
        for (now, light) in [(0.0, 0.13), (0.12, 0.47), (0.30, 1.0)] {
            let _ = ctx.run(
                RawInput {
                    time: Some(now),
                    ..Default::default()
                },
                |ctx| {
                    update(ctx, Optics { light, ..initial });
                    flush_if_idle(ctx);
                    assert_eq!(current(ctx).light, light);
                    assert!(ctx
                        .data(|d| d.get_temp::<f64>(key().with("dirty")))
                        .is_some());
                },
            );
        }
        let _ = ctx.run(
            RawInput {
                time: Some(0.60),
                ..Default::default()
            },
            flush_if_idle,
        );
        assert!(ctx
            .data(|d| d.get_temp::<f64>(key().with("dirty")))
            .is_none());
        assert_eq!(current(&ctx).light, 1.0);
        assert_eq!(current(&Context::default()), initial);
        update(&ctx, initial);
        flush(&ctx);
        assert_eq!(current(&ctx), initial);
    }

    #[test]
    fn optical_accessibility_only_disables_incompatible_materials() {
        let mut material = glass::Capabilities {
            kind: glass::MaterialKind::LiquidGlass,
            reduce_transparency: false,
            increase_contrast: false,
            reduce_motion: true,
        };
        assert_eq!(unavailable(material), None);
        material.kind = glass::MaterialKind::Vibrancy;
        assert_eq!(unavailable(material), None);
        material.increase_contrast = true;
        assert!(unavailable(material).is_some());
        material.increase_contrast = false;
        material.reduce_transparency = true;
        assert!(unavailable(material).is_some());
        material.reduce_transparency = false;
        material.kind = glass::MaterialKind::Opaque;
        assert!(unavailable(material).is_some());
    }

    #[test]
    fn optics_file_is_private_atomic_and_checked() -> Result<()> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir = env::temp_dir().join(format!("studio-optics-{}-{stamp}", std::process::id()));
        fs::create_dir(&dir)?;
        let file = dir.join("optics.json");
        let initial = Optics::default();
        save(&file, initial)?;
        let changed = Optics {
            depth: 0.,
            light: 1.,
            ..initial
        };
        save(&file, changed)?;
        assert_eq!(read(&file), Some(changed));
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(&file)?.permissions().mode() & 0o777, 0o600);
        }
        for frost in [f32::NAN, -0.01, 1.01] {
            assert!(save(&file, Optics { frost, ..initial }).is_err());
            assert_eq!(read(&file), Some(changed));
        }
        for invalid in [
            Saved {
                schema: 2,
                optics: initial,
            },
            Saved {
                schema: 1,
                optics: Optics {
                    splay: 8.,
                    ..initial
                },
            },
        ] {
            fs::write(&file, serde_json::to_vec(&invalid)?)?;
            assert!(read(&file).is_none());
        }
        fs::write(&file, b"{")?;
        assert!(read(&file).is_none());
        fs::write(&file, [b'x'; 4097])?;
        assert!(read(&file).is_none());
        fs::remove_file(file)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
