//! Scelta ricercabile di famiglie e facce: la pagina cambia soltanto al clic.
//! Le anteprime sono piccoli bitmap CoreText, con ritardo e cache limitata;
//! sfogliare i font non accumula file e glifi nell'atlante dell'interfaccia.
use super::*;
use std::{collections::VecDeque, time::Duration};
use std::{fs, path::PathBuf, sync::Mutex};
use studio_pdf::fonts;
#[cfg(target_os = "macos")]
#[path = "font_menu.rs"]
mod word_menu;

const RECENT_LIMIT: usize = 6;
static RECENT: Mutex<Option<Vec<String>>> = Mutex::new(None);

pub(super) fn family_name(face: Typeface) -> &'static str {
    match face {
        Typeface::System(id) | Typeface::Document(id) => fonts::installed()
            .get(id as usize)
            .map_or(crate::language::tr("Carattere non disponibile"), |font| {
                font.family.as_str()
            }),
        Typeface::Regular | Typeface::Bold | Typeface::Italic | Typeface::BoldItalic => "Helvetica",
        Typeface::Times
        | Typeface::TimesBold
        | Typeface::TimesItalic
        | Typeface::TimesBoldItalic => "Times",
        Typeface::Courier
        | Typeface::CourierBold
        | Typeface::CourierItalic
        | Typeface::CourierBoldItalic => "Courier",
        Typeface::Original(_) => face.label(),
    }
}
fn recent_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    let folder = if let Some(directory) = env::var_os("STUDIO_TEST_SCREENSHOTS") {
        PathBuf::from(directory).join("font-prova")
    } else {
        PathBuf::from(env::var_os("HOME")?).join("Library/Application Support/Studio PDF")
    };
    Some(folder.join("font-recenti.json"))
}
fn recent_key(face: Typeface) -> Option<String> {
    let name = descriptor(face)?;
    Some(format!(
        "{}:{name}",
        if matches!(face, Typeface::System(_) | Typeface::Document(_)) {
            "system"
        } else {
            "pdf"
        }
    ))
}
fn face_for_key(key: &str) -> Option<Typeface> {
    let (kind, name) = key.split_once(':')?;
    if kind == "pdf" {
        let face = Typeface::from_name(name);
        return (!matches!(
            face,
            Typeface::System(_) | Typeface::Document(_) | Typeface::Original(_)
        ))
        .then_some(face);
    }
    if kind != "system" {
        return None;
    }
    fonts::installed()
        .iter()
        .find(|font| font.postscript == name && font.unavailable.is_none())
        .map(|font| Typeface::System(font.id))
}
fn load_recent(path: &std::path::Path) -> Vec<String> {
    if fs::metadata(path).map_or(true, |metadata| metadata.len() > 8192) {
        return Vec::new();
    }
    let Ok(data) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(saved) = serde_json::from_slice::<Vec<String>>(&data) else {
        return Vec::new();
    };
    let mut recent = Vec::new();
    for key in saved.into_iter().filter(|key| key.len() <= 512) {
        if face_for_key(&key).is_some() && !recent.contains(&key) {
            recent.push(key);
        }
        if recent.len() == RECENT_LIMIT {
            break;
        }
    }
    recent
}
fn save_recent(path: &std::path::Path, recent: &[String]) -> studio_pdf::Result<()> {
    use std::io::Write;
    let directory = path.parent().ok_or("Cartella dei font recenti assente.")?;
    fs::create_dir_all(directory)?;
    let temporary = directory.join(format!("font-recenti-{}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    file.write_all(&serde_json::to_vec(recent)?)?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    Ok(())
}
fn recent_faces() -> Vec<Typeface> {
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    recent
        .get_or_insert_with(|| recent_path().map_or_else(Vec::new, |path| load_recent(&path)))
        .iter()
        .filter_map(|key| face_for_key(key))
        .collect()
}
fn remember_font(ctx: &Context, face: Typeface) {
    let Some(key) = recent_key(face) else { return };
    let mut store = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let recent =
        store.get_or_insert_with(|| recent_path().map_or_else(Vec::new, |path| load_recent(&path)));
    let family = family_name(face);
    recent.retain(|key| face_for_key(key).is_none_or(|old| family_name(old) != family));
    recent.insert(0, key);
    recent.truncate(RECENT_LIMIT);
    if let Some(path) = recent_path() {
        if let Err(error) = save_recent(&path, recent) {
            ctx.data_mut(|d| d.insert_temp(Id::new("font-recenti-errore"), error.to_string()));
        }
    }
}

/// Dropdown nativo delle famiglie; la lente apre la ricerca ricca con anteprima.
pub(super) fn show_family(ui: &mut Ui, style: &mut TextStylePdf, actual: Option<&str>) {
    #[cfg(target_os = "macos")]
    if !cfg!(test)
        && env::var_os("STUDIO_TEST_SCREENSHOTS").is_none()
        && !ui.ctx().data(|d| {
            d.get_temp::<bool>(Id::new("font-ricerca-attiva"))
                .unwrap_or(false)
        })
    {
        let (rect, response) = ui.allocate_exact_size(vec2(168., 26.), Sense::click());
        let enabled = ui.is_enabled();
        let fill = if enabled && response.hovered() {
            appearance::ui_color(ui.ctx(), TINT)
        } else if appearance::dark(ui.ctx()) {
            appearance::palette(ui.ctx()).input
        } else {
            WHITE
        };
        ui.painter().rect(
            rect,
            4,
            fill,
            Stroke::new(1.0_f32, appearance::ui_color(ui.ctx(), EDGE)),
            StrokeKind::Inside,
        );
        let caption = family_name(style.face);
        let galley = WidgetText::from(RichText::new(caption).size(14.)).into_galley(
            ui,
            Some(TextWrapMode::Truncate),
            rect.width() - 30.,
            FontId::proportional(14.),
        );
        ui.painter().galley(
            pos2(rect.left() + 7., rect.center().y - galley.size().y * 0.5),
            galley,
            appearance::ui_color(ui.ctx(), if enabled { INK } else { FADE }),
        );
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(2.0_f32, appearance::ui_color(ui.ctx(), BLUE)),
                StrokeKind::Inside,
            );
        }
        response
            .widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, ui.is_enabled(), caption));
        icon(
            ui.painter(),
            "down",
            pos2(rect.right() - 10., rect.center().y),
            12.,
            if enabled { SLATE } else { FADE },
        );
        if response.clicked() {
            // Come per il menu delle dimensioni, AppKit vuole punti finestra,
            // anche quando il livello egui ha una trasformazione propria.
            let rect = ui
                .ctx()
                .layer_transform_to_global(ui.layer_id())
                .unwrap_or_default()
                * rect;
            let scale = ui.ctx().zoom_factor();
            let anchor = [rect.left() * scale, (rect.bottom() + 2.) * scale];
            match word_menu::popup(style.face, actual, anchor) {
                Ok(Some(word_menu::Choice::Font(face))) => {
                    style.face = face;
                    remember_font(ui.ctx(), face);
                }
                Ok(Some(word_menu::Choice::Search)) | Err(_) => open_search(ui.ctx()),
                Ok(None) => {}
            }
            ui.ctx().request_repaint();
        }
        let mut tip = studio_pdf::localized!("{} · famiglie, stili e recenti" => "{} · families, styles and recent fonts", family_name(style.face));
        if ui.ctx().data(|d| {
            d.get_temp::<String>(Id::new("font-recenti-errore"))
                .is_some()
        }) {
            tip.push_str(crate::language::tr(
                "\nI recenti sono disponibili per questa sessione; salvataggio non riuscito.",
            ));
        }
        response.on_hover_text(tip);
        let (lens, click) = ui.allocate_exact_size(vec2(22., 26.), Sense::click());
        if enabled
            && click.hovered()
            && !appearance::glass_surface(
                ui.painter(),
                lens,
                10.,
                appearance::palette(ui.ctx()).hover,
            )
        {
            ui.painter()
                .rect_filled(lens, 4, appearance::ui_color(ui.ctx(), TINT));
        }
        icon(
            ui.painter(),
            "search",
            lens.center(),
            16.,
            if enabled { SLATE } else { FADE },
        );
        click.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                enabled,
                crate::language::tr("Cerca un carattere"),
            )
        });
        if click.clicked() {
            open_search(ui.ctx());
        }
        click.on_hover_text(crate::language::tr("Cerca un carattere…"));
        return;
    }
    show_search(ui, style, actual);
}
pub(super) fn open_search(ctx: &Context) {
    ctx.data_mut(|d| {
        d.insert_temp(Id::new("font-ricerca-attiva"), true);
        d.insert_temp(Id::new("prova-apri-font"), true);
    });
    ctx.request_repaint();
}

#[cfg(target_os = "macos")]
pub(super) fn native_probe() -> studio_pdf::Result<String> {
    Ok(format!(
        "{}\n{}",
        word_menu::probe()?,
        formatting::palette_probe()?
    ))
}

const PREVIEW_LIMIT: usize = 8;
const HOVER_DELAY: f64 = 0.15;
const SAMPLE: &str = "Aa Bb Cc · Città di Forlì 0123";

#[derive(Clone)]
struct PreviewImage {
    name: String,
    scale: u16,
    image: std::result::Result<TextureHandle, String>,
}
#[derive(Clone, Default)]
struct PreviewState {
    pending: Option<(u32, f64)>,
    face: Typeface,
    images: VecDeque<PreviewImage>,
}

#[derive(Clone, Copy)]
enum FontRow {
    Family(&'static str),
    Installed(u32),
    Standard(Typeface),
}
#[derive(Clone)]
struct FilteredRows {
    needle: String,
    rows: Arc<Vec<FontRow>>,
}
fn filtered_rows(ctx: &Context, id: Id, needle: &str) -> Arc<Vec<FontRow>> {
    if let Some(cache) = ctx.data_mut(|d| d.get_temp::<FilteredRows>(id)) {
        if cache.needle == needle {
            return cache.rows;
        }
    }
    let mut rows = Vec::new();
    let mut family = "";
    for font in fonts::installed().iter().filter(|font| {
        needle.is_empty()
            || font.family.to_lowercase().contains(needle)
            || font.label.to_lowercase().contains(needle)
            || font.postscript.to_lowercase().contains(needle)
    }) {
        if family != font.family {
            family = &font.family;
            rows.push(FontRow::Family(family));
        }
        rows.push(FontRow::Installed(font.id));
    }
    let standard: Vec<_> = [Typeface::Regular, Typeface::Times, Typeface::Courier]
        .into_iter()
        .filter(|font| needle.is_empty() || font.label().to_lowercase().contains(needle))
        .collect();
    if !standard.is_empty() {
        rows.push(FontRow::Family(crate::language::tr(
            "Caratteri standard PDF",
        )));
        rows.extend(standard.into_iter().map(FontRow::Standard));
    }
    let rows = Arc::new(rows);
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            FilteredRows {
                needle: needle.to_string(),
                rows: rows.clone(),
            },
        )
    });
    rows
}

fn show_search(ui: &mut Ui, style: &mut TextStylePdf, actual: Option<&str>) {
    let mut face = style.face;
    let search_id = Id::new("ricerca-font");
    let open_id = search_id.with("aperto");
    let preview_id = search_id.with("anteprima");
    let was_open = ui
        .ctx()
        .data_mut(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    let mut query = ui
        .ctx()
        .data_mut(|d| d.get_temp::<String>(search_id).unwrap_or_default());
    let mut preview = ui
        .ctx()
        .data_mut(|d| d.get_temp::<PreviewState>(preview_id).unwrap_or_default());
    // La cattura automatica usa lo stesso popup e la stessa anteprima della UI.
    if ui
        .ctx()
        .data_mut(|d| d.remove_temp::<bool>(Id::new("prova-apri-font")))
        .unwrap_or(false)
    {
        Popup::open_id(
            ui.ctx(),
            ui.make_persistent_id(Id::new("font")).with("popup"),
        );
    }
    let popup = ComboBox::from_id_salt("font")
        .width(195.)
        .height(440.)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .truncate()
        .selected_text(RichText::new(face.label()).size(14.))
        .show_ui(ui, |ui| {
            ui.set_width(310.);
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            let search = ui.add(
                TextEdit::singleline(&mut query)
                    .hint_text(crate::language::tr("Cerca un carattere o uno stile…"))
                    .desired_width(310.),
            );
            #[cfg(test)]
            {
                super::interaction::record(ui, "font-search", search.rect);
                ui.ctx()
                    .data_mut(|d| d.insert_temp(Id::new("font-search-widget"), search.id));
            }
            if !was_open {
                search.request_focus();
                preview.face = face;
                preview.pending = None;
            }
            ui.ctx()
                .data_mut(|d| d.insert_temp(search_id, query.clone()));
            if let Some(name) = actual {
                ui.label(
                    RichText::new(studio_pdf::localized!("Nel documento: {name}" => "In this document · {name}"))
                        .small()
                        .color(appearance::color(
                            ui.ctx(),
                            SLATE,
                            appearance::palette(ui.ctx()).secondary_text,
                        )),
                );
                ui.separator();
            }
            let needle = query.trim().to_lowercase();
            let mut hover = None;
            let rows = filtered_rows(ui.ctx(), search_id.with("risultati"), &needle);
            if rows.is_empty() {
                ui.add_space(10.);
                ui.label(crate::language::tr("Nessun carattere trovato."));
                ui.label(
                    RichText::new(crate::language::tr("Prova un altro nome o cancella la ricerca."))
                        .small()
                        .color(appearance::color(
                            ui.ctx(),
                            SLATE,
                            appearance::palette(ui.ctx()).secondary_text,
                        )),
                );
                ui.add_space(10.);
            } else {
                // Si creano soltanto i widget visibili. Il filtro e l'ordine
                // vengono ricalcolati quando cambia la ricerca, non al mousemove.
                ScrollArea::vertical()
                    .max_height(220.)
                    .id_salt("elenco-font")
                    .show_rows(ui, 28., rows.len(), |ui, range| {
                        for index in range {
                            match rows[index] {
                                FontRow::Family(name) => {
                                    let label = RichText::new(name)
                                        .small()
                                        .strong()
                                        .color(appearance::ui_color(ui.ctx(), SLATE));
                                    ui.add_sized(
                                        [ui.available_width(), 28.],
                                        Label::new(label).halign(Align::Min),
                                    );
                                }
                                FontRow::Installed(id) => {
                                    let font = &fonts::installed()[id as usize];
                                    let choice = Typeface::System(id);
                                    let selected = face == choice || face == Typeface::Document(id);
                                    let row = ui
                                        .push_id(("font-installed", id), |ui| {
                                            ui.add_enabled_ui(font.unavailable.is_none(), |ui| {
                                                ui.add_sized(
                                                    [ui.available_width(), 28.],
                                                    Button::selectable(selected, &font.style)
                                                        .truncate(),
                                                )
                                            })
                                            .inner
                                        })
                                        .inner;
                                    #[cfg(test)]
                                    super::interaction::record(
                                        ui,
                                        &format!("font-{}", font.postscript),
                                        row.rect,
                                    );
                                    if row.contains_pointer() {
                                        hover = Some(id);
                                    }
                                    if row.clicked() {
                                        face = choice;
                                        preview.face = choice;
                                        ui.close();
                                    }
                                    if let Some(reason) = font.unavailable {
                                        row.on_hover_text(reason);
                                    }
                                }
                                FontRow::Standard(base) => {
                                    let row = ui.add_sized(
                                        [ui.available_width(), 28.],
                                        Button::selectable(face == base, base.label()),
                                    );
                                    if row.hovered() {
                                        preview.face = base;
                                        preview.pending = None;
                                    }
                                    if row.clicked() {
                                        face = base;
                                        preview.face = base;
                                        ui.close();
                                    }
                                }
                            }
                        }
                    });
            }
            if let Some(id) = hover {
                let now = ui.input(|i| i.time);
                if preview.face != Typeface::System(id) && preview.face != Typeface::Document(id) {
                    match preview.pending {
                        Some((pending, since)) if pending == id => {
                            let remaining = HOVER_DELAY - (now - since);
                            if remaining <= 0. {
                                preview.face = Typeface::System(id);
                                preview.pending = None;
                            } else {
                                ui.ctx()
                                    .request_repaint_after(Duration::from_secs_f64(remaining));
                            }
                        }
                        _ => {
                            preview.pending = Some((id, now));
                            ui.ctx()
                                .request_repaint_after(Duration::from_secs_f64(HOVER_DELAY));
                        }
                    }
                }
            } else {
                preview.pending = None;
            }
            ui.separator();
            ui.label(
                RichText::new(preview.face.label())
                    .small()
                    .color(appearance::color(
                        ui.ctx(),
                        SLATE,
                        appearance::palette(ui.ctx()).secondary_text,
                    )),
            );
            paint_preview(ui, &mut preview);
        });
    #[cfg(test)]
    {
        super::interaction::record(ui, "font", popup.response.rect);
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                Id::new("font-popup-widget"),
                popup.response.id.with("popup"),
            )
        });
    }
    ui.ctx().data_mut(|d| {
        d.insert_temp(open_id, popup.inner.is_some());
        d.insert_temp(preview_id, preview);
    });
    popup
        .response
        .on_hover_text(crate::language::tr("Scegli famiglia e stile del carattere"));
    if face != style.face {
        remember_font(ui.ctx(), face);
    }
    style.face = face;
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::new("font-ricerca-attiva"), popup.inner.is_some()));
}

pub(super) fn show_traits(ui: &mut Ui, style: &mut TextStylePdf) {
    let mut face = style.face;
    let bold = face.bold();
    let italic = face.italic();
    let bold_button = ui
        .add_enabled(
            face.available_traits(!bold, italic),
            Button::selectable(bold, RichText::new("B").size(17.).strong()),
        )
        .on_hover_text(crate::language::tr("Grassetto nella stessa famiglia"));
    #[cfg(test)]
    super::interaction::record(ui, "B", bold_button.rect);
    if bold_button.clicked() {
        face = face.with_traits(!bold, italic);
    }
    let italic_button = ui
        .add_enabled(
            face.available_traits(face.bold(), !italic),
            Button::selectable(italic, RichText::new("I").size(17.).italics()),
        )
        .on_hover_text(crate::language::tr("Corsivo nella stessa famiglia"));
    #[cfg(test)]
    super::interaction::record(ui, "I", italic_button.rect);
    if italic_button.clicked() {
        face = face.with_traits(face.bold(), !italic);
    }
    style.face = face;
}

fn descriptor(face: Typeface) -> Option<String> {
    Some(match face {
        Typeface::Regular => "Helvetica".into(),
        Typeface::Bold => "Helvetica-Bold".into(),
        Typeface::Italic => "Helvetica-Oblique".into(),
        Typeface::BoldItalic => "Helvetica-BoldOblique".into(),
        Typeface::Times => "Times-Roman".into(),
        Typeface::TimesBold => "Times-Bold".into(),
        Typeface::TimesItalic => "Times-Italic".into(),
        Typeface::TimesBoldItalic => "Times-BoldItalic".into(),
        Typeface::Courier => "Courier".into(),
        Typeface::CourierBold => "Courier-Bold".into(),
        Typeface::CourierItalic => "Courier-Oblique".into(),
        Typeface::CourierBoldItalic => "Courier-BoldOblique".into(),
        Typeface::System(id) | Typeface::Document(id) => {
            fonts::installed().get(id as usize)?.postscript.clone()
        }
        Typeface::Original(_) => return None,
    })
}

fn paint_preview(ui: &mut Ui, preview: &mut PreviewState) {
    let Some(name) = descriptor(preview.face) else {
        ui.label(
            RichText::new(crate::language::tr(
                "Scegli un font disponibile per vedere l’anteprima.",
            ))
            .small()
            .color(appearance::color(
                ui.ctx(),
                SLATE,
                appearance::palette(ui.ctx()).secondary_text,
            )),
        );
        return;
    };
    let scale = (ui.ctx().pixels_per_point().clamp(1., 3.) * 32.).round() as u16;
    let index = preview
        .images
        .iter()
        .position(|p| p.name == name && p.scale == scale);
    let entry = if let Some(index) = index {
        preview.images.remove(index).unwrap()
    } else {
        let image = render_preview(&name, f64::from(scale) / 32.).map(|bitmap| {
            ui.ctx()
                .load_texture(format!("anteprima-{name}"), bitmap, TextureOptions::LINEAR)
        });
        PreviewImage { name, scale, image }
    };
    match &entry.image {
        Ok(texture) => {
            // Preserve the actual CoreText preview (dark glyphs on transparent pixels).
            let preview = egui::Image::new((texture.id(), vec2(310., 38.)));
            let _response = ui.add(if appearance::dark(ui.ctx()) {
                preview.bg_fill(WHITE)
            } else {
                preview
            });
            #[cfg(test)]
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    Id::new("font-preview-layout"),
                    (_response.rect, ui.clip_rect()),
                )
            });
        }
        Err(reason) => {
            ui.label(RichText::new(reason).small().color(appearance::color(
                ui.ctx(),
                SLATE,
                appearance::palette(ui.ctx()).secondary_text,
            )));
        }
    }
    preview.images.push_back(entry);
    while preview.images.len() > PREVIEW_LIMIT {
        preview.images.pop_front();
    }
}

#[cfg(not(target_os = "macos"))]
fn render_preview(_: &str, _: f64) -> std::result::Result<ColorImage, String> {
    Err("Il carattere scelto è visibile direttamente sulla pagina.".into())
}

/// CoreText usa il font locale e un bitmap RGBA, senza caricarne il file in egui.
/// Il campione ha solo caratteri BMP e non richiede composizione contestuale.
#[cfg(target_os = "macos")]
fn render_preview(name: &str, scale: f64) -> std::result::Result<ColorImage, String> {
    use std::{ffi::c_void, ptr};
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Size {
        width: f64,
        height: f64,
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCharacters(
            allocator: *const c_void,
            characters: *const u16,
            count: isize,
        ) -> *const c_void;
        fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
        fn CFRelease(value: *const c_void);
    }
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontCreateWithName(
            name: *const c_void,
            size: f64,
            matrix: *const c_void,
        ) -> *const c_void;
        fn CTFontCopyPostScriptName(font: *const c_void) -> *const c_void;
        fn CTFontGetGlyphsForCharacters(
            font: *const c_void,
            characters: *const u16,
            glyphs: *mut u16,
            count: isize,
        ) -> bool;
        fn CTFontGetAdvancesForGlyphs(
            font: *const c_void,
            orientation: u32,
            glyphs: *const u16,
            advances: *mut Size,
            count: isize,
        ) -> f64;
        fn CTFontDrawGlyphs(
            font: *const c_void,
            glyphs: *const u16,
            positions: *const Point,
            count: usize,
            context: *mut c_void,
        );
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits: usize,
            stride: usize,
            space: *mut c_void,
            info: u32,
        ) -> *mut c_void;
        fn CGContextRelease(context: *mut c_void);
        fn CGContextSetRGBFillColor(context: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextScaleCTM(context: *mut c_void, x: f64, y: f64);
        fn CGContextFlush(context: *mut c_void);
    }
    struct Cf(*const c_void);
    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }
    let no_preview =
        || crate::language::tr("Anteprima non disponibile per questo carattere.").to_string();
    let chars: Vec<u16> = name.encode_utf16().collect();
    let text: Vec<u16> = crate::language::tr(SAMPLE).encode_utf16().collect();
    let width = (310. * scale).ceil() as usize;
    let height = (38. * scale).ceil() as usize;
    let mut rgba = vec![0u8; width * height * 4];
    // SAFETY: every CF Copy/Create result is owned by a local guard. The bitmap
    // and all character/glyph arrays keep their allocations until drawing ends.
    // CGFloat is f64 on both supported 64-bit macOS architectures.
    unsafe {
        let name_ref = Cf(CFStringCreateWithCharacters(
            ptr::null(),
            chars.as_ptr(),
            chars.len() as isize,
        ));
        if name_ref.0.is_null() {
            return Err(no_preview());
        }
        let font = Cf(CTFontCreateWithName(name_ref.0, 23., ptr::null()));
        if font.0.is_null() {
            return Err(no_preview());
        }
        let actual = Cf(CTFontCopyPostScriptName(font.0));
        if actual.0.is_null() || CFEqual(name_ref.0, actual.0) == 0 {
            return Err(no_preview());
        }
        let mut glyphs = vec![0u16; text.len()];
        if !CTFontGetGlyphsForCharacters(
            font.0,
            text.as_ptr(),
            glyphs.as_mut_ptr(),
            text.len() as isize,
        ) {
            return Err("Questo carattere non include le lettere dell’anteprima.".into());
        }
        let mut advances = vec![Size::default(); text.len()];
        CTFontGetAdvancesForGlyphs(
            font.0,
            0,
            glyphs.as_ptr(),
            advances.as_mut_ptr(),
            text.len() as isize,
        );
        let text_width: f64 = advances.iter().map(|advance| advance.width).sum();
        if !text_width.is_finite() || text_width <= 0. {
            return Err(no_preview());
        }
        let fit = (306. / text_width).min(1.);
        let mut x = 2. / fit;
        let positions: Vec<_> = advances
            .iter()
            .map(|advance| {
                let at = Point { x, y: 10. / fit };
                x += advance.width;
                at
            })
            .collect();
        let space = CGColorSpaceCreateDeviceRGB();
        if space.is_null() {
            return Err(no_preview());
        }
        // kCGBitmapByteOrder32Big | kCGImageAlphaPremultipliedLast => RGBA.
        let context = CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            space,
            0x4001,
        );
        CGColorSpaceRelease(space);
        if context.is_null() {
            return Err(no_preview());
        }
        CGContextScaleCTM(context, scale * fit, scale * fit);
        CGContextSetRGBFillColor(context, 0.12, 0.16, 0.21, 1.);
        CTFontDrawGlyphs(
            font.0,
            glyphs.as_ptr(),
            positions.as_ptr(),
            glyphs.len(),
            context,
        );
        CGContextFlush(context);
        CGContextRelease(context);
    }
    Ok(ColorImage::from_rgba_premultiplied([width, height], &rgba))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn anteprime_native_non_vuote_e_senza_sostituzioni() {
        let regular = render_preview("Helvetica", 2.).unwrap();
        let bold = render_preview("Helvetica-Bold", 2.).unwrap();
        assert_eq!(regular.size, [620, 76]);
        assert!(regular.pixels.iter().any(|p| p.a() != 0));
        assert_ne!(regular.pixels, bold.pixels);
        assert!(render_preview("StudioPdfFontInesistente", 2.).is_err());
        if let Some(path) = std::env::var_os("STUDIO_TEST_FONT_PREVIEW") {
            let rgba: Vec<u8> = regular
                .pixels
                .iter()
                .flat_map(|p| p.to_srgba_unmultiplied())
                .collect();
            ::image::save_buffer(path, &rgba, 620, 76, ::image::ColorType::Rgba8).unwrap();
        }
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn font_recenti_persistono_per_nome_e_rifiutano_dati_estranei() -> studio_pdf::Result<()> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "studio-pdf-font-recenti-{}-{nonce}",
            std::process::id()
        ));
        let path = directory.join("recenti.json");
        let keys = vec![
            recent_key(Typeface::TimesItalic).unwrap(),
            recent_key(Typeface::CourierBold).unwrap(),
            recent_key(Typeface::Bold).unwrap(),
        ];
        save_recent(&path, &keys)?;
        let restored = load_recent(&path);
        assert_eq!(restored, keys);
        assert_eq!(face_for_key(&restored[0]), Some(Typeface::TimesItalic));
        assert_eq!(face_for_key(&restored[1]), Some(Typeface::CourierBold));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o077, 0);
        }
        fs::write(
            &path,
            serde_json::to_vec(&vec![
                "pdf:Times-Italic",
                "pdf:Times-Italic",
                "not-a-font",
                "pdf:Courier-Bold",
            ])?,
        )?;
        assert_eq!(
            load_recent(&path),
            vec!["pdf:Times-Italic", "pdf:Courier-Bold"]
        );
        fs::write(&path, vec![b' '; 8193])?;
        assert!(load_recent(&path).is_empty());
        fs::remove_dir_all(&directory)?;
        Ok(())
    }
}
