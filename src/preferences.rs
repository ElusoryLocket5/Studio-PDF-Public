//! Impostazioni separate dai comandi e dalla geometria del documento.
use super::*;

impl Studio {
    pub(super) fn settings_ui(&mut self, ctx: &Context, action: &mut Option<Action>) {
        let reveal = appearance::transition(ctx, "preferences", self.ui.settings_open as usize);
        if !self.ui.settings_open {
            return;
        }
        let mut open = true;
        let mut close = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let mut chosen = self.ui.appearance.mode();
        let mut dark = self.ui.appearance.dark();
        let mut sheet = lens::Sheet::new(ctx, Frame::window(&ctx.style()));
        let response = Window::new("Impostazioni").frame(sheet.frame)
            .id(Id::new("impostazioni-studio-pdf"))
            .collapsible(false).resizable(false).default_width(480.)
            .open(&mut open)
            .show(ctx, |ui| {
                sheet.begin(ui);
                ui.multiply_opacity(0.65+0.35*reveal);
                ui.spacing_mut().item_spacing.y = 9.;
                ScrollArea::vertical().max_height((ctx.content_rect().height()-176.).clamp(210.,680.)).show(ui, |ui| {
                ui.label(RichText::new("Aspetto").strong());
                ui.horizontal(|ui| {
                    for mode in [appearance::ThemeMode::Classic, appearance::ThemeMode::Glass] {
                        let button = ui.selectable_value(&mut chosen, mode, mode.label());
                        #[cfg(test)]
                        interaction::record(ui, mode.label(), button.rect);
                        #[cfg(not(test))]
                        let _ = button;
                    }
                    ui.add_space(8.);
                    let _toggle = ui.checkbox(&mut dark,"Modalità scura");
                    #[cfg(test)]
                    interaction::record(ui,"Modalità scura",_toggle.rect);
                });
                ui.label("Categorie, nomi e posizioni dei comandi rimangono gli stessi.");
                let material = glass::availability();
                ui.label(RichText::new(match material.kind {
                    glass::MaterialKind::LiquidGlass => "Materiale Liquid Glass nativo di macOS.",
                    glass::MaterialKind::Vibrancy => "Materiale macOS compatibile con questa versione del sistema.",
                    glass::MaterialKind::Opaque => "Superfici opache per rispettare accessibilità e contrasto.",
                }).small().color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)));
                if chosen == appearance::ThemeMode::Glass {
                    optics::controls(ui);
                } else {
                    optics::classic_controls(ui);
                }
                ui.separator();
                if let Some(recovery)=&mut self.recovery {
                    ui.label(RichText::new("Recupero automatico").strong());
                    let mut secs=recovery.interval();
                    ui.horizontal(|ui|{
                        ui.label("Conserva una bozza privata ogni");
                        egui::ComboBox::from_id_salt("intervallo-recupero")
                            .selected_text(format!("{secs} s")).show_ui(ui,|ui|{
                                for n in [5,10,30,60] {ui.selectable_value(&mut secs,n,format!("{n} s"));}
                            });
                    });
                    if secs!=recovery.interval(){
                        if let Err(e)=recovery.set_interval(secs){self.ui.update_error=Some(e.to_string());}
                    }
                    ui.small("L’originale cambia solo quando premi Salva. Applica le modifiche nell’editor foto per includerle nella bozza.");
                    ui.separator();
                }
                self.versions.settings(ui);
                #[cfg(target_os = "macos")]
                {
                    ui.label(RichText::new("Aggiornamenti").strong());
                    let status = if cfg!(test) || self.ui.capture.is_some() {
                        "Aggiornamenti pubblici senza account. Verifica automatica esclusa dai campioni di prova.".into()
                    } else {
                        updates::status().unwrap_or_else(|e| e.to_string())
                    };
                    ui.label(status);
                    ui.horizontal(|ui| {
                        if ui.button("Verifica aggiornamenti…").clicked() { *action = Some(Action::Cmd("updates")); }
                        if ui.button("Informazioni…").clicked() { *action = Some(Action::Cmd("updateaccess")); }
                    });
                    ui.label(RichText::new("Gli aggiornamenti pubblici non richiedono un account. Prima del riavvio l’app conserva i documenti aperti e le modifiche, poi li ripristina senza sovrascrivere gli originali.").small().color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)));
                }
                if let Some(error) = &self.ui.update_error { ui.colored_label(appearance::ui_color(ui.ctx(),RED), error); }
                });
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Fine").clicked() { close = true; }
                });
            });
        if chosen != self.ui.appearance.mode() || dark != self.ui.appearance.dark() {
            if let Err(error) = self.ui.appearance.set_appearance(chosen, dark) {
                self.ui.update_error = Some(error.to_string());
            }
            ctx.request_repaint();
        }
        self.ui.settings_open = open && !close;
        if !self.ui.settings_open || chosen != appearance::ThemeMode::Glass {
            optics::flush(ctx);
        }
        if let Some(window) = response {
            sheet.finish(window.response.rect);
            appearance::record_region(ctx, window.response.rect, 14., glass::Role::Floating);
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
