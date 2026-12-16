//! Misure dell'immagine: si cambia la geometria PDF, senza ricampionare i pixel.
use super::*;
use studio_pdf::image_layout::Unit;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImageEdit {
    pub(super) object: usize,
    pub(super) original: [f32; 4],
    pub(super) pixels: [u32; 2],
    pub(super) dpi: f32,
    pub(super) locked: bool,
    pub(super) proportions: bool,
    pub(super) open: bool,
    pub(super) units: Unit,
    pub(super) width: String,
    pub(super) height: String,
    bounds: [f32; 4],
}

fn number(value: f32) -> String {
    let text = format!("{value:.6}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn dimension_number(value: f32, units: Unit) -> String {
    // Integer pixel counts can pick up one or two f32 rounding steps while
    // passing through centimetres. Keep physical dimensions at full precision.
    let value = if units == Unit::Pixels
        && (value - value.round()).abs() <= value.abs().max(1.) * f32::EPSILON * 2.
    {
        value.round()
    } else {
        value
    };
    number(value)
}

fn measure(text: &str) -> Option<f32> {
    let value = text.trim().replace(',', ".").parse::<f32>().ok()?;
    (value.is_finite() && value > 0.).then_some(value)
}

impl ImageEdit {
    pub(super) fn new(object: usize, bounds: [f32; 4], pixels: [u32; 2], dpi: f32) -> Self {
        let mut state = Self {
            object,
            original: bounds,
            pixels,
            dpi: if dpi.is_finite() && dpi > 0. {
                dpi
            } else {
                72.
            },
            locked: false,
            proportions: true,
            open: true,
            units: Unit::Points,
            width: String::new(),
            height: String::new(),
            bounds,
        };
        state.sync_bounds(bounds);
        state
    }

    /// Dopo un commit si mantengono unità, blocchi e rapporto iniziale della selezione.
    pub(super) fn sync_bounds(&mut self, bounds: [f32; 4]) {
        self.bounds = bounds;
        self.set_points([bounds[2] - bounds[0], bounds[3] - bounds[1]]);
    }

    fn set_points(&mut self, points: [f32; 2]) {
        self.width = dimension_number(self.units.from_points(points[0], self.dpi), self.units);
        self.height = dimension_number(self.units.from_points(points[1], self.dpi), self.units);
    }

    pub(super) fn draft_points(&self) -> Option<[f32; 2]> {
        let points = [
            self.units.to_points(measure(&self.width)?, self.dpi),
            self.units.to_points(measure(&self.height)?, self.dpi),
        ];
        points
            .iter()
            .all(|n| n.is_finite() && *n > 0. && *n < 100_000.)
            .then_some(points)
    }

    fn change_units(&mut self, previous: Unit) {
        // Anche le misure non ancora applicate vengono convertite, non reinterpretate.
        for value in [&mut self.width, &mut self.height] {
            if let Some(n) = measure(value) {
                *value = dimension_number(
                    self.units
                        .from_points(previous.to_points(n, self.dpi), self.dpi),
                    self.units,
                );
            }
        }
    }

    pub(super) fn original_ratio(&self) -> f32 {
        (self.original[2] - self.original[0]) / (self.original[3] - self.original[1])
    }
    pub(super) fn valid_session(&self) -> bool {
        self.original_ratio().is_finite()
            && self.original_ratio() > 0.
            && self
                .original
                .iter()
                .chain(&self.bounds)
                .all(|n| n.is_finite())
            && self.pixels.iter().all(|&n| n > 0)
            && self.dpi.is_finite()
            && self.dpi > 0.
            && self.width.len() <= 128
            && self.height.len() <= 128
    }

    fn link_dimension(&mut self, width_changed: bool) {
        let ratio = self.original_ratio();
        if !self.proportions || !ratio.is_finite() || ratio <= 0. {
            return;
        }
        if width_changed {
            if let Some(width) = measure(&self.width) {
                self.height = dimension_number(width / ratio, self.units);
            }
        } else if let Some(height) = measure(&self.height) {
            self.width = dimension_number(height * ratio, self.units);
        }
    }

    fn dirty(&self, points: [f32; 2]) -> bool {
        (points[0] - (self.bounds[2] - self.bounds[0])).abs() > 0.001
            || (points[1] - (self.bounds[3] - self.bounds[1])).abs() > 0.001
    }
}

fn dimension_field(ui: &mut Ui, label: &str, value: &mut String) -> Response {
    ui.label(label);
    let response = ui.add_sized(
        [112., 27.],
        TextEdit::singleline(value)
            .horizontal_align(Align::RIGHT)
            .margin(vec2(7., 5.)),
    );
    ui.end_row();
    response
}

impl Studio {
    pub(super) fn image_panel(&mut self, ctx: &Context, act: &mut Option<Action>) {
        if self.ui.graphic.is_some() {
            self.graphic_panel(ctx, act);
            return;
        }
        // Keep the hidden state in sync so reopening the same photo also fades in.
        let key = self
            .ui
            .image_edit
            .as_ref()
            .filter(|s| {
                s.open
                    && self.edit.is_none()
                    && self
                        .selected
                        .as_ref()
                        .is_some_and(|sel| sel.count() == 1 && sel.indices()[0] == s.object)
            })
            .map_or(0, |s| s.object + 1);
        let reveal = appearance::transition(ctx, "photo", key);
        if self.ui.home || self.ui.empty || self.edit.is_some() {
            return;
        }
        let Some(selection) = self.selected.as_ref().filter(|s| s.count() == 1) else {
            return;
        };
        let object = selection.indices()[0];
        let Some(item) = self.view.as_ref().and_then(|v| v.items.get(object)) else {
            return;
        };
        if !matches!(item.kind, Kind::Image) {
            return;
        }
        let page = self.view.as_ref().unwrap().points;
        let background = self.view.as_ref().and_then(|v| v.background_for(object));
        let Some(state) = self
            .ui
            .image_edit
            .as_mut()
            .filter(|s| s.open && s.object == object)
        else {
            return;
        };
        if state.bounds != item.bounds {
            state.sync_bounds(item.bounds);
        }
        let panel = SidePanel::right("modifica-immagine")
            .resizable(false)
            .exact_width(300.)
            .frame(
                Frame::new()
                    .fill(appearance::color(ctx, Color32::from_rgb(248, 248, 250), appearance::palette(ctx).panel))
                    .inner_margin(Margin {
                        left: 16,
                        right: 45,
                        top: 16,
                        bottom: 16,
                    }),
            )
            .show(ctx, |ui| {
                ui.multiply_opacity(0.60+0.40*reveal);
                ui.spacing_mut().item_spacing.y = 9.;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Modifica immagine").strong().size(16.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text("Chiudi pannello")
                            .clicked()
                        {
                            state.open = false;
                        }
                    });
                });
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    ui.label(RichText::new("Immagine originale").strong());
                    ui.label(format!(
                        "{} × {} pixel",
                        state.pixels[0], state.pixels[1]
                    ));
                    let photo = ui.add_enabled(self.modify && !self.view.as_ref().is_some_and(|view| view.read_only), Button::new("Apri editor foto…"));
                    #[cfg(test)] interaction::record(ui, "Apri editor foto", photo.rect);
                    if photo.clicked() { *act = Some(Action::PhotoOpen); }
                    if let Some(command)=background {
                        let bg=ui.add_enabled(self.modify && !self.view.as_ref().is_some_and(|v|v.read_only),Button::new("Modifica sfondo"));
                        #[cfg(test)] interaction::record(ui,"Modifica sfondo",bg.rect);
                        if bg.clicked(){ *act=Some(command); }
                    }
                    ui.add_space(8.);
                    ui.label(RichText::new("Dimensioni nel documento").strong());
                    let locked = ui.checkbox(&mut state.locked, "Blocca dimensioni");
                    #[cfg(test)]
                    interaction::record(ui, "Blocca dimensioni", locked.rect);
                    locked.on_hover_text(
                        "Protegge larghezza e altezza. Puoi continuare a spostare l’immagine.",
                    );
                    ui.add_enabled_ui(!state.locked, |ui| {
                        let previous = state.units;
                        let combo = ComboBox::from_id_salt("unita-immagine")
                            .width(112.)
                            .selected_text(match state.units {
                                Unit::Points => "Punti (pt)",
                                Unit::Pixels => "Pixel (px)",
                                Unit::Centimetres => "Centimetri (cm)",
                            })
                            .show_ui(ui, |ui| {
                                for (unit, label) in [
                                    (Unit::Points, "Punti (pt)"),
                                    (Unit::Pixels, "Pixel (px)"),
                                    (Unit::Centimetres, "Centimetri (cm)"),
                                ] {
                                    let response = ui.selectable_value(&mut state.units, unit, label);
                                    #[cfg(test)]
                                    interaction::record(ui, label, response.rect);
                                    #[cfg(not(test))]
                                    let _ = response;
                                }
                            });
                        #[cfg(test)]
                        interaction::record(ui, "Unità immagine", combo.response.rect);
                        #[cfg(not(test))]
                        let _ = combo;
                        if previous != state.units {
                            state.change_units(previous);
                        }
                        ui.add_space(3.);
                        Grid::new("dimensioni-immagine")
                            .spacing(vec2(12., 9.))
                            .show(ui, |ui| {
                                let width = dimension_field(ui, "Larghezza", &mut state.width);
                                #[cfg(test)]
                                interaction::record(ui, "Larghezza immagine", width.rect);
                                if width.changed() {
                                    state.link_dimension(true);
                                }
                                let height = dimension_field(ui, "Altezza", &mut state.height);
                                #[cfg(test)]
                                interaction::record(ui, "Altezza immagine", height.rect);
                                if height.changed() {
                                    state.link_dimension(false);
                                }
                            });
                        let proportions =
                            ui.checkbox(&mut state.proportions, "Mantieni proporzioni");
                        #[cfg(test)]
                        interaction::record(ui, "Mantieni proporzioni", proportions.rect);
                        if proportions.changed() && state.proportions {
                            state.link_dimension(true);
                        }
                        proportions.on_hover_text(
                            "Collega le due misure al rapporto iniziale. Le maniglie sul foglio mantengono sempre le proporzioni.",
                        );
                        ui.add_space(3.);
                        if state.units == Unit::Pixels {
                            ui.label(
                                RichText::new(format!("Pixel a {} ppi", number(state.dpi)))
                                    .small()
                                    .color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)),
                            );
                        }
                        let points = state.draft_points();
                        let fits = points.is_some_and(|p| p[0] <= page.x + 0.001 && p[1] <= page.y + 0.001);
                        if points.is_none() {
                            ui.label(
                                RichText::new("Inserisci due misure valide, maggiori di zero.")
                                    .small()
                                    .color(appearance::ui_color(ui.ctx(),RED)),
                            );
                        } else if !fits {
                            ui.label(RichText::new("Le dimensioni superano la pagina.").small().color(appearance::ui_color(ui.ctx(),RED)));
                        }
                        let apply = ui.add_enabled(
                            fits && points.is_some_and(|p| state.dirty(p)),
                            Button::new("Applica").min_size(vec2(100., 29.)),
                        );
                        #[cfg(test)]
                        interaction::record(ui, "Applica immagine", apply.rect);
                        if apply.clicked() {
                            if let Some(points) = points {
                                *act = Some(Action::ImageResize(points));
                            }
                        }
                        let initial = [
                            state.original[2] - state.original[0],
                            state.original[3] - state.original[1],
                        ];
                        let restore = ui.add_enabled(
                            state.dirty(initial),
                            Button::new("Dimensioni iniziali"),
                        );
                        #[cfg(test)]
                        interaction::record(ui, "Dimensioni iniziali", restore.rect);
                        if restore.clicked() {
                            *act = Some(Action::ImageResize(initial));
                        }
                    });
                    ui.add_space(8.);
                    ui.separator();
                    ui.label(
                        RichText::new("Il ridimensionamento non ricampiona l’immagine.")
                            .small()
                            .color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)),
                    );
                    ui.label(
                        RichText::new("Le maniglie sui bordi mantengono le proporzioni.")
                            .small()
                            .color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)),
                    );
                });
            });
        appearance::record_region(ctx, panel.response.rect, 0., glass::Role::Sidebar);
        appearance::glass_edge(
            &ctx.layer_painter(panel.response.layer_id),
            panel.response.rect,
            0.,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_units_does_not_make_unchanged_dimensions_dirty() {
        let mut edit = ImageEdit::new(0, [0., 0., 123.456, 78.912], [600, 400], 300.);
        for units in [Unit::Centimetres, Unit::Pixels, Unit::Points] {
            let previous = edit.units;
            edit.units = units;
            edit.change_units(previous);
            let points = edit.draft_points().unwrap();
            assert!(
                !edit.dirty(points),
                "Unit change {units:?} created a geometry edit: {points:?}"
            );
        }
        assert_eq!(dimension_number(299.99997, Unit::Pixels), "300");
        assert_eq!(
            measure(&dimension_number(123.456, Unit::Points)),
            Some(123.456)
        );
    }

    #[test]
    fn uncommitted_dimensions_convert_units_and_link_original_ratio() {
        let mut edit = ImageEdit::new(0, [0., 0., 180., 120.], [750, 500], 300.);
        edit.width = "72".into();
        edit.link_dimension(true);
        assert_eq!(edit.draft_points(), Some([72., 48.]));
        edit.units = Unit::Centimetres;
        edit.change_units(Unit::Points);
        assert_eq!(edit.width, "2.54");
        assert!((edit.draft_points().unwrap()[1] - 48.).abs() < 0.002);
        edit.units = Unit::Pixels;
        edit.change_units(Unit::Centimetres);
        assert_eq!(edit.width, "300");
        assert!((edit.draft_points().unwrap()[1] - 48.).abs() < 0.002);
        edit.height = "100".into();
        edit.link_dimension(false);
        assert_eq!(edit.width, "150");
        edit.proportions = false;
        edit.width = "200".into();
        edit.link_dimension(true);
        assert_eq!(edit.height, "100");
        edit.sync_bounds([5., 10., 77., 58.]);
        assert_eq!(edit.original, [0., 0., 180., 120.]);
        assert_eq!(edit.draft_points(), Some([72., 48.]));
        edit.width = "NaN".into();
        assert!(edit.draft_points().is_none());
        edit.width = "-5".into();
        assert!(edit.draft_points().is_none());
        edit.width = "2,5".into();
        assert!(edit.draft_points().is_some());
    }
}
