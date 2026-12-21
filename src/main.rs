//! Finestra di prova condivisa fra Windows e macOS.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use ::image::DynamicImage;
use eframe::egui::{self, *};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use studio_pdf::{
    Element, Engine, Field, Found, Graphic, GraphicEdit, GraphicKind, History, Item, Kind, Mark,
    Result, Selection, Snapshot, Style as TextStylePdf, Typeface,
};
#[cfg(target_os = "macos")]
mod acquisition;
mod appearance;
#[cfg(target_os = "macos")]
mod apple;
mod automation;
mod catalog;
mod choices;
mod chrome;
mod commands;
#[cfg(target_os = "macos")]
mod continuity;
mod continuous;
mod diagnostics;
mod fill_sign;
mod find_replace;
mod font_picker;
mod formatting;
mod gestures;
mod glass;
mod graphic_ui;
mod guides;
mod icons;
mod image_edit;
#[cfg(unix)]
mod instance;
#[cfg(test)]
mod interaction;
mod language;
#[cfg(target_os = "macos")]
mod large_alloc;
mod lens;
mod live;
#[cfg(target_os = "macos")]
mod mac_ui;
#[cfg(target_os = "macos")]
mod metal;
mod multiselect;
#[cfg(target_os = "macos")]
mod native_menu;
mod nudge;
mod open_events;
mod opening;
mod optics;
mod page_cache;
mod pending;
mod photo_background;
mod photo_detail;
mod photo_editor;
mod photo_move;
mod preferences;
mod review_ui;
mod rotation_ui;
mod saving;
#[cfg(target_os = "macos")]
mod scanner;
mod session;
#[cfg(target_os = "macos")]
mod sharing;
mod sheet;
#[cfg(target_os = "macos")]
mod sign_trackpad;
mod signature_ui;
mod smart_fill;
mod thumbnails;
mod travel;
mod turbulence;
#[cfg(target_os = "macos")]
mod updates;
mod versions;
mod workflows;
use live::Edit;
#[cfg(target_os = "macos")]
mod vision;
use icons::icon;
const APP_NAME: &str = concat!("Studio PDF ", env!("CARGO_PKG_VERSION"));
const INK: Color32 = Color32::from_rgb(27, 35, 43);
const NAVY: Color32 = Color32::from_rgb(10, 14, 19);
const TOPBAR: Color32 = if cfg!(target_os = "macos") {
    Color32::from_rgb(245, 245, 247)
} else {
    Color32::from_rgb(10, 14, 19)
};
const PAPER: Color32 = Color32::from_rgb(239, 241, 244);
const RED: Color32 = Color32::from_rgb(211, 22, 44);
const BLUE: Color32 = Color32::from_rgb(0, 105, 220);
const SLATE: Color32 = Color32::from_rgb(76, 86, 101);
const EDGE: Color32 = Color32::from_rgb(214, 218, 224);
const TINT: Color32 = Color32::from_rgb(231, 239, 250);
const WHITE: Color32 = Color32::WHITE;
const FADE: Color32 = Color32::from_rgb(183, 192, 201);
const MODULES: [&str; 10] = [
    "Leggi",
    "Creazione e Conversione",
    "Compila e Firma",
    "Modifica",
    "Pagina",
    "Commento",
    "Protezione",
    "Modulistica",
    "E-Sign",
    "OCR",
];
fn context_click(response: &Response) -> bool {
    response.secondary_clicked()
        || (cfg!(target_os = "macos")
            && response.clicked_by(PointerButton::Primary)
            && response.ctx.input(|i| i.modifiers.ctrl))
}
fn library() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let dir = exe.parent().ok_or("Percorso non disponibile.")?;
    #[cfg(target_os = "macos")]
    let packaged = dir.join("../Frameworks/libpdfium.dylib");
    #[cfg(not(target_os = "macos"))]
    let packaged = dir.join(format!(
        "{}pdfium{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    ));
    if packaged.is_file() {
        return Ok(packaged);
    }
    let location = env::var_os("PDFIUM_LIB").map(PathBuf::from);
    #[cfg(target_os = "windows")]
    let location = location.or_else(|| option_env!("PDFIUM_LIB").map(PathBuf::from));
    location
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| {
            crate::language::tr(
                "PDFium assente. Imposta PDFIUM_LIB con il percorso assoluto della libreria.",
            )
            .into()
        })
}

fn app_icon() -> IconData {
    let bitmap = ::image::load_from_memory(include_bytes!("../strumenti/StudioPDF.png"))
        .expect("Icona inclusa non valida")
        .into_rgba8();
    IconData {
        width: bitmap.width(),
        height: bitmap.height(),
        rgba: bitmap.into_raw(),
    }
}

fn setup_fonts(ctx: &Context) {
    let file = if cfg!(target_os = "macos") {
        PathBuf::from("/System/Library/Fonts/SFNS.ttf")
    } else {
        env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Fonts/arial.ttf")
    };
    if file.is_absolute() {
        if let Ok(data) = fs::read(file) {
            let mut fonts = FontDefinitions::default();
            fonts
                .font_data
                .insert("ui".to_string(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "ui".to_string());
            ctx.set_fonts(fonts);
        }
    }
}

fn start(#[cfg(unix)] owner: Option<instance::Service>) -> Result<()> {
    #[cfg(target_os = "macos")]
    open_events::install()?;
    #[cfg(target_os = "macos")]
    if env::args_os().any(|a| a == "--prova-menu") {
        let context = Context::default();
        println!("{}", native_menu::probe(&context)?);
        println!("{}", font_picker::native_probe()?);
        println!("{}", continuity::probe(&context)?);
        println!("{}", open_events::probe(&context)?);
        println!("{}", glass::probe()?);
        println!("{}", glass::diagnostic_report());
        println!("{}", updates::probe()?);
        apple::probe_reference()?;
        println!("PDFKit ha aperto e chiuso la finestra di consultazione.");
        photo_background::probe()?;
        println!("Foto: controlli maschere RGBA nativi riusciti.");
        return Ok(());
    }
    // CoreText e il parser non richiedono AppKit: il primo menu non attende la scansione.
    std::thread::spawn(|| {
        let _ = studio_pdf::fonts::installed();
    });
    let engine = Engine::load(&library()?)?;
    let capture = env::var_os("STUDIO_TEST_SCREENSHOTS").map(PathBuf::from);
    let marked = capture.is_none() && env::args_os().any(|a| a == "--prova-segni");
    let demo = marked || capture.is_some() || env::args_os().any(|a| a == "--esempi");
    let start_full = capture
        .as_ref()
        .is_some_and(|_| env::var_os("STUDIO_TEST_FULL").is_some());
    // On macOS let the Dock render the bundle icon with the user's tint.
    // eframe treats an explicit empty icon as "leave AppKit alone". Omitting
    // the icon would install eframe's own bitmap over the bundle icon.
    let mut viewport = ViewportBuilder::default()
        .with_icon(if cfg!(target_os = "macos") {
            IconData::default()
        } else {
            app_icon()
        })
        .with_inner_size(if start_full {
            [2560., 1392.]
        } else {
            [1440., 930.]
        })
        .with_min_inner_size([850., 600.]);
    if cfg!(target_os = "windows") {
        viewport = viewport.with_decorations(false);
    }
    if cfg!(target_os = "macos") {
        viewport = viewport
            .with_transparent(true)
            .with_title_shown(false)
            .with_titlebar_shown(false)
            .with_titlebar_buttons_shown(true)
            .with_fullsize_content_view(true);
    }
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let options = metal::configure(options);
    let mut studio = Studio::new(engine, demo, capture);
    #[cfg(unix)]
    let direct_paths = owner.is_none();
    #[cfg(not(unix))]
    let direct_paths = true;
    #[cfg(unix)]
    {
        studio.instance = owner;
    }
    if direct_paths && !studio.ui.capture_preferences {
        open_events::enqueue_paths(open_events::argument_paths(env::args_os().skip(1)));
    }
    if marked {
        studio.example_marks()?;
    }
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            open_events::bind_services();
            #[cfg(target_os = "macos")]
            metal::init(cc);
            #[cfg(unix)]
            if let Some(owner) = &studio.instance {
                owner.bind_context(&cc.egui_ctx);
            }
            cc.egui_ctx.set_visuals(Visuals::light());
            setup_fonts(&cc.egui_ctx);
            cc.egui_ctx.options_mut(|o| {
                o.zoom_with_keyboard = false;
                o.input_options.zoom_modifier = Modifiers::COMMAND | Modifiers::CTRL;
            });
            cc.egui_ctx.style_mut(|s| {
                s.visuals.override_text_color = None;
                s.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, INK);
                s.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, INK);
                s.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, INK);
                s.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, INK);
                s.text_styles
                    .insert(TextStyle::Small, FontId::proportional(12.));
                s.spacing.button_padding = vec2(10., 6.);
                s.spacing.item_spacing = vec2(5., 5.);
                s.visuals.selection.bg_fill = BLUE;
                s.visuals.selection.stroke = Stroke::new(1.0_f32, WHITE);
                s.spacing.button_padding = vec2(8., 5.);
                s.visuals.panel_fill = WHITE;
                s.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(224, 233, 244);
                s.visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
                s.visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
                s.visuals.widgets.active.corner_radius = CornerRadius::same(6);
                s.visuals.window_corner_radius = CornerRadius::same(12);
                s.visuals.menu_corner_radius = CornerRadius::same(8);
                s.visuals.window_stroke = Stroke::new(1.0_f32, EDGE);
                s.visuals.window_shadow = epaint::Shadow {
                    offset: [0, 6],
                    blur: 20,
                    spread: 0,
                    color: Color32::from_black_alpha(30),
                };
                s.spacing.scroll = egui::style::ScrollStyle::floating();
                s.animation_time = 0.1;
            });
            Ok(Box::new(studio))
        }),
    )?;
    Ok(())
}

fn main() {
    language::load();
    // Headless regression probe, isolated from the user's running session.
    #[cfg(target_os = "macos")]
    if env::args_os().nth(1).is_some_and(|s| s == "--prova-finder") {
        match open_events::finder_only() {
            Ok(report) => println!("{report}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    // Comandi Rapidi non apre finestre, non acquisisce la sessione e non inoltra i
    // PDF all'eventuale finestra di Studio PDF già aperta.
    let mut args = env::args_os().skip(1);
    if args.next().is_some_and(|s| s == "--automazione") {
        if let Err(error) = automation::run(args) {
            eprintln!("Studio PDF · {error}");
            std::process::exit(1);
        }
        return;
    }
    // Claim before NSApplication/Apple Events, PDFium, session restoration or updater startup.
    #[cfg(unix)]
    let owner = {
        let isolated = env::var_os("STUDIO_TEST_SCREENSHOTS").is_some()
            || env::args_os().any(|a| a == "--prova-menu");
        if isolated {
            None
        } else {
            match instance::claim(open_events::argument_paths(env::args_os().skip(1))) {
                Ok(instance::Claim::Primary(owner)) => Some(owner),
                Ok(instance::Claim::Forwarded) => return,
                Ok(instance::Claim::Relaunch(path)) => {
                    use std::os::unix::process::CommandExt;
                    let error = std::process::Command::new(path)
                        .arg("--instance-resume")
                        .exec();
                    eprintln!("Impossibile avviare la versione aggiornata: {error}");
                    std::process::exit(1);
                }
                Err(error) => {
                    eprintln!("Avvio sospeso: {error}");
                    std::process::exit(1);
                }
            }
        }
    };
    #[cfg(unix)]
    let result = start(owner);
    #[cfg(not(unix))]
    let result = start();
    if let Err(e) = result {
        if env::args_os().any(|a| a == "--prova-menu") {
            eprintln!("{e}");
            std::process::exit(1);
        }
        rfd::MessageDialog::new()
            .set_title("Studio PDF")
            .set_level(rfd::MessageLevel::Error)
            .set_description(language::tr(&e.to_string()))
            .show();
    }
}

struct Document {
    id: u64,
    revision: u64,
    needs_save: bool,
    name: String,
    path: Option<PathBuf>,
    locked: bool,
    locked_pages: Option<i32>,
    pending_edit: Option<session::SavedEdit>,
    pending_layout: Option<session::SavedLayout>,
    history: History,
    saved: Snapshot,
    page: i32,
}
impl Document {
    fn new(name: &str, data: Snapshot) -> Self {
        static NEXT_DOCUMENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT_DOCUMENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            revision: 0,
            needs_save: false,
            name: name.into(),
            path: None,
            locked: false,
            locked_pages: None,
            pending_edit: None,
            pending_layout: None,
            history: History::new(data.clone()),
            saved: data,
            page: 0,
        }
    }
    fn dirty(&self) -> bool {
        self.needs_save
            || self.pending_edit.is_some()
            || !Arc::ptr_eq(self.history.current(), &self.saved)
    }
}

struct View {
    drag_layers: Option<photo_move::Layers>,
    solo_photo: photo_move::Solo,
    prepared: studio_pdf::Prepared,
    meta_bytes: usize,
    photo_frames: std::collections::BTreeMap<usize, studio_pdf::TextQuad>,
    rotated_text: std::collections::BTreeMap<usize, studio_pdf::TextQuad>,
    origin: Vec2,
    rotation: u8,
    texture: TextureHandle,
    points: Vec2,
    user_unit: f32,
    pages: i32,
    items: Vec<Item>,
    fragments: Vec<studio_pdf::text_fragments::FragmentLine>,
    graphics: Vec<Graphic>,
    groups: Vec<Vec<Element>>,
    group_targets: Vec<Graphic>,
    read_only: bool,
    pages_editable: bool,
    encrypted: bool,
    fields: Vec<Field>,
}
impl View {
    fn turn(&self, upright: bool, angle: u8) -> u8 {
        if upright {
            (angle + 4 - self.rotation) % 4
        } else {
            angle
        }
    }
    fn logical_max(&self) -> Vec2 {
        self.origin + self.logical_points()
    }
    fn image_placement(
        &self,
        info: studio_pdf::image_layout::ImageInfo,
        at: Option<[f32; 2]>,
    ) -> Option<[f32; 4]> {
        use studio_pdf::image_layout::{placement_at, placement_center};
        let size = self.logical_points().into();
        let [x, y] = self.origin.into();
        let [l, b, r, t] = match at {
            Some([u, v]) => placement_at(info, size, [u - x, v - y])?,
            None => placement_center(info, size)?,
        };
        Some([l + x, b + y, r + x, t + y])
    }
    fn logical_points(&self) -> Vec2 {
        if self.rotation % 2 == 1 {
            vec2(self.points.y, self.points.x)
        } else {
            self.points
        }
    }
    fn load(ctx: &Context, engine: &Engine, doc: &Document) -> Result<Self> {
        let p = engine.preview_snapshot(doc.history.current(), doc.page)?;
        Ok(Self::from_preview(
            ctx,
            engine,
            doc.history.current(),
            doc.page,
            p,
        ))
    }
    fn from_preview(
        ctx: &Context,
        engine: &Engine,
        bytes: &Snapshot,
        page: i32,
        p: studio_pdf::Preview,
    ) -> Self {
        let mut p = p;
        let info = p
            .inspection
            .take()
            .unwrap_or_else(|| engine.inspect_page(bytes, page, &p));
        let fields = info.fields;
        let image = ColorImage::from_rgba_unmultiplied(p.size, &p.rgba);
        let texture = ctx.load_texture("Pagina", image, TextureOptions::LINEAR);
        let groups = info.groups;
        let mut view = Self {
            solo_photo: Default::default(),
            drag_layers: p
                .drag_layers
                .map(|layers| photo_move::Layers::new(ctx, layers)),
            prepared: p.prepared,
            meta_bytes: 0,
            group_targets: info.targets,
            photo_frames: p.photo_frames,
            rotated_text: p.rotated_text,
            texture,
            fields,
            fragments: vec![],
            origin: p.origin.into(),
            rotation: p.rotation,
            points: p.points.into(),
            user_unit: info.unit,
            pages: p.pages,
            items: p.items,
            graphics: p.graphics,
            groups,
            read_only: p.read_only,
            pages_editable: p.pages_editable,
            encrypted: p.encrypted,
        };
        let mut drawn = Vec::new();
        if !info.lines.is_empty() {
            drawn.resize(view.items.len(), false);
            for &i in view.graphics.iter().flat_map(|g| &g.indices) {
                if let Some(flag) = drawn.get_mut(i) {
                    *flag = true;
                }
            }
        }
        view.fragments = info
            .lines
            .into_iter()
            .filter(|line| {
                let [l, b, r, t] = line.bounds;
                !view.fields.iter().any(|field| {
                    let [x, y, u, v] = field.rect;
                    l < u && r > x && b < v && t > y
                }) && line.indices.iter().all(|i| {
                    view.group_of(&Element::Item(*i)).is_none() && drawn.get(*i) == Some(&false)
                })
            })
            .collect();
        view.meta_bytes = view.page_storage();
        view
    }

    fn pick_item(
        &self,
        engine: &Engine,
        data: &Snapshot,
        page: i32,
        index: usize,
    ) -> Result<Selection> {
        if let Some(sel) = self.prepared.selection(data, page, &[index]) {
            return Ok(sel);
        }
        engine.expand_groups(engine.select_item(data, page, index)?)
    }

    fn line_details(
        &self,
        engine: &Engine,
        data: &Snapshot,
        page: i32,
        index: usize,
    ) -> Result<(TextStylePdf, studio_pdf::LineGeometry)> {
        if let Some(pair) = self
            .items
            .get(index)
            .and_then(|item| self.prepared.line(index, item))
        {
            return Ok(pair);
        }
        Ok((
            engine.style_at(data, page, index)?,
            engine.line_geometry(data, page, index)?,
        ))
    }

    fn fragment(&self, index: usize) -> Option<&studio_pdf::text_fragments::FragmentLine> {
        self.fragments
            .iter()
            .find(|line| line.indices.contains(&index))
    }
    fn text_row(&self, sel: &Selection) -> bool {
        let Some(&i) = sel.indices().first() else {
            return false;
        };
        if sel.count() == 1 {
            return matches!(self.items[i].kind, Kind::Text(_));
        }
        self.fragment(i).is_some_and(|row| {
            row.indices.len() == sel.count()
                && row
                    .indices
                    .iter()
                    .all(|i| sel.indices().binary_search(i).is_ok())
        })
    }
}

/// Converte le coordinate del PDF (y verso l'alto) e della finestra (y verso il basso).
struct Canvas {
    origin: Vec2,
    rotation: u8,
    rect: Rect,
    scale: f32,
}
impl Canvas {
    fn project(&self, [x, y]: [f32; 2]) -> Pos2 {
        let (x, y) = (x - self.origin.x, y - self.origin.y);
        match self.rotation {
            1 => self.rect.left_top() + vec2(y, x) * self.scale,
            2 => self.rect.right_top() + vec2(-x, y) * self.scale,
            3 => self.rect.right_bottom() + vec2(-y, -x) * self.scale,
            _ => self.rect.left_bottom() + vec2(x, -y) * self.scale,
        }
    }
    fn screen(&self, [l, b, r, t]: [f32; 4]) -> Rect {
        Rect::from_two_pos(self.project([l, b]), self.project([r, t]))
    }
    fn unproject(&self, p: Pos2) -> [f32; 2] {
        let d = match self.rotation {
            1 => p - self.rect.left_top(),
            2 => p - self.rect.right_top(),
            3 => p - self.rect.right_bottom(),
            _ => p - self.rect.left_bottom(),
        } / self.scale;
        let [x, y] = Self::delta(self.rotation, [d.x, -d.y]);
        [x + self.origin.x, y + self.origin.y]
    }
    fn delta(rotation: u8, [x, y]: [f32; 2]) -> [f32; 2] {
        match rotation {
            1 => [-y, x],
            2 => [-x, -y],
            3 => [y, -x],
            _ => [x, y],
        }
    }
    fn pdf(&self, r: Rect) -> [f32; 4] {
        let [l, b] = self.unproject(r.left_bottom());
        let [x, y] = self.unproject(r.right_top());
        [l.min(x), b.min(y), l.max(x), b.max(y)]
    }
}
enum Action {
    Open,
    Save,
    SaveAs,
    SaveCopy,
    Close,
    Switch(usize),
    Page(i32),
    Tab(usize),
    Home,
    Cmd(&'static str),
    Choose(usize),
    RenameBookmark(usize),
    ExtractAttachment(usize),
    ReplaceAttachment(usize),
    Submit,
    Form(usize),
    SignatureRename(usize),
    SignaturePlace(usize, [f32; 4]),
    Search,
    ScrollHit(i32),
    Paint(&'static str, [f32; 4]),
    AddText([f32; 2]),
    Format(TextStylePdf, [bool; 3]),
    Load(PathBuf),
    Arrange(studio_pdf::Arrangement),
    RotateSelection(f32),
    Transform([f32; 4], [f32; 4]),
    MovePhoto(Selection, [f32; 4], [f32; 4]),
    ImageResize([f32; 2]),
    PhotoOpen,
    GraphicPick(usize, bool),
    ToggleElement(Element),
    SelectElements(Vec<Element>),
    MoveTogether(Vec<Element>, [f32; 2]),
    DropOnPage(sheet::PageDrop),
    Nudge([f32; 2]),
    GraphicMove(usize, [f32; 4]),
    GraphicColor([u8; 3], [u8; 3]),
    Zoom(f32),
    Pick(usize, bool),
    #[cfg(target_os = "macos")]
    Spelling(usize, String),
    Box([f32; 4]),

    Clear,
    Replace,
    Copy,
    Paste,
    Undo,
    Redo,
}

impl Action {
    // Anche a Home vuota docs contiene un segnaposto interno. Solo i flussi
    // che non richiedono un documento possono partire da questo stato.
    fn available_on_empty_home(&self) -> bool {
        use Action::*;
        matches!(
            self,
            Open | Home
                | Load(_)
                | Choose(_)
                | Submit
                | Clear
                | Cmd("menu"
                    | "new"
                    | "examples"
                    | "convert"
                    | "mergehome"
                    | "clipboard"
                    | "docx"
                    | "xlsx"
                    | "pptx"
                    | "advanced_convert"
                    | "batch"
                    | "scan"
                    | "scanocr"
                    | "ocrimage"
                    | "ocrsettings"
                    | "settings"
                    | "help"
                    | "updates"
                    | "updateaccess")
        )
    }
}

#[derive(Default)]
struct UiState {
    rotation_degrees: f32,
    mix: Vec<Element>,
    explicit_multi: bool,
    graphic: Option<graphic_ui::GraphicPanel>,
    appearance: appearance::Preferences,
    classic_visuals: Option<Visuals>,
    settings_open: bool,
    diagnostics: diagnostics::State,
    update_error: Option<String>,
    updates_ready: Option<bool>,
    update_close_approved: bool,
    #[cfg(test)]
    test_update_pending: bool,
    session_unlock_prompted: Option<u64>,
    brand: Option<TextureHandle>,
    esign_directory: Option<PathBuf>,
    signature: Option<studio_pdf::esign::Profile>,
    signature_preview: Option<TextureHandle>,
    measure_unit: String,
    measure_ratio: f32,
    measure_precision: u8,
    #[cfg(target_os = "macos")]
    speech: Option<vision::Speech>,
    #[cfg(target_os = "macos")]
    ocr_prefs: vision::Preferences,
    #[cfg(target_os = "macos")]
    pending_ocr: Option<vision::PendingArea>,
    home: bool,
    empty: bool,
    tab: usize,
    sidebar: bool,
    bookmarks_open: bool,
    attachments: Option<std::result::Result<Vec<studio_pdf::pages::Attachment>, String>>,
    bookmarks: Option<std::result::Result<Vec<studio_pdf::pages::Bookmark>, String>>,
    properties: bool,
    text_dimensions: Option<image_edit::TextDimensions>,
    grid: bool,
    rulers: bool,
    draw: &'static str,
    selected_text: Option<studio_pdf::TextSelection>,
    img: Option<DynamicImage>,
    img_info: Option<studio_pdf::image_layout::ImageInfo>,
    image_edit: Option<image_edit::ImageEdit>,
    photo_editor: Option<photo_editor::PhotoEditor>,
    pasteboard: rotation_ui::Pasteboard,
    image_editors: std::collections::BTreeMap<(u64, i32, usize), image_edit::ImageEdit>,
    style: TextStylePdf,
    next_marks: [bool; 3],
    highlight_rgb: [u8; 3],
    #[cfg(target_os = "macos")]
    acquisitions: std::collections::VecDeque<continuity::Delivery>,
    dialog: Option<Dialog>,
    angle: u8,
    upright: bool,
    width_fit: bool,
    facing: bool,
    layout_document: Option<u64>,
    spread: sheet::Spread,
    continuous: continuous::Reader,
    compare: bool,
    compare_with: Option<review_ui::Partner>,
    search_open: bool,
    focus_search: bool,
    query: String,
    hits: Vec<Found>,
    hit_index: Option<usize>,
    fields: bool,
    signature_widget: Option<usize>,
    menu: bool,
    zoom_menu: bool,
    tip: Option<f64>,
    points: Vec<[f32; 2]>,
    thumbs: thumbnails::Thumbnails,
    partner: Option<(TextureHandle, Vec2, u8)>,
    page_cache: page_cache::Cache,
    ribbon_scroll: [f32; 10],
    recent: Vec<PathBuf>,
    sheet_rect: Option<Rect>,
    canvas_viewport: Option<Rect>,
    pressed_viewport_width: Option<f32>,
    zoom_anchor: Option<(Vec2, Pos2)>,
    #[cfg(target_os = "macos")]
    native_ready: bool,
    #[cfg(target_os = "macos")]
    native_reported: bool,
    #[cfg(target_os = "macos")]
    native_thumbnail: Option<i32>,
    #[cfg(target_os = "macos")]
    native_pending: std::collections::VecDeque<Action>,
    goto: String,
    tab_start: usize,
    capture: Option<PathBuf>,
    capture_preferences: bool,
    capture_step: usize,
    capture_wait: u32,
    capture_since: Option<f64>,
    capture_requested: bool,
}
impl UiState {
    fn native_ready_for_shortcuts(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.native_ready
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }
}
struct Dialog {
    extra: workflows::Extra,
    #[cfg(target_os = "macos")]
    spelling: Vec<apple::Spelling>,
    cmd: &'static str,
    title: String,
    text: String,
    text2: String,
    rect: [f32; 4],
    field: Option<Field>,
    color: [u8; 3],
    focus: bool,
}
impl Dialog {
    fn new(cmd: &'static str, title: &str, text: &str) -> Self {
        Self {
            extra: workflows::Extra::default(),
            #[cfg(target_os = "macos")]
            spelling: Vec::new(),
            cmd,
            title: language::tr(title).into(),
            text: text.into(),
            text2: String::new(),
            rect: [0.; 4],
            field: None,
            color: [230, 240, 255],
            focus: true,
        }
    }
}
#[derive(Clone, Copy)]
enum EditAt {
    Existing(usize),
    New([f32; 2]),
}

struct Studio {
    photo_move: Option<photo_move::Job>,
    pending: Option<pending::Job>,
    submission: Option<live::Submission>,
    closing_after_edits: bool,
    travel: Option<travel::Job>,
    writing: Option<saving::Writing>,
    opening: Option<opening::Job>,
    session: Option<session::Store>,
    session_initialized: bool,
    recovery: Option<session::Recovery>,
    versions: versions::Archive,
    ui: UiState,
    engine: Engine,
    docs: Vec<Document>,
    active: usize,
    view: Option<View>,
    modify: bool,
    zoom: f32,
    selected: Option<Selection>,
    clip: Option<Selection>,
    edit: Option<Edit>,
    status: String,
    error: bool,
    drag_start: Option<sheet::PagePress>,
    // Last field: release ownership only after the session lock and documents.
    #[cfg(unix)]
    instance: Option<instance::Service>,
}

impl Studio {
    fn update_installation_pending(&self) -> Result<bool> {
        #[cfg(test)]
        {
            Ok(self.ui.test_update_pending)
        }
        #[cfg(all(target_os = "macos", not(test)))]
        {
            updates::install_pending()
        }
        #[cfg(all(not(target_os = "macos"), not(test)))]
        {
            Ok(false)
        }
    }

    fn new(engine: Engine, demo: bool, capture: Option<PathBuf>) -> Self {
        let isolated = capture.is_some() || cfg!(test);
        let default_glass = capture.is_none()
            && matches!(glass::availability().kind, glass::MaterialKind::LiquidGlass);
        let a = Document::new(
            "A-origine",
            Arc::from(&include_bytes!("../output/pdf/A-origine.pdf")[..]),
        );
        let b = Document::new(
            "B-destinazione",
            Arc::from(&include_bytes!("../output/pdf/B-destinazione.pdf")[..]),
        );
        Self {
            #[cfg(unix)]
            instance: None,
            photo_move: None,
            pending: None,
            submission: None,
            closing_after_edits: false,
            travel: None,
            writing: None,
            opening: None,
            session: None,
            session_initialized: false,
            recovery: None,
            versions: versions::Archive::load(isolated),
            engine,
            docs: if demo { vec![a, b] } else { vec![b] },
            ui: UiState {
                esign_directory: capture.as_ref().map(|p| p.join("firme-prova")),
                measure_precision: 2,
                highlight_rgb: studio_pdf::HIGHLIGHT_RGB,
                empty: !demo,
                home: !demo,
                tab: 3,
                goto: "1".into(),
                capture_preferences: capture.is_some()
                    && env::var("STUDIO_TEST_PREFERENCES").as_deref() == Ok("1"),
                capture,
                appearance: appearance::Preferences::load(default_glass, isolated),
                diagnostics: diagnostics::State::load(isolated),
                ..Default::default()
            },
            active: usize::from(demo),
            view: None,
            modify: true,
            zoom: 1.,
            selected: None,
            clip: None,
            edit: None,
            status: String::new(),
            error: false,
            drag_start: None,
        }
    }
    /// Variante dei soli documenti sintetici, pronta per provare il trascinamento.
    fn example_marks(&mut self) -> Result<()> {
        let sample: Snapshot = Arc::from(&include_bytes!("../output/pdf/B-destinazione.pdf")[..]);
        let row = 6;
        let marked = self
            .engine
            .set_line_marks(sample, 0, row, [false, true, true])?;
        self.docs[1] = Document::new("B-prova-segni", marked.clone());
        self.active = 1;
        self.view = None;
        self.reset_page();
        self.selected = Some(self.engine.select_item(&marked, 0, row)?);
        self.status = crate::language::tr(
            "Trascina Roma dal centro della parola per spostare anche i due segni.",
        )
        .into();
        Ok(())
    }

    fn current(&self) -> &Document {
        &self.docs[self.active]
    }

    fn prepare_image_editor(&mut self) -> Result<()> {
        let Some(sel) = self.selected.as_ref().filter(|s| s.count() == 1) else {
            return Ok(());
        };
        let index = sel.indices()[0];
        let Some(item) = self.view.as_ref().and_then(|v| v.items.get(index)) else {
            return Ok(());
        };
        if !matches!(item.kind, Kind::Image) {
            return Ok(());
        }
        if self
            .ui
            .image_edit
            .as_ref()
            .is_none_or(|e| e.object != index)
        {
            if let Some(previous) = &self.ui.image_edit {
                self.ui.image_editors.insert(
                    (self.current().id, self.current().page, previous.object),
                    previous.clone(),
                );
            }
            if sel.count() == 1 && self.current().history.current().len() >= 16 << 20 {
                if let Ok(path) = library() {
                    self.ui.page_cache.reader.prepare_photo(path, sel);
                }
            }
            let cached = self
                .ui
                .image_editors
                .get(&(self.current().id, self.current().page, index))
                .cloned();
            let mut editor = if let Some(editor) = cached {
                editor
            } else {
                let pixels = match self.view.as_ref().and_then(|v| v.prepared.pixels(index)) {
                    Some(pixels) => pixels,
                    None => self.engine.selected_image_pixels(sel)?,
                };
                let dpi = pixels[0] as f32 * 72. / (item.bounds[2] - item.bounds[0]);
                image_edit::ImageEdit::new(index, item.bounds, pixels, dpi)
            };
            editor.sync_bounds(item.bounds);
            self.ui.image_edit = Some(editor);
        }
        Ok(())
    }

    fn insert_image(
        &mut self,
        ctx: &Context,
        image: &DynamicImage,
        info: studio_pdf::image_layout::ImageInfo,
    ) -> Result<()> {
        let page = self.current().page;
        let bounds = self
            .view
            .as_ref()
            .ok_or("Documento assente.")?
            .image_placement(info, None)
            .ok_or("Dimensioni immagine non valide.")?;
        let data = self
            .engine
            .add_image(self.current().history.current(), page, bounds, image)?;
        self.change(
            ctx,
            data,
            crate::language::tr("Immagine inserita senza deformazioni. Modifica le dimensioni dal pannello a destra."),
        )?;
        let index = self
            .engine
            .object_count(self.current().history.current(), page)?
            - 1;
        self.selected = Some(self.engine.select_item(
            self.current().history.current(),
            page,
            index,
        )?);
        self.ui.image_edit = Some(image_edit::ImageEdit::new(
            index,
            bounds,
            info.pixels,
            info.dpi,
        ));
        self.modify = true;
        self.ui.tab = 3;
        let natural = info.natural_points();
        if bounds[2] - bounds[0] < natural[0] - 0.1 {
            self.status = crate::language::tr("Immagine adattata alla pagina mantenendo le proporzioni. Tutti i pixel originali sono conservati.").into();
        }
        Ok(())
    }

    fn refresh(&mut self, ctx: &Context, index: usize, page: i32) -> Result<()> {
        let doc = self
            .docs
            .get_mut(index)
            .ok_or("La scheda non è più aperta.")?;
        if doc.locked {
            self.active = index;
            self.view = None;
            self.reset_page();
            self.ui.dialog = None;
            self.ui.session_unlock_prompted = None;
            self.error = false;
            return Ok(());
        }
        doc.page = self
            .ui
            .page_cache
            .navigate(ctx, &self.engine, doc, page, &mut self.view)?;
        self.active = index;
        self.reset_page();
        self.selected = None;
        self.edit = None;
        self.status.clear();
        Ok(())
    }

    fn install_text(
        &mut self,
        ctx: &Context,
        next: Snapshot,
        ready: Option<(View, studio_pdf::worker::PageReader)>,
    ) -> Result<()> {
        let page = self.current().page;
        // A font change can replace and reorder text objects. Image order
        // and bounds are invariant for this operation, indices are not.
        let id = self.current().id;
        let photos = |v: &View| {
            v.items
                .iter()
                .enumerate()
                .filter(|(_, o)| matches!(o.kind, Kind::Image))
                .map(|(i, o)| (i, o.bounds))
                .collect::<Vec<_>>()
        };
        let before = self.view.as_ref().map(&photos).unwrap_or_default();
        let cached = self
            .ui
            .image_editors
            .iter()
            .filter(|((doc, _, _), _)| *doc == id)
            .map(|(key, value)| (*key, value.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let message = crate::language::tr("Modifica confermata.");
        if let Some((view, reader)) = ready {
            self.commit_view(next, page, view, reader, true, message);
        } else {
            self.change(ctx, next, message)?;
        }
        let after = self.view.as_ref().map(photos).unwrap_or_default();
        if before.len() == after.len() {
            for ((old, a), (new, b)) in before.into_iter().zip(after) {
                if a.iter().zip(b).any(|(x, y)| (x - y).abs() >= 0.01) {
                    continue;
                }
                if let Some(mut item) = cached.get(&(id, page, old)).cloned() {
                    item.object = new;
                    self.ui.image_editors.insert((id, page, new), item);
                }
            }
        }
        self.ui
            .image_editors
            .extend(cached.into_iter().filter(|((_, p, _), _)| *p != page));
        Ok(())
    }

    fn change(&mut self, ctx: &Context, data: Snapshot, message: &str) -> Result<()> {
        self.change_at(ctx, data, self.current().page, message)
    }

    fn change_at(
        &mut self,
        ctx: &Context,
        data: Snapshot,
        requested: i32,
        message: &str,
    ) -> Result<()> {
        self.pause_update_installation();
        let doc = &mut self.docs[self.active];
        // Non aggiornare la cronologia finché la nuova pagina non si può visualizzare.
        let compact = self.ui.page_cache.reader.movement_pending();
        let (reader, preview, page) = self.ui.page_cache.reader.after_edit(
            &self.engine,
            doc.history.current(),
            &data,
            requested,
        )?;
        let view = View::from_preview(ctx, &self.engine, &data, page, preview);
        self.commit_view(data, page, view, reader, compact, message);
        Ok(())
    }

    fn commit_view(
        &mut self,
        data: Snapshot,
        page: i32,
        view: View,
        reader: studio_pdf::worker::PageReader,
        compact: bool,
        message: &str,
    ) {
        let doc = &mut self.docs[self.active];
        if compact {
            doc.history.apply_move(data, &doc.saved);
        } else {
            doc.history.apply(data);
        }
        self.finish_view(page, view, reader, message);
    }

    fn finish_view(
        &mut self,
        page: i32,
        view: View,
        reader: studio_pdf::worker::PageReader,
        message: &str,
    ) {
        let doc = &mut self.docs[self.active];
        // Gli indici possono cambiare dopo rimozioni o sostituzioni di oggetti.
        // Le trasformazioni, che mantengono gli indici, conservano la cache sotto.
        self.ui.image_editors.retain(|(id, _, _), _| *id != doc.id);
        doc.revision = doc.revision.wrapping_add(1);
        doc.page = page;
        self.ui.page_cache.bind(Some(doc));
        self.ui.page_cache.reader = reader;
        self.reset_page();
        self.view = Some(view);
        self.selected = None;
        self.edit = None;
        self.status = message.into();
    }

    // One close request may arrive during a chain of different workers,
    // or in the very frame that starts one. Re-enter the standard unsaved
    // document prompt only after the entire chain succeeds.
    fn delay_close(&mut self, ctx: &Context, requested: bool) -> bool {
        if !requested || !self.editing_busy() {
            return false;
        }
        self.closing_after_edits = true;
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        true
    }

    fn action(&mut self, ctx: &Context, action: Action) -> Result<()> {
        if matches!(action, Action::Clear)
            || (matches!(action, Action::Undo) && self.editing_busy())
        {
            self.closing_after_edits = false;
        }
        if self.travel.is_some() {
            return self.during_revision(ctx, action);
        }
        if self.submission.is_some() {
            return self.during_text(ctx, action);
        }
        if self.pending.is_some() {
            return self.during_geometry(ctx, action);
        }
        if self.photo_move.is_some() {
            return self.during_photo_move(ctx, action);
        }
        // Dispatch before edit_scope: even waiting for the first structural
        // preflight must happen off the UI thread.
        if self.write_action(ctx, &action)? {
            return Ok(());
        }
        if matches!(action, Action::Replace) && self.submit_text(ctx)? {
            return Ok(());
        }
        if self.start_revision(ctx, &action)?
            || self.start_photo_move(ctx, &action)?
            || self.start_geometry(ctx, &action)?
        {
            return Ok(());
        }
        if let Some(data) = self
            .docs
            .get(self.active)
            .map(|d| d.history.current().clone())
        {
            let page = match &action {
                Action::Transform(..)
                | Action::Paint(..)
                | Action::GraphicColor(..)
                | Action::Arrange(..)
                | Action::Submit
                | Action::SignaturePlace(..)
                | Action::GraphicMove(..)
                | Action::MoveTogether(..)
                | Action::Nudge(..) => Some(self.current().page),
                Action::DropOnPage(drop) => drop.object_destination(),
                _ => None,
            };
            self.ui
                .page_cache
                .reader
                .clone()
                .edit_scope(&data, page, || self.apply_action(ctx, action))
        } else {
            self.apply_action(ctx, action)
        }
    }

    fn apply_action(&mut self, ctx: &Context, action: Action) -> Result<()> {
        // Verifica l'indice prima di confermare una bozza per cambiare scheda.
        if matches!(&action, Action::Switch(index) if *index >= self.docs.len()) {
            return Err("La scheda richiesta è già stata chiusa.".into());
        }
        if self.ui.empty && !action.available_on_empty_home() {
            return Ok(());
        }
        self.pause_update_installation();
        if self.ui.photo_editor.is_some() {
            return Err(
                "Applica o annulla l’editor foto prima di usare i comandi del documento.".into(),
            );
        }
        use Action::*;
        if let Cmd(cmd @ ("text-next" | "text-prev")) = &action {
            return self.step_text(ctx, *cmd == "text-prev");
        }
        if self.edit.is_some()
            && !matches!(
                &action,
                Clear
                    | Close
                    | Replace
                    | Zoom(_)
                    | Format(_, _)
                    | Cmd("fit"
                        | "width"
                        | "actual"
                        | "full"
                        | "sidebar"
                        | "bookmarks"
                        | "properties"
                        | "grid"
                        | "ruler")
                    | Cmd("character" | "paragraph")
                    | Cmd("settings" | "updates" | "updateaccess")
            )
        {
            self.action(ctx, Replace)?;
            if let Some(job) = &mut self.submission {
                job.then = Some(action);
                return Ok(());
            }
        }
        let i = self.active;
        let page = self.current().page;
        let data = self.current().history.current().clone();
        let writable = self.modify && self.view.as_ref().is_some_and(|v| !v.read_only);
        self.error = false;
        if matches!(
            &action,
            Clear
                | Home
                | Pick(..)
                | GraphicPick(..)
                | Box(_)
                | MovePhoto(..)
                | AddText(_)
                | Form(_)
        ) {
            self.ui.graphic = None;
            self.ui.mix.clear();
            self.ui.explicit_multi = false;
            self.ui.signature_widget = None;
        }
        if matches!(&action, Clear | Home | Tab(_)) {
            self.ui.signature = None;
            self.ui.signature_preview = None;
        }
        if matches!(&action, Tab(_) | ToggleElement(_) | SelectElements(_)) {
            self.ui.signature_widget = None;
        }
        if writable {
            let view = self.view.as_ref().unwrap();
            let picked = match &action {
                Pick(i, _) => Some(Element::Item(*i)),
                GraphicPick(i, _) => view.graphics.get(*i).map(Graphic::element),
                _ => None,
            };
            if let Some(group) = picked.as_ref().and_then(|e| view.group_of(e)) {
                return self.select_elements(ctx, group.clone());
            }
        }
        // Il cambio di pagina ricostruisce la vista e azzera lo strumento.
        // Ripristinalo solo dopo la riuscita del suo gesto sullo stesso PDF.
        let tool = self.ui.draw;
        let repeat = commands::repeatable(tool)
            && match &action {
                Replace => tool == "text",
                Paint(kind, _) => *kind == tool,
                Submit => self.ui.dialog.as_ref().is_some_and(|d| d.cmd == tool),
                Page(_) | Undo | Redo => true,
                _ => false,
            };
        let symbol = (repeat && tool == "quick-symbol")
            .then(|| self.ui.signature.clone())
            .flatten();
        match action {
            Clear => {
                #[cfg(target_os = "macos")]
                {
                    self.ui.pending_ocr = None;
                }
                self.edit = None;
                self.drag_start = None;
                self.ui.draw = "";
                self.ui.menu = false;
                self.ui.search_open = false;
                self.ui.zoom_menu = false;
                self.selected = None;
                self.ui.points.clear();
                self.status.clear();
            }
            Home => {
                self.ui.home = !self.ui.home || self.ui.empty;
                self.ui.menu = false;
                self.selected = None;
                self.ui.draw = "";
            }
            Tab(n) => {
                self.ui.points.clear();
                self.ui.tab = n;
                self.ui.home = false;
                self.ui.draw = "";
                self.selected = None;
                self.modify = n != 0;
                self.ui.sidebar = n == 4;
                self.ui.bookmarks_open = false;
                self.ui.angle = 0;
                // La modalità di pagina è indipendente dalla categoria della barra.
                self.ui.compare = false;
            }
            Cmd("paragraph") if writable => {
                if self.edit.is_none() {
                    let selection = self
                        .selected
                        .as_ref()
                        .filter(|s| self.view.as_ref().is_some_and(|v| v.text_row(s)))
                        .ok_or("Seleziona una riga di testo.")?;
                    let index = selection.indices()[0];
                    if !self.view.as_ref().is_some_and(|view| {
                        matches!(
                            view.items.get(index).map(|item| &item.kind),
                            Some(Kind::Text(_))
                        )
                    }) {
                        return Err("Seleziona una riga di testo.".into());
                    }
                    self.action(ctx, Pick(index, true))?;
                }
                let edit = self.edit.as_mut().ok_or("Seleziona una riga di testo.")?;
                let view = self.view.as_ref().ok_or("Pagina assente.")?;
                edit.enable_paragraph(view.logical_max().x);
                self.status.clear();
                ctx.request_repaint();
            }
            #[cfg(target_os = "macos")]
            Cmd("reference-window") if !self.ui.empty => {
                apple::reference_window(&self.current().name, &data, page)?;
                self.status=crate::language::tr("Istantanea aperta in sola lettura. Le modifiche successive restano nella finestra principale.").into();
            }
            // Il secondo clic conferma prima la riga in corso. Esc annulla invece la bozza.
            Cmd(name) if name == tool && commands::repeatable(tool) => self.action(ctx, Clear)?,
            Cmd(name) => self.command(ctx, name)?,
            RenameBookmark(index) => {
                let rows = self.engine.bookmarks(&data)?;
                let item = rows.get(index).ok_or("Segnalibro assente.")?;
                let mut d = Dialog::new(
                    "bookmark-rename",
                    crate::language::tr("Rinomina segnalibro"),
                    &item.title,
                );
                d.extra.choice = index;
                d.text2 = format!("{}:{}", self.current().id, self.current().revision);
                self.ui.dialog = Some(d);
            }
            ExtractAttachment(index) => self.attachment_file(ctx, index, false)?,
            ReplaceAttachment(index) => self.attachment_file(ctx, index, true)?,
            Choose(n) => {
                self.ui.recent.get(n).cloned().map_or_else(
                    || Err("File non disponibile.".into()),
                    |path| self.start_open(ctx, path, None),
                )?;
            }
            Submit => self.submit(ctx)?,
            Form(n) => self.edit_field(ctx, n)?,
            SignatureRename(i) if writable => {
                self.select_signature_field(i)?;
                self.command(ctx, "rename-sigfield")?;
            }
            SignaturePlace(i, rect) if writable => {
                self.select_signature_field(i)?;
                self.change_signature_field(ctx, studio_pdf::SignatureFieldEdit::Place(rect))?;
            }
            Search => self.search(ctx)?,
            ScrollHit(d) => self.goto_hit(ctx, d)?,
            Paint(kind, area) => self.paint(ctx, kind, area)?,
            AddText(pos) if writable => {
                self.selected = None;
                self.edit = Some(Edit::start(
                    EditAt::New(pos),
                    "",
                    self.ui.style,
                    studio_pdf::LineGeometry::blank(pos, self.ui.style.size),
                ));
                let edit = self.edit.as_mut().unwrap();
                edit.marks = self.ui.next_marks;
                edit.highlight_rgb = self.ui.highlight_rgb;
                self.status = crate::language::tr(
                    "Scrivi sul foglio. Clic fuori o Invio per finire, Esc per annullare.",
                )
                .into();
                if tool != "text" {
                    self.ui.draw = "";
                }
            }
            Format(style, marks) if writable => {
                let rgb = self.ui.highlight_rgb;
                if self.edit.is_none() {
                    let index = *self
                        .selected
                        .as_ref()
                        .and_then(|s| s.indices().first())
                        .ok_or("Seleziona una riga di testo.")?;
                    self.action(ctx, Pick(index, true))?;
                }
                let edit = self.edit.as_mut().ok_or("Seleziona una riga di testo.")?;
                self.ui.style = style;
                self.ui.next_marks = marks;
                edit.marks = marks;
                edit.highlight_rgb = rgb;
                self.ui.highlight_rgb = rgb;
            }
            Load(path) => self.start_open(ctx, path, None)?,
            Open => open_events::select_pdf(open_events::Picker::Open)?,
            Save | SaveAs | SaveCopy => {
                let mode = match action {
                    SaveAs => saving::Mode::As,
                    SaveCopy => saving::Mode::Copy,
                    _ => saving::Mode::Save,
                };
                self.save_document(i, mode)?;
            }
            Switch(index) => self.refresh(ctx, index, self.docs[index].page)?,
            Close if self.docs.len() > 1 => {
                if !self.allow_close(ctx, false)? {
                    return Ok(());
                }
                let next = if i == 0 { 1 } else { i - 1 };
                self.refresh(ctx, next, self.docs[next].page)?;
                self.ui.pasteboard.close(self.docs[i].id);
                self.docs.remove(i);
                if !self.docs.iter().any(|d| d.history.current() == &data) {
                    self.engine.forget_password(&data);
                }
                self.recovery_changed();
                if next > i {
                    self.active -= 1;
                }
            }
            Close => {
                if !self.allow_close(ctx, false)? {
                    return Ok(());
                }
                self.ui.pasteboard.close(self.docs[0].id);
                self.docs[0] = Document::new("", self.engine.blank()?);
                self.engine.forget_password(&data);
                self.ui.home = true;
                self.ui.empty = true;
                self.ui.menu = false;
                self.ui.search_open = false;
                self.ui.focus_search = false;
                self.ui.zoom_menu = false;
                self.view = None;
                self.reset_page();
            }
            Page(p) => {
                self.refresh(ctx, i, p)?;
                self.start_spread();
            }
            Zoom(z) => {
                self.set_document_zoom(z, None);
            }
            Undo | Redo => {
                let doc = &mut self.docs[i];
                let undo = matches!(action, Undo);
                if doc.history.navigate(undo, &doc.saved) {
                    if let Err(e) = self.refresh(ctx, i, page) {
                        let doc = &mut self.docs[i];
                        doc.history.navigate(!undo, &doc.saved);
                        return Err(e);
                    }
                    self.status = if undo {
                        crate::language::tr("Modifica annullata.")
                    } else {
                        crate::language::tr("Modifica ripetuta.")
                    }
                    .into();
                    self.docs[i].revision = self.docs[i].revision.wrapping_add(1);
                    let id = self.docs[i].id;
                    self.ui.image_editors.retain(|(doc, _, _), _| *doc != id);
                }
            }
            Copy if self.ui.draw == "select" => {
                let value = self
                    .ui
                    .selected_text
                    .as_ref()
                    .filter(|s| s.matches(&data, page))
                    .and_then(|s| s.selected_text())
                    .ok_or("Seleziona prima il testo da copiare.")?;
                ctx.copy_text(value);
                self.status = crate::language::tr("Testo copiato.").into();
            }
            Copy => {
                let sel = self
                    .selected
                    .as_ref()
                    .ok_or("Seleziona prima gli oggetti da copiare.")?;
                self.status = studio_pdf::localized!("Oggetti copiati negli appunti interni: {}. Apri la scheda di destinazione e premi Incolla." => "Copied {} objects to the internal clipboard. Open the destination tab and choose Paste.",sel.count());
                self.clip = self.selected.clone();
            }
            #[cfg(target_os = "macos")]
            Spelling(index, replacement) => {
                self.ui.dialog = None;
                self.modify = true;
                self.action(ctx, Pick(index, true))?;
                let edit = self.edit.as_mut().ok_or("Testo non modificabile.")?;
                edit.new = replacement;
                self.status =
                    crate::language::tr("Controlla la correzione e premi Invio. Esc la scarta.")
                        .into();
            }
            ToggleElement(e) if writable => self.toggle_element(ctx, e)?,
            SelectElements(elements) if writable => self.select_elements(ctx, elements)?,
            Nudge(delta) if writable => self.nudge(ctx, delta)?,
            DropOnPage(drop) if writable => self.drop_on_page(ctx, drop)?,
            MoveTogether(elements, delta) if writable => {
                self.move_together(ctx, elements, delta)?
            }
            GraphicPick(i, double) if writable => self.pick_graphic(ctx, i, double)?,
            GraphicMove(i, to) if writable => {
                self.update_graphic(ctx, i, GraphicEdit::Transform(to))?
            }
            GraphicColor(original, new) if writable => {
                if let Some(panel) = &self.ui.graphic {
                    self.update_graphic(ctx, panel.index, GraphicEdit::Color { original, new })?;
                }
            }
            Pick(index, double) if writable => {
                let view = self.view.as_ref().unwrap();
                let sel = view.pick_item(&self.engine, &data, page, index)?;
                if sel.is_group() {
                    self.status = studio_pdf::localized!("Gruppo di {} oggetti. Usa il menu contestuale per separarli." => "Group of {} objects. Use the context menu to ungroup them.",
                        sel.count()
                    );
                    self.ui.image_edit = None;
                    self.selected = Some(sel);
                    return Ok(());
                }
                if let Some(line) = view.fragment(index) {
                    let mut indices = line.indices.clone();
                    indices.sort_unstable();
                    let selection = match view.prepared.selection(&data, page, &indices) {
                        Some(s) => s,
                        None => self.engine.select_items(&data, page, &indices)?,
                    };
                    let first = line.indices[0];
                    let (style, mut layout) =
                        view.line_details(&self.engine, &data, page, first)?;
                    self.ui.style = style;
                    self.ui.next_marks = layout.marks;
                    if layout.marks[0] {
                        self.ui.highlight_rgb = layout.highlight_rgb;
                    }
                    self.ui.explicit_multi = true;
                    self.ui.image_edit = None;
                    if double {
                        let parts = Edit::parts(line, &view.items, &mut layout)?;
                        let mut edit =
                            Edit::start(EditAt::Existing(first), &line.text, style, layout);
                        edit.fragments = parts;
                        if !edit.marks[0] {
                            edit.highlight_rgb = self.ui.highlight_rgb;
                        }
                        self.edit = Some(edit);
                        self.status =
                            crate::language::tr("Modifica la riga. Invio conferma, Esc annulla.")
                                .into();
                    } else {
                        self.status = crate::language::tr(
                            "Riga selezionata. Doppio clic per modificare il testo.",
                        )
                        .into();
                    }
                    self.selected = Some(selection);
                    return Ok(());
                }
                self.selected = Some(sel);
                match &self.view.as_ref().unwrap().items[index].kind {
                    Kind::Text(t) if double => {
                        let (style, layout) =
                            view.line_details(&self.engine, &data, page, index)?;
                        self.ui.style = style;
                        self.edit = Some(Edit::start(EditAt::Existing(index), t, style, layout));
                        if let Some(editor) = &mut self.edit {
                            if !editor.marks[0] {
                                editor.highlight_rgb = self.ui.highlight_rgb;
                            }
                        }
                        self.status =
                            crate::language::tr("Tab passa al testo successivo, Maiusc+Tab al precedente. Invio conferma, Esc annulla.")
                                .into();
                    }
                    Kind::Text(_) => {
                        let (style, layout) =
                            view.line_details(&self.engine, &data, page, index)?;
                        self.ui.style = style;
                        self.ui.next_marks = layout.marks;
                        if layout.marks[0] {
                            self.ui.highlight_rgb = layout.highlight_rgb;
                        }
                        self.status =
                            crate::language::tr("Doppio clic per scrivere. Per larghezza e altezza, apri Proprietà a destra.")
                                .into();
                    }
                    Kind::Image => {
                        view.request_photo(
                            ctx,
                            &self.docs[self.active],
                            &self.ui.page_cache.reader,
                            index,
                        );
                        self.prepare_image_editor()?;
                        if let Some(editor) = &mut self.ui.image_edit {
                            editor.open = true;
                        }
                        self.status = crate::language::tr("Trascina l’immagine per spostarla. Le maniglie mantengono le proporzioni; le misure sono nel pannello a destra.").into()
                    }
                    _ => {
                        self.status = crate::language::tr(
                            "Oggetto selezionato. Doppio clic per modificare una riga di testo.",
                        )
                        .into()
                    }
                }
            }
            Box(area) if writable => {
                self.selected = None;
                let sel = self.engine.select(&data, page, area)?;
                let sel = self.engine.expand_groups(sel)?;
                // Un riquadro che sfiora la foto conserva la selezione per
                // copiare, ma solo gli oggetti racchiusi si muovono in blocco.
                let v = self.view.as_ref().unwrap();
                self.ui.explicit_multi = sel.count() > 1
                    && sel.indices().iter().all(|&i| {
                        let [l, b, r, t] = v.items[i].bounds;
                        l >= area[0] - 0.5
                            && b >= area[1] - 0.5
                            && r <= area[2] + 0.5
                            && t <= area[3] + 0.5
                    });
                self.status = studio_pdf::localized!("Oggetti selezionati: {}. Copia trasferisce gli oggetti interi." => "{} objects selected. Copy transfers complete objects.",
                    sel.count()
                );
                self.selected = Some(sel);
            }
            RotateSelection(angle) if writable => self.rotate_selection(ctx, angle)?,
            Arrange(how) if writable => {
                let sel = self.selected.as_ref().ok_or("Selezione assente.")?;
                let outcome = self.engine.arrange(&data, sel, how)?;
                self.change(
                    ctx,
                    outcome,
                    crate::language::tr("Oggetti disposti sulla pagina."),
                )?;
            }
            MovePhoto(target, from, to) if writable => {
                // Il pannello laterale cambia l'origine del foglio. Aprirlo solo
                // dopo il rilascio, quando le coordinate PDF sono già definitive.
                self.selected = Some(target);
                self.prepare_image_editor()?;
                self.action(ctx, Transform(from, to))?;
            }
            Transform(from, to) if writable => {
                if from.iter().zip(to).all(|(a, b)| (*a - b).abs() < 0.0001) {
                    return Ok(());
                }
                let sel = self.selected.as_ref().ok_or("Selezione assente.")?;
                let image = sel.count() == 1
                    && matches!(
                        self.view.as_ref().unwrap().items[sel.indices()[0]].kind,
                        Kind::Image
                    );
                let resized = ((to[2] - to[0]) - (from[2] - from[0])).abs() > 0.01
                    || ((to[3] - to[1]) - (from[3] - from[1])).abs() > 0.01;
                let locked = sel.indices().iter().any(|&index| {
                    matches!(self.view.as_ref().unwrap().items[index].kind, Kind::Image)
                        && (self
                            .ui
                            .image_edit
                            .as_ref()
                            .is_some_and(|e| e.object == index && e.locked)
                            || self
                                .ui
                                .image_editors
                                .get(&(self.current().id, page, index))
                                .is_some_and(|e| e.locked))
                });
                if !resized && sel.count() > 1 {
                    return self.move_together(
                        ctx,
                        self.elements(),
                        [to[0] - from[0], to[1] - from[1]],
                    );
                }
                if resized && locked {
                    self.status = crate::language::tr(
                        "Dimensioni bloccate. Sbloccale dal pannello Modifica immagine.",
                    )
                    .into();
                    return Ok(());
                }
                let index = sel.indices()[0];
                let next = self.engine.transform(&data, sel, from, to)?;
                let resized_text = if resized && self.text_size_target().is_some() {
                    Some((
                        self.engine.select_item(&next, page, index)?,
                        self.engine.style_at(&next, page, index)?,
                    ))
                } else {
                    None
                };
                let moved_group = if sel.is_group() {
                    let updated = self
                        .engine
                        .expand_groups(self.engine.select_item(&next, page, index)?)?;
                    if !updated.is_group() || updated.indices() != sel.indices() {
                        return Err(
                            "Il gruppo non è stato conservato. Spostamento annullato.".into()
                        );
                    }
                    Some(updated)
                } else {
                    None
                };
                let locks = self.ui.image_editors.clone();
                let mut editor = if image {
                    self.ui.image_edit.clone()
                } else {
                    None
                };
                let elements = self.elements();
                self.change(ctx, next, crate::language::tr("Selezione trasformata."))?;
                self.note_placement(&elements);
                self.selected = moved_group;
                if let Some((selection, style)) = resized_text {
                    self.selected = Some(selection);
                    self.ui.style = style;
                    self.status = crate::language::tr("Testo ridimensionato.").into();
                }
                self.ui.image_editors = locks;
                if image {
                    let data = self.current().history.current();
                    let view = self.view.as_ref().unwrap();
                    self.selected = Some(match view.prepared.selection(data, page, &[index]) {
                        Some(selection) => selection,
                        None => self.engine.select_item(data, page, index)?,
                    });
                    if let Some(e) = &mut editor {
                        e.sync_bounds(self.view.as_ref().unwrap().items[index].bounds);
                    }
                    self.ui.image_edit = editor;
                }
            }
            PhotoOpen if writable => self.open_photo_editor(ctx)?,
            ImageResize([width, height]) if writable => {
                self.prepare_image_editor()?;
                let sel = self
                    .selected
                    .as_ref()
                    .filter(|s| s.count() == 1)
                    .ok_or("Seleziona un’immagine.")?;
                if !matches!(
                    self.view.as_ref().unwrap().items[sel.indices()[0]].kind,
                    Kind::Image
                ) {
                    return Err("Seleziona un’immagine.".into());
                }
                let from = self.view.as_ref().unwrap().items[sel.indices()[0]].bounds;
                if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
                    return Err("Inserisci misure positive e valide.".into());
                }
                let to = [from[0], from[3] - height, from[0] + width, from[3]];
                self.action(ctx, Transform(from, to))?;
            }
            Replace if writable => {
                let edit = self.edit.as_ref().ok_or("Seleziona un testo.")?;
                if let Some(next) = edit.finish(&self.engine, self.current(), self.ui.style)? {
                    self.install_text(ctx, next, None)?;
                } else {
                    self.edit = None;
                    self.selected = None;
                    self.status.clear();
                }
            }
            Paste if writable => {
                let sel = self.clip.as_ref().ok_or("Appunti interni vuoti.")?;
                let next =
                    self.engine
                        .paste(&data, page, sel, studio_pdf::Offset { x: 12., y: -12. })?;
                self.change(
                    ctx,
                    next,
                    &studio_pdf::localized!("Oggetti incollati: {}. Seleziona l'immagine per spostarla." => "Pasted {} objects. Select the image to move it.",
                        sel.count()
                    ),
                )?;
            }
            _ => return Err("Comando non disponibile in questa modalità.".into()),
        }
        if repeat
            && self.ui.draw.is_empty()
            && self.ui.dialog.is_none()
            && self.view.as_ref().is_some_and(|v| {
                matches!(tool, "select" | "snapshot") || (self.modify && !v.read_only)
            })
        {
            self.ui.draw = tool;
            self.ui.signature = symbol;
            self.ui.points.clear();
            self.drag_start = None;
            if tool == "text" {
                self.status =
                    crate::language::tr("Fai clic per un’altra casella. Esc per uscire.").into();
            }
        }
        if self.ui.draw != "select" {
            self.ui.selected_text = None;
        } else if self.ui.selected_text.is_none() {
            // Dopo pagina, Annulla o Ripeti non può restare una selezione della
            // revisione precedente. Una scansione priva di testo è comunque leggibile.
            let doc = self.current();
            self.ui.selected_text = self
                .engine
                .selectable_text(doc.history.current(), doc.page)
                .ok();
            if self.ui.selected_text.is_none() {
                self.ui.draw = "";
            }
        }
        Ok(())
    }

    fn shortcuts(&self, ctx: &Context) -> Option<Action> {
        use Action::*;
        if self
            .drag_start
            .as_ref()
            .is_some_and(sheet::PagePress::turning)
        {
            return None;
        }
        if self.ui.photo_editor.is_some() || self.ui.settings_open || Popup::is_any_open(ctx) {
            return None;
        }
        let keyboard = ctx.wants_keyboard_input();
        if self.edit.is_none()
            && !self.ui.home
            && !self.ui.empty
            && self.ui.dialog.is_none()
            && !keyboard
            && self
                .view
                .as_ref()
                .is_some_and(|v| !v.read_only && v.fields.iter().any(|f| f.editable))
        {
            if let Some(action) = fill_sign::tab_key(ctx) {
                return Some(action);
            }
        }
        let other_editor = self.edit.is_some()
            && ctx.memory(|m| m.focused().is_some_and(|id| id != live::editor_id()));
        if other_editor {
            return None;
        }
        let overlay = ctx.memory(|m| m.top_modal_layer().is_some());
        if !overlay
            && self.ui.dialog.is_none()
            && self.edit.as_ref().is_some_and(Edit::tab_allowed)
            && ctx.memory(|m| m.focused() == Some(live::editor_id()))
        {
            if let Some(action) = live::navigation::tab_key(ctx) {
                return Some(action);
            }
        }
        let mut exit_full = false;
        let result = ctx.input(|i| {
            if self.ui.dialog.is_some() {
                return None;
            }
            if i.key_pressed(Key::Escape) {
                if !self.editing_busy()
                    && self.ui.draw.is_empty()
                    && self.edit.is_none()
                    && i.viewport().fullscreen.unwrap_or(false)
                {
                    exit_full = true;
                }
                return Some(Clear);
            }
            if self.edit.is_some() {
                if let Some(command) = i.events.iter().find_map(|event| match event {
                    Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command || modifiers.ctrl => match key {
                        Key::S if modifiers.shift => Some(SaveAs),
                        Key::S if modifiers.alt => Some(SaveCopy),
                        Key::S => Some(Save),
                        Key::Plus | Key::Equals => Some(Zoom(self.document_zoom() + 0.125)),
                        Key::Minus => Some(Zoom((self.document_zoom() - 0.125).max(0.125))),
                        Key::Num0 => Some(Zoom(1.)),
                        Key::D => Some(Cmd("character")),
                        _ => None,
                    },
                    _ => None,
                }) {
                    return Some(command);
                }
                // Nel pannello Paragrafo il tasto Invio inserisce una nuova riga.
                return (i.key_pressed(Key::Enter)
                    && !self.edit.as_ref().is_some_and(Edit::is_paragraph))
                .then_some(Replace);
            }
            if keyboard {
                return None;
            }
            if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                return Some(Cmd("delete"));
            }
            if i.key_pressed(Key::F11) {
                return Some(Cmd("full"));
            }
            if !overlay {
                if i.key_pressed(Key::PageDown) {
                    return self.page_step(1);
                }
                if i.key_pressed(Key::PageUp) {
                    return self.page_step(-1);
                }
                if let Some(action) = self.arrow_action(i) {
                    return Some(action);
                }
            }
            // I modificatori possono essere già stati rilasciati a fine fotogramma.
            // egui-winit invia Paste soltanto con testo negli appunti di sistema.
            // Per il gruppo interno usiamo il rilascio di V, una sola volta.
            i.events.iter().find_map(|e| match e {
                Event::Copy => Some(Copy),
                Event::Cut => Some(Cmd("cut")),
                Event::Key {
                    key,
                    pressed,
                    modifiers,
                    repeat: false,
                    ..
                } if modifiers.command || modifiers.ctrl => match (key, pressed) {
                    (Key::G, true) if self.modify && !self.ui.home && !self.ui.empty => {
                        Some(Cmd(if modifiers.shift {
                            "ungroup-objects"
                        } else {
                            "group-objects"
                        }))
                    }
                    (Key::O, true) => Some(Open),
                    #[cfg(target_os = "macos")]
                    (Key::P, true) if !self.ui.empty => Some(Cmd("print")),
                    (Key::F, true) => Some(Cmd("search")),
                    (Key::D, true) => Some(Cmd("character")),
                    (Key::N, true) => Some(Cmd("new")),
                    (Key::X, true) => Some(Cmd("cut")),
                    (Key::Plus | Key::Equals, true) => Some(Zoom(self.document_zoom() + 0.125)),
                    (Key::Minus, true) => Some(Zoom((self.document_zoom() - 0.125).max(0.125))),
                    (Key::Num0, true) => Some(Zoom(1.)),
                    (Key::S, true) if modifiers.shift => Some(SaveAs),
                    (Key::S, true) if modifiers.alt => Some(SaveCopy),
                    (Key::S, true) => Some(Save),
                    (Key::W, true) => Some(Close),
                    (Key::Z, true) if !modifiers.shift => Some(Undo),
                    (Key::Y | Key::Z, true) => Some(Redo),
                    (Key::C, true) => Some(Copy),
                    (Key::A, true) if self.ui.draw == "select" => Some(Cmd("select-all-text")),
                    (Key::V, false)
                        if !cfg!(target_os = "macos") || !self.ui.native_ready_for_shortcuts() =>
                    {
                        Some(Paste)
                    }
                    _ => None,
                },
                _ => None,
            })
        });
        if exit_full {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        result.filter(|action| !self.ui.empty || action.available_on_empty_home())
    }
}
impl Studio {
    /// Tour breve sui soli PDF di esempio. Le preferenze di cattura restano in memoria.
    fn preference_shot(&mut self, ctx: &Context) -> Option<String> {
        use appearance::ThemeMode::{Classic, Glass};
        let step = self.ui.capture_step;
        if env::var_os("STUDIO_TEST_COMPARE").is_some() {
            let (mode, dark, name) = match step {
                0 => (Classic, false, "studio-classico"),
                1 => (Glass, true, "studio-glass"),
                _ => return None,
            };
            if self.ui.capture_wait == 0 {
                self.ui.appearance.set_appearance(mode, dark).unwrap();
                optics::capture_accent(ctx, 0);
                self.action(ctx, Action::Tab(3)).unwrap();
                self.action(ctx, Action::Cmd("fit")).unwrap();
                self.ui.sidebar = true;
            }
            return Some(name.to_string());
        }
        let (mode, dark, accent, theme) = match step {
            0 | 1 | 9..=11 => (Classic, false, 0, "classico-chiaro-ambra"),
            2 | 3 => (Classic, true, 2, "classico-scuro-giada"),
            4..=6 => (Glass, false, 1, "glass-chiaro-blu"),
            7 | 8 => (Glass, true, 0, "glass-scuro-ambra"),
            _ => return None,
        };
        let split = matches!(step, 1 | 3 | 6 | 8);
        let expanded = step == 5;
        let (tab, panel) = match step {
            9 => (1usize, "recupero-automatico"),
            10 => (2, "versioni-precedenti"),
            11 => (3, "aggiornamenti"),
            _ if split => (0, "dividi"),
            _ if expanded => (0, "regolazioni"),
            _ => (0, "impostazioni"),
        };
        if self.ui.capture_wait == 0 {
            Popup::close_all(ctx);
            self.ui.dialog = None;
            self.ui.settings_open = !split;
            self.ui.appearance.set_appearance(mode, dark).unwrap();
            optics::capture_accent(ctx, accent);
            ctx.data_mut(|d| {
                d.insert_temp(Id::new("settings-tab"), tab);
                d.insert_temp(Id::new("settings-glass-expanded"), expanded);
            });
            self.action(ctx, Action::Tab(1)).unwrap();
            if split {
                self.command(ctx, "split").unwrap();
            }
        }
        Some(format!("{panel}-{theme}"))
    }

    fn capture(&mut self, ctx: &Context) {
        let Some(dir) = self.ui.capture.clone() else {
            return;
        };
        let preferences = if self.ui.capture_preferences {
            let Some(name) = self.preference_shot(ctx) else {
                self.ui.dialog = None;
                self.ui.settings_open = false;
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            };
            Some(name)
        } else {
            None
        };
        // Optional isolated optical regression pass on synthetic files only.
        let proof = preferences.is_none()
            && cfg!(debug_assertions)
            && env::var_os("STUDIO_TEST_LENSES").is_some();
        if proof && self.ui.capture_step < 44 {
            self.ui
                .appearance
                .set_mode(appearance::ThemeMode::Glass)
                .unwrap();
            self.action(ctx, Action::Tab(3)).unwrap();
            self.ui.capture_step = 44;
            self.ui.settings_open = true;
        }
        let frame = ctx.input(|i| {
            i.events.iter().find_map(|e| {
                if let Event::Screenshot { image, .. } = e {
                    Some(image.clone())
                } else {
                    None
                }
            })
        });
        if let Some(frame) = frame {
            let name = if let Some(name) = preferences {
                name
            } else if proof {
                format!("lente-{}", self.ui.capture_step - 44)
            } else {
                match self.ui.capture_step {
                    0 => "home".to_owned(),
                    1..=10 => format!("scheda-{:02}", self.ui.capture_step),
                    11 => "testo".to_owned(),
                    12 => "gruppo".to_owned(),
                    13 => "immagine".to_owned(),
                    14 => "testo-live".to_owned(),
                    15 => "testo-confermato".to_owned(),
                    16 => "segni-prima".to_owned(),
                    17 => "segni-dopo".to_owned(),
                    k @ 18..=29 => format!("nuovo-{:02}", k - 17),
                    30 => "caratteri".to_owned(),
                    31 => "zoom-160".to_owned(),
                    32 => "immagine-misure".to_owned(),
                    33 => "immagine-bloccata".to_owned(),
                    k @ 34..=43 => format!("glass-scheda-{:02}", k - 33),
                    44 => "glass-impostazioni".to_owned(),
                    45 => "glass-caratteri".to_owned(),
                    46 => "glass-immagine".to_owned(),
                    47 => "glass-protezione".to_owned(),
                    48 => "glass-commento".to_owned(),
                    49 => "glass-misure".to_owned(),
                    50 => "glass-editor-foto".to_owned(),
                    51 => "glass-editor-foto-zoom".to_owned(),
                    _ => "fine".to_owned(),
                }
            };
            let target = dir.join(format!("{name}.png"));
            if !target.exists() {
                let rgba: Vec<u8> = frame
                    .pixels
                    .iter()
                    .flat_map(|x| x.to_srgba_unmultiplied())
                    .collect();
                ::image::save_buffer(
                    target,
                    &rgba,
                    frame.width() as u32,
                    frame.height() as u32,
                    ::image::ColorType::Rgba8,
                )
                .expect("Salvataggio schermata di test");
            }
            self.ui.capture_step += 1;
            self.ui.capture_wait = 0;
            self.ui.capture_since = None;
            self.ui.capture_requested = false;
            if self.ui.capture_preferences {
                ctx.request_repaint();
                return;
            }
            if proof {
                if !optics::proof(ctx, self.ui.capture_step - 44) {
                    self.ui.settings_open = false;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                ctx.request_repaint();
                return;
            }
            match self.ui.capture_step {
                k @ 1..=10 => self.action(ctx, Action::Tab(k - 1)).unwrap(),
                11 => {
                    self.action(ctx, Action::Tab(3)).unwrap();
                    self.action(ctx, Action::Pick(6, true)).unwrap();
                }
                12 => {
                    self.edit = None;
                    self.action(ctx, Action::Switch(0)).unwrap();
                    self.action(ctx, Action::Box([35., 134., 532., 276.]))
                        .unwrap();
                }
                13 => {
                    let index = self
                        .view
                        .as_ref()
                        .unwrap()
                        .items
                        .iter()
                        .position(|o| matches!(o.kind, Kind::Image))
                        .unwrap();
                    self.action(ctx, Action::Pick(index, false)).unwrap();
                }
                14 => {
                    self.action(ctx, Action::Switch(1)).unwrap();
                    self.action(ctx, Action::Pick(6, true)).unwrap();
                    let edit = self.edit.as_mut().unwrap();
                    edit.new = "Milano · Città di Forlì".into();
                    edit.marks = [true, false, true];
                    self.ui.style = TextStylePdf {
                        face: Typeface::BoldItalic,
                        size: 29.,
                        rgb: [23, 90, 145],
                    };
                }
                15 => {
                    self.action(ctx, Action::Replace).unwrap();
                }
                16 => {
                    self.action(ctx, Action::Undo).unwrap();
                    self.example_marks().unwrap();
                }
                17 => {
                    let before = self.view.as_ref().unwrap().items[6].bounds;
                    let [l, b, r, t] = before;
                    self.action(
                        ctx,
                        Action::Transform(before, [l + 135., b - 117., r + 135., t - 117.]),
                    )
                    .unwrap();
                }
                k @ 18..=29 => {
                    self.edit = None;
                    self.ui.dialog = None;
                    if k == 18 {
                        self.action(ctx, Action::Undo).unwrap();
                    }
                    let commands = [
                        "permissions",
                        "digital",
                        "redsearch",
                        "redapply",
                        "sanitize",
                        "my_signature",
                        "signers",
                        "esignrequest",
                        "inbox",
                        "advanced_convert",
                        "advanced_comment",
                        "measure_settings",
                    ];
                    self.command(ctx, commands[k - 18]).unwrap();
                }
                30 => {
                    self.ui.dialog = None;
                    self.action(ctx, Action::Tab(3)).unwrap();
                    self.action(ctx, Action::Pick(6, true)).unwrap();
                    if let Some(font) = studio_pdf::fonts::installed().iter().find(|font| {
                        font.family == "Arial"
                            && !font.bold
                            && !font.italic
                            && font.unavailable.is_none()
                    }) {
                        self.ui.style.face = Typeface::System(font.id);
                    }
                    self.edit.as_mut().unwrap().new = "Città di Forlì · Caratteri del Mac".into();
                    self.edit.as_mut().unwrap().marks = [false; 3];
                    ctx.data_mut(|d| {
                        d.insert_temp(Id::new("prova-apri-font"), true);
                        d.insert_temp(Id::new("ricerca-font"), "Arial".to_owned());
                    });
                }
                31 => {
                    Popup::close_all(ctx);
                    self.action(ctx, Action::Replace).unwrap();
                    self.action(ctx, Action::Zoom(1.6)).unwrap();
                }
                32 => {
                    self.action(ctx, Action::Zoom(1.)).unwrap();
                    let image =
                        DynamicImage::ImageRgb8(::image::RgbImage::from_fn(640, 360, |x, y| {
                            ::image::Rgb([
                                (x * 210 / 640 + 25) as u8,
                                (y * 160 / 360 + 55) as u8,
                                170,
                            ])
                        }));
                    let info = studio_pdf::image_layout::ImageInfo {
                        pixels: [640, 360],
                        dpi: 144.,
                        dpi_from_file: true,
                    };
                    self.insert_image(ctx, &image, info).unwrap();
                    let editor = self.ui.image_edit.as_mut().unwrap();
                    editor.units = studio_pdf::image_layout::Unit::Centimetres;
                    editor.sync_bounds(editor.original);
                }
                33 => {
                    self.action(ctx, Action::ImageResize([144., 81.])).unwrap();
                    self.ui.image_edit.as_mut().unwrap().locked = true;
                }
                k @ 34..=43 => {
                    optics::capture_accent(ctx, k - 34);
                    if k == 34 {
                        self.action(ctx, Action::Clear).unwrap();
                        self.ui.image_edit = None;
                        self.ui
                            .appearance
                            .set_appearance(
                                appearance::ThemeMode::Glass,
                                env::var_os("STUDIO_TEST_DARK").is_some(),
                            )
                            .unwrap();
                    }
                    self.action(ctx, Action::Tab(k - 34)).unwrap();
                }
                44 => self.ui.settings_open = true,
                45 => {
                    self.ui.settings_open = false;
                    self.action(ctx, Action::Tab(3)).unwrap();
                    self.action(ctx, Action::Pick(6, true)).unwrap();
                    ctx.data_mut(|d| {
                        d.insert_temp(Id::new("prova-apri-font"), true);
                        d.insert_temp(Id::new("ricerca-font"), "Arial".to_owned());
                    });
                }
                46 => {
                    Popup::close_all(ctx);
                    self.action(ctx, Action::Clear).unwrap();
                    let index = self
                        .view
                        .as_ref()
                        .unwrap()
                        .items
                        .iter()
                        .position(|o| matches!(o.kind, Kind::Image))
                        .unwrap();
                    self.action(ctx, Action::Pick(index, false)).unwrap();
                }
                47..=49 => {
                    self.action(ctx, Action::Clear).unwrap();
                    self.ui.image_edit = None;
                    self.ui.dialog = None;
                    let command = ["permissions", "advanced_comment", "measure_settings"]
                        [self.ui.capture_step - 47];
                    self.command(ctx, command).unwrap();
                }
                50 => {
                    self.ui.dialog = None;
                    self.action(ctx, Action::Clear).unwrap();
                    let index = self
                        .view
                        .as_ref()
                        .unwrap()
                        .items
                        .iter()
                        .position(|item| matches!(item.kind, Kind::Image))
                        .unwrap();
                    self.action(ctx, Action::Pick(index, false)).unwrap();
                    self.prepare_image_editor().unwrap();
                    if let Some(editor) = &mut self.ui.image_edit {
                        editor.locked = false;
                    }
                    self.open_photo_editor(ctx).unwrap();
                }
                51 if env::var_os("STUDIO_TEST_PHOTO_ZOOM").is_some() => {
                    self.ui
                        .photo_editor
                        .as_mut()
                        .unwrap()
                        .capture_zoomed_stroke();
                }
                _ => {
                    self.ui.photo_editor = None;
                    self.ui.dialog = None;
                    self.edit = None;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }
        if self.ui.capture_step == 0 && !self.ui.capture_preferences {
            self.ui.home = true;
        }
        if self.ui.capture_step == 50
            && self
                .ui
                .photo_editor
                .as_ref()
                .is_some_and(photo_editor::PhotoEditor::busy)
        {
            ctx.request_repaint();
            return;
        }
        self.ui.capture_wait += 1;
        let now = ctx.input(|i| i.time);
        let since = *self.ui.capture_since.get_or_insert(now);
        let (frames, delay) = if self.ui.capture_preferences {
            (10, 0.3)
        } else {
            (6, 0.2)
        };
        if self.ui.capture_wait >= frames && !self.ui.capture_requested && now - since >= delay {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
            self.ui.capture_requested = true;
        }
        if now - since > 10. {
            self.edit = None;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}
impl eframe::App for Studio {
    fn raw_input_hook(&mut self, _ctx: &Context, input: &mut egui::RawInput) {
        if self.ui.capture_preferences {
            // Nessun clic, hover o trascinamento reale durante le anteprime.
            input
                .events
                .retain(|e| matches!(e, Event::Screenshot { .. }));
            input.hovered_files.clear();
            input.dropped_files.clear();
        }
    }

    fn clear_color(&self, _visuals: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        lens::destroy(gl);
    }
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        let glass = self.ui.appearance.mode() == appearance::ThemeMode::Glass
            && glass::availability().kind != glass::MaterialKind::Opaque;
        #[cfg(target_os = "macos")]
        if let Some(state) = frame.wgpu_render_state() {
            lens::metal::begin(state, glass);
            self.draw(ctx);
            lens::metal::finish(state, ctx.pixels_per_point());
            return;
        }
        if glass {
            lens::prepare(frame.gl().map(Arc::as_ref));
        }
        self.draw(ctx);
    }
}
impl Studio {
    fn show_startup_error(&mut self, message: String) {
        self.status = message.clone();
        self.error = true;
        self.ui.tip = Some(f64::INFINITY);
        self.ui.update_error = Some(message);
    }

    #[cfg(unix)]
    fn receive_instance_requests(&mut self, ctx: &Context) -> Result<()> {
        let Some(owner) = &self.instance else {
            return Ok(());
        };
        owner.bind_context(ctx);
        if owner.take_focus() {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        if self.session.is_none()
            || self.editing_busy()
            || self.opening_busy()
            || self.session_restore_pending()
            || self.edit.is_some()
            || self.ui.dialog.is_some()
            || self.ui.settings_open
            || self.ui.photo_editor.is_some()
            || self.ui.update_close_approved
            || self.pending_placement()
            || self.drag_start.is_some()
        {
            return Ok(());
        }
        let Some(request) = owner.peek()? else {
            return Ok(());
        };
        let result = if let Some(path) = request.path.clone() {
            // Replaying a request after handoff activates the already restored
            // document instead of making a second copy of its unsaved state.
            if let Some(index) = self
                .docs
                .iter()
                .position(|doc| doc.path.as_ref() == Some(&path))
            {
                self.action(ctx, Action::Switch(index))
            } else {
                self.action(ctx, Action::Load(path))
            }
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            Ok(())
        };
        // Success or a user-visible open error handles this request. A request
        // that is still blocked by editing/modals is never removed from disk.
        if let Some(job) = &mut self.opening {
            job.forwarded = Some(request);
        } else {
            self.instance.as_ref().unwrap().acknowledge(&request)?;
        }
        ctx.request_repaint();
        result
    }

    /// AppKit may run a nested event loop during a native dialog. Invalidate the
    /// last clean frame before touching a document or accepting another action.
    fn pause_update_installation(&mut self) {
        #[cfg(target_os = "macos")]
        if self.ui.capture.is_none() && !cfg!(test) && self.ui.updates_ready == Some(true) {
            if let Err(error) = updates::sync(false) {
                self.ui.update_error = Some(error.to_string());
            }
        }
    }

    fn ready_for_update(&mut self) -> bool {
        if self.editing_busy() || self.opening_busy() {
            return false;
        }
        if self.ui.photo_editor.is_some() {
            if matches!(self.update_installation_pending(), Ok(true)) {
                self.ui.update_error = Some(
                    crate::language::tr(
                        "Applica o annulla l’editor foto prima di installare l’aggiornamento.",
                    )
                    .into(),
                );
            }
            return false;
        }
        if self.ui.dialog.is_some() {
            return false;
        }
        if self.ui.capture.is_none() {
            match self.update_installation_pending() {
                Ok(true) => {
                    // Preferences are applied at the control itself. This window
                    // has no draft and must not hide a ready installer forever.
                    let settings = std::mem::take(&mut self.ui.settings_open);
                    return match self.checkpoint_session(false) {
                        Ok(()) => true,
                        Err(error) => {
                            self.ui.settings_open = settings;
                            self.ui.update_error = Some(
                                studio_pdf::localized!("Installazione sospesa: {}" => "Installation paused. {}", crate::language::message(&error)),
                            );
                            false
                        }
                    };
                }
                Ok(false) => {}
                Err(error) => {
                    self.ui.update_error = Some(error.to_string());
                    return false;
                }
            }
        }
        !self.ui.settings_open && !self.docs.iter().any(Document::dirty) && self.edit.is_none()
    }

    fn draw(&mut self, ctx: &Context) {
        let report_active = self.ui.diagnostics.previewing();
        self.ui.diagnostics.tick(ctx);
        self.initialize_session(ctx);
        self.pause_update_installation();
        let mut edit_failed = false;
        if let Err(e) = self
            .collect_photo_move(ctx)
            .and_then(|_| self.poll_geometry(ctx))
            .and_then(|_| self.poll_text(ctx))
            .and_then(|_| self.poll_revision(ctx))
            .and_then(|_| self.poll_write(ctx))
        {
            edit_failed = true;
            self.closing_after_edits = false;
            self.ui.diagnostics.offer(e.as_ref(), ctx.input(|i| i.time));
            self.status = e.to_string();
            self.error = true;
            self.ui.tip = Some(ctx.input(|i| i.time) + 8.);
        }
        if self.closing_after_edits && !self.editing_busy() {
            self.closing_after_edits = false;
            if !ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        let classic = self
            .ui
            .classic_visuals
            .get_or_insert_with(|| ctx.style().visuals.clone())
            .clone();
        let material = glass::availability();
        appearance::display(ctx, material, self.ui.capture.is_none());
        appearance::apply_theme(
            ctx,
            self.ui.appearance.mode(),
            &classic,
            material.kind == glass::MaterialKind::Opaque,
            self.ui.appearance.dark(),
        );
        appearance::begin_frame(ctx);
        #[cfg(target_os = "macos")]
        if self.ui.capture.is_none() && !cfg!(test) && self.ui.updates_ready.is_none() {
            self.ui.updates_ready = Some(match updates::initialize() {
                Ok(()) => true,
                Err(error) => {
                    self.ui.update_error = Some(error.to_string());
                    false
                }
            });
        }
        let opening_at_start = self.opening_busy();
        if let Err(e) = self.finish_open(ctx) {
            self.ui.diagnostics.offer(e.as_ref(), ctx.input(|i| i.time));
            self.status = e.to_string();
            self.error = true;
            self.ui.tip = Some(ctx.input(|i| i.time) + 8.);
        }
        let mut close_for_update = false;
        let mut close_normally = false;
        if self.ui.capture.is_none()
            && self.ui.photo_editor.is_some()
            && ctx.input(|i| i.viewport().close_requested())
        {
            self.status = crate::language::tr(
                "Applica o annulla l’editor foto prima di chiudere o aggiornare l’app.",
            )
            .into();
            self.ui.update_error = Some(self.status.clone());
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        let requested = ctx.input(|i| i.viewport().close_requested());
        if requested && edit_failed {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        self.delay_close(ctx, requested && !edit_failed);
        if self.ui.capture.is_none()
            && !edit_failed
            && !self.editing_busy()
            && self.ui.photo_editor.is_none()
            && ctx.input(|i| i.viewport().close_requested())
        {
            if self.ui.update_close_approved {
                return;
            }
            let updating = match self.update_installation_pending() {
                Ok(pending) => pending,
                Err(error) => {
                    self.ui.update_error = Some(error.to_string());
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    return;
                }
            };
            if updating && self.opening_busy() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                return;
            }
            if updating {
                // This RawInput can also contain the last typed characters.
                // Defer the checkpoint until TextEdit and actions consumed it.
                close_for_update = true;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            } else {
                // As with updates, process the last text and canvas input
                // before asking whether to save. Cancel leaves all tabs intact.
                close_normally = true;
            }
        }
        if self.current().locked
            && !self.ui.empty
            && self.ui.dialog.is_none()
            && self.ui.session_unlock_prompted != Some(self.current().id)
        {
            self.request_session_unlock();
        }
        if self.view.is_none() && !self.ui.empty && !self.error && !self.current().locked {
            match View::load(ctx, &self.engine, self.current()) {
                Ok(view) => self.view = Some(view),
                Err(e) => {
                    self.error = true;
                    self.ui.diagnostics.offer(e.as_ref(), ctx.input(|i| i.time));
                    self.status = e.to_string();
                    self.ui.tip = Some(f64::INFINITY);
                }
            }
        }
        self.capture(ctx);
        #[cfg(target_os = "macos")]
        let native_action = if self.ui.capture_preferences || report_active {
            None
        } else {
            self.native_frame(ctx)
        };
        #[cfg(not(target_os = "macos"))]
        let native_action = None;
        let mut action = native_action.or_else(|| {
            if self.ui.settings_open || report_active || self.opening_busy() {
                None
            } else {
                self.shortcuts(ctx)
            }
        });
        #[cfg(target_os = "macos")]
        if !self.ui.capture_preferences
            && !report_active
            && !self.opening_busy()
            && !self.editing_busy()
        {
            self.receive_acquisitions(ctx, action.is_none() && self.ui.photo_editor.is_none());
        }
        open_events::enqueue_paths(ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect::<Vec<_>>()
        }));
        self.receive_open_requests(
            ctx,
            !report_active
                && !self.editing_busy()
                && !opening_at_start
                && !close_for_update
                && !close_normally
                && !self.ui.diagnostics.previewing()
                && !self.ui.capture_preferences
                && action.is_none()
                && !self.ui.settings_open
                && self.ui.photo_editor.is_none(),
        );
        self.header(ctx, &mut action);
        if self.ui.photo_editor.is_none() && !self.opening_busy() {
            self.gesture_zoom(ctx);
        }
        if cfg!(target_os = "windows")
            && !ctx.input(|i| {
                i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
            })
        {
            let r = ctx.content_rect();
            if let Some(pos) = ctx.pointer_hover_pos() {
                let x = if pos.x <= 3. {
                    -1
                } else if pos.x > r.max.x - 4. {
                    1
                } else {
                    0
                };
                let y = if pos.y <= 3. {
                    -1
                } else if pos.y > r.max.y - 4. {
                    1
                } else {
                    0
                };
                use egui::viewport::ResizeDirection as Dir;
                let resize = match (x, y) {
                    (-1, -1) => Some((Dir::NorthWest, CursorIcon::ResizeNwSe)),
                    (1, -1) => Some((Dir::NorthEast, CursorIcon::ResizeNeSw)),
                    (1, 1) => Some((Dir::SouthEast, CursorIcon::ResizeNwSe)),
                    (-1, 1) => Some((Dir::SouthWest, CursorIcon::ResizeNeSw)),
                    (-1, 0) => Some((Dir::West, CursorIcon::ResizeHorizontal)),
                    (1, 0) => Some((Dir::East, CursorIcon::ResizeHorizontal)),
                    (0, -1) => Some((Dir::North, CursorIcon::ResizeVertical)),
                    (0, 1) => Some((Dir::South, CursorIcon::ResizeVertical)),
                    _ => None,
                };
                if let Some((dir, cursor)) = resize {
                    ctx.set_cursor_icon(cursor);
                    if ctx.input(|i| i.pointer.primary_pressed()) {
                        ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
                    }
                }
            }
        }
        if !self.ui.home && !self.ui.empty {
            if self.selected.is_some() || self.edit.is_some() || !self.modify {
                self.ui.mix.clear();
                self.ui.graphic = None;
            }
            if let Err(e) = self.prepare_image_editor() {
                self.status = e.to_string();
            }
            self.panels(ctx, &mut action);
            self.image_panel(ctx, &mut action);
            if let Some(editor) = &self.ui.image_edit {
                self.ui.image_editors.insert(
                    (self.current().id, self.current().page, editor.object),
                    editor.clone(),
                );
            }
            if self.ui.continuous.flow.is_some()
                && (self.ui.facing || self.ui.compare || self.ui.angle != 0)
            {
                self.ui.continuous = Default::default();
            }
            self.partner(ctx);
        }
        CentralPanel::default()
            .frame(Frame::new().fill(appearance::palette(ctx).canvas))
            .show(ctx, |ui| {
                if self.ui.home {
                    ScrollArea::vertical()
                        .id_salt("home")
                        .show(ui, |ui| self.home_ui(ui, &mut action));
                } else if !self.ui.empty && self.current().locked {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.);
                        ui.heading(crate::language::tr("Documento protetto della sessione"));
                        ui.label(crate::language::tr("Il PDF cifrato è conservato. Inserisci nuovamente la password per aprirlo."));
                        if ui.button(crate::language::tr("Sblocca documento…")).clicked() { self.request_session_unlock(); }
                    });
                } else if !self.ui.empty {
                    // Cambiando pagina può chiudersi l’ispettore di destra.
                    // Concludi il gesto nelle coordinate in cui è iniziato.
                    let mut bounds = ui.available_rect_before_wrap();
                    if let Some(width) = self.ui.pressed_viewport_width.take() {
                        if ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
                            bounds.set_width(width.min(bounds.width()));
                            if ui.input(|i| i.pointer.any_down()) {
                                self.ui.pressed_viewport_width = Some(width);
                            } else {
                                ui.ctx().request_repaint();
                            }
                        }
                    }
                    let mut canvas = ui.new_child(UiBuilder::new().id_salt("area-pagine").max_rect(bounds));
                    let ui = &mut canvas;
                    let area = ScrollArea::both()
                        .scroll_source(
                            egui::scroll_area::ScrollSource::SCROLL_BAR
                                | egui::scroll_area::ScrollSource::MOUSE_WHEEL,
                        )
                        .auto_shrink([false, false]);
                    let layout = self.continuous_layout(ui);
                    let area = if let Some(layout) = &layout {
                        layout.scroll_area(area, self.current().id)
                    } else {
                        self.page_scroll_area(ui, area)
                    };
                    let scroll = area.show_viewport(ui, |ui, viewport| {
                            if let Some(layout) = &layout {
                                self.continuous_ui(ui, layout, viewport, &mut action);
                            } else {
                                self.page_ui(ui, &mut action);
                            }
                            viewport.min.to_vec2()
                        });
                    self.ui.canvas_viewport = Some(scroll.inner_rect);
                    self.spread_scroll(ui, &scroll, &mut action);

                }
            });
        let style_before = self.ui.style;
        let marks_before = self.edit.as_ref().map(|e| (e.marks, e.highlight_rgb));
        self.overlays(ctx, &mut action);
        self.settings_ui(ctx, &mut action);
        self.photo_editor_ui(ctx, &mut action);
        if report_active || self.ui.diagnostics.previewing() {
            action = None;
            self.ui.diagnostics.dialog(ctx);
        }
        if !cfg!(test) {
            let enabled = self.ui.appearance.mode() == appearance::ThemeMode::Glass;
            if let Err(error) = glass::sync(ctx, enabled, &appearance::regions(ctx)) {
                self.ui.update_error = Some(error.to_string());
            }
        }
        #[cfg(target_os = "macos")]
        if self.ui.photo_editor.is_none() && !self.opening_busy() {
            self.native_text_context(ctx);
        }
        if self.edit.is_some()
            && (self.ui.style != style_before
                || self.edit.as_ref().map(|e| (e.marks, e.highlight_rgb)) != marks_before)
        {
            ctx.request_repaint();
        }
        if self.opening_busy() {
            action = None;
            self.opening_ui(ctx);
        }
        if let Some(cmd) = action {
            self.status.clear();
            self.ui.diagnostics.discard();
            if let Err(e) = self.action(ctx, cmd) {
                self.ui.diagnostics.offer(e.as_ref(), ctx.input(|i| i.time));
                self.status = e.to_string();
                self.error = true;
            }
            self.ui.tip = Some(ctx.input(|i| i.time) + if self.error { 7. } else { 3. });
            ctx.request_repaint();
        }
        #[cfg(target_os = "macos")]
        sharing::sync(self);
        // A release and a window-close request can share a frame.
        if self.delay_close(ctx, close_normally || close_for_update) {
            close_normally = false;
            close_for_update = false;
        }
        if close_normally {
            match self.finish_normal_close(ctx) {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => {
                    #[cfg(unix)]
                    if let Some(owner) = &self.instance {
                        let _ = owner.cancel_closing();
                    }
                    self.show_startup_error(studio_pdf::localized!("Chiusura sospesa. {}" => "Closing paused. {}", crate::language::message(&error)));
                }
            }
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        if close_for_update {
            let result = self.checkpoint_session(true).and_then(|()| {
                #[cfg(unix)]
                if let Some(owner) = &self.instance {
                    owner.mark_closing(true)?;
                }
                #[cfg(target_os = "macos")]
                if !cfg!(test) {
                    updates::prepare_to_quit()?;
                }
                Ok(())
            });
            match result {
                Ok(()) => {
                    // The armed update manifest now owns the freshest snapshot.
                    if let Err(error) = self.clear_recovery() {
                        if let Some(store) = &mut self.session {
                            let _ = store.disarm();
                        }
                        #[cfg(unix)]
                        if let Some(owner) = &self.instance {
                            let _ = owner.cancel_closing();
                        }
                        self.show_startup_error(studio_pdf::localized!("Riavvio sospeso. {}" => "Restart paused. {}", crate::language::message(&error)));
                        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                        return;
                    }
                    self.ui.update_close_approved = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                Err(error) => {
                    #[cfg(unix)]
                    if let Some(owner) = &self.instance {
                        let _ = owner.cancel_closing();
                    }
                    if let Some(store) = &mut self.session {
                        let _ = store.disarm();
                    }
                    self.show_startup_error(studio_pdf::localized!("Aggiornamento sospeso; documenti e bozza restano aperti: {}" => "Update paused. Your documents and draft remain open. {}", crate::language::message(&error)
                    ));
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
            }
        }
        if let Err(error) = self.complete_session_restore(ctx) {
            self.show_startup_error(studio_pdf::localized!("Ripristino non ancora confermato: {}" => "Restore not yet confirmed. {}", crate::language::message(&error)));
            return;
        }
        #[cfg(unix)]
        if !opening_at_start {
            if let Err(error) = self.receive_instance_requests(ctx) {
                self.show_startup_error(studio_pdf::localized!("Apertura nell’istanza esistente: {}" => "Opening in the running app. {}", crate::language::message(&error)));
            }
        }
        self.autorecover(ctx);
        // Only publish readiness after ALL keyboard, canvas, dialog and command
        // mutations in this frame. On-Quit installation has a separate explicit
        // approval above and is never driven by this periodic gate.
        #[cfg(target_os = "macos")]
        if self.ui.capture.is_none() && !cfg!(test) && self.ui.updates_ready == Some(true) {
            let ready = self.ready_for_update();
            if let Err(error) = updates::sync(ready) {
                self.ui.update_error = Some(error.to_string());
            }
        }
    }
}
