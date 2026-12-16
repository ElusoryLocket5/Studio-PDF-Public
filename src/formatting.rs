//! Gruppo Carattere: famiglia, corpo, stili e colore nell'ordine di Word.
use super::*;

const SIZES: [f32; 18] = [
    8., 9., 10., 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36., 48., 72., 96., 144.,
];

impl Studio {
    pub(super) fn formatting_bar(&mut self, ui: &mut Ui, action: &mut Option<Action>) {
        let actual = self
            .selected
            .as_ref()
            .and_then(|s| {
                self.view
                    .as_ref()?
                    .items
                    .get(*s.indices().first()?)?
                    .font
                    .as_ref()
            })
            .map(|f| f.0.as_str());
        use studio_pdf::InlineStyle;
        let base = InlineStyle {
            style: self.ui.style,
            marks: self.edit.as_ref().map_or(self.ui.next_marks, |e| e.marks),
        };
        let shown = self.edit.as_ref().map_or(base, |e| e.selected_format(base));
        let InlineStyle {
            mut style,
            mut marks,
        } = shown;
        let before = (style, marks);
        // Il tema cambia soltanto la pittura; le misure originali della barra restano identiche.
        ui.visuals_mut().text_edit_bg_color = Some(appearance::color(
            ui.ctx(),
            WHITE,
            appearance::palette(ui.ctx()).input,
        ));
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().button_padding = vec2(5., 4.);
        font_picker::show_family(ui, &mut style, actual);
        ui.add(
            DragValue::new(&mut style.size)
                .range(4.0..=180.)
                .max_decimals(1)
                .speed(0.5),
        )
        .on_hover_text("Dimensione carattere (pt)");
        let (size_rect, size_menu) = ui.allocate_exact_size(vec2(18., 26.), Sense::click());
        icon(ui.painter(), "down", size_rect.center(), 12., SLATE);
        Popup::menu(&size_menu)
            .id(ui.id().with("dimensioni-carattere"))
            .show(|ui| {
                for size in SIZES {
                    if ui
                        .selectable_label(style.size == size, format!("{size:.0}"))
                        .clicked()
                    {
                        style.size = size;
                        ui.close();
                    }
                }
            });
        size_menu.on_hover_text("Dimensioni del carattere");
        for (increase, label, tip) in [
            (true, "A⁺", "Aumenta dimensione carattere"),
            (false, "A⁻", "Riduci dimensione carattere"),
        ] {
            let response = ui.button(RichText::new(label).size(15.)).on_hover_text(tip);
            #[cfg(test)]
            interaction::record(
                ui,
                if increase { "font-grow" } else { "font-shrink" },
                response.rect,
            );
            if response.clicked() {
                style.size = if increase {
                    SIZES
                        .iter()
                        .copied()
                        .find(|&n| n > style.size)
                        .unwrap_or(style.size + 2.)
                } else {
                    SIZES
                        .iter()
                        .copied()
                        .rev()
                        .find(|&n| n < style.size)
                        .unwrap_or(style.size - 1.)
                }
                .clamp(4., 180.);
            }
        }
        ui.separator();
        font_picker::show_traits(ui, &mut style);
        for (index, label, tip) in [
            (2, RichText::new("U").underline(), "Sottolineato"),
            (1, RichText::new("ab").strikethrough(), "Barrato"),
        ] {
            let response = ui
                .selectable_label(marks[index], label.size(15.))
                .on_hover_text(tip);
            #[cfg(test)]
            interaction::record(
                ui,
                if index == 2 { "underline" } else { "strike" },
                response.rect,
            );
            if response.clicked() {
                marks[index] = !marks[index];
            }
        }
        ui.separator();
        let marker = ui
            .selectable_label(
                marks[0],
                RichText::new("ab")
                    .color(INK)
                    .background_color(Color32::from_rgb(255, 235, 114)),
            )
            .on_hover_text("Colore evidenziatore: giallo");
        #[cfg(test)]
        interaction::record(ui, "marker", marker.rect);
        if marker.clicked() {
            marks[0] = !marks[0];
        }
        let (rect, color_response) = ui.allocate_exact_size(vec2(29., 27.), Sense::click());
        let selected_color = Color32::from_rgb(style.rgb[0], style.rgb[1], style.rgb[2]);
        ui.painter().text(
            rect.center() - vec2(0., 2.),
            Align2::CENTER_CENTER,
            "A",
            FontId::proportional(17.),
            appearance::ui_color(ui.ctx(), INK),
        );
        ui.painter().line_segment(
            [
                rect.left_bottom() + vec2(5., -3.),
                rect.right_bottom() + vec2(-5., -3.),
            ],
            Stroke::new(3_f32, selected_color),
        );
        Popup::menu(&color_response)
            .id(ui.id().with("colore-carattere"))
            .show(|ui| {
                ui.label("Colore carattere");
                ui.horizontal(|ui| {
                    for rgb in [
                        [0, 0, 0],
                        [23, 45, 65],
                        [0, 105, 220],
                        [190, 20, 45],
                        [0, 122, 80],
                        [123, 60, 160],
                        [235, 125, 20],
                        [128, 128, 128],
                    ] {
                        if ui
                            .add(
                                Button::new("")
                                    .min_size(vec2(22., 22.))
                                    .fill(Color32::from_rgb(rgb[0], rgb[1], rgb[2])),
                            )
                            .on_hover_text(format!("RGB {}, {}, {}", rgb[0], rgb[1], rgb[2]))
                            .clicked()
                        {
                            style.rgb = rgb;
                            ui.close();
                        }
                    }
                });
                ui.separator();
                ui.label("Altri colori");
                ui.color_edit_button_srgb(&mut style.rgb);
            });
        color_response.on_hover_text("Colore carattere");
        if style != before.0 || marks != before.1 {
            let partial = self
                .edit
                .as_mut()
                .is_some_and(|e| e.apply_format(base, shown, InlineStyle { style, marks }));
            if !partial {
                self.ui.style = style;
                self.ui.next_marks = marks;
                if let Some(edit) = &mut self.edit {
                    edit.marks = marks;
                } else if self.selected.is_some() {
                    *action = Some(Action::Format(style, marks));
                }
            }
            ui.ctx().request_repaint();
        }
        if let Some(edit) = &self.edit {
            ui.separator();
            if ui
                .add_enabled(edit.problem().is_none(), Button::new("Fine"))
                .on_hover_text(if edit.is_paragraph() {
                    "Applica il paragrafo"
                } else {
                    "Termina la modifica (Invio)"
                })
                .clicked()
            {
                *action = Some(Action::Replace);
            }
        }
    }
}
