//! Gruppo Carattere: famiglia, corpo, stili e colore nell'ordine di Word.
use super::*;

const SIZES: [f32; 18] = [
    8., 9., 10., 11., 12., 14., 16., 18., 20., 22., 24., 26., 28., 36., 48., 72., 96., 144.,
];

fn size_menu(ui: &mut Ui, size: &mut f32, field: Rect) {
    let (rect, button) = ui.allocate_exact_size(vec2(18., 26.), Sense::click());
    button.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::ComboBox,
            ui.is_enabled(),
            crate::language::tr("Dimensioni del carattere"),
        )
    });
    if button.has_focus() {
        ui.painter().rect_stroke(
            rect,
            5,
            (2., appearance::accent(ui.ctx())),
            StrokeKind::Inside,
        );
    }
    icon(ui.painter(), "down", rect.center(), 12., SLATE);
    let button = button.on_hover_text(crate::language::tr("Dimensioni del carattere"));
    #[cfg(test)]
    interaction::record(ui, "font-size", rect);
    #[cfg(target_os = "macos")]
    if !cfg!(test) && env::var_os("STUDIO_TEST_SCREENSHOTS").is_none() {
        if button.clicked() {
            // Una dimensione digitata a mano può non corrispondere a nessuna voce.
            let current = SIZES.iter().position(|v| v == size).unwrap_or(usize::MAX);
            let labels = SIZES.map(|v| format!("{v:.0}"));
            if let Some(choice) =
                native_menu::pick_index_at(ui, field.union(rect), &labels, current)
                    .and_then(|i| SIZES.get(i))
            {
                *size = *choice;
            }
            ui.ctx().request_repaint();
        }
        return;
    }
    lens::menu(
        ui,
        Popup::menu(&button)
            .id(ui.id().with("dimensioni-carattere"))
            .anchor(field.union(rect)),
        |ui| {
            ui.set_min_width(field.union(rect).width());
            for value in SIZES {
                if ui
                    .selectable_label(*size == value, format!("{value:.0}"))
                    .clicked()
                {
                    *size = value;
                    ui.close();
                }
            }
        },
    );
}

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

type ColorRow = [(&'static str, Rgb); 8];

#[derive(Clone, Copy)]
struct Palette {
    title: &'static str,
    standard: &'static ColorRow,
}

const TEXT_PALETTE: Palette = Palette {
    title: "Colore carattere",
    standard: &TEXT,
};
const MARKER_PALETTE: Palette = Palette {
    title: "Colore evidenziatore",
    standard: &MARKERS,
};

fn palette_rows(palette: Palette) -> impl Iterator<Item = ColorRow> {
    std::iter::once(
        palette
            .standard
            .map(|(name, rgb)| (crate::language::tr(name), rgb)),
    )
    .chain(SHADES.map(|shades| {
        std::array::from_fn(|i| {
            let [_, r, g, b] = shades[i].to_be_bytes();
            let name = if shades[i] == 0xFFFFFF {
                crate::language::tr("Bianco")
            } else {
                crate::language::tr(HUES[i])
            };
            (name, [r, g, b])
        })
    }))
}

#[cfg(target_os = "macos")]
enum PaletteChoice {
    Color(Rgb),
    Custom,
}

#[cfg(target_os = "macos")]
struct NativePalette {
    choice: native_menu::ChoiceMenu,
    selected: std::rc::Rc<std::cell::Cell<Option<Rgb>>>,
}

/// Le sette righe sono tavolozze AppKit in linea, ognuna con la propria
/// selezione. Il callback non tocca l'editor durante il tracking del menu.
#[cfg(target_os = "macos")]
fn native_palette(current: Rgb, palette: Palette) -> Option<NativePalette> {
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSColor, NSMenu, NSMenuItem, NSMenuSelectionMode};
    use objc2_foundation::{NSArray, NSString};
    use std::{cell::Cell, ptr::NonNull, rc::Rc};

    if !objc2::available!(macos = 14.0) {
        return None;
    }
    let mtm = MainThreadMarker::new()?;
    let choice = native_menu::ChoiceMenu::new(
        mtm,
        &[crate::language::tr("Altri colori…").to_owned()],
        usize::MAX,
    );
    let menu = choice.menu();
    let selected = Rc::new(Cell::new(None));
    let insert = |item: &NSMenuItem| menu.insertItem_atIndex(item, menu.numberOfItems() - 1);
    let [r, g, b] = current;
    let title = format!(
        "{} · #{r:02X}{g:02X}{b:02X}",
        crate::language::tr(palette.title)
    );
    insert(&NSMenuItem::sectionHeaderWithTitle(
        &NSString::from_str(&title),
        mtm,
    ));
    for (index, row) in palette_rows(palette).enumerate() {
        if index == 1 {
            insert(&NSMenuItem::separatorItem(mtm));
            insert(&NSMenuItem::sectionHeaderWithTitle(
                &NSString::from_str(crate::language::tr("Sfumature")),
                mtm,
            ));
        }
        let colors = row.map(|(_, rgb)| {
            let [r, g, b] = rgb.map(|c| f64::from(c) / 255.);
            NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.)
        });
        let names = row.map(|(name, [r, g, b])| {
            NSString::from_str(&format!("{name} · #{r:02X}{g:02X}{b:02X}"))
        });
        let selection = selected.clone();
        let callback = RcBlock::new(move |source: NonNull<NSMenu>| {
            // SAFETY: AppKit passes the live palette menu to its selection handler.
            let source = unsafe { source.as_ref() };
            if let Some(item) = source.selectedItems().firstObject() {
                if let Some((_, rgb)) = row.get(source.indexOfItem(&item) as usize) {
                    selection.set(Some(*rgb));
                }
            }
        });
        let palette = NSMenu::paletteMenuWithColors_titles_selectionHandler(
            &NSArray::from_retained_slice(&colors),
            &NSArray::from_retained_slice(&names),
            Some(&callback),
            mtm,
        );
        palette.setSelectionMode(NSMenuSelectionMode::SelectOne);
        for (item, (_, rgb)) in palette.itemArray().iter().zip(row) {
            item.setState(isize::from(current == rgb));
        }
        let group = NSMenuItem::new(mtm);
        group.setSubmenu(Some(&palette));
        insert(&group);
    }
    insert(&NSMenuItem::separatorItem(mtm));
    selected.set(None);
    Some(NativePalette { choice, selected })
}

#[cfg(target_os = "macos")]
impl NativePalette {
    fn track(self, ui: &Ui, rect: Rect) -> Option<PaletteChoice> {
        let anchor = rect.translate(vec2(0., rect.height() + 2.));
        if self.choice.track_at(ui, anchor, usize::MAX).is_some() {
            Some(PaletteChoice::Custom)
        } else {
            self.selected.get().map(PaletteChoice::Color)
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn palette_probe() -> Result<&'static str> {
    if !objc2::available!(macos = 14.0) {
        return Ok("Tavolozze compatibili con macOS 13");
    }
    for config in [TEXT_PALETTE, MARKER_PALETTE] {
        let current = config.standard[0].1;
        let palette = native_palette(current, config).ok_or("Tavolozza AppKit assente")?;
        let menu = palette.choice.menu();
        let rows: Vec<_> = menu
            .itemArray()
            .iter()
            .filter_map(|item| item.submenu())
            .collect();
        if rows.len() != 7
            || rows.iter().any(|row| row.numberOfItems() != 8)
            || rows[0].itemAtIndex(0).is_none_or(|item| item.state() != 1)
            || palette.selected.get().is_some()
        {
            return Err("Griglia o selezione iniziale della tavolozza errata".into());
        }
        for (row, entries) in rows.iter().zip(palette_rows(config)) {
            row.performActionForItemAtIndex(2);
            if palette.selected.take() != Some(entries[2].1) {
                return Err("La tavolozza AppKit non ha restituito il colore scelto".into());
            }
        }
    }
    Ok("Tavolozze AppKit 8 × 7 verificate per testo ed evidenziatore")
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
    let round = 7;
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
fn picker(ui: &mut Ui, current: Rgb, palette: Palette, custom_only: bool) -> Option<Rgb> {
    let width = 8. * 30. + 7. * 4.;
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(4., 5.);
    let id = ui.id().with("colore-personalizzato");
    let pass = ui.ctx().cumulative_pass_nr();
    let mut draft = ui
        .data_mut(|d| d.remove_temp::<(u64, Color32)>(id))
        .filter(|(previous, _)| *previous + 1 == pass)
        .map(|(_, c)| c)
        .or_else(|| custom_only.then(|| color(current)));
    ui.horizontal(|ui| {
        ui.strong(crate::language::tr(palette.title));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let preview = draft.unwrap_or_else(|| color(current));
            let [r, g, b, _] = preview.to_array();
            ui.monospace(format!("#{r:02X}{g:02X}{b:02X}"));
            let (dot, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
            ui.painter().circle(
                dot.center(),
                7.,
                preview,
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
        ui.separator();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let confirm = Button::new(RichText::new(crate::language::tr("Applica")).color(WHITE))
                .fill(appearance::primary(ui.ctx()))
                .min_size(vec2(76., 24.));
            if ui.add(confirm).clicked() {
                picked = Some([custom.r(), custom.g(), custom.b()]);
            }
            if ui
                .add_sized(
                    [76., 24.],
                    Button::new(if custom_only {
                        crate::language::tr("Annulla")
                    } else {
                        crate::language::tr("Indietro")
                    }),
                )
                .clicked()
            {
                draft = None;
                if custom_only {
                    ui.close();
                }
            }
        });
    } else {
        for (index, row) in palette_rows(palette).enumerate() {
            if index == 1 {
                ui.separator();
                ui.small(crate::language::tr("Sfumature"));
            }
            ui.horizontal(|ui| {
                for (name, rgb) in row {
                    if swatch(ui, name, rgb, rgb == current) {
                        picked = Some(rgb);
                    }
                }
            });
        }
        ui.separator();
        if ui.button(crate::language::tr("Altri colori…")).clicked() {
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

fn color_menu(ui: &Ui, button: &Response, current: Rgb, palette: Palette) -> Option<Rgb> {
    button.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::ColorButton,
            button.enabled(),
            crate::language::tr(palette.title),
        )
    });
    #[cfg(target_os = "macos")]
    let native = !cfg!(test)
        && env::var_os("STUDIO_TEST_SCREENSHOTS").is_none()
        && objc2::available!(macos = 14.0);
    #[cfg(not(target_os = "macos"))]
    let native = false;
    #[cfg(target_os = "macos")]
    if native && button.clicked() {
        Popup::close_all(ui.ctx());
        let result = native_palette(current, palette)?.track(ui, button.rect);
        ui.ctx().request_repaint();
        match result? {
            PaletteChoice::Color(rgb) => return Some(rgb),
            PaletteChoice::Custom => {}
        }
    }
    // macOS 13 e le prove automatiche condividono la stessa griglia e gli stessi RGB.
    // Da macOS 14 solo l'editor RGB personalizzato resta nella finestra del documento.
    let mut picked = None;
    lens::menu(
        ui,
        Popup::menu(button).close_behavior(PopupCloseBehavior::CloseOnClickOutside),
        |ui| picked = picker(ui, current, palette, native),
    );
    picked
}

pub(super) fn highlight_menu(ui: &Ui, button: &Response, current: Rgb) -> Option<Rgb> {
    color_menu(ui, button, current, MARKER_PALETTE)
}

/// Mantiene l'ingombro del campo e modifica solo il colore in bozza nel pannello.
pub(super) fn color_field(ui: &mut Ui, rgb: &mut Rgb, title: &'static str) {
    let (rect, button) = ui.allocate_exact_size(ui.spacing().interact_size, Sense::click());
    let fill = color(*rgb);
    ui.painter().rect(
        rect.shrink(1.),
        5,
        fill,
        (1., contrast(fill).gamma_multiply(0.3)),
        StrokeKind::Inside,
    );
    if button.has_focus() || button.hovered() {
        ui.painter().rect_stroke(
            rect,
            6,
            (2., appearance::accent(ui.ctx())),
            StrokeKind::Outside,
        );
    }
    let palette = Palette {
        title,
        ..TEXT_PALETTE
    };
    if let Some(selected) = color_menu(ui, &button, *rgb, palette) {
        *rgb = selected;
    }
    let [r, g, b] = *rgb;
    button.on_hover_text(format!("{title} · #{r:02X}{g:02X}{b:02X}"));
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
            let size_field = ui
                .add(
                    DragValue::new(&mut style.size)
                        .range(4.0..=180.)
                        .max_decimals(1)
                        .speed(0.5),
                )
                .on_hover_text(crate::language::tr("Dimensione carattere (pt)"));
            size_menu(ui, &mut style.size, size_field.rect);
            for (increase, label, tip) in [
                (
                    true,
                    "A⁺",
                    crate::language::tr("Aumenta dimensione carattere"),
                ),
                (
                    false,
                    "A⁻",
                    crate::language::tr("Riduci dimensione carattere"),
                ),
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
            crate::language::tr("Simbolo del PDF. Il carattere e la dimensione originali sono protetti. Per cambiare il testo, seleziona la scritta accanto."),
        );
        if protected {
            // DragValue può normalizzare alla sua gamma perfino una misura disabilitata.
            style = shown.style;
        }
        for (index, label, tip) in [
            (
                2,
                RichText::new("U").underline(),
                crate::language::tr("Sottolineato"),
            ),
            (
                1,
                RichText::new("ab").strikethrough(),
                crate::language::tr("Barrato"),
            ),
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
                crate::language::tr("Rimuovi evidenziazione")
            } else {
                crate::language::tr("Evidenzia testo")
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
        if let Some(rgb) = highlight_menu(ui, &menu, highlight_rgb) {
            highlight_rgb = rgb;
            marks[0] = true;
        }
        menu.on_hover_text(crate::language::tr("Colore evidenziatore"));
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
        if let Some(rgb) = color_menu(ui, &color_response, style.rgb, TEXT_PALETTE) {
            style.rgb = rgb;
        }
        color_response.on_hover_text(crate::language::tr("Colore carattere"));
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
                .add_enabled(
                    edit.problem().is_none(),
                    Button::new(crate::language::tr("Fine")),
                )
                .on_hover_text(if edit.is_paragraph() {
                    crate::language::tr("Applica il paragrafo")
                } else {
                    crate::language::tr("Termina la modifica (Invio)")
                })
                .clicked()
            {
                *action = Some(Action::Replace);
            }
        }
    }
}
