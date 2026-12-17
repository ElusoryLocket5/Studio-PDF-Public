//! Misure nel PDF. Immagini e testo usano le stesse unità fisiche.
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

impl ImageEdit {
    fn valid_size(&self, _page: Vec2) -> Option<[f32; 2]> {
        self.draft_points()
            .filter(|[w, h]| *w < 100_000. && *h < 100_000.)
    }

    fn stepped(&self, width: bool, delta: f32, page: Vec2) -> Option<Self> {
        if self.locked {
            return None;
        }
        let mut next = self.clone();
        let value = if width {
            &mut next.width
        } else {
            &mut next.height
        };
        // Il passo è nell'unità dell'utente, anche con una risoluzione diversa da 72 ppi.
        *value = dimension_number(measure(value)? + delta, self.units);
        next.link_dimension(width);
        next.valid_size(page)?;
        Some(next)
    }
}

// Due zone cliccabili in una sola colonna della griglia. Il tratto disegnato
// resta nitido anche senza i glifi delle frecce nel font selezionato.
fn photo_dimension(ui: &mut Ui, state: &mut ImageEdit, page: Vec2, width: bool) -> bool {
    let (label, field, up, down) = if width {
        (
            crate::language::tr("Larghezza"),
            crate::language::tr("Larghezza immagine"),
            crate::language::tr("Aumenta larghezza"),
            crate::language::tr("Riduci larghezza"),
        )
    } else {
        (
            crate::language::tr("Altezza"),
            crate::language::tr("Altezza immagine"),
            crate::language::tr("Aumenta altezza"),
            crate::language::tr("Riduci altezza"),
        )
    };
    ui.label(label);
    let (box_rect, _) = ui.allocate_exact_size(vec2(24., 30.), Sense::hover());
    let base = ui.visuals().widgets.inactive;
    ui.painter().rect(
        box_rect,
        6,
        base.weak_bg_fill,
        base.bg_stroke,
        StrokeKind::Inside,
    );
    let mid = box_rect.center().y;
    ui.painter().hline(
        box_rect.shrink(2.).x_range(),
        mid,
        ui.visuals().widgets.noninteractive.bg_stroke,
    );
    let mut clicked = false;
    for (name, delta) in [(up, 1.), (down, -1.)] {
        let mut half = box_rect;
        if delta > 0. {
            half.max.y = mid;
        } else {
            half.min.y = mid;
        }
        let next = state.stepped(width, delta, page);
        let enabled = next.is_some() && ui.is_enabled();
        let response = ui.interact(
            half,
            ui.id().with(name),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, name));
        #[cfg(test)]
        interaction::record(ui, name, response.rect);
        if enabled && (response.hovered() || response.has_focus()) {
            ui.painter()
                .rect_filled(half.shrink(1.), 4, ui.style().interact(&response).bg_fill);
        }
        let c = half.center();
        let color = if enabled {
            ui.style().interact(&response).fg_stroke.color
        } else {
            ui.visuals().weak_text_color()
        };
        ui.painter().add(Shape::line(
            vec![
                c + vec2(-3.5, delta * 1.6),
                c + vec2(0., -delta * 1.6),
                c + vec2(3.5, delta * 1.6),
            ],
            Stroke::new(1.4_f32, color),
        ));
        if enabled && response.clicked() {
            if let Some(next) = next {
                *state = next;
                clicked = true;
            }
        }
        response.on_hover_text(
            studio_pdf::localized!("{name} di 1 {}" => "{name} by 1 {}", state.units.label()),
        );
    }
    let value = if width {
        &mut state.width
    } else {
        &mut state.height
    };
    let edit = ui.add_sized(
        [112., 27.],
        TextEdit::singleline(value)
            .id_salt(field)
            .char_limit(64)
            .horizontal_align(Align::RIGHT)
            .margin(vec2(7., 5.)),
    );
    #[cfg(test)]
    interaction::record(ui, field, edit.rect);
    if edit.changed() {
        state.link_dimension(width);
    }
    ui.end_row();
    // In egui Invio conclude il TextEdit a riga singola togliendogli il focus.
    clicked || edit.lost_focus()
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

// Il rapporto è quello del testo visibile, compresi eventuali adattamenti
// già presenti nel PDF. Le modifiche restano una bozza fino ad Applica.
pub(super) struct TextDimensions {
    target: (u64, i32, usize),
    bounds: [f32; 4],
    values: [String; 2],
    unit: Unit,
    linked: bool,
}

impl TextDimensions {
    fn new(target: (u64, i32, usize), bounds: [f32; 4], unit: Unit) -> Self {
        let [l, b, r, t] = bounds;
        Self {
            target,
            bounds,
            values: [r - l, t - b].map(|n| number(unit.from_points(n, 72.))),
            unit,
            linked: true,
        }
    }

    fn link(&mut self, axis: usize) {
        if self.linked {
            if let Some(value) = measure(&self.values[axis]) {
                let [l, b, r, t] = self.bounds;
                let size = [r - l, t - b];
                self.values[1 - axis] = number(value * size[1 - axis] / size[axis]);
            }
        }
    }

    fn destination(&self, _page: Vec2) -> Option<[f32; 4]> {
        let [l, b, r, t] = self.bounds;
        let width = self.unit.to_points(measure(&self.values[0])?, 72.);
        let height = self.unit.to_points(measure(&self.values[1])?, 72.);
        if ![width / (r - l), height / (t - b)]
            .iter()
            .all(|scale| (0.01..=100.).contains(scale))
            || width >= 100_000.
            || height >= 100_000.
        {
            return None;
        }
        // Mantieni fisso l’angolo superiore sinistro anche a cavallo del bordo.
        Some([l, t - height, l + width, t])
    }

    pub(super) fn show(&mut self, ui: &mut Ui, page: Vec2, act: &mut Option<Action>) {
        ui.horizontal(|ui| {
            ui.strong(crate::language::tr("Dimensioni testo"));
            let old = self.unit;
            ui.selectable_value(&mut self.unit, Unit::Points, "pt");
            ui.selectable_value(&mut self.unit, Unit::Centimetres, "cm");
            if self.unit != old {
                for field in &mut self.values {
                    if let Some(value) = measure(field) {
                        *field = number(self.unit.from_points(old.to_points(value, 72.), 72.));
                    }
                }
            }
        });
        ui.add_space(5.);
        Grid::new("dimensioni-testo")
            .spacing(vec2(12., 9.))
            .show(ui, |ui| {
                for (i, label) in [
                    crate::language::tr("Larghezza"),
                    crate::language::tr("Altezza"),
                ]
                .into_iter()
                .enumerate()
                {
                    let field = dimension_field(ui, label, &mut self.values[i]);
                    #[cfg(test)]
                    interaction::record(
                        ui,
                        if i == 0 {
                            crate::language::tr("Larghezza testo")
                        } else {
                            crate::language::tr("Altezza testo")
                        },
                        field.rect,
                    );
                    if field.changed() {
                        self.link(i);
                    }
                }
            });
        ui.add_space(4.);
        let keep = ui.checkbox(
            &mut self.linked,
            crate::language::tr("Mantieni proporzioni"),
        );
        #[cfg(test)]
        interaction::record(ui, "Proporzioni testo", keep.rect);
        if keep.changed() && self.linked {
            self.link(0);
        }
        ui.small(crate::language::tr(
            "Le maniglie sul foglio mantengono sempre le proporzioni.",
        ));
        let to = self.destination(page);
        if to.is_none() {
            ui.colored_label(
                appearance::ui_color(ui.ctx(), RED),
                crate::language::tr("Verifica le misure e i limiti della pagina."),
            );
        }
        let changed = to.is_some_and(|dest| {
            dest.iter()
                .zip(self.bounds)
                .any(|(x, y)| (x - y).abs() > 0.001)
        });
        let apply = ui.add_enabled(
            changed,
            Button::new(crate::language::tr("Applica")).min_size(vec2(100., 29.)),
        );
        #[cfg(test)]
        interaction::record(ui, "Applica testo", apply.rect);
        if apply.clicked() {
            if let Some(dest) = to {
                *act = Some(Action::Transform(self.bounds, dest));
            }
        }
    }
}

impl Studio {
    pub(super) fn text_size_target(&self) -> Option<(u64, i32, usize)> {
        let view = self.view.as_ref()?;
        let selection = self.selected.as_ref()?;
        if !self.modify || self.edit.is_some() || view.read_only || selection.count() != 1 {
            return None;
        }
        let index = selection.indices()[0];
        let item = view.items.get(index)?;
        let [l, b, r, t] = item.bounds;
        (matches!(item.kind, Kind::Text(_)) && r > l && t > b)
            .then(|| (self.current().id, self.current().page, index))
    }

    pub(super) fn prepare_text_dimensions(&mut self) {
        let Some(target) = self.text_size_target().filter(|_| self.ui.properties) else {
            self.ui.text_dimensions = None;
            return;
        };
        let bounds = self.view.as_ref().unwrap().items[target.2].bounds;
        let state = &mut self.ui.text_dimensions;
        if state
            .as_ref()
            .is_none_or(|s| s.target != target || s.bounds != bounds)
        {
            let unit = state.as_ref().map_or(Unit::Points, |s| s.unit);
            *state = Some(TextDimensions::new(target, bounds, unit));
        }
    }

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
        let page = self.view.as_ref().unwrap().logical_points();
        let background = self.view.as_ref().and_then(|v| v.background_for(object));
        let target = (self.current().id, self.current().page, object);
        let editable = self.modify && self.view.as_ref().is_some_and(|v| !v.read_only);
        let mut resize = None;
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
                appearance::inspector(ui);
                let _slide=appearance::slide(ui,reveal,vec2(9.,0.));
                ui.multiply_opacity(0.60+0.40*reveal);
                ui.spacing_mut().item_spacing.y = 9.;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::language::tr("Modifica immagine")).strong().size(16.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text(crate::language::tr("Chiudi pannello"))
                            .clicked()
                        {
                            state.open = false;
                        }
                    });
                });
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    ui.label(RichText::new(crate::language::tr("Immagine originale")).strong());
                    ui.label(studio_pdf::localized!("{} × {} pixel" => "{} × {} pixels",
                        state.pixels[0], state.pixels[1]
                    ));
                    let photo = ui.add_enabled(self.modify && !self.view.as_ref().is_some_and(|view| view.read_only), Button::new(crate::language::tr("Apri editor foto…")));
                    #[cfg(test)] interaction::record(ui, "Apri editor foto", photo.rect);
                    if photo.clicked() { *act = Some(Action::PhotoOpen); }
                    if let Some(command)=background {
                        let bg=ui.add_enabled(self.modify && !self.view.as_ref().is_some_and(|v|v.read_only),Button::new(crate::language::tr("Modifica sfondo")));
                        #[cfg(test)] interaction::record(ui,"Modifica sfondo",bg.rect);
                        if let Action::GraphicPick(i,_)=command {
                            let pair=ui.button(crate::language::tr("Seleziona foto e sfondo"));
                            #[cfg(test)] interaction::record(ui,"Seleziona foto e sfondo",pair.rect);
                            if pair.clicked(){*act=Some(Action::ToggleElement(self.view.as_ref().unwrap().graphics[i].element()));}
                        }
                        if bg.clicked(){ *act=Some(command); }
                    }
                    ui.add_space(8.);
                    ui.label(RichText::new(crate::language::tr("Dimensioni nel documento")).strong());
                    let locked = ui.checkbox(&mut state.locked, crate::language::tr("Blocca dimensioni"));
                    #[cfg(test)]
                    interaction::record(ui, "Blocca dimensioni", locked.rect);
                    locked.on_hover_text(
                        crate::language::tr("Protegge larghezza e altezza. Puoi continuare a spostare l’immagine."),
                    );
                    ui.add_enabled_ui(editable && !state.locked, |ui| {
                        let previous = state.units;
                        let units = [
                            (Unit::Points, crate::language::tr("Punti (pt)")),
                            (Unit::Pixels, crate::language::tr("Pixel (px)")),
                            (Unit::Centimetres, crate::language::tr("Centimetri (cm)")),
                        ];
                        let mut index = units.iter().position(|&(unit, _)| unit == previous).unwrap_or(0);
                        let combo = crate::choices::popup(
                            ui, "unita-immagine", 112., &mut index, &units.map(|(_, name)| name),
                        );
                        #[cfg(test)]
                        interaction::record(ui, "Unità immagine", combo.rect);
                        if combo.changed() {
                            state.units = units[index].0;
                            state.change_units(previous);
                        }
                        ui.add_space(3.);
                        let mut confirm = false;
                        Grid::new(("dimensioni-immagine", target))
                            .spacing(vec2(7., 8.))
                            .show(ui, |ui| {
                                confirm |= photo_dimension(ui, state, page, true);
                                confirm |= photo_dimension(ui, state, page, false);
                            });
                        let proportions =
                            ui.checkbox(&mut state.proportions, crate::language::tr("Mantieni proporzioni"));
                        #[cfg(test)]
                        interaction::record(ui, "Mantieni proporzioni", proportions.rect);
                        if proportions.changed() && state.proportions {
                            state.link_dimension(true);
                        }
                        proportions.on_hover_text(
                            crate::language::tr("Collega le due misure al rapporto iniziale. Le maniglie sul foglio mantengono sempre le proporzioni."),
                        );
                        ui.add_space(3.);
                        if state.units == Unit::Pixels {
                            ui.label(
                                RichText::new(studio_pdf::localized!("Pixel a {} ppi" => "Pixels at {} ppi", number(state.dpi)))
                                    .small()
                                    .color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)),
                            );
                        }
                        let points = state.draft_points();
                        let valid = state.valid_size(page);
                        let changed = valid.filter(|p| state.dirty(*p));
                        if points.is_none() {
                            ui.label(
                                RichText::new(crate::language::tr("Inserisci due misure valide, maggiori di zero."))
                                    .small()
                                    .color(appearance::ui_color(ui.ctx(),RED)),
                            );
                        } else if valid.is_none() {
                            ui.label(RichText::new(crate::language::tr("Inserisci misure positive e valide.")).small().color(appearance::ui_color(ui.ctx(),RED)));
                        }
                        let apply = ui.add_enabled(
                            changed.is_some(),
                            Button::new(crate::language::tr("Applica")).min_size(vec2(100., 29.)),
                        );
                        #[cfg(test)]
                        interaction::record(ui, "Applica immagine", apply.rect);
                        if apply.clicked() || confirm {
                            resize = changed;
                        }
                        let initial = [
                            state.original[2] - state.original[0],
                            state.original[3] - state.original[1],
                        ];
                        let restore = ui.add_enabled(
                            state.dirty(initial),
                            Button::new(crate::language::tr("Dimensioni iniziali")),
                        );
                        #[cfg(test)]
                        interaction::record(ui, "Dimensioni iniziali", restore.rect);
                        if restore.clicked() {
                            resize = Some(initial);
                        }
                    });
                    if editable {
                        ui.separator();
                        ui.add_enabled_ui(!state.locked,|ui|{
                            rotation_ui::controls(ui, &mut self.ui.rotation_degrees, act);
                        });
                    }
                    ui.add_space(8.);
                    ui.separator();
                    ui.label(
                        RichText::new(crate::language::tr("Il ridimensionamento non ricampiona l’immagine."))
                            .small()
                            .color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)),
                    );
                    ui.label(
                        RichText::new(crate::language::tr("Le maniglie sui bordi mantengono le proporzioni."))
                            .small()
                            .color(appearance::color(ui.ctx(), SLATE, appearance::palette(ui.ctx()).secondary_text)),
                    );
                });
            });
        // Il clic che sposta il focus può selezionare un'altra foto nello stesso
        // frame. Applica la misura alla selezione di partenza prima del foglio.
        // Applica, Invio, perdita del focus e frecce confluiscono in un solo passo.
        if let Some(points) = resize.filter(|_| {
            editable
                && !state.locked
                && self.ui.dialog.is_none()
                && self.ui.photo_editor.is_none()
                && !self.ui.settings_open
                && !matches!(
                    act,
                    Some(Action::Clear | Action::Undo | Action::Redo | Action::Cmd("delete"))
                )
                && !ctx.input(|i| i.key_pressed(Key::Escape))
        }) {
            if let Err(error) = self.action(ctx, Action::ImageResize(points)) {
                self.status = error.to_string();
                self.error = true;
                self.ui.tip = Some(ctx.input(|i| i.time) + 7.);
            }
            ctx.request_repaint();
        }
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
    fn testo_libero_solo_dopo_aver_scollegato_le_due_misure() {
        let from = [30., 80., 174., 92.];
        let mut size = TextDimensions::new((1, 0, 0), from, Unit::Centimetres);
        let page = vec2(600., 800.);
        assert!(size.linked);
        size.values[0] = "7,62".into();
        size.link(0);
        let [l, b, r, t] = size.destination(page).unwrap();
        assert_eq!((l, t), (30., 92.));
        assert!((r - l - 216.).abs() < 0.001 && (t - b - 18.).abs() < 0.001);
        size.linked = false;
        size.values[1] = "1,27".into();
        size.link(1);
        let [_, b, r, t] = size.destination(page).unwrap();
        assert!((r - l - 216.).abs() < 0.001 && (t - b - 36.).abs() < 0.001);
        size.linked = true;
        size.link(1);
        let [_, _, r, _] = size.destination(page).unwrap();
        assert!((r - l - 432.).abs() < 0.001);
    }

    #[test]
    fn testo_oltre_il_bordo_con_misure_valide() {
        let mut size = TextDimensions::new((1, 0, 0), [480., 1., 580., 11.], Unit::Points);
        let page = vec2(600., 800.);
        size.values[0] = "200".into();
        size.link(0);
        assert_eq!(size.destination(page), Some([480., -9., 680., 11.]));
        for value in ["", "-4", "0", "NaN", "inf", "100001", "0.001"] {
            size.values[0] = value.into();
            assert!(size.destination(page).is_none());
        }
    }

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
