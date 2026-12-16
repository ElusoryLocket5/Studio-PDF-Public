//! Gruppo Carattere: famiglia, corpo, stili e colore nell'ordine di Word.
use super::*;

const SIZES: [f32; 18] = [
    8., 9., 10., 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36., 48., 72., 96., 144.,
];

type Rgb = [u8; 3];
const TEXT: [(&str, Rgb); 8] = [
    ("Nero", [0, 0, 0]),
    ("Blu notte", [23, 45, 65]),
    ("Blu", [0, 105, 220]),
    ("Rosso", [190, 20, 45]),
    ("Verde", [0, 122, 80]),
    ("Viola", [123, 60, 160]),
    ("Arancione", [235, 125, 20]),
    ("Grigio", [128, 128, 128]),
];
const MARKERS: [(&str, Rgb); 8] = [
    ("Giallo", studio_pdf::HIGHLIGHT_RGB),
    ("Lime", [181, 244, 44]),
    ("Menta", [82, 218, 179]),
    ("Ciano", [25, 217, 255]),
    ("Lavanda", [174, 148, 255]),
    ("Rosa", [255, 115, 204]),
    ("Corallo", [255, 103, 91]),
    ("Arancione", [255, 166, 42]),
];
// Ogni colonna mantiene la stessa tinta dal pastello allo scuro.
const HUES: [&str; 8] = [
    "Grigio", "Rosso", "Arancio", "Giallo", "Verde", "Turchese", "Blu", "Viola",
];
const SHADES: [[u32; 8]; 6] = [
    [
        0xFFFFFF, 0xFFE0E6, 0xFFE4CF, 0xFFF4BB, 0xDDF4C9, 0xCCF6F2, 0xDCEBFF, 0xF0DEFF,
    ],
    [
        0xE0E0E0, 0xFFADB8, 0xFFC687, 0xFFE781, 0xB6EF92, 0x83E6E0, 0xA6D3FF, 0xD6B2FF,
    ],
    [
        0xABABAB, 0xFF667F, 0xFF994D, 0xFFDA36, 0x72D461, 0x27C8C5, 0x60A9FF, 0xAF7AF4,
    ],
    [
        0x707070, 0xE42549, 0xEF6E16, 0xE2B600, 0x34A944, 0x009C9E, 0x197DE9, 0x893FE0,
    ],
    [
        0x454545, 0xAE1032, 0xB54300, 0xA37B00, 0x177132, 0x006969, 0x154CA9, 0x6823A8,
    ],
    [
        0x171717, 0x67001A, 0x772B00, 0x624600, 0x004C1E, 0x003D42, 0x092D70, 0x3B106F,
    ],
];

fn color([r, g, b]: Rgb) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn contrast(fill: Color32) -> Color32 {
    let c = Rgba::from(fill);
    if 0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() > 0.179 {
        Color32::BLACK
    } else {
        WHITE
    }
}

fn swatch(ui: &mut Ui, name: &str, rgb: Rgb, active: bool) -> bool {
    let [r, g, b] = rgb;
    let hex = format!("{r:02X}{g:02X}{b:02X}");
    let (rect, response) = ui.allocate_exact_size(vec2(30., 26.), Sense::click());
    #[cfg(test)]
    interaction::record(ui, &format!("swatch-{hex}"), rect);
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::Button, ui.is_enabled(), active, name));
    let fill = color(rgb);
    let round = if appearance::current(ui.ctx()) == appearance::ThemeMode::Glass {
        11
    } else {
        6
    };
    ui.painter().rect(
        rect,
        round,
        fill,
        (1., contrast(fill).gamma_multiply(0.18)),
        StrokeKind::Inside,
    );
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.),
            round + 1,
            (2., appearance::ui_color(ui.ctx(), BLUE)),
            StrokeKind::Outside,
        );
    }
    if active {
        let p = rect.center();
        let stroke = Stroke::new(2_f32, contrast(fill));
        ui.painter()
            .line_segment([p + vec2(-6., 0.), p + vec2(-2., 4.)], stroke);
        ui.painter()
            .line_segment([p + vec2(-2., 4.), p + vec2(6., -5.)], stroke);
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{name} · #{hex}\nRGB {r}, {g}, {b}"))
        .clicked()
}

/// La bozza RGB resta nel pannello fino ad Applica. Chiudendo il pannello
/// senza confermare non si modifica il documento né la cronologia.
fn picker(ui: &mut Ui, current: Rgb, marker: bool) -> Option<Rgb> {
    let width = 8. * 30. + 7. * 4.;
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(4., 5.);
    let id = ui.id().with("colore-personalizzato");
    let pass = ui.ctx().cumulative_pass_nr();
    let mut draft = ui
        .data_mut(|d| d.remove_temp::<(u64, Color32)>(id))
        .filter(|(previous, _)| *previous + 1 == pass)
        .map(|(_, c)| c);
    ui.horizontal(|ui| {
        ui.strong(if marker {
            "Colore evidenziatore"
        } else {
            "Colore carattere"
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let [r, g, b] = current;
            ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
            let (dot, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
            ui.painter().circle(
                dot.center(),
                7.,
                color(current),
                (1., ui.visuals().weak_text_color()),
            );
        });
    });
    ui.separator();
    let mut picked = None;
    if let Some(mut custom) = draft {
        ui.spacing_mut().slider_width = width;
        color_picker::color_picker_color32(ui, &mut custom, color_picker::Alpha::Opaque);
        draft = Some(custom);
        ui.horizontal(|ui| {
            if ui.button("Indietro").clicked() {
                draft = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Applica").clicked() {
                    picked = Some([custom.r(), custom.g(), custom.b()]);
                }
            });
        });
    } else {
        ui.horizontal(|ui| {
            for (name, rgb) in if marker { MARKERS } else { TEXT } {
                if swatch(ui, name, rgb, rgb == current) {
                    picked = Some(rgb);
                }
            }
        });
        ui.small("Sfumature");
        for row in SHADES {
            ui.horizontal(|ui| {
                for (name, hex) in HUES.into_iter().zip(row) {
                    let [_, r, g, b] = hex.to_be_bytes();
                    let rgb = [r, g, b];
                    if swatch(
                        ui,
                        if hex == 0xFFFFFF { "Bianco" } else { name },
                        rgb,
                        rgb == current,
                    ) {
                        picked = Some(rgb);
                    }
                }
            });
        }
        ui.separator();
        if ui.button("Altri colori…").clicked() {
            draft = Some(color(current));
        }
    }
    if picked.is_some() {
        ui.close();
    } else if let Some(c) = draft {
        ui.data_mut(|d| d.insert_temp(id, (pass, c)));
    }
    picked
}

pub(super) fn highlight_picker(ui: &mut Ui, current: Rgb) -> Option<Rgb> {
    picker(ui, current, true)
}

impl Studio {
    pub(super) fn formatting_bar(&mut self, ui: &mut Ui, action: &mut Option<Action>) {
        let selected = self
            .selected
            .as_ref()
            .and_then(|s| self.view.as_ref()?.items.get(*s.indices().first()?));
        let actual = selected
            .and_then(|item| item.font.as_ref())
            .map(|f| f.0.as_str());
        let protected = self
            .edit
            .as_ref()
            .map(|edit| edit.new.as_str())
            .or_else(|| match &selected?.kind {
                Kind::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .is_some_and(studio_pdf::fonts::has_private_symbols);
        use studio_pdf::InlineStyle;
        let base = InlineStyle {
            style: self.ui.style,
            marks: self.edit.as_ref().map_or(self.ui.next_marks, |e| e.marks),
            highlight_rgb: self
                .edit
                .as_ref()
                .map_or(self.ui.highlight_rgb, |e| e.highlight_rgb),
        };
        let shown = self.edit.as_ref().map_or(base, |e| e.selected_format(base));
        let InlineStyle {
            mut style,
            mut marks,
            mut highlight_rgb,
        } = shown;
        // Il tema cambia soltanto la pittura; le misure originali della barra restano identiche.
        ui.visuals_mut().text_edit_bg_color = Some(appearance::color(
            ui.ctx(),
            WHITE,
            appearance::palette(ui.ctx()).input,
        ));
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().button_padding = vec2(5., 4.);
        let controls = ui.add_enabled_ui(!protected, |ui| {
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
            lens::menu(
                ui,
                Popup::menu(&size_menu).id(ui.id().with("dimensioni-carattere")),
                |ui| {
                    for size in SIZES {
                        if ui
                            .selectable_label(style.size == size, format!("{size:.0}"))
                            .clicked()
                        {
                            style.size = size;
                            ui.close();
                        }
                    }
                },
            );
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
        });
        controls.response.on_disabled_hover_text(
            "Simbolo del PDF. Il carattere e la dimensione originali sono protetti. \
             Per cambiare il testo, seleziona la scritta accanto.",
        );
        if protected {
            // DragValue può normalizzare alla sua gamma perfino una misura disabilitata.
            style = shown.style;
        }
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
        let marker_fill = color(highlight_rgb);
        let marker = ui
            .selectable_label(
                marks[0],
                RichText::new("ab")
                    .color(contrast(marker_fill))
                    .background_color(marker_fill),
            )
            .on_hover_text(if marks[0] {
                "Rimuovi evidenziazione"
            } else {
                "Evidenzia testo"
            });
        #[cfg(test)]
        interaction::record(ui, "marker", marker.rect);
        if marker.clicked() {
            marks[0] = !marks[0];
        }
        let (arrow, menu) = ui.allocate_exact_size(vec2(14., 26.), Sense::click());
        icon(ui.painter(), "down", arrow.center(), 12., SLATE);
        #[cfg(test)]
        interaction::record(ui, "marker-color", arrow);
        lens::menu(
            ui,
            Popup::menu(&menu)
                .id(ui.id().with("colore-evidenziatore"))
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside),
            |ui| {
                if let Some(rgb) = highlight_picker(ui, highlight_rgb) {
                    highlight_rgb = rgb;
                    marks[0] = true;
                }
            },
        );
        menu.on_hover_text("Colore evidenziatore");
        let (rect, color_response) = ui.allocate_exact_size(vec2(29., 27.), Sense::click());
        #[cfg(test)]
        interaction::record(ui, "text-color", rect);
        let selected_color = color(style.rgb);
        ui.painter().text(
            rect.center() - vec2(0., 2.),
            Align2::CENTER_CENTER,
            "A",
            FontId::proportional(17.),
            appearance::ui_color(ui.ctx(), INK),
        );
        ui.painter().rect(
            Rect::from_center_size(rect.center_bottom() - vec2(0., 3.), vec2(20., 5.)),
            2,
            selected_color,
            (1., contrast(selected_color).gamma_multiply(0.25)),
            StrokeKind::Inside,
        );
        lens::menu(
            ui,
            Popup::menu(&color_response)
                .id(ui.id().with("colore-carattere"))
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside),
            |ui| {
                if let Some(rgb) = picker(ui, style.rgb, false) {
                    style.rgb = rgb;
                }
            },
        );
        color_response.on_hover_text("Colore carattere");
        let after = InlineStyle {
            style,
            marks,
            highlight_rgb,
        };
        if shown != after {
            let partial = self
                .edit
                .as_mut()
                .is_some_and(|e| e.apply_format(base, shown, after));
            if !partial {
                self.ui.style = style;
                self.ui.next_marks = marks;
                self.ui.highlight_rgb = highlight_rgb;
                if let Some(edit) = &mut self.edit {
                    edit.marks = marks;
                    edit.highlight_rgb = highlight_rgb;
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
