//! Stesse metriche e stesso accento nei pannelli Classico e Liquid Glass.
use super::*;

fn neutral(ctx: &Context, light: u8, dark: u8) -> Color32 {
    Color32::from_gray(if appearance::dark(ctx) { dark } else { light })
}

pub(super) fn frame(ctx: &Context, base: Frame) -> Frame {
    base.fill(neutral(ctx, 255, 45))
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 13,
        })
        .corner_radius(17)
        .stroke(Stroke::new(1_f32, neutral(ctx, 200, 89)))
}

// Apply locally. A dialog must never recolor a document, its tools or the next window.
pub(super) fn form_style(ui: &mut Ui) {
    let ctx = ui.ctx();
    let p = appearance::palette(ctx);
    let focus = appearance::accent(ctx);
    let (hover, selected) = optics::current(ctx).accent.tints(appearance::dark(ctx));
    let divider = neutral(ctx, 222, 87);
    let control = neutral(ctx, 237, 79);
    let edge = neutral(ctx, 180, 136);
    let input = neutral(ctx, 255, 43);
    let v = ui.visuals_mut();
    v.selection.bg_fill = selected;
    v.selection.stroke = Stroke::new(1.5_f32, focus);
    v.text_cursor.stroke.color = focus;
    v.weak_text_color = Some(p.secondary_text);
    v.hyperlink_color = focus;
    v.text_edit_bg_color = Some(input);
    v.extreme_bg_color = input;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, divider);
    v.widgets.noninteractive.fg_stroke.color = p.text;
    v.widgets.noninteractive.bg_fill = control;
    for (w, fill, border) in [
        (&mut v.widgets.inactive, control, edge),
        (&mut v.widgets.hovered, hover, focus),
        (&mut v.widgets.active, selected, focus),
        (&mut v.widgets.open, selected, focus),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1_f32, border);
        w.fg_stroke.color = p.text;
        w.corner_radius = CornerRadius::same(6);
        w.expansion = 0.;
    }
}

// Keep the egui response, focus, hit area and accessibility state. Only the
// indicator changes to match the selected accent in both materials.
pub(super) fn check<'a>(ui: &mut Ui, checked: &'a mut bool, label: impl IntoAtoms<'a>) -> Response {
    let was_checked = *checked;
    let r = ui.checkbox(checked, label);
    let rect = ui.spacing().icon_rectangles(r.rect).1;
    let c = rect.center();
    if was_checked != r.changed() {
        ui.painter()
            .rect_filled(rect, 4, appearance::primary(ui.ctx()));
        ui.painter().add(Shape::line(
            vec![c + vec2(-4., 0.), c + vec2(-1., 3.), c + vec2(4., -4.)],
            Stroke::new(1.7_f32, WHITE),
        ));
    } else {
        let v = ui.style().interact(&r);
        ui.painter()
            .rect(rect, 4, v.bg_fill, v.bg_stroke, StrokeKind::Inside);
    }
    r
}

pub(super) fn radio<'a, T: PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    choice: T,
    label: impl IntoAtoms<'a>,
) -> Response {
    let selected = *value == choice;
    let r = ui.radio_value(value, choice, label);
    if selected || r.changed() {
        let rect = ui.spacing().icon_rectangles(r.rect).1;
        ui.painter().circle_filled(
            rect.center(),
            rect.width() / 2.,
            appearance::primary(ui.ctx()),
        );
        ui.painter().circle_filled(rect.center(), 3., WHITE);
    }
    r
}

pub(super) fn heading(ui: &mut Ui, title: &str, closable: bool) -> bool {
    let spacing = ui.spacing_mut();
    spacing.item_spacing = vec2(8., 7.);
    spacing.button_padding = vec2(10., 4.);
    spacing.interact_size.y = 25.;
    spacing.icon_width = 15.;
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::hover());
    ui.painter().hline(
        bar.left() - 16. ..=bar.right() + 16.,
        bar.bottom(),
        Stroke::new(1_f32, neutral(ui.ctx(), 228, 79)),
    );
    ui.painter().text(
        bar.left_center() + vec2(3., 0.),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(14.),
        neutral(ui.ctx(), 78, 232),
    );
    let mut close = false;
    if closable {
        let c = bar.right_center() - vec2(7., 0.);
        let r = ui
            .interact(
                Rect::from_center_size(c, vec2(24., 24.)),
                ui.id().with("close"),
                Sense::click(),
            )
            .on_hover_text(crate::language::tr("Chiudi (Esc)"));
        r.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, true, crate::language::tr("Chiudi"))
        });
        if r.hovered() || r.has_focus() {
            ui.painter()
                .circle_filled(c, 10., ui.visuals().widgets.hovered.bg_fill);
        }
        for dy in [4., -4.] {
            let d = vec2(4., dy);
            ui.painter().line_segment(
                [c - d, c + d],
                Stroke::new(1.35_f32, neutral(ui.ctx(), 86, 219)),
            );
        }
        close = r.clicked();
    }
    ui.add_space(6.);
    close
}

pub(super) fn hint(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(12.)
            .color(appearance::palette(ui.ctx()).secondary_text),
    );
}

pub(super) fn inset(ui: &Ui) -> Frame {
    Frame::new()
        .inner_margin(Margin::symmetric(16, 14))
        .corner_radius(7)
        .fill(neutral(ui.ctx(), 248, 53))
        .stroke(Stroke::new(1_f32, neutral(ui.ctx(), 234, 75)))
}

pub(super) fn primary_button(ctx: &Context, label: &'static str) -> Button<'static> {
    Button::new(RichText::new(label).color(WHITE))
        .fill(appearance::primary(ctx))
        .stroke(Stroke::NONE)
        .corner_radius(6)
        .min_size(vec2(72., 26.))
}

pub(super) fn segments(ui: &mut Ui, key: &str, labels: &[&str], index: &mut usize, center: bool) {
    let font = FontId::proportional(13.);
    let widths: Vec<_> = labels
        .iter()
        .map(|&s| {
            ui.painter()
                .layout_no_wrap(s.to_owned(), font.clone(), WHITE)
                .size()
                .x
                .ceil()
                + 24.
        })
        .collect();
    let width = widths.iter().sum::<f32>();
    let (line, _) = ui.allocate_exact_size(
        vec2(if center { ui.available_width() } else { width }, 26.),
        Sense::hover(),
    );
    let track = Rect::from_center_size(line.center(), vec2(width, line.height()));
    let mut x = track.left();
    let mut buttons = Vec::new();
    for (i, (&name, w)) in labels.iter().zip(widths).enumerate() {
        let rect = Rect::from_min_size(pos2(x, track.top()), vec2(w, track.height()));
        let r = ui.interact(rect, ui.make_persistent_id((key, i)), Sense::click());
        if r.clicked() {
            *index = i;
        }
        r.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::SelectableLabel,
                ui.is_enabled(),
                i == *index,
                name,
            )
        });
        #[cfg(test)]
        interaction::record(ui, name, rect);
        buttons.push((name, r));
        x += w;
    }
    let p = ui.painter();
    p.rect_filled(track, 6, neutral(ui.ctx(), 236, 78));
    for (i, (name, r)) in buttons.iter().enumerate() {
        let rect = r.rect;
        let active = *index == i;
        if active {
            p.rect_filled(rect, 6, appearance::primary(ui.ctx()));
        } else if r.hovered() {
            p.rect_filled(rect, 6, ui.visuals().widgets.hovered.bg_fill);
        } else if i > 0 && *index != i - 1 {
            p.vline(
                rect.left(),
                rect.top() + 6. ..=rect.bottom() - 6.,
                Stroke::new(1_f32, neutral(ui.ctx(), 208, 105)),
            );
        }
        if r.has_focus() && !r.hovered() {
            p.rect_stroke(
                rect.expand(2.),
                7,
                Stroke::new(1.5_f32, appearance::accent(ui.ctx())),
                StrokeKind::Outside,
            );
        }
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            *name,
            font.clone(),
            if active {
                WHITE
            } else {
                appearance::palette(ui.ctx()).text
            },
        );
    }
}

fn style_label(ui: &mut Ui, label: &str) {
    // Reserve the entire column even when the text is short. A right-to-left
    // child in a Grid would report its text width instead of its full bounds.
    let (rect, response) = ui.allocate_exact_size(vec2(145., 26.), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, label));
    ui.painter().text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        label,
        FontId::proportional(13.),
        appearance::palette(ui.ctx()).text,
    );
    #[cfg(test)]
    interaction::record(ui, label, rect);
}

fn appearance_tab(ui: &mut Ui, chosen: &mut appearance::ThemeMode, dark: &mut bool) {
    crate::language::controls(ui);
    use appearance::ThemeMode::{Classic, Glass};
    let mut style = usize::from(*chosen == Glass);
    Grid::new("settings-style")
        .spacing(vec2(14., 10.))
        .num_columns(2)
        .show(ui, |ui| {
            style_label(ui, crate::language::tr("Stile"));
            segments(
                ui,
                "theme",
                &[Classic.label(), Glass.label()],
                &mut style,
                false,
            );
            *chosen = if style == 0 { Classic } else { Glass };
            ui.end_row();
            style_label(ui, crate::language::tr("Colore dei comandi"));
            optics::accent_choice(ui);
            ui.end_row();
            ui.label("");
            let _toggle = check(ui, dark, crate::language::tr("Modalità scura"));
            #[cfg(test)]
            interaction::record(ui, "Modalità scura", _toggle.rect);
            ui.end_row();
        });
    ui.separator();
    if *chosen == Glass {
        let id = Id::new("settings-glass-expanded");
        let mut expanded = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let label = if expanded {
            crate::language::tr("▾  Regolazioni Liquid Glass")
        } else {
            crate::language::tr("▸  Regolazioni Liquid Glass")
        };
        if ui
            .add(Button::new(RichText::new(label).color(appearance::accent(ui.ctx()))).frame(false))
            .clicked()
        {
            expanded = !expanded;
            ui.ctx().data_mut(|d| d.insert_temp(id, expanded));
        }
        if expanded {
            optics::controls(ui);
        }
        hint(
            ui,
            match glass::availability().kind {
                glass::MaterialKind::LiquidGlass => {
                    crate::language::tr("Materiale Liquid Glass nativo di macOS.")
                }
                glass::MaterialKind::Vibrancy => {
                    crate::language::tr("Materiale compatibile con questa versione di macOS.")
                }
                glass::MaterialKind::Opaque => crate::language::tr(
                    "Superfici opache per rispettare accessibilità e contrasto.",
                ),
            },
        );
    } else {
        hint(
            ui,
            crate::language::tr(
                "Lo stile e il colore dei comandi non modificano l’aspetto del PDF.",
            ),
        );
    }
}

impl Studio {
    fn recovery_tab(&mut self, ui: &mut Ui) {
        workflows::section_title(ui, crate::language::tr("Bozze private su questo Mac"));
        let intervals = [5, 10, 30, 60];
        let seconds = self.recovery.as_ref().map_or(10, |r| r.interval());
        let mut i = intervals.iter().position(|&s| s == seconds).unwrap_or(1);
        ui.horizontal(|ui| {
            ui.label(crate::language::tr("Conserva una bozza privata ogni"));
            let r = ui.add_enabled_ui(self.recovery.is_some(), |ui| {
                crate::choices::popup(
                    ui,
                    "intervallo-recupero",
                    116.,
                    &mut i,
                    &[
                        crate::language::tr("5 secondi"),
                        crate::language::tr("10 secondi"),
                        crate::language::tr("30 secondi"),
                        crate::language::tr("1 minuto"),
                    ],
                )
            });
            if let Some(recovery) = &mut self.recovery {
                if r.inner.changed() && intervals[i] != seconds {
                    if let Err(e) = recovery.set_interval(intervals[i]) {
                        self.ui.update_error = Some(e.to_string());
                    }
                }
            }
        });
        if self.recovery.is_none() && self.ui.capture.is_none() {
            ui.label(crate::language::tr(
                "Recupero automatico non disponibile in questa sessione.",
            ));
        }
        ui.separator();
        hint(ui,crate::language::tr("L’originale cambia solo quando premi Salva. Nell’editor foto, scegli Applica foto per includere il ritocco nella bozza."));
    }

    #[cfg(target_os = "macos")]
    fn updates_tab(&self, ui: &mut Ui, action: &mut Option<Action>) {
        workflows::section_title(ui, &format!("Studio PDF {}", env!("CARGO_PKG_VERSION")));
        let status = if cfg!(test) || self.ui.capture.is_some() {
            crate::language::tr("Controllo automatico sospeso durante la prova.").into()
        } else {
            updates::status().unwrap_or_else(|e| e.to_string())
        };
        ui.label(status);
        ui.horizontal(|ui| {
            if ui
                .button(crate::language::tr("Verifica aggiornamenti…"))
                .clicked()
            {
                *action = Some(Action::Cmd("updates"));
            }
            if ui.button(crate::language::tr("Informazioni…")).clicked() {
                *action = Some(Action::Cmd("updateaccess"));
            }
        });
        ui.separator();
        hint(ui,crate::language::tr("Gli aggiornamenti sono pubblici e non richiedono un account. Al riavvio Studio PDF riapre i documenti con le modifiche in corso, senza sovrascrivere gli originali."));
    }

    pub(super) fn settings_ui(&mut self, ctx: &Context, _action: &mut Option<Action>) {
        let reveal = appearance::transition(ctx, "preferences", self.ui.settings_open as usize);
        if !self.ui.settings_open {
            return;
        }
        let mut close = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut chosen = self.ui.appearance.mode();
        let mut dark = self.ui.appearance.dark();
        let id = Id::new("settings-tab");
        let mut tab = ctx.data(|d| d.get_temp::<usize>(id)).unwrap_or(0);
        let mut sheet = lens::Sheet::new(ctx, frame(ctx, Frame::window(&ctx.style())));
        let width = 602.;
        let response = Window::new(crate::language::tr("Impostazioni"))
            .frame(sheet.frame)
            .id(Id::new("impostazioni-studio-pdf"))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .default_width(width)
            .default_height(0.)
            .default_pos(ctx.content_rect().center() - vec2((width + 34.) * 0.5, 150.))
            .show(ctx, |ui| {
                sheet.begin(ui);
                ui.set_width(width);
                ui.multiply_opacity(0.65 + 0.35 * reveal);
                close |= heading(ui, crate::language::tr("Impostazioni"), true);
                let labels = [
                    crate::language::tr("Aspetto"),
                    crate::language::tr("Recupero automatico"),
                    crate::language::tr("Versioni precedenti"),
                    #[cfg(target_os = "macos")]
                    crate::language::tr("Aggiornamenti"),
                    #[cfg(target_os = "macos")]
                    "Privacy",
                ];
                let bg = ui.painter().add(Shape::Noop);
                let top = ui.cursor().top() + 13.;
                segments(ui, "prefs-tabs", &labels, &mut tab, true);
                ctx.data_mut(|d| d.insert_temp(id, tab));
                let body = Frame::new()
                    .inner_margin(Margin::symmetric(17, 10))
                    .show(ui, |ui| {
                        ui.set_width(width - 34.);
                        ScrollArea::vertical()
                            .id_salt(("settings-content", tab))
                            .max_height((ctx.content_rect().height() - 182.).max(142.))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_min_height(150.);
                                match tab {
                                    1 => self.recovery_tab(ui),
                                    2 => self.versions.settings(ui),
                                    #[cfg(target_os = "macos")]
                                    3 => self.updates_tab(ui, _action),
                                    #[cfg(target_os = "macos")]
                                    4 => self.ui.diagnostics.settings(ui),
                                    _ => appearance_tab(ui, &mut chosen, &mut dark),
                                }
                                if let Some(error) = &self.ui.update_error {
                                    ui.colored_label(
                                        appearance::ui_color(ctx, RED),
                                        crate::language::tr(error),
                                    );
                                }
                            });
                    });
                let mut rect = body.response.rect;
                rect.min.y = top;
                ui.painter().set(bg, inset(ui).inner_margin(0).paint(rect));
                ui.add_space(5.);
                ui.horizontal(|ui| {
                    hint(ui, concat!("Studio PDF ", env!("CARGO_PKG_VERSION")));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(primary_button(ctx, crate::language::tr("Fine")))
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        if chosen != self.ui.appearance.mode() || dark != self.ui.appearance.dark() {
            if let Err(error) = self.ui.appearance.set_appearance(chosen, dark) {
                self.ui.update_error = Some(error.to_string());
            }
            ctx.request_repaint();
        }
        self.ui.settings_open = !close;
        if close {
            ctx.data_mut(|d| d.remove::<usize>(id));
        }
        if close || chosen != appearance::ThemeMode::Glass {
            optics::flush(ctx);
        }
        if let Some(window) = response {
            sheet.finish(window.response.rect);
            appearance::record_region(ctx, window.response.rect, 17., glass::Role::Floating);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_keeps_draft_and_update_waits_for_every_document() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                time: Some(0.),
                ..Default::default()
            },
            |ctx| studio.draw(ctx),
        );
        let original = studio.current().history.current().clone();
        assert!(studio.ready_for_update());
        studio.action(&ctx, Action::Pick(6, true))?;
        studio.edit.as_mut().unwrap().new = "Bozza da conservare".into();
        studio.action(&ctx, Action::Cmd("settings"))?;
        studio
            .ui
            .appearance
            .set_mode(appearance::ThemeMode::Glass)?;
        for frame in 1..4 {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                    time: Some(frame as f64),
                    ..Default::default()
                },
                |ctx| studio.draw(ctx),
            );
        }
        assert_eq!(studio.edit.as_ref().unwrap().new, "Bozza da conservare");
        assert_eq!(
            studio.current().history.current().as_ref(),
            original.as_ref()
        );
        assert!(!studio.current().dirty());
        assert!(!studio.ready_for_update());
        studio.ui.settings_open = false;
        assert!(!studio.ready_for_update());
        studio.action(&ctx, Action::Replace)?;
        assert!(studio.current().dirty());
        studio.action(&ctx, Action::Switch(0))?;
        assert!(!studio.current().dirty());
        // A saved active document cannot hide another tab's unsaved changes.
        assert!(!studio.ready_for_update());
        Ok(())
    }
}
