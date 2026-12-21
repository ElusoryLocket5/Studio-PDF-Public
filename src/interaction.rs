//! Prova degli eventi di egui sullo stesso codice usato dalla finestra, senza dati personali.
use super::*;

/// I controlli cambiano posizione con la famiglia di caratteri e la scala di sistema.
pub(super) fn record(ui: &Ui, label: &str, rect: Rect) {
    appearance::record_layout(ui.ctx(), label, rect);
    ui.ctx()
        .data_mut(|data| data.insert_temp(Id::new(("comando-testo", label)), rect.center()));
}

struct Pilot {
    ctx: Context,
    studio: Studio,
    time: f64,
}
impl Pilot {
    fn frame(&mut self, events: Vec<Event>) {
        self.frame_with_modifiers(events, Modifiers::NONE);
    }
    fn frame_with_modifiers(&mut self, events: Vec<Event>, modifiers: Modifiers) {
        self.time += 0.035;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
            time: Some(self.time),
            events,
            modifiers,
            ..Default::default()
        };
        let _ = self.ctx.run(input, |ctx| self.studio.draw(ctx));
    }
    fn button(&mut self, point: Pos2, pressed: bool) {
        self.button_with_modifiers(point, pressed, Modifiers::NONE);
    }
    fn button_with_modifiers(&mut self, point: Pos2, pressed: bool, modifiers: Modifiers) {
        self.frame_with_modifiers(
            vec![
                Event::PointerMoved(point),
                Event::PointerButton {
                    pos: point,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ],
            modifiers,
        );
    }
    fn click(&mut self, x: f32, y: f32) {
        self.button(pos2(x, y), true);
        self.button(pos2(x, y), false);
        self.frame(vec![]);
    }
    fn drag(&mut self, a: Pos2, b: Pos2) {
        self.drag_with_modifiers(a, b, Modifiers::NONE);
    }
    fn drag_with_modifiers(&mut self, a: Pos2, b: Pos2, modifiers: Modifiers) {
        self.button(a, true);
        self.frame_with_modifiers(vec![Event::PointerMoved(a.lerp(b, 0.5))], modifiers);
        self.frame_with_modifiers(vec![Event::PointerMoved(b)], modifiers);
        self.button_with_modifiers(b, false, modifiers);
        self.frame(vec![]);
    }
    fn shortcut(&mut self, key: Key, mods: Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: mods,
            }]);
        }
        self.frame(vec![]);
    }
    fn tool(&mut self, label: &str) {
        let xy = self
            .ctx
            .data(|data| data.get_temp::<Pos2>(Id::new(("comando-testo", label))))
            .expect("Pulsante di testo assente");
        self.click(xy.x, xy.y);
    }
    fn ok(&self) {
        assert!(!self.studio.error, "{}", self.studio.status);
    }
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn home_senza_pdf_blocca_editor_fino_ad_apertura_o_creazione() -> Result<()> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, false, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    let category = |t: &Pilot| {
        appearance::layout(&t.ctx)
            .into_iter()
            .find(|(name, _)| name == "Pagina")
            .expect("Scheda Pagina assente")
            .1
            .center()
    };
    let initial_tab = t.studio.ui.tab;
    let zoom = t.studio.zoom;
    let p = category(&t);
    t.click(p.x, p.y);
    assert!(t.studio.ui.home && t.studio.ui.empty);
    assert_eq!(t.studio.ui.tab, initial_tab);
    for key in [Key::F, Key::D, Key::Plus, Key::S] {
        t.shortcut(key, Modifiers::COMMAND);
    }
    for action in [
        Action::Tab(4),
        Action::Cmd("search"),
        Action::Cmd("properties"),
        Action::AddText([10., 10.]),
        Action::Home,
    ] {
        t.studio.action(&t.ctx, action)?;
        assert!(t.studio.ui.home && t.studio.ui.empty);
    }
    t.ok();
    assert_eq!(t.studio.ui.tab, initial_tab);
    assert_eq!(t.studio.zoom, zoom);
    assert!(!t.studio.ui.search_open && t.studio.ui.dialog.is_none());
    assert!(t.studio.view.is_none() && t.studio.edit.is_none());
    t.shortcut(Key::N, Modifiers::COMMAND);
    t.ok();
    assert!(!t.studio.ui.empty && !t.studio.ui.home);
    t.studio.action(&t.ctx, Action::Home)?;
    t.frame(vec![]);
    let p = category(&t);
    t.click(p.x, p.y);
    assert!(!t.studio.ui.home && t.studio.ui.tab == 4);
    t.studio.action(&t.ctx, Action::Cmd("search"))?;
    t.studio.action(&t.ctx, Action::Close)?;
    t.frame(vec![]);
    assert!(t.studio.ui.empty && t.studio.ui.home && !t.studio.ui.search_open);
    assert!(t.studio.view.is_none());
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("output/pdf/A-origine.pdf");
    // Il Finder può aprire il file nello stesso frame di una scorciatoia disabilitata.
    open_events::enqueue_paths([file]);
    t.frame(vec![Event::Key {
        key: Key::F,
        physical_key: Some(Key::F),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    assert!(t.studio.opening.is_some());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while t.studio.opening.is_some() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
        t.frame(vec![]);
    }
    t.ok();
    assert!(!t.studio.ui.empty && !t.studio.ui.home);
    assert_eq!(t.studio.docs.len(), 1);
    assert!(t.studio.view.is_some());
    Ok(())
}

fn image_test_pilot() -> Result<Pilot> {
    let ctx = Context::default();
    let engine = Engine::load(&library()?)?;
    let blank = engine.blank()?;
    let mut studio = Studio::new(engine, false, None);
    studio.open_doc(&ctx, "Immagine sintetica", blank)?;
    studio.action(&ctx, Action::Zoom(0.6))?;
    let mut pilot = Pilot {
        ctx,
        studio,
        time: 1.,
    };
    pilot.frame(vec![]);
    pilot.frame(vec![]);
    Ok(pilot)
}

fn image_test_picture() -> DynamicImage {
    DynamicImage::ImageRgb8(::image::RgbImage::from_fn(160, 80, |x, y| {
        ::image::Rgb([
            (x % 251) as u8,
            ((y * 3) % 251) as u8,
            ((x + y) % 251) as u8,
        ])
    }))
}

fn selected_image_bounds(t: &Pilot) -> [f32; 4] {
    let selection = t
        .studio
        .selected
        .as_ref()
        .expect("Immagine non selezionata");
    assert_eq!(selection.count(), 1);
    let item = &t.studio.view.as_ref().unwrap().items[selection.indices()[0]];
    assert!(matches!(item.kind, Kind::Image));
    item.bounds
}

fn selected_image_screen(t: &Pilot) -> Rect {
    let rect = t.studio.ui.sheet_rect.unwrap();
    let scale = rect.width() / t.studio.view.as_ref().unwrap().points.x;
    Canvas {
        origin: Vec2::ZERO,
        rotation: 0,
        rect,
        scale,
    }
    .screen(selected_image_bounds(t))
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pannello_immagine_converte_cm_e_pixel_senza_ricampionare_con_un_annulla_per_applica(
) -> Result<()> {
    use studio_pdf::image_layout::{ImageInfo, Unit};
    let mut t = image_test_pilot()?;
    let blank = t.studio.current().history.current().clone();
    let image = image_test_picture();
    let pixels = image.to_rgb8();
    t.studio
        .insert_image(&t.ctx, &image, ImageInfo::from_image(&image))?;
    t.frame(vec![]);
    t.frame(vec![]);
    t.ok();
    let [l, b, r, top] = selected_image_bounds(&t);
    assert!(((r - l) - 160.).abs() < 0.01);
    assert!(((top - b) - 80.).abs() < 0.01);
    assert_eq!(
        t.studio
            .engine
            .images(t.studio.current().history.current(), 0)?[0]
            .to_rgb8(),
        pixels
    );
    let state = t.studio.ui.image_edit.as_ref().unwrap();
    assert_eq!(state.pixels, [160, 80]);
    assert!(state.open && state.proportions && !state.locked);
    let inserted = t.studio.current().history.current().clone();
    let object = t.studio.selected.as_ref().unwrap().indices()[0];

    t.tool("Unità immagine");
    t.tool("Centimetri (cm)");
    assert_eq!(
        t.studio.ui.image_edit.as_ref().unwrap().units,
        Unit::Centimetres
    );
    assert!(Arc::ptr_eq(&inserted, t.studio.current().history.current()));
    t.tool("Larghezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("5,08".into())]);
    t.frame(vec![]);
    let draft = t
        .studio
        .ui
        .image_edit
        .as_ref()
        .unwrap()
        .draft_points()
        .unwrap();
    assert!((draft[0] - 144.).abs() < 0.01);
    assert!((draft[1] - 72.).abs() < 0.01);
    assert!(Arc::ptr_eq(&inserted, t.studio.current().history.current()));
    t.tool("Applica immagine");
    t.ok();
    let [l, b, r, top] = selected_image_bounds(&t);
    assert!(((r - l) - 144.).abs() < 0.01);
    assert!(((top - b) - 72.).abs() < 0.01);
    assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[object]);
    assert_eq!(
        t.studio.ui.image_edit.as_ref().unwrap().units,
        Unit::Centimetres
    );
    let centimetres = t.studio.current().history.current().clone();

    t.tool("Unità immagine");
    t.tool("Pixel (px)");
    assert_eq!(t.studio.ui.image_edit.as_ref().unwrap().units, Unit::Pixels);
    assert!(Arc::ptr_eq(
        &centimetres,
        t.studio.current().history.current()
    ));
    t.tool("Altezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("40".into())]);
    t.frame(vec![]);
    t.tool("Applica immagine");
    t.ok();
    let [l, b, r, top] = selected_image_bounds(&t);
    assert!(((r - l) - 80.).abs() < 0.01);
    assert!(((top - b) - 40.).abs() < 0.01);
    assert_eq!(
        t.studio
            .engine
            .images(t.studio.current().history.current(), 0)?[0]
            .to_rgb8(),
        pixels
    );

    let before_invalid_size = t.studio.current().history.current().clone();
    assert!(t
        .studio
        .action(&t.ctx, Action::ImageResize([100_001., 40.]))
        .is_err());
    assert!(Arc::ptr_eq(
        &before_invalid_size,
        t.studio.current().history.current()
    ));
    assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[object]);

    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(
        &centimetres,
        t.studio.current().history.current()
    ));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&inserted, t.studio.current().history.current()));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&blank, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());
    assert!(t
        .studio
        .engine
        .images(t.studio.current().history.current(), 0)?
        .is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn maniglie_immagine_conservano_proporzioni_e_blocco_dimensioni_consente_solo_spostamento(
) -> Result<()> {
    use studio_pdf::image_layout::ImageInfo;
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    let pixels = image.to_rgb8();
    t.studio
        .insert_image(&t.ctx, &image, ImageInfo::from_image(&image))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let start = selected_image_bounds(&t);
    let corner = selected_image_screen(&t).expand(3.).right_bottom();
    t.drag(corner, corner + vec2(65., 13.));
    t.ok();
    let after_corner = selected_image_bounds(&t);
    assert!((after_corner[2] - after_corner[0]) > (start[2] - start[0]) + 1.);
    assert!(
        ((after_corner[2] - after_corner[0]) / (after_corner[3] - after_corner[1]) - 2.).abs()
            < 0.001
    );
    assert!(t.studio.ui.image_edit.as_ref().unwrap().open);

    let edge = selected_image_screen(&t).expand(3.).right_center();
    t.drag(edge, edge + vec2(36., 24.));
    t.ok();
    let after_edge = selected_image_bounds(&t);
    assert!((after_edge[2] - after_edge[0]) > (after_corner[2] - after_corner[0]) + 1.);
    assert!(((after_edge[2] - after_edge[0]) / (after_edge[3] - after_edge[1]) - 2.).abs() < 0.001);
    assert!((after_edge[0] - after_corner[0]).abs() < 0.01);
    assert!(((after_edge[1] + after_edge[3]) - (after_corner[1] + after_corner[3])).abs() < 0.01);

    // Oltrepassare l'angolo opposto non deve capovolgere l'immagine o avviare
    // un riquadro di selezione al posto del ridimensionamento.
    let before_crossing = t.studio.current().history.current().clone();
    let previous_status = t.studio.status.clone();
    let screen = selected_image_screen(&t);
    t.drag(
        screen.expand(3.).right_bottom(),
        screen.left_top() - vec2(20., 20.),
    );
    t.ok();
    assert!(Arc::ptr_eq(
        &before_crossing,
        t.studio.current().history.current()
    ));
    assert_eq!(selected_image_bounds(&t), after_edge);
    assert_eq!(t.studio.status, previous_status);

    let before_lock = t.studio.current().history.current().clone();
    t.tool("Blocca dimensioni");
    assert!(t.studio.ui.image_edit.as_ref().unwrap().locked);
    assert!(Arc::ptr_eq(
        &before_lock,
        t.studio.current().history.current()
    ));
    let edge = selected_image_screen(&t).expand(3.).right_center();
    t.drag(edge, edge + vec2(46., 0.));
    t.ok();
    assert!(
        Arc::ptr_eq(&before_lock, t.studio.current().history.current()),
        "Una maniglia bloccata non deve creare revisioni"
    );
    assert_eq!(selected_image_bounds(&t), after_edge);
    t.studio.action(&t.ctx, Action::ImageResize([60., 30.]))?;
    assert!(Arc::ptr_eq(
        &before_lock,
        t.studio.current().history.current()
    ));

    let center = selected_image_screen(&t).center();
    t.drag(center, center + vec2(32., -14.));
    t.ok();
    let moved = selected_image_bounds(&t);
    assert!((moved[0] - after_edge[0]) > 1.);
    assert!((moved[1] - after_edge[1]) > 1.);
    assert!(((moved[2] - moved[0]) - (after_edge[2] - after_edge[0])).abs() < 0.01);
    assert!(((moved[3] - moved[1]) - (after_edge[3] - after_edge[1])).abs() < 0.01);
    assert!(t.studio.ui.image_edit.as_ref().unwrap().locked);
    assert_eq!(
        t.studio
            .engine
            .images(t.studio.current().history.current(), 0)?[0]
            .to_rgb8(),
        pixels
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(
        &before_lock,
        t.studio.current().history.current()
    ));

    // Mantiene l'angolo superiore sinistro anche se la foto esce dal foglio.
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.frame(vec![]);
    let from = selected_image_bounds(&t);
    let (width, height) = (from[2] - from[0], from[3] - from[1]);
    let page = t.studio.view.as_ref().unwrap().points;
    t.studio.action(
        &t.ctx,
        Action::Transform(from, [page.x - width - 1., 2., page.x - 1., 2. + height]),
    )?;
    t.studio
        .action(&t.ctx, Action::ImageResize([width * 1.35, height * 1.35]))?;
    let [l, b, r, top] = selected_image_bounds(&t);
    assert!(r > page.x && b < 0.);
    assert!((l - (page.x - width - 1.)).abs() < 0.01);
    assert!((top - (2. + height)).abs() < 0.01);
    assert!(((r - l) - width * 1.35).abs() < 0.01);
    assert!(((top - b) - height * 1.35).abs() < 0.01);
    assert!(((r - l) / (top - b) - 2.).abs() < 0.001);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascinamento_immagine_completo_in_un_fotogramma_non_perde_il_rilascio() -> Result<()> {
    coalesced_image_drag(false)
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascinamento_immagine_con_movimento_e_rilascio_coalescenti_non_perde_il_rilascio() -> Result<()>
{
    coalesced_image_drag(true)
}

fn coalesced_image_drag(separate_press_frame: bool) -> Result<()> {
    use studio_pdf::image_layout::ImageInfo;
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    t.studio
        .insert_image(&t.ctx, &image, ImageInfo::from_image(&image))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let inserted = t.studio.current().history.current().clone();
    let old = selected_image_bounds(&t);
    let corner = selected_image_screen(&t).expand(3.).right_bottom();
    let end = corner + vec2(48., 12.);
    let press = Event::PointerButton {
        pos: corner,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    };
    let release = Event::PointerButton {
        pos: end,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    };
    if separate_press_frame {
        t.frame(vec![Event::PointerMoved(corner), press]);
        // Native input can already contain a subsequent hover position after
        // mouse-up. The release location remains the resize destination.
        t.frame(vec![
            Event::PointerMoved(end),
            release,
            Event::PointerMoved(corner),
        ]);
    } else {
        t.frame(vec![
            Event::PointerMoved(corner),
            press,
            Event::PointerMoved(end),
            release,
        ]);
    }
    t.ok();
    let resized = selected_image_bounds(&t);
    assert!(
        resized[2] - resized[0] > old[2] - old[0] + 1.,
        "La sequenza rapida press/move/release deve applicare il ridimensionamento al rilascio, senza attendere un altro clic"
    );
    assert!(((resized[2] - resized[0]) / (resized[3] - resized[1]) - 2.).abs() < 0.001);
    let committed = t.studio.current().history.current().clone();
    assert!(!Arc::ptr_eq(&inserted, &committed));
    t.frame(vec![]);
    assert!(Arc::ptr_eq(
        &committed,
        t.studio.current().history.current()
    ));
    let center = selected_image_screen(&t).center();
    t.click(center.x, center.y);
    t.ok();
    assert!(
        Arc::ptr_eq(&committed, t.studio.current().history.current()),
        "Un clic successivo non deve applicare un ridimensionamento rimasto in sospeso"
    );
    assert_eq!(
        t.studio
            .engine
            .images(t.studio.current().history.current(), 0)?[0]
            .to_rgb8(),
        image.to_rgb8()
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&inserted, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascinamento_rapido_non_usa_pressioni_di_pannelli_menu_o_gesti_annullati() -> Result<()> {
    use studio_pdf::image_layout::ImageInfo;
    for case in [
        "campo",
        "fuori",
        "secondario",
        "ctrl",
        "annullato",
        "pagina",
        "bloccata",
        "clic",
    ] {
        if case == "ctrl" && !cfg!(target_os = "macos") {
            continue;
        }
        let mut t = image_test_pilot()?;
        let image = image_test_picture();
        t.studio
            .insert_image(&t.ctx, &image, ImageInfo::from_image(&image))?;
        t.frame(vec![]);
        t.frame(vec![]);
        if case == "bloccata" {
            t.tool("Blocca dimensioni");
        }
        let unchanged = t.studio.current().history.current().clone();
        let screen = selected_image_screen(&t);
        let corner = screen.expand(3.).right_bottom();
        let start = match case {
            "campo" => t
                .ctx
                .data(|data| {
                    data.get_temp::<Pos2>(Id::new(("comando-testo", "Larghezza immagine")))
                })
                .unwrap(),
            "fuori" => pos2(
                t.studio.ui.sheet_rect.unwrap().left() - 15.,
                screen.center().y,
            ),
            _ => corner,
        };
        let end = if case == "clic" {
            start
        } else {
            corner + vec2(48., 12.)
        };
        let button = if case == "secondario" {
            PointerButton::Secondary
        } else {
            PointerButton::Primary
        };
        let modifiers = Modifiers {
            ctrl: case == "ctrl",
            ..Modifiers::NONE
        };
        let press = Event::PointerButton {
            pos: start,
            button,
            pressed: true,
            modifiers,
        };
        let release = Event::PointerButton {
            pos: end,
            button,
            pressed: false,
            modifiers,
        };
        if matches!(case, "annullato" | "pagina") {
            t.frame(vec![Event::PointerMoved(start), press]);
            if case == "annullato" {
                t.frame(vec![Event::PointerGone]);
            } else {
                t.studio.action(&t.ctx, Action::Page(0))?;
            }
            t.frame(vec![Event::PointerMoved(end), release]);
        } else {
            t.frame(vec![
                Event::PointerMoved(start),
                press,
                Event::PointerMoved(end),
                release,
            ]);
        }
        t.ok();
        assert!(
            Arc::ptr_eq(&unchanged, t.studio.current().history.current()),
            "Input {case} non deve ridimensionare il PDF"
        );
        assert!(
            t.studio.drag_start.is_none(),
            "Input {case} non deve lasciare una pressione pendente"
        );
        t.frame(vec![]);
        t.click(screen.center().x, screen.center().y);
        t.ok();
        assert!(
            Arc::ptr_eq(&unchanged, t.studio.current().history.current()),
            "Input {case} non deve applicarsi al clic successivo"
        );
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn misure_immagine_a_300_ppi_restano_stabili_cambiando_selezione_e_pagina() -> Result<()> {
    use studio_pdf::image_layout::{ImageInfo, Unit};
    let mut t = image_test_pilot()?;
    let text = t.studio.engine.insert_text(
        t.studio.current().history.current(),
        0,
        [40., 720.],
        "Riga campione",
        TextStylePdf::default(),
    )?;
    let other =
        t.studio
            .engine
            .add_image(&text, 0, [40., 660., 56., 668.], &image_test_picture())?;
    let base = t
        .studio
        .engine
        .page_op(&other, 0, studio_pdf::PageOp::Blank)?;
    t.studio.open_doc(&t.ctx, "Selezioni sintetiche", base)?;
    let image = DynamicImage::ImageRgb8(::image::RgbImage::from_pixel(
        600,
        300,
        ::image::Rgb([30, 120, 210]),
    ));
    t.studio.insert_image(
        &t.ctx,
        &image,
        ImageInfo {
            pixels: [600, 300],
            dpi: 300.,
            dpi_from_file: true,
        },
    )?;
    let object = t.studio.selected.as_ref().unwrap().indices()[0];
    let initial = selected_image_bounds(&t);
    assert!(((initial[2] - initial[0]) - 144.).abs() < 0.01);
    assert!(((initial[3] - initial[1]) - 72.).abs() < 0.01);
    t.studio.action(&t.ctx, Action::ImageResize([72., 36.]))?;
    t.frame(vec![]);
    t.frame(vec![]);
    t.tool("Unità immagine");
    t.tool("Pixel (px)");
    t.tool("Mantieni proporzioni");
    t.tool("Blocca dimensioni");
    let check = |t: &Pilot| {
        let state = t.studio.ui.image_edit.as_ref().unwrap();
        assert_eq!(state.object, object);
        assert_eq!(state.dpi, 300.);
        assert_eq!(state.units, Unit::Pixels);
        assert_eq!(state.original, initial);
        assert!(state.locked && !state.proportions && state.open);
        assert!((state.width.parse::<f32>().unwrap() - 300.).abs() < 0.01);
        assert!((state.height.parse::<f32>().unwrap() - 150.).abs() < 0.01);
    };
    check(&t);
    let unchanged = t.studio.current().history.current().clone();
    let text_index = t
        .studio
        .view
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|item| matches!(item.kind, Kind::Text(_)))
        .unwrap();
    let other_index = t
        .studio
        .view
        .as_ref()
        .unwrap()
        .items
        .iter()
        .enumerate()
        .find(|(index, item)| *index != object && matches!(item.kind, Kind::Image))
        .unwrap()
        .0;
    for action in [
        Action::Clear,
        Action::Pick(text_index, false),
        Action::Pick(other_index, false),
        Action::Page(1),
    ] {
        t.studio.action(&t.ctx, action)?;
        t.frame(vec![]);
        if t.studio.current().page != 0 {
            t.studio.action(&t.ctx, Action::Page(0))?;
        }
        t.studio.action(&t.ctx, Action::Pick(object, false))?;
        t.frame(vec![]);
        check(&t);
        assert!(Arc::ptr_eq(
            &unchanged,
            t.studio.current().history.current()
        ));
    }

    // Undo/Redo ripristinano una diversa revisione: i vecchi indici e blocchi
    // vengono abbandonati e le misure sono ricavate dall'immagine ripristinata.
    t.studio.action(&t.ctx, Action::Undo)?;
    t.studio.action(&t.ctx, Action::Pick(object, false))?;
    t.frame(vec![]);
    let restored = t.studio.ui.image_edit.as_ref().unwrap();
    assert!(!restored.locked && restored.proportions);
    assert_eq!(restored.units, Unit::Points);
    assert_eq!(restored.dpi, 300.);
    t.studio.action(&t.ctx, Action::Redo)?;
    t.studio.action(&t.ctx, Action::Pick(object, false))?;
    t.frame(vec![]);
    let restored = t.studio.ui.image_edit.as_ref().unwrap();
    assert!(!restored.locked && restored.proportions);
    assert_eq!(restored.units, Unit::Points);
    assert_eq!(restored.dpi, 600.);
    t.tool("Unità immagine");
    t.tool("Pixel (px)");
    t.tool("Blocca dimensioni");
    let changed = t.studio.engine.insert_text(
        t.studio.current().history.current(),
        0,
        [40., 690.],
        "Altra riga",
        TextStylePdf::default(),
    )?;
    t.studio.change(&t.ctx, changed, "Modifica sintetica")?;
    t.studio.action(&t.ctx, Action::Pick(object, false))?;
    t.frame(vec![]);
    let refreshed = t.studio.ui.image_edit.as_ref().unwrap();
    assert!(!refreshed.locked && refreshed.proportions);
    assert_eq!(refreshed.units, Unit::Points);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn interazione_fra_schede_e_modifica() -> Result<()> {
    let ctx = Context::default();
    let engine = Engine::load(&library()?)?;
    let mut t = Pilot {
        ctx,
        studio: Studio::new(engine, true, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    let rect = t.studio.ui.sheet_rect.unwrap();
    let xy = rect.left_top() + vec2(95., 175.);
    t.click(xy.x, xy.y);
    t.click(xy.x, xy.y);
    assert!(t.studio.edit.is_some(), "Il doppio clic non apre la riga.");
    t.frame(vec![Event::Text("Città di Forlì".into())]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert_eq!(
        t.studio
            .engine
            .find(t.studio.current().history.current(), "Forlì")?
            .len(),
        1
    );
    t.click(65., 157.);
    assert_eq!(t.studio.active, 0);
    t.drag(
        rect.left_top() + vec2(46., 272.),
        rect.left_top() + vec2(712., 461.),
    );
    t.ok();
    assert_eq!(t.studio.selected.as_ref().map(Selection::count), Some(5));
    t.frame(vec![Event::Copy]);
    t.frame(vec![]);
    t.ok();
    t.shortcut(Key::W, Modifiers::COMMAND);
    assert_eq!(t.studio.docs.len(), 1);
    t.shortcut(Key::V, Modifiers::COMMAND);
    t.ok();
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 15);
    t.shortcut(Key::Z, Modifiers::COMMAND);
    t.ok();
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 10);
    t.shortcut(Key::Y, Modifiers::COMMAND);
    t.ok();
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 15);
    t.click(520., 67.);
    assert_eq!(t.studio.ui.tab, 4);
    assert!(t.studio.ui.sidebar);
    t.click(50., 102.);
    assert_eq!(t.studio.ui.dialog.as_ref().map(|d| d.cmd), Some("insert"));
    t.studio.ui.dialog = None;
    t.frame(vec![]);
    t.studio.command(&t.ctx, "addblank")?;
    t.frame(vec![]);
    assert_eq!(t.studio.current().page, 1);
    assert_eq!(t.studio.view.as_ref().unwrap().pages, 3);
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert_eq!(t.studio.view.as_ref().unwrap().pages, 2);
    t.studio.action(&t.ctx, Action::Page(0))?;
    t.studio.action(&t.ctx, Action::Tab(7))?;
    t.studio.action(&t.ctx, Action::Form(0))?;
    t.studio.ui.dialog.as_mut().unwrap().text = "IT-872".into();
    t.studio.action(&t.ctx, Action::Submit)?;
    assert_eq!(t.studio.view.as_ref().unwrap().fields[0].value, "IT-872");
    t.studio.ui.query = "percorso".into();
    t.studio.search(&t.ctx)?;
    assert_eq!(t.studio.ui.hits.len(), 1);
    t.studio.action(&t.ctx, Action::Tab(7))?;
    t.studio.command(&t.ctx, "combo")?;
    t.studio.paint(&t.ctx, "combo", [280., 245., 444., 270.])?;
    t.studio.ui.dialog.as_mut().unwrap().text2 = "Torino | Padova".into();
    t.studio.action(&t.ctx, Action::Submit)?;
    t.studio.action(&t.ctx, Action::Form(1))?;
    t.studio.ui.dialog.as_mut().unwrap().text = "Padova".to_owned();
    t.studio.action(&t.ctx, Action::Submit)?;
    assert_eq!(t.studio.view.as_ref().unwrap().fields[1].value, "Padova");
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Pick(6, true))?;
    t.studio.edit.as_mut().unwrap().marks[0] = true;
    t.studio.action(&t.ctx, Action::Replace)?;
    assert!(t
        .studio
        .engine
        .export_entries(t.studio.current().history.current(), false)?
        .contains("Highlight"));
    Ok(())
}
#[test]
fn catalogo_completo() {
    assert_eq!(catalog::BARS.len(), MODULES.len());
    assert_eq!(catalog::BARS.iter().map(|bar| bar.len()).sum::<usize>(), 90);
    assert_eq!(
        catalog::BARS
            .iter()
            .flat_map(|bar| bar.iter())
            .filter(|item| !item.command.is_empty())
            .count(),
        90
    );
    assert_eq!(catalog::BARS[2][4].command, "smart-fill");
    for bar in catalog::BARS {
        assert!(bar.windows(2).all(|pair| pair[0].center < pair[1].center));
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn modifica_live_senza_applica() -> Result<()> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    let rect = t.studio.ui.sheet_rect.unwrap();
    let original = t.studio.current().history.current().clone();
    let xy = rect.left_top() + vec2(95., 175.);
    t.click(xy.x, xy.y);
    t.click(xy.x, xy.y);
    t.frame(vec![Event::Text("Torino".into())]);
    let edit = t.studio.edit.as_ref().unwrap();
    assert_eq!(edit.new, "Torino");
    assert!(edit.texture().is_some(), "{:?}", edit.problem());
    let first = edit.texture().unwrap().id();
    assert!(!t.studio.current().history.can_undo());
    let bytes = edit
        .finish(&t.studio.engine, t.studio.current(), t.studio.ui.style)?
        .unwrap();
    assert!(t.studio.engine.readable_text(&bytes, 0)?.contains("Torino"));
    t.frame(vec![]);
    assert_eq!(
        t.studio.edit.as_ref().unwrap().texture().unwrap().id(),
        first
    );
    t.tool("B");
    t.ok();
    assert!(
        t.studio.edit.is_some(),
        "Il clic sulla barra ha chiuso l’editor."
    );
    assert_eq!(t.studio.ui.style.face, Typeface::Bold);
    t.tool("I");
    assert_eq!(t.studio.ui.style.face, Typeface::BoldItalic);
    t.frame(vec![Event::Text("!".into())]);
    assert_eq!(t.studio.edit.as_ref().unwrap().new, "Torino!");
    t.tool("marker");
    assert_eq!(t.studio.edit.as_ref().unwrap().marks, [true, false, false]);
    t.studio.ui.style.size = 35.;
    t.studio.ui.style.rgb = [95, 30, 160];
    t.studio.edit.as_mut().unwrap().marks = [true, true, true];
    t.frame(vec![]);
    let edit = t.studio.edit.as_ref().unwrap();
    assert_ne!(edit.texture().unwrap().id(), first);
    let bytes = edit
        .finish(&t.studio.engine, t.studio.current(), t.studio.ui.style)?
        .unwrap();
    let last = t.studio.engine.object_count(&bytes, 0)? - 1;
    let style = t.studio.engine.style_at(&bytes, 0, last)?;
    assert_eq!(style.face, Typeface::BoldItalic);
    assert!((style.size - 35.).abs() < 0.01);
    assert_eq!(style.rgb, [95, 30, 160]);
    let annotations = t.studio.engine.export_entries(&bytes, false)?;
    for kind in ["Highlight", "StrikeOut", "Underline"] {
        assert!(annotations.contains(kind));
    }
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    let outside = rect.center();
    t.click(outside.x, outside.y);
    t.ok();
    assert!(t.studio.edit.is_none());
    assert!(
        Arc::ptr_eq(&bytes, t.studio.current().history.current()),
        "La conferma deve riusare i byte dell’anteprima"
    );
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());
    t.studio.action(&t.ctx, Action::AddText([65., 210.]))?;
    t.frame(vec![]);
    t.frame(vec![Event::Text("Una riga nuova".into())]);
    assert!(t.studio.edit.as_ref().unwrap().texture().is_some());
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert!(t.studio.edit.is_none());
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(t.studio.current().history.can_redo());
    t.studio.action(&t.ctx, Action::Pick(6, true))?;
    t.frame(vec![]);
    t.frame(vec![Event::Text("漢字".into())]);
    assert!(t.studio.edit.as_ref().unwrap().problem().is_some());
    t.click(outside.x, outside.y);
    assert!(t.studio.edit.is_some());
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.shortcut(Key::Escape, Modifiers::NONE);
    Ok(())
}

fn scegli_colore(t: &mut Pilot, picker: &str, swatch: &str) {
    t.tool(picker);
    t.frame(vec![]);
    let cells: Vec<_> = appearance::layout(&t.ctx)
        .into_iter()
        .filter(|(label, _)| label.starts_with("swatch-"))
        .collect();
    assert_eq!(cells.len(), 56, "{picker}");
    for (i, (name, rect)) in cells.iter().enumerate() {
        assert!(
            t.ctx.content_rect().contains_rect(*rect),
            "{picker} {name} {rect:?}"
        );
        assert!(!cells[..i]
            .iter()
            .any(|(label, other)| name == label || rect.intersects(*other)));
    }
    assert!(cells.iter().any(|(label, _)| label == swatch));
    t.tool(swatch);
    t.ok();
    assert!(!Popup::is_any_open(&t.ctx), "{picker} {swatch}");
}

fn salva_e_riapri_colori(t: &mut Pilot) -> Result<()> {
    let path = std::env::temp_dir().join(format!(
        "studio-colori-{}-{}.pdf",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    saving::write_copy(&path, t.studio.current().history.current())?;
    let reopened = t.studio.open_path(&t.ctx, path.clone());
    std::fs::remove_file(path)?;
    reopened?;
    t.frame(vec![]);
    t.frame(vec![]);
    assert!(!t.studio.current().dirty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn tavolozza_testo_e_evidenziatore_indipendenti_dopo_salvataggio() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::AddText([32., 640.]))?;
    t.frame(vec![]);
    t.frame(vec![Event::Text("Prova colori".into())]);
    t.frame(vec![]);
    let initial = t.studio.current().history.current().clone();
    scegli_colore(&mut t, "text-color", "swatch-FFFFFF");
    assert_eq!(t.studio.ui.style.rgb, [255; 3]);
    scegli_colore(&mut t, "text-color", "swatch-0069DC");
    scegli_colore(&mut t, "marker-color", "swatch-52DAB3");
    let edit = t.studio.edit.as_ref().unwrap();
    assert_eq!(edit.new, "Prova colori");
    assert_eq!(edit.highlight_rgb, [82, 218, 179]);
    assert_eq!(edit.marks, [true, false, false]);
    assert_eq!(t.studio.ui.style.rgb, [0, 105, 220]);
    assert!(Arc::ptr_eq(&initial, t.studio.current().history.current()));
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert!(t.studio.edit.is_none());
    salva_e_riapri_colori(&mut t)?;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.frame(vec![]);
    t.frame(vec![]);
    assert_eq!(t.studio.ui.style.rgb, [0, 105, 220]);
    assert_eq!(t.studio.ui.highlight_rgb, [82, 218, 179]);
    assert_eq!(t.studio.ui.next_marks, [true, false, false]);
    scegli_colore(&mut t, "marker-color", "swatch-FFFFFF");
    assert_eq!(t.studio.edit.as_ref().unwrap().highlight_rgb, [255; 3]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    let saved = t.studio.current().history.current();
    assert_eq!(t.studio.engine.style_at(saved, 0, 0)?.rgb, [0, 105, 220]);
    assert_eq!(
        t.studio.engine.line_geometry(saved, 0, 0)?.highlight_rgb,
        [255; 3]
    );
    t.shortcut(Key::Z, Modifiers::COMMAND);
    let restored = t.studio.current().history.current();
    assert_eq!(
        t.studio.engine.line_geometry(restored, 0, 0)?.highlight_rgb,
        [82, 218, 179]
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn tavolozza_commento_attiva_lo_strumento_e_salva_il_colore_dell_area() -> Result<()> {
    use appearance::ThemeMode;
    for (mode, dark) in [(ThemeMode::Classic, false), (ThemeMode::Glass, true)] {
        let mut t = image_test_pilot()?;
        t.studio.ui.appearance.set_appearance(mode, dark)?;
        t.studio.action(&t.ctx, Action::Tab(5))?;
        t.frame(vec![]);
        t.frame(vec![]);
        scegli_colore(&mut t, "comment-color", "swatch-52DAB3");
        assert_eq!(t.studio.ui.draw, "highlight");
        assert_eq!(t.studio.ui.highlight_rgb, [82, 218, 179]);
        assert!(!t.studio.current().history.can_undo());
        let point = t.studio.ui.sheet_rect.unwrap().center();
        t.drag(point, point + vec2(120., 21.));
        t.ok();
        assert!(t.studio.current().history.can_undo());
        salva_e_riapri_colori(&mut t)?;
        let pdf = lopdf::Document::load_mem(t.studio.current().history.current())?;
        let annots = pdf.get_page_annotations(pdf.get_pages()[&1])?;
        assert_eq!(annots.len(), 1);
        assert_eq!(annots[0].get(b"Subtype")?.as_name()?, b"Highlight");
        let color = annots[0].get(b"C")?.as_array()?;
        assert_eq!(color.len(), 3);
        for (c, byte) in color.iter().zip([82, 218, 179]) {
            assert_eq!((c.as_float()? * 255.).round() as u8, byte);
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pannello_dimensioni_testo_sblocca_larghezza_senza_alterare_altezza() -> Result<()> {
    let mut t = image_test_pilot()?;
    let sample = t.studio.engine.insert_text(
        t.studio.current().history.current(),
        0,
        [32., 640.],
        "Misure",
        TextStylePdf::default(),
    )?;
    t.studio.open_doc(&t.ctx, "Dimensioni", sample.clone())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.studio.action(&t.ctx, Action::Cmd("properties"))?;
    t.frame(vec![]);
    t.frame(vec![]);
    t.ok();
    assert!(t.studio.ui.text_dimensions.is_some());
    let bounds = |pilot: &Pilot| pilot.studio.view.as_ref().unwrap().items[0].bounds;
    let [l, b, _, top] = bounds(&t);
    t.tool("Proporzioni testo");
    t.tool("Larghezza testo");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("120,5".into())]);
    t.frame(vec![]);
    assert!(Arc::ptr_eq(&sample, t.studio.current().history.current()));
    t.tool("Applica testo");
    t.ok();
    let first = t.studio.current().history.current().clone();
    let [left, bottom, right, upper] = bounds(&t);
    assert!((right - left - 120.5).abs() < 0.01);
    assert!((left - l).abs() < 0.01);
    assert!((bottom - b).abs() < 0.01 && (upper - top).abs() < 0.01);
    assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[0]);

    // Il nuovo riquadro ha di nuovo le misure collegate e il rapporto aggiornato.
    t.frame(vec![]);
    t.tool("Altezza testo");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("18".into())]);
    t.frame(vec![]);
    assert!(Arc::ptr_eq(&first, t.studio.current().history.current()));
    t.tool("Applica testo");
    t.ok();
    let [l2, b2, r2, t2] = bounds(&t);
    assert!((t2 - b2 - 18.).abs() < 0.01);
    assert!((r2 - l2 - 120.5 * 18. / (top - b)).abs() < 0.02);
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert!(Arc::ptr_eq(&first, t.studio.current().history.current()));
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert!(Arc::ptr_eq(&sample, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascina_testo_con_sottolineatura_e_barratura() -> Result<()> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    let row = |studio: &Studio| {
        let v = studio.view.as_ref().unwrap();
        let bounds = v
            .items
            .iter()
            .find(|i| matches!(&i.kind,Kind::Text(s) if s=="Roma"))
            .unwrap()
            .bounds;
        let sheet = studio.ui.sheet_rect.unwrap();
        let canvas = Canvas {
            origin: Vec2::ZERO,
            rotation: 0,
            rect: sheet,
            scale: sheet.width() / v.points.x,
        };
        (bounds, canvas.screen(bounds).center())
    };
    let (old, at) = row(&t.studio);
    t.click(at.x, at.y);
    t.click(at.x, at.y);
    t.tool("underline");
    t.tool("strike");
    assert_eq!(t.studio.edit.as_ref().unwrap().marks, [false, true, true]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    let before = t.studio.current().history.current().clone();
    verify_marks(&before, old)?;
    t.time += 0.7;
    t.click(at.x, at.y);
    assert_eq!(t.studio.selected.as_ref().unwrap().count(), 1);
    // Opzione esclude le guide vicine per verificare lo spostamento esatto.
    t.drag_with_modifiers(at, at + vec2(180., 156.), Modifiers::ALT);
    t.ok();
    let (moved, there) = row(&t.studio);
    assert!(
        (moved[0] - old[0] - 135.).abs() < 0.1 && (moved[1] - old[1] + 117.).abs() < 0.1,
        "{old:?} -> {moved:?}"
    );
    let after = t.studio.current().history.current().clone();
    verify_marks(&after, moved)?;
    t.shortcut(Key::Z, Modifiers::COMMAND);
    t.ok();
    assert!(Arc::ptr_eq(&before, t.studio.current().history.current()));
    verify_marks(t.studio.current().history.current(), old)?;
    t.shortcut(Key::Y, Modifiers::COMMAND);
    t.ok();
    assert!(Arc::ptr_eq(&after, t.studio.current().history.current()));
    verify_marks(t.studio.current().history.current(), moved)?;
    t.time += 0.7;
    t.click(there.x, there.y);
    let view = t.studio.view.as_ref().unwrap();
    let sheet = t.studio.ui.sheet_rect.unwrap();
    let canvas = Canvas {
        origin: Vec2::ZERO,
        rotation: 0,
        rect: sheet,
        scale: sheet.width() / view.points.x,
    };
    let grip = canvas.screen(moved).expand(3.).right_bottom();
    t.drag(grip, grip + vec2(92., 46.));
    t.ok();
    let (resized, there) = row(&t.studio);
    let ratio = |r: [f32; 4]| (r[2] - r[0]) / (r[3] - r[1]);
    assert!(
        resized[2] - resized[0] > moved[2] - moved[0] + 1.
            && resized[3] - resized[1] > moved[3] - moved[1] + 1.
            && (ratio(resized) - ratio(moved)).abs() < 0.001,
        "La maniglia deve ingrandire la riga mantenendo le proporzioni. {moved:?} -> {resized:?}"
    );
    verify_marks(t.studio.current().history.current(), resized)?;
    t.time += 0.7;
    t.click(there.x, there.y);
    t.click(there.x, there.y);
    assert_eq!(t.studio.edit.as_ref().unwrap().marks, [false, true, true]);
    t.shortcut(Key::Escape, Modifiers::NONE);
    if let Some(path) = std::env::var_os("STUDIO_TEST_MOVED") {
        t.studio.current().history.save_copy(Path::new(&path))?;
        t.studio.open_path(&t.ctx, path.into())?;
        t.frame(vec![]);
        verify_marks(t.studio.current().history.current(), row(&t.studio).0)?;
    }
    Ok(())
}

fn verify_marks(bytes: &[u8], bounds: [f32; 4]) -> Result<()> {
    let pdf = lopdf::Document::load_mem(bytes)?;
    let annots = pdf.get_page_annotations(pdf.get_pages()[&1])?;
    let [l, b, r, t] = bounds;
    for kind in ["Underline", "StrikeOut"] {
        let matching: Vec<_> = annots
            .iter()
            .filter(|a| {
                a.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(kind.as_bytes())
            })
            .collect();
        assert_eq!(matching.len(), 1, "{kind}");
        for (key, expected) in [
            ("Rect", bounds.to_vec()),
            ("QuadPoints", vec![l, t, r, t, l, b, r, b]),
        ] {
            let coords = matching[0].get(key.as_bytes())?.as_array()?;
            assert_eq!(coords.len(), expected.len());
            for (v, w) in coords.iter().zip(&expected) {
                assert!(
                    (v.as_float()? - w).abs() < 0.05,
                    "{kind} {key} {coords:?}, atteso {expected:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn nuovi_comandi_dialoghi_redazioni_e_misure() -> Result<()> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    let folder = std::env::temp_dir().join(format!("studio-ui-firme-{}", std::process::id()));
    t.studio.ui.esign_directory = Some(folder);
    t.frame(vec![]);
    t.frame(vec![]);
    for command in [
        "permissions",
        "digital",
        "redapply",
        "redsearch",
        "sanitize",
        "my_signature",
        "signers",
        "esignrequest",
        "inbox",
        "esignsign",
        "advanced_convert",
        "advanced_comment",
        "measure_settings",
    ] {
        t.studio.command(&t.ctx, command)?;
        t.frame(vec![]);
        t.ok();
        assert_eq!(t.studio.ui.dialog.as_ref().map(|d| d.cmd), Some(command));
        t.studio.ui.dialog = None;
    }
    let original = t.studio.current().history.current().clone();
    t.studio.command(&t.ctx, "redsearch")?;
    t.studio.ui.dialog.as_mut().unwrap().text = "Roma".into();
    assert!(t.studio.submit(&t.ctx).is_err());
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.studio.ui.dialog.as_mut().unwrap().text = "Spazio per gli elementi del documento A".into();
    t.studio.submit(&t.ctx)?;
    t.frame(vec![]);
    assert_eq!(
        t.studio
            .engine
            .redactions(t.studio.current().history.current())?
            .len(),
        1
    );
    t.studio.command(&t.ctx, "redapply")?;
    assert!(!t.studio.ui.dialog.as_ref().unwrap().extra.flags[7]);
    t.studio.submit(&t.ctx)?;
    t.frame(vec![]);
    assert!(t
        .studio
        .engine
        .find(
            t.studio.current().history.current(),
            "Spazio per gli elementi del documento A"
        )?
        .is_empty());
    t.studio.action(&t.ctx, Action::Undo)?;
    t.frame(vec![]);
    assert_eq!(
        t.studio
            .engine
            .redactions(t.studio.current().history.current())?
            .len(),
        1
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    t.frame(vec![]);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.studio.ui.points = vec![[50., 100.], [122., 100.], [80., 120.]];
    t.studio
        .special_paint(&t.ctx, "measure_distance", [0.; 4])?;
    assert!(t
        .studio
        .engine
        .export_entries(t.studio.current().history.current(), false)?
        .contains("25.40 mm"));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn relocated_navigation_and_info_keep_their_actions() -> Result<()> {
    let mut t = gesture_pilot()?;
    t.studio
        .ui
        .appearance
        .set_mode(appearance::ThemeMode::Glass)?;
    t.studio.action(&t.ctx, Action::Tab(5))?;
    for _ in 0..3 {
        t.frame(vec![])
    }
    let layout = appearance::layout(&t.ctx);
    let at = |label: &str| {
        layout
            .iter()
            .find(|(s, r)| s == label && r.top() > 135.)
            .unwrap()
            .1
    };
    let pages = at("Pagine");
    let bookmarks = at("Segnalibri");
    let right = at("Proprietà");
    assert!(pages.top() > 178. && bookmarks.top() > pages.bottom());
    let search = at("Cerca");
    let open = at("Apri file");
    assert_eq!(search.top(), pages.top());
    assert_eq!(open.top(), bookmarks.top());
    assert_eq!(right.top() - open.top(), bookmarks.top() - pages.top());
    assert!(right.top() > open.bottom());
    let pos = layout
        .iter()
        .find(|(s, _)| s == "Proprietà del documento")
        .unwrap()
        .1
        .center();
    assert_eq!(pos, pos2(1414., 68.));
    let active = t.studio.active;
    let data = t.studio.current().history.current().clone();
    t.click(pages.center().x, pages.center().y);
    assert!(t.studio.ui.sidebar);
    t.click(bookmarks.center().x, bookmarks.center().y);
    assert!(t.studio.ui.bookmarks_open && !t.studio.ui.sidebar);
    t.click(pos.x, pos.y);
    assert!(t.studio.ui.properties && !t.studio.ui.settings_open);
    assert_eq!(active, t.studio.active);
    assert!(Arc::ptr_eq(&data, t.studio.current().history.current()));
    t.ok();
    Ok(())
}

/// Parte da una pagina più grande del riquadro in entrambi gli assi: il punto
/// sotto il cursore può restare fermo senza urtare i limiti dello scorrimento.
fn gesture_pilot() -> Result<Pilot> {
    let ctx = Context::default();
    ctx.options_mut(|options| {
        options.zoom_with_keyboard = false;
        options.input_options.zoom_modifier = Modifiers::COMMAND | Modifiers::CTRL;
    });
    let mut t = Pilot {
        ctx,
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    t.studio.set_document_zoom(1.8, None);
    t.frame(vec![]);
    t.frame(vec![]);
    t.ok();
    Ok(t)
}

/// Coordinate relative della pagina, indipendenti dalla scala e dallo scroll.
fn page_point(studio: &Studio, pointer: Pos2) -> Vec2 {
    let page = studio.ui.sheet_rect.unwrap();
    (pointer - page.min) / page.size()
}

fn assert_anchored(studio: &Studio, point: Vec2, pointer: Pos2) {
    let page = studio.ui.sheet_rect.unwrap();
    let after = page.min + point * page.size();
    // egui arrotonda l'origine dello ScrollArea ai pixel fisici: a scala 1×
    // l'ancora può quindi distare al massimo mezzo punto per ciascun asse.
    assert!(
        after.distance(pointer) < 0.75,
        "Il punto della pagina deve restare sotto il cursore: {pointer:?} -> {after:?}"
    );
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pinch_ingrandisce_la_pagina_e_conserva_il_punto_sotto_il_cursore() -> Result<()> {
    let mut t = gesture_pilot()?;
    let pointer = t.studio.ui.canvas_viewport.unwrap().center() + vec2(75., -45.);
    let point = page_point(&t.studio, pointer);
    let zoom = t.studio.document_zoom();
    let ui_zoom = t.ctx.zoom_factor();
    let texture = t.studio.view.as_ref().unwrap().texture.id();
    let bytes = t.studio.current().history.current().clone();
    t.frame(vec![Event::PointerMoved(pointer), Event::Zoom(1.4)]);
    t.frame(vec![]);
    t.frame(vec![]);
    t.ok();
    assert!((t.studio.document_zoom() - zoom * 1.4).abs() < 0.001);
    assert_anchored(&t.studio, point, pointer);
    assert_eq!(
        t.ctx.zoom_factor(),
        ui_zoom,
        "I comandi non devono ingrandirsi."
    );
    assert_eq!(t.studio.view.as_ref().unwrap().texture.id(), texture);
    assert!(Arc::ptr_eq(&bytes, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());

    // Anche il gesto inverso deve tornare sullo stesso contenuto senza deriva.
    t.frame(vec![Event::Zoom(1. / 1.4)]);
    t.frame(vec![]);
    t.frame(vec![]);
    assert!((t.studio.document_zoom() - zoom).abs() < 0.001);
    assert_anchored(&t.studio, point, pointer);
    assert_eq!(t.studio.view.as_ref().unwrap().texture.id(), texture);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn rotellina_cmd_ctrl_e_pinch_conservano_lo_stesso_contenuto() -> Result<()> {
    let mut results = Vec::new();
    // Un delta piccolo è un gesto liscio del trackpad, privo di inerzia residua.
    // Secondo la scala predefinita egui, quattro punti corrispondono a exp(0,02).
    let ratio = 0.02_f32.exp();
    for modifier in [None, Some(Modifiers::MAC_CMD), Some(Modifiers::CTRL)] {
        let mut t = gesture_pilot()?;
        let pointer = t.studio.ui.canvas_viewport.unwrap().center() + vec2(-80., 65.);
        let point = page_point(&t.studio, pointer);
        let ui_zoom = t.ctx.zoom_factor();
        let texture = t.studio.view.as_ref().unwrap().texture.id();
        let event = modifier.map_or(Event::Zoom(ratio), |modifiers| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., 4.),
            modifiers,
        });
        t.frame(vec![Event::PointerMoved(pointer), event]);
        t.frame(vec![]);
        t.frame(vec![]);
        t.ok();
        assert!(
            t.studio.document_zoom() > 1.8,
            "Gesto ignorato: {modifier:?}"
        );
        assert_anchored(&t.studio, point, pointer);
        assert_eq!(t.ctx.zoom_factor(), ui_zoom);
        assert_eq!(t.studio.view.as_ref().unwrap().texture.id(), texture);
        results.push((t.studio.document_zoom(), t.studio.ui.sheet_rect.unwrap()));
    }
    for (zoom, page) in &results[1..] {
        assert!((zoom - results[0].0).abs() < 0.001);
        assert!(page.min.distance(results[0].1.min) < 0.3);
        assert!(page.max.distance(results[0].1.max) < 0.3);
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn due_dita_scorrono_senza_modificare_lo_zoom() -> Result<()> {
    let mut t = gesture_pilot()?;
    let pointer = t.studio.ui.canvas_viewport.unwrap().center();
    let before = t.studio.ui.sheet_rect.unwrap();
    let zoom = t.studio.document_zoom();
    let texture = t.studio.view.as_ref().unwrap().texture.id();
    t.frame(vec![
        Event::PointerMoved(pointer),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(2., -5.),
            modifiers: Modifiers::NONE,
        },
    ]);
    t.frame(vec![]);
    t.ok();
    let after = t.studio.ui.sheet_rect.unwrap();
    assert!((after.min - before.min - vec2(2., -5.)).length() < 0.3);
    assert!((t.studio.document_zoom() - zoom).abs() < 0.001);
    assert_eq!(after.size(), before.size());
    assert_eq!(t.studio.view.as_ref().unwrap().texture.id(), texture);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pinch_su_barre_e_dialoghi_non_muove_la_pagina() -> Result<()> {
    let mut t = gesture_pilot()?;
    let before = t.studio.ui.sheet_rect.unwrap();
    let zoom = t.studio.document_zoom();
    let ui_zoom = t.ctx.zoom_factor();
    let toolbar = pos2(420., 66.);
    assert!(!t.studio.ui.canvas_viewport.unwrap().contains(toolbar));
    t.frame(vec![Event::PointerMoved(toolbar), Event::Zoom(1.5)]);
    t.frame(vec![]);
    assert!((t.studio.document_zoom() - zoom).abs() < 0.001);
    assert_eq!(t.studio.ui.sheet_rect.unwrap(), before);

    t.studio.command(&t.ctx, "help")?;
    t.frame(vec![]);
    assert!(t.studio.ui.dialog.is_some());
    let pointer = t.studio.ui.canvas_viewport.unwrap().center();
    t.frame(vec![Event::PointerMoved(pointer), Event::Zoom(1.5)]);
    t.frame(vec![]);
    t.ok();
    assert!((t.studio.document_zoom() - zoom).abs() < 0.001);
    assert_eq!(t.studio.ui.sheet_rect.unwrap(), before);
    assert_eq!(t.ctx.zoom_factor(), ui_zoom);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn incolla_nativo_non_duplica_il_gruppo_al_rilascio_di_cmd_v() -> Result<()> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    t.studio.action(&t.ctx, Action::Switch(0))?;
    t.studio
        .action(&t.ctx, Action::Box([35., 134., 532., 276.]))?;
    assert_eq!(t.studio.selected.as_ref().map(Selection::count), Some(5));
    t.studio.action(&t.ctx, Action::Copy)?;
    t.studio.action(&t.ctx, Action::Switch(1))?;
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 10);
    let original = t.studio.current().history.current().clone();

    // Il menu nativo consegna Incolla al key-down. Il key-up arriva poi anche
    // a egui: deve completare lo stesso gesto senza incollare altri 5 oggetti.
    // La sola costante MAC_CMD non basta: winit imposta anche command=true.
    let release = Event::Key {
        key: Key::V,
        physical_key: Some(Key::V),
        pressed: false,
        repeat: false,
        modifiers: Modifiers::MAC_CMD | Modifiers::COMMAND,
    };
    t.studio.ui.native_ready = true;
    t.studio.action(&t.ctx, Action::Paste)?;
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 15);
    let pasted = t.studio.current().history.current().clone();
    t.frame(vec![release.clone()]);
    t.frame(vec![]);
    t.ok();
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 15);
    assert!(Arc::ptr_eq(&pasted, t.studio.current().history.current()));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 10);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());

    // Senza menu nativo, lo stesso key-up deve ancora attivare il percorso
    // di riserva: questo controllo evita un falso verde con eventi ignorati.
    t.studio.ui.native_ready = false;
    t.frame(vec![release]);
    t.frame(vec![]);
    t.ok();
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 15);
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB e font di macOS"]
fn scegli_font_con_mouse_ricerca_e_conferma_pdf() -> Result<()> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    t.ctx.style_mut(|s| {
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(12.));
    });
    t.frame(vec![]);
    t.frame(vec![]);
    t.studio.action(&t.ctx, Action::Pick(6, true))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let original = t.studio.current().history.current().clone();
    let text = t.studio.edit.as_ref().unwrap().new.clone();
    let initial_face = t.studio.ui.style.face;
    let popup = |t: &Pilot| {
        t.ctx
            .data(|d| d.get_temp::<Id>(Id::new("font-popup-widget")))
            .unwrap()
    };
    t.tool("font");
    assert!(
        Popup::is_id_open(&t.ctx, popup(&t)),
        "Il clic non apre il selettore"
    );
    t.tool("font-search");
    assert!(
        Popup::is_id_open(&t.ctx, popup(&t)),
        "Il clic sulla ricerca chiude il selettore"
    );
    t.frame(vec![Event::Text("Arial".into())]);
    t.frame(vec![]);
    assert_eq!(
        t.ctx
            .data(|d| d.get_temp::<String>(Id::new("ricerca-font")))
            .as_deref(),
        Some("Arial")
    );
    let (preview, clip) = t
        .ctx
        .data(|d| d.get_temp::<(Rect, Rect)>(Id::new("font-preview-layout")))
        .expect("Anteprima assente dal selettore");
    assert!(
        clip.contains_rect(preview),
        "Anteprima tagliata: {preview:?} fuori da {clip:?}"
    );
    let search = t
        .ctx
        .data(|d| d.get_temp::<Id>(Id::new("font-search-widget")))
        .unwrap();
    for _ in 0..3 {
        t.frame(vec![]);
        assert!(t.ctx.memory(|m| m.has_focus(search)));
    }
    assert_eq!(
        t.studio.edit.as_ref().unwrap().new,
        text,
        "La ricerca è stata scritta nel PDF"
    );
    assert!(Popup::is_id_open(&t.ctx, popup(&t)));
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert!(!Popup::is_id_open(&t.ctx, popup(&t)));
    assert!(
        t.studio.edit.is_some(),
        "Esc dal selettore ha annullato la riga"
    );
    t.tool("font");
    assert!(Popup::is_id_open(&t.ctx, popup(&t)));
    let font = studio_pdf::fonts::installed()
        .iter()
        .find(|f| f.postscript == "ArialMT" && f.unavailable.is_none())
        .ok_or("Arial di macOS non disponibile")?;
    let row = format!("font-{}", font.postscript);
    let at = t
        .ctx
        .data(|d| d.get_temp::<Pos2>(Id::new(("comando-testo", row.as_str()))))
        .expect("Riga Arial assente dai risultati");
    for _ in 0..7 {
        t.frame(vec![Event::PointerMoved(at)]);
    }
    assert_eq!(
        t.studio.ui.style.face, initial_face,
        "Il passaggio sull'anteprima ha cambiato il font"
    );
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.tool(&row);
    t.ok();
    assert_eq!(t.studio.ui.style.face, Typeface::System(font.id));
    assert!(!Popup::is_id_open(&t.ctx, popup(&t)));
    assert!(t.studio.edit.is_some());
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert!(t.studio.edit.is_none());
    let doc = t.studio.current().history.current();
    let index = t.studio.engine.object_count(doc, 0)? - 1;
    assert_eq!(
        t.studio.engine.style_at(doc, 0, index)?.face.label(),
        font.label
    );
    assert!(t.studio.engine.readable_text(doc, 0)?.contains(&text));
    assert!(!Arc::ptr_eq(&original, doc));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn zoom_da_tastiera_conserva_la_riga_in_modifica() -> Result<()> {
    let mut t = gesture_pilot()?;
    t.studio.action(&t.ctx, Action::Pick(6, true))?;
    t.frame(vec![]);
    t.frame(vec![Event::Text("Città di Forlì".into())]);
    let snapshot = t.studio.current().history.current().clone();
    let zoom = t.studio.document_zoom();
    t.shortcut(Key::Plus, Modifiers::COMMAND);
    assert!(
        t.studio.edit.is_some(),
        "Lo zoom ha confermato il testo in anticipo"
    );
    assert!(t.studio.document_zoom() > zoom);
    assert!(Arc::ptr_eq(&snapshot, t.studio.current().history.current()));
    assert_eq!(t.studio.edit.as_ref().unwrap().new, "Città di Forlì");
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert!(t.studio.edit.is_none());
    assert_eq!(
        t.studio
            .engine
            .find(t.studio.current().history.current(), "Città di Forlì")?
            .len(),
        1
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(
        t.studio
            .engine
            .find(t.studio.current().history.current(), "Città di Forlì")?
            .len(),
        0
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn acquisition_pilot() -> Result<Pilot> {
    let ctx = Context::default();
    let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
    studio.refresh(&ctx, 1, 0)?;
    Ok(Pilot {
        ctx,
        studio,
        time: 1.,
    })
}

#[cfg(target_os = "macos")]
fn acquisition_scan(engine: &Engine) -> Result<Snapshot> {
    let blank = engine.blank()?;
    let first = engine.insert_text(&blank, 0, [48., 720.], "SCAN-UNO", TextStylePdf::default())?;
    let second = engine.page_op(&first, 0, studio_pdf::PageOp::Blank)?;
    let scan = engine.insert_text(&second, 1, [48., 720.], "SCAN-DUE", TextStylePdf::default())?;
    assert_eq!(engine.page_count(&scan)?, 2);
    Ok(scan)
}

#[cfg(target_os = "macos")]
fn acquisition_image() -> DynamicImage {
    DynamicImage::ImageRgb8(::image::RgbImage::from_fn(8, 6, |x, y| {
        ::image::Rgb([(x * 29) as u8, (y * 41) as u8, 170])
    }))
}

#[cfg(target_os = "macos")]
fn pdf_page_rotation(bytes: &[u8], page: u32) -> Result<i64> {
    let pdf = lopdf::Document::load_mem(bytes)?;
    let mut id = *pdf
        .get_pages()
        .get(&page)
        .ok_or("Pagina campione assente")?;
    // Rotate può essere ereditato dal nodo Pages: non dipendere dal posto
    // in cui PDFium serializza la proprietà dopo l'inserimento delle scansioni.
    for _ in 0..64 {
        let dict = pdf.get_object(id)?.as_dict()?;
        if let Ok(rotation) = dict.get(b"Rotate") {
            return Ok(rotation.as_i64()?);
        }
        let Ok(parent) = dict.get(b"Parent") else {
            return Ok(0);
        };
        id = parent.as_reference()?;
    }
    Err("Gerarchia pagine campione non valida".into())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn acquisizione_pdf_raggiunge_la_scheda_originale_e_preserva_campi_e_rotazione() -> Result<()> {
    use continuity::{Delivery, Payload, Target};
    let mut t = acquisition_pilot()?;
    let original = t.studio.current().history.current().clone();
    let original_id = t.studio.current().id;
    let target = Target {
        document: original_id,
        page: 0,
        revision: t.studio.current().revision,
    };
    let scan = acquisition_scan(&t.studio.engine)?;
    let other = t.studio.docs[0].history.current().clone();
    assert_eq!(pdf_page_rotation(&original, 2)?, 90);
    t.studio.action(&t.ctx, Action::Switch(0))?;
    assert_ne!(t.studio.current().id, target.document);

    t.studio.apply_acquisition(
        &t.ctx,
        Delivery {
            target,
            result: Ok(Payload::Pdf(scan.to_vec())),
        },
    )?;
    t.ok();
    assert_eq!(t.studio.current().id, original_id);
    assert_eq!(t.studio.current().page, 1);
    assert!(Arc::ptr_eq(&other, t.studio.docs[0].history.current()));
    let received = t.studio.current().history.current();
    assert_eq!(t.studio.engine.page_count(received)?, 4);
    let first = t.studio.engine.find(received, "SCAN-UNO")?;
    let second = t.studio.engine.find(received, "SCAN-DUE")?;
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(first[0].page, 1);
    assert_eq!(second[0].page, 2);
    assert!(t
        .studio
        .engine
        .fields(received, 0)?
        .iter()
        .any(|field| field.name == "codice" && field.value == "IT-042"));
    assert_eq!(pdf_page_rotation(received, 4)?, 90);
    assert!(t.studio.current().history.can_undo());

    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert_eq!(
        t.studio
            .engine
            .page_count(t.studio.current().history.current())?,
        2
    );
    assert!(
        !t.studio.current().history.can_undo(),
        "L'acquisizione deve essere un unico passaggio della cronologia"
    );
    assert!(Arc::ptr_eq(&other, t.studio.docs[0].history.current()));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn acquisizione_foto_multiple_diventano_oggetti_modificabili_senza_sovrascriversi() -> Result<()> {
    use continuity::{Delivery, Payload, Target};
    let mut t = acquisition_pilot()?;
    let original = t.studio.current().history.current().clone();
    let target = Target {
        document: t.studio.current().id,
        page: 0,
        revision: t.studio.current().revision,
    };
    let other = t.studio.docs[0].history.current().clone();
    let image = acquisition_image();
    let first_pixels = image.to_rgb8();
    let initial_objects = t.studio.engine.object_count(&original, 0)?;
    t.studio.action(&t.ctx, Action::Switch(0))?;

    t.studio.apply_acquisition(
        &t.ctx,
        Delivery {
            target,
            result: Ok(Payload::Image(image)),
        },
    )?;
    t.ok();
    assert_eq!(t.studio.current().id, target.document);
    assert_eq!(t.studio.current().page, target.page);
    assert_eq!(t.studio.docs.len(), 2);
    assert!(
        t.studio.ui.draw.is_empty(),
        "La foto deve essere già nel PDF, non soltanto in attesa di posizionamento"
    );
    assert!(t.studio.current().dirty());
    let first_snapshot = t.studio.current().history.current().clone();
    assert!(!Arc::ptr_eq(&original, &first_snapshot));
    assert_eq!(
        t.studio.engine.object_count(&first_snapshot, 0)?,
        initial_objects + 1
    );
    let first_images = t.studio.engine.images(&first_snapshot, 0)?;
    assert_eq!(first_images.len(), 1);
    assert_eq!(first_images[0].to_rgb8(), first_pixels);
    let selected = t
        .studio
        .selected
        .as_ref()
        .ok_or("La foto acquisita deve essere selezionata e spostabile")?;
    assert_eq!(selected.count(), 1);
    let preview = t.studio.engine.preview(&first_snapshot, 0)?;
    assert!(!preview.read_only);
    let item = &preview.items[selected.indices()[0]];
    assert!(matches!(item.kind, Kind::Image));
    let [left, bottom, right, top] = item.bounds;
    assert!(((right - left) - 8.).abs() < 0.01);
    assert!(((top - bottom) - 6.).abs() < 0.01);
    assert!(((left + right) * 0.5 - preview.points[0] * 0.5).abs() < 0.01);
    assert!(((bottom + top) * 0.5 - preview.points[1] * 0.5).abs() < 0.01);
    assert!(Arc::ptr_eq(&other, t.studio.docs[0].history.current()));

    // Una seconda acquisizione può arrivare prima di spostare la prima foto.
    // La nuova richiesta fotografa la revisione aggiornata dello stesso PDF.
    let second_target = Target {
        document: t.studio.current().id,
        page: t.studio.current().page,
        revision: t.studio.current().revision,
    };
    assert_ne!(second_target.revision, target.revision);
    let second_image = DynamicImage::ImageRgb8(::image::RgbImage::from_pixel(
        5,
        11,
        ::image::Rgb([14, 150, 210]),
    ));
    let second_pixels = second_image.to_rgb8();
    t.studio.action(&t.ctx, Action::Switch(0))?;
    t.studio.apply_acquisition(
        &t.ctx,
        Delivery {
            target: second_target,
            result: Ok(Payload::Image(second_image)),
        },
    )?;
    t.ok();
    assert_eq!(t.studio.current().id, target.document);
    assert_eq!(t.studio.docs.len(), 2);
    let document = t.studio.current().history.current();
    assert_eq!(
        t.studio.engine.object_count(document, 0)?,
        initial_objects + 2
    );
    let images = t.studio.engine.images(document, 0)?;
    assert_eq!(images.len(), 2);
    assert!(
        images.iter().any(|image| image.to_rgb8() == first_pixels),
        "La prima acquisizione è stata sovrascritta"
    );
    assert!(images.iter().any(|image| image.to_rgb8() == second_pixels));
    let selected = t
        .studio
        .selected
        .as_ref()
        .ok_or("La seconda foto acquisita deve essere selezionata")?;
    assert_eq!(selected.count(), 1);
    assert!(matches!(
        t.studio.view.as_ref().unwrap().items[selected.indices()[0]].kind,
        Kind::Image
    ));
    assert!(Arc::ptr_eq(&other, t.studio.docs[0].history.current()));

    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(
        &first_snapshot,
        t.studio.current().history.current()
    ));
    assert_eq!(
        t.studio
            .engine
            .images(t.studio.current().history.current(), 0)?
            .len(),
        1
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());
    assert!(Arc::ptr_eq(&other, t.studio.docs[0].history.current()));
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn acquisizione_tardiva_si_conserva_in_un_nuovo_pdf_se_la_destinazione_non_e_piu_valida(
) -> Result<()> {
    use continuity::{Delivery, Payload, Target};
    for closed in [true, false] {
        let mut t = acquisition_pilot()?;
        let target = Target {
            document: t.studio.current().id,
            page: 0,
            revision: t.studio.current().revision,
        };
        let scan = acquisition_scan(&t.studio.engine)?;
        let image = acquisition_image();
        let pixels = image.to_rgb8();
        if closed {
            // La fixture elimina la scheda senza aprire una conferma di chiusura.
            t.studio.docs.remove(1);
            t.studio.refresh(&t.ctx, 0, 0)?;
        } else {
            let changed = t.studio.engine.replace_text(
                t.studio.current().history.current(),
                0,
                "Roma",
                "Genova",
            )?;
            t.studio
                .change(&t.ctx, changed, "Modifica avvenuta durante l'acquisizione")?;
            assert_ne!(t.studio.current().revision, target.revision);
            t.studio.action(&t.ctx, Action::Switch(0))?;
        }
        let survivors: Vec<_> = t
            .studio
            .docs
            .iter()
            .map(|doc| (doc.id, doc.history.current().clone()))
            .collect();
        let count = t.studio.docs.len();
        let payload = if closed {
            Payload::Image(image)
        } else {
            Payload::Pdf(scan.to_vec())
        };
        t.studio.apply_acquisition(
            &t.ctx,
            Delivery {
                target,
                result: Ok(payload),
            },
        )?;
        t.ok();
        assert_eq!(t.studio.docs.len(), count + 1);
        assert_ne!(t.studio.current().id, target.document);
        assert!(t.studio.current().needs_save);
        assert!(
            t.studio.current().dirty(),
            "L'acquisizione va segnalata da salvare anche senza modifica successiva"
        );
        assert!(!t.studio.current().history.can_undo());
        for (id, before) in survivors {
            let doc = t
                .studio
                .docs
                .iter()
                .find(|doc| doc.id == id)
                .ok_or("Scheda precedente persa")?;
            assert!(
                Arc::ptr_eq(&before, doc.history.current()),
                "Una risposta tardiva non deve alterare altri documenti"
            );
        }
        let captured = t.studio.current().history.current();
        if closed {
            assert_eq!(t.studio.engine.page_count(captured)?, 1);
            let images = t.studio.engine.images(captured, 0)?;
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].to_rgb8(), pixels);
        } else {
            assert_eq!(captured.as_ref(), scan.as_ref());
            assert_eq!(t.studio.engine.find(captured, "SCAN-UNO")?.len(), 1);
            assert_eq!(t.studio.engine.find(captured, "SCAN-DUE")?.len(), 1);
        }
    }
    Ok(())
}

fn word_bar_pilot() -> Result<Pilot> {
    let mut t = Pilot {
        ctx: Context::default(),
        studio: Studio::new(Engine::load(&library()?)?, true, None),
        time: 1.,
    };
    t.frame(vec![]);
    t.frame(vec![]);
    assert_eq!(t.studio.active, 1);
    assert_eq!(t.studio.ui.tab, 3);
    assert!(
        t.ctx
            .data(|d| d.get_temp::<Pos2>(Id::new(("comando-testo", "B"))))
            .is_some(),
        "La barra Carattere deve essere disponibile anche prima di aprire un editor"
    );
    Ok(t)
}

fn word_text_index(t: &Pilot, text: &str) -> Result<usize> {
    let page = t
        .studio
        .engine
        .preview(t.studio.current().history.current(), 0)?;
    page.items
        .iter()
        .position(|item| matches!(&item.kind, Kind::Text(value) if value == text))
        .ok_or_else(|| format!("Riga {text:?} assente dal PDF").into())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn barra_word_formatta_la_riga_selezionata_in_un_solo_annulla() -> Result<()> {
    let mut t = word_bar_pilot()?;
    let original = t.studio.current().history.current().clone();
    let original_style = t.studio.engine.style_at(&original, 0, 6)?;
    assert_eq!(original_style.size, 21.);
    assert!(!original_style.face.bold());
    t.studio.action(&t.ctx, Action::Pick(6, false))?;
    t.frame(vec![]);
    assert!(t.studio.selected.is_some());
    assert!(
        t.studio.edit.is_none(),
        "Il clic semplice non deve aprire l’editor"
    );

    t.tool("B");
    t.ok();
    assert!(
        t.studio.edit.is_some(),
        "Il comando B deve aprire la modifica della riga selezionata"
    );
    assert!(t.studio.ui.style.face.bold());
    t.tool("underline");
    t.tool("font-grow");
    t.ok();
    assert!(t.studio.edit.as_ref().unwrap().marks[2]);
    assert_eq!(t.studio.ui.style.size, 22.);
    assert!(
        Arc::ptr_eq(&original, t.studio.current().history.current()),
        "Le scelte della barra non devono creare revisioni prima della conferma"
    );
    assert!(!t.studio.current().history.can_undo());

    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert!(t.studio.edit.is_none());
    let index = word_text_index(&t, "Roma")?;
    let styled = t.studio.current().history.current();
    let style = t.studio.engine.style_at(styled, 0, index)?;
    assert!(style.face.bold());
    assert_eq!(style.size, 22.);
    assert_eq!(
        t.studio.engine.line_geometry(styled, 0, index)?.marks,
        [false, false, true]
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(
        !t.studio.current().history.can_undo(),
        "La formattazione deve essere un’unica operazione"
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn barra_word_prepara_lo_stile_per_una_nuova_riga() -> Result<()> {
    let mut t = word_bar_pilot()?;
    let original = t.studio.current().history.current().clone();
    let other_document = t.studio.docs[0].history.current().clone();
    let original_count = t.studio.engine.object_count(&original, 0)?;
    assert!(t.studio.selected.is_none());
    assert!(t.studio.edit.is_none());
    t.tool("B");
    t.tool("underline");
    t.ok();
    let prepared = t.studio.ui.style;
    assert!(prepared.face.bold());
    assert_eq!(t.studio.ui.next_marks, [false, false, true]);
    assert!(
        t.studio.edit.is_none(),
        "Preparare uno stile non deve creare una riga"
    );
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());

    t.studio.action(&t.ctx, Action::AddText([60., 160.]))?;
    t.frame(vec![]);
    t.frame(vec![Event::Text("Nuova città di Forlì".into())]);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert!(t.studio.edit.is_none());
    let index = word_text_index(&t, "Nuova città di Forlì")?;
    let current = t.studio.current().history.current();
    assert_eq!(
        t.studio.engine.object_count(current, 0)?,
        original_count + 1
    );
    let applied = t.studio.engine.style_at(current, 0, index)?;
    assert!(applied.face.bold());
    assert_eq!(applied.size, prepared.size);
    assert_eq!(
        t.studio.engine.line_geometry(current, 0, index)?.marks,
        [false, false, true]
    );
    assert!(Arc::ptr_eq(
        &other_document,
        t.studio.docs[0].history.current()
    ));

    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    assert!(!t.studio.current().history.can_undo());
    assert!(t
        .studio
        .engine
        .find(t.studio.current().history.current(), "Nuova città di Forlì")?
        .is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn classico_e_vetro_conservano_tutte_le_barre_e_i_controlli() -> Result<()> {
    fn frame_at(pilot: &mut Pilot, width: f32) {
        pilot.time += 0.035;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 930.))),
            time: Some(pilot.time),
            ..Default::default()
        };
        let _ = pilot.ctx.run(input, |ctx| pilot.studio.draw(ctx));
    }
    fn snapshot(
        pilot: &mut Pilot,
        mode: appearance::ThemeMode,
        width: f32,
        dark: bool,
    ) -> Vec<(String, Rect)> {
        pilot
            .studio
            .ui
            .appearance
            .set_appearance(mode, dark)
            .unwrap();
        for _ in 0..3 {
            frame_at(pilot, width);
        }
        pilot.ok();
        appearance::layout(&pilot.ctx)
    }
    let mut pilot = gesture_pilot()?;
    for width in [1440., 1100., 2560., 850.] {
        for (tab, module) in MODULES.iter().enumerate() {
            pilot.studio.action(&pilot.ctx, Action::Tab(tab))?;
            let original = pilot.studio.current().history.current().clone();
            let classic = snapshot(&mut pilot, appearance::ThemeMode::Classic, width, false);
            let glass = snapshot(&mut pilot, appearance::ThemeMode::Glass, width, false);
            assert_eq!(
                classic,
                snapshot(&mut pilot, appearance::ThemeMode::Classic, width, true)
            );
            assert_eq!(
                glass,
                snapshot(&mut pilot, appearance::ThemeMode::Glass, width, true)
            );
            assert!(
                classic.len() > 25,
                "Copertura incompleta della scheda {}",
                module
            );
            assert_eq!(
                classic, glass,
                "Nomi, ordine o riquadri modificati: {} a {width}px",
                module
            );
            assert!(Arc::ptr_eq(
                &original,
                pilot.studio.current().history.current()
            ));
        }
    }
    // Anche i campi del pannello immagine e la barra contestuale restano fermi.
    let mut picture = image_test_pilot()?;
    let image = image_test_picture();
    picture.studio.insert_image(
        &picture.ctx,
        &image,
        studio_pdf::image_layout::ImageInfo::from_image(&image),
    )?;
    for width in [1440., 1100., 2560., 850.] {
        let classic = snapshot(&mut picture, appearance::ThemeMode::Classic, width, false);
        assert!(classic.iter().any(|(name, _)| name == "Larghezza immagine"));
        let glass = snapshot(&mut picture, appearance::ThemeMode::Glass, width, false);
        assert_eq!(classic, glass, "Pannello immagine modificato a {width}px");
        assert_eq!(
            classic,
            snapshot(&mut picture, appearance::ThemeMode::Classic, width, true)
        );
        assert_eq!(
            glass,
            snapshot(&mut picture, appearance::ThemeMode::Glass, width, true)
        );
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn modalita_scura_indipendente_dallo_stile_e_dalla_bozza() -> Result<()> {
    let mut t = gesture_pilot()?;
    let original = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::Pick(6, true))?;
    t.studio.edit.as_mut().unwrap().new = "Bozza intatta".into();
    t.studio.action(&t.ctx, Action::Cmd("settings"))?;
    for _ in 0..10 {
        t.frame(vec![]);
    }
    t.tool("Modalità scura");
    assert!(appearance::dark(&t.ctx));
    t.tool("Liquid Glass");
    assert_eq!(appearance::current(&t.ctx), appearance::ThemeMode::Glass);
    assert!(appearance::dark(&t.ctx));
    t.tool("Classico");
    assert_eq!(appearance::current(&t.ctx), appearance::ThemeMode::Classic);
    assert!(appearance::dark(&t.ctx));
    t.tool("Modalità scura");
    assert!(!appearance::dark(&t.ctx));
    assert_eq!(t.studio.edit.as_ref().unwrap().new, "Bozza intatta");
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.ok();
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn barra_stretta_primo_e_ultimo_comando_interamente_visibili() -> Result<()> {
    let mut t = gesture_pilot()?;
    t.studio
        .ui
        .appearance
        .set_appearance(appearance::ThemeMode::Glass, true)?;
    for width in [850., 1024., 1280.] {
        for (tab, entries) in catalog::BARS.iter().enumerate() {
            t.studio.action(&t.ctx, Action::Tab(tab))?;
            for (offset, name) in [
                (0., entries[0].label),
                (f32::MAX, entries.last().unwrap().label),
            ] {
                t.studio.ui.ribbon_scroll[tab] = offset;
                for _ in 0..3 {
                    t.time += 0.035;
                    let input = RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                        time: Some(t.time),
                        ..Default::default()
                    };
                    let _ = t.ctx.run(input, |ctx| t.studio.draw(ctx));
                }
                let layout = appearance::layout(&t.ctx);
                let (hit, text) = {
                    let mut rects = layout
                        .iter()
                        .filter(|(title, r)| title == name && r.top() >= 88. && r.bottom() <= 138.)
                        .map(|(_, r)| *r);
                    (rects.next().unwrap(), rects.next().unwrap())
                };
                assert!(
                    hit.expand(0.5).contains_rect(text),
                    "{name} @ {width}: {hit:?} vs {text:?}"
                );
                let search = layout.iter().find(|(title, _)| title == "Cerca").unwrap().1;
                for title in MODULES {
                    let r = layout
                        .iter()
                        .find(|(label, r)| label == title && r.top() > 48. && r.bottom() <= 87.)
                        .unwrap()
                        .1;
                    assert!(
                        r.right() <= search.left(),
                        "{title} @ {width}: {r:?} vs {search:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn paragrafo_anteprima_con_invii_salvataggio_e_annulla() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    let original = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::AddText([32., 720.]))?;
    t.frame(vec![]);
    t.frame(vec![]);
    t.tool("paragrafo");
    t.frame(vec![]);
    assert!(t.studio.edit.as_ref().unwrap().is_paragraph());
    t.frame(vec![Event::Text("Viaggio in barca".into())]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.frame(vec![Event::Text("Città di Forlì".into())]);
    let edit = t.studio.edit.as_ref().unwrap();
    assert_eq!(edit.new, "Viaggio in barca\nCittà di Forlì");
    assert!(edit.texture().is_some(), "{:?}", edit.problem());
    let saved = serde_json::to_vec(&edit.persisted(t.studio.ui.style))?;
    let restored = Edit::resume(
        &serde_json::from_slice(&saved)?,
        &t.studio.engine,
        t.studio.current(),
    )?;
    assert!(restored.is_paragraph());
    assert_eq!(restored.new, edit.new);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    let proposed = edit
        .finish(&t.studio.engine, t.studio.current(), t.studio.ui.style)?
        .unwrap();
    t.tool("paragrafo-applica");
    t.ok();
    assert!(t.studio.edit.is_none());
    assert!(Arc::ptr_eq(&proposed, t.studio.current().history.current()));
    let view = t.studio.view.as_ref().unwrap();
    assert_eq!(view.items.len(), 2);
    assert!(matches!(&view.items[1].kind,Kind::Text(s) if s=="Città di Forlì"));
    assert!(view.items[0].bounds[1] > view.items[1].bounds[3]);
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.frame(vec![]);
    t.frame(vec![]);
    t.tool("paragrafo");
    t.frame(vec![]);
    t.tool("paragrafo-unisci");
    t.frame(vec![]);
    let edit = t.studio.edit.as_mut().unwrap();
    assert_eq!(edit.new, "Viaggio in barca Città di Forlì");
    edit.new = "Percorso riveduto".into();
    t.frame(vec![]);
    let edit = t.studio.edit.as_ref().unwrap();
    assert!(edit.problem().is_none(), "{:?}", edit.problem());
    t.studio.action(&t.ctx, Action::Replace)?;
    let view = t.studio.view.as_ref().unwrap();
    assert_eq!(view.items.len(), 1);
    assert!(matches!(&view.items[0].kind,Kind::Text(s) if s=="Percorso riveduto"));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&proposed, t.studio.current().history.current()));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn paragrafo_metriche_pdf_allineamento_stili_e_limiti() -> Result<()> {
    use studio_pdf::{Alignment, Paragraph, ParagraphEdit};
    let engine = Engine::load(&library()?)?;
    let blank = engine.blank()?;
    let style = TextStylePdf {
        face: Typeface::Bold,
        size: 16.,
        rgb: [25, 85, 200],
    };
    let first = engine.insert_text(&blank, 0, [45., 750.], "Prima", style)?;
    let second = engine.insert_text(&first, 0, [45., 730.], "Seconda", style)?;
    let other = engine.insert_text(&second, 0, [45., 50.], "Invariato", style)?;
    let marked = engine.set_line_marks(other, 0, 0, [true, false, false])?;
    let mut options = Paragraph::new(115.);
    options.following.push((1, "Seconda".into()));
    options.alignment = Alignment::Right;
    options.spacing = 1.5;
    let write = |opts: &Paragraph, text: &str| {
        engine.edit_paragraph(
            &marked,
            0,
            ParagraphEdit {
                options: opts,
                original: Some((0, "Prima")),
                anchor: [45., 750.],
                text,
                style,
                highlight_rgb: studio_pdf::HIGHLIGHT_RGB,
                marks: [false, true, true],
            },
        )
    };
    let text = "Nuovo testo in italiano\n\nPietà";
    let (result, layout) = write(&options, text)?;
    let view = engine.preview(&result, 0)?;
    assert!(view.items.len() >= 4);
    assert!(matches!(&view.items[0].kind,Kind::Text(s) if s=="Invariato"));
    let mut words = vec![];
    for (i, item) in view.items.iter().enumerate().skip(1) {
        let Kind::Text(s) = &item.kind else {
            panic!("Riga assente")
        };
        words.push(s.as_str());
        assert!((item.bounds[2] - 160.).abs() < 1., "{:?}", item.bounds);
        assert!(item.bounds[0] >= 44.9 && item.bounds[1] >= layout.bounds[1] - 0.01);
        let save_style = engine.style_at(&result, 0, i)?;
        assert_eq!(save_style.face, style.face);
        assert_eq!(save_style.rgb, style.rgb);
        assert_eq!(
            engine.line_geometry(&result, 0, i)?.marks,
            [false, true, true]
        );
    }
    assert_eq!(words.join(" "), text.replace("\n\n", " "));
    let last = view.items.len() - 1;
    let drop = engine.line_geometry(&result, 0, last - 1)?.anchor[1]
        - engine.line_geometry(&result, 0, last)?.anchor[1];
    assert!((drop - 48.).abs() < 0.1);
    options.alignment = Alignment::Center;
    options.width = 37.;
    let (long, _) = write(&options, "Lunghissimaparola")?;
    let rows = engine
        .preview(&long, 0)?
        .items
        .into_iter()
        .skip(1)
        .map(|item| {
            if let Kind::Text(s) = item.kind {
                s
            } else {
                panic!()
            }
        })
        .collect::<String>();
    assert_eq!(rows, "Lunghissimaparola");
    assert!(write(&options, &("\n".repeat(90) + "Testo")).is_err());
    options.following[0].1 = "Sbagliata".into();
    assert!(write(&options, text).is_err());
    options.width = f32::NAN;
    assert!(write(&options, text).is_err());
    assert_eq!(engine.object_count(&marked, 0)?, 3);
    Ok(())
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "richiede PDFIUM_LIB e font di macOS"]
fn paragrafo_alternativa_font_con_anteprima_senza_applicazione_implicita() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    let original = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::AddText([32., 640.]))?;
    t.frame(vec![]);
    let value = "Saldo 25 €";
    t.frame(vec![Event::Text(value.into())]);
    t.frame(vec![]);
    let edit = t.studio.edit.as_ref().unwrap();
    let font = edit
        .alternative()
        .ok_or("Manca alternativa compatibile con il simbolo euro.")?;
    assert!(matches!(font, Typeface::System(_)));
    assert!(edit.problem().is_some());
    assert_eq!(t.studio.ui.style.face, Typeface::Regular);
    t.tool("font-alternativo");
    t.frame(vec![]);
    assert_eq!(t.studio.ui.style.face, font);
    let edit = t.studio.edit.as_ref().unwrap();
    assert!(edit.texture().is_some(), "{:?}", edit.problem());
    assert_eq!(edit.new, value);
    t.tool("paragrafo");
    t.frame(vec![]);
    let s = "Saldo 25 €\nLunedì • 20 €";
    t.studio.edit.as_mut().unwrap().new = s.into();
    t.frame(vec![]);
    let edit = t.studio.edit.as_ref().unwrap();
    assert!(edit.texture().is_some(), "{:?}", edit.problem());
    let saved = serde_json::to_vec(&edit.persisted(t.studio.ui.style))?;
    let after = Edit::resume(
        &serde_json::from_slice(&saved)?,
        &t.studio.engine,
        t.studio.current(),
    )?;
    assert!(after.is_paragraph());
    assert_eq!(after.new, s);
    let result = after
        .finish(&t.studio.engine, t.studio.current(), t.studio.ui.style)?
        .unwrap();
    let view = t.studio.engine.preview(&result, 0)?;
    assert_eq!(view.items.len(), 2);
    assert!(matches!(&view.items[0].kind,Kind::Text(row) if row==value));
    assert!(matches!(&view.items[1].kind,Kind::Text(row) if row=="Lunedì • 20 €"));
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.studio.action(&t.ctx, Action::Clear)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_lock_survives_text_revision() -> Result<()> {
    use studio_pdf::image_layout::ImageInfo;
    let mut t = image_test_pilot()?;
    let base = t.studio.engine.insert_text(
        t.studio.current().history.current(),
        0,
        [42., 724.],
        "Prima",
        TextStylePdf::default(),
    )?;
    t.studio.open_doc(&t.ctx, "Campione", base)?;
    let image = image_test_picture();
    t.studio
        .insert_image(&t.ctx, &image, ImageInfo::from_image(&image))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let object = t.studio.selected.as_ref().unwrap().indices()[0];
    let initial = selected_image_bounds(&t);
    t.tool("Blocca dimensioni");
    assert!(t.studio.ui.image_edit.as_ref().unwrap().locked);
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.frame(vec![]);
    t.studio.action(&t.ctx, Action::Pick(object, false))?;
    t.frame(vec![]);
    t.frame(vec![]);
    assert!(t.studio.ui.image_edit.as_ref().unwrap().locked);
    t.studio.action(&t.ctx, Action::Pick(0, true))?;
    t.studio.edit.as_mut().unwrap().new = "Dopo".into();
    t.studio.action(&t.ctx, Action::Replace)?;
    t.frame(vec![]);
    let after = t
        .studio
        .view
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|o| matches!(o.kind, Kind::Image))
        .unwrap();
    assert_eq!(after, object);
    t.studio.action(&t.ctx, Action::Pick(after, false))?;
    t.frame(vec![]);
    t.frame(vec![]);
    assert_eq!(initial, selected_image_bounds(&t));
    assert!(t.studio.ui.image_edit.as_ref().unwrap().locked);
    let handle = selected_image_screen(&t).expand(3.).right_center();
    t.drag(handle, handle + vec2(36., 0.));
    t.ok();
    let dest = selected_image_bounds(&t);
    assert_eq!(initial, dest);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn paragrafo_stile_sulla_parola_e_recupero() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::AddText([32., 720.]))?;
    t.frame(vec![]);
    t.frame(vec![]);
    t.tool("paragrafo");
    t.frame(vec![]);
    t.frame(vec![Event::Text("Città di Roma oggi".into())]);
    let mut state = egui::text_edit::TextEditState::load(&t.ctx, live::editor_id()).unwrap();
    state.cursor.set_char_range(Some(text::CCursorRange::two(
        text::CCursor::new(9),
        text::CCursor::new(13),
    )));
    state.store(&t.ctx, live::editor_id());
    t.frame(vec![]);
    t.tool("B");
    t.tool("underline");
    scegli_colore(&mut t, "text-color", "swatch-0069DC");
    scegli_colore(&mut t, "marker-color", "swatch-52DAB3");
    t.frame(vec![]);
    let edit = t.studio.edit.as_ref().unwrap();
    assert!(edit.texture().is_some(), "{:?}", edit.problem());
    let saved = serde_json::to_vec(&edit.persisted(t.studio.ui.style))?;
    let restored = Edit::resume(
        &serde_json::from_slice(&saved)?,
        &t.studio.engine,
        t.studio.current(),
    )?;
    let engine = &t.studio.engine;
    let bytes = restored
        .finish(engine, t.studio.current(), t.studio.ui.style)?
        .unwrap();
    let preview = engine.preview(&bytes, 0)?;
    assert_eq!(preview.items.len(), 3);
    for (i, s) in ["Città di", "Roma", "oggi"].iter().enumerate() {
        assert!(matches!(&preview.items[i].kind,Kind::Text(word) if word.trim_end()==*s));
        assert_eq!(
            engine.style_at(&bytes, 0, i)?.face == Typeface::Bold,
            i == 1
        );
        assert_eq!(
            engine.style_at(&bytes, 0, i)?.rgb,
            if i == 1 {
                [0, 105, 220]
            } else {
                TextStylePdf::default().rgb
            }
        );
        let line = engine.line_geometry(&bytes, 0, i)?;
        assert_eq!(line.marks, [i == 1, false, i == 1]);
        if i == 1 {
            assert_eq!(line.highlight_rgb, [82, 218, 179]);
        }
        if i > 0 {
            assert!(preview.items[i - 1].bounds[2] < preview.items[i].bounds[0]);
        }
    }
    t.tool("paragrafo-applica");
    t.ok();
    assert!(t.studio.edit.is_none());
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 3);
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(t.studio.view.as_ref().unwrap().items.is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn relink_photo_ratio_immediately_on_drag() -> Result<()> {
    use studio_pdf::image_layout::ImageInfo;
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    t.studio
        .insert_image(&t.ctx, &image, ImageInfo::from_image(&image))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let initial = selected_image_bounds(&t);
    t.tool("Mantieni proporzioni");
    assert!(!t.studio.ui.image_edit.as_ref().unwrap().proportions);
    t.tool("Larghezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("80".into())]);
    t.frame(vec![]);
    t.tool("Applica immagine");
    t.ok();
    t.frame(vec![]);
    let square = selected_image_bounds(&t);
    let sizes = |r: [f32; 4]| (r[2] - r[0], r[3] - r[1]);
    assert_eq!(sizes(initial), (160., 80.));
    assert_eq!(sizes(square), (80., 80.));
    t.tool("Mantieni proporzioni");
    assert!(t.studio.ui.image_edit.as_ref().unwrap().proportions);

    let edge = selected_image_screen(&t).expand(3.).right_center();
    t.drag(edge, edge + vec2(36., 0.));
    t.ok();
    let dest = sizes(selected_image_bounds(&t));
    assert!(dest.0 > 81. && (dest.0 / dest.1 - 2.).abs() < 0.001);
    assert!(t.studio.ui.image_edit.as_ref().unwrap().proportions);
    t.tool("Mantieni proporzioni");
    t.tool("Mantieni proporzioni");
    t.tool("Applica immagine");
    t.ok();
    t.frame(vec![]);
    let rect = sizes(selected_image_bounds(&t));
    let edge = selected_image_screen(&t).expand(3.).right_center();
    t.drag(edge, edge + vec2(36., 0.));
    t.ok();
    let dest = sizes(selected_image_bounds(&t));
    assert!(dest.0 > rect.0 && (dest.0 / dest.1 - 2.).abs() < 0.001);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn paragrafo_giustificato_rientri_elenchi() -> Result<()> {
    use studio_pdf::{Alignment, ListKind, Paragraph, ParagraphEdit};
    let engine = Engine::load(&library()?)?;
    let doc = engine.blank()?;
    let style = TextStylePdf {
        face: Typeface::Regular,
        size: 14.,
        rgb: [15, 30, 45],
    };
    let mut options = Paragraph::new(220.);
    options.alignment = Alignment::Justify;
    options.indent = 12.;
    options.right_indent = 10.;
    options.first_indent = 8.;
    for list in [ListKind::Number, ListKind::Bullet] {
        options.list = list;
        let (bytes, _) = engine.edit_paragraph(
            &doc,
            0,
            ParagraphEdit {
                options: &options,
                original: None,
                anchor: [45., 720.],
                style,
                highlight_rgb: studio_pdf::HIGHLIGHT_RGB,
                marks: [false; 3],
                text: "Una bella giornata di sole in cima alla montagna\nSeconda voce",
            },
        )?;
        let view = engine.preview(&bytes, 0)?;
        assert!(view.items.len() > 5);
        let marker = if list == ListKind::Number {
            "1."
        } else {
            "•"
        };
        assert!(matches!(&view.items[0].kind,Kind::Text(s) if s.trim_end()==marker));
        assert!(view.items[0].bounds[0] >= 64.9);
        assert!(view.items.iter().any(|o| (o.bounds[2] - 255.).abs() < 1.));
        assert!(view.items.iter().all(|o| o.bounds[2] < 256.));
    }
    Ok(())
}

#[test]
fn paragrafo_intervalli_unicode_dopo_modifica() -> Result<()> {
    use studio_pdf::{InlineStyle, Paragraph};
    let mut p = Paragraph::new(200.);
    let base = InlineStyle {
        style: TextStylePdf {
            face: Typeface::Regular,
            size: 11.,
            rgb: [20, 40, 60],
        },
        highlight_rgb: studio_pdf::HIGHLIGHT_RGB,
        marks: [false; 3],
    };
    let alt = InlineStyle {
        style: TextStylePdf {
            face: Typeface::TimesBoldItalic,
            size: 17.,
            rgb: [230, 50, 5],
        },
        highlight_rgb: studio_pdf::HIGHLIGHT_RGB,
        marks: [true, false, true],
    };
    let mut seq = vec![base; 12];
    seq[6..10].fill(alt);
    p.set_styles(&seq, base);
    p.rebase("Città Roma x", "La città Roma x", base);
    p.rebase("La città Roma x", "La città Napoli x", base);
    let restored: Paragraph = serde_json::from_slice(&serde_json::to_vec(&p)?)?;
    assert!(restored.valid_runs(17));
    for i in 0..17 {
        assert!(restored.style_at(i, base) == if (9..15).contains(&i) { alt } else { base });
    }
    assert!(!restored.valid_runs(12));
    Ok(())
}

fn photo_drag_page(t: &mut Pilot) -> Result<(Snapshot, Canvas)> {
    let engine = &t.studio.engine;
    let text = engine.insert_text(
        t.studio.current().history.current(),
        0,
        [196., 398.],
        "Testo fermo",
        TextStylePdf::default(),
    )?;
    let image = image_test_picture();
    let behind = engine.add_image(&text, 0, [191., 382., 351., 462.], &image)?;
    let page = engine.add_image(&behind, 0, [120., 360., 280., 440.], &image)?;
    t.studio
        .open_doc(&t.ctx, "Foto sovrapposte", page.clone())?;
    t.frame(vec![]);
    t.frame(vec![]);
    let rect = t.studio.ui.sheet_rect.unwrap();
    let scale = rect.width() / t.studio.view.as_ref().unwrap().points.x;
    Ok((
        page,
        Canvas {
            origin: Vec2::ZERO,
            rotation: 0,
            rect,
            scale,
        },
    ))
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascinamento_foto_isola_quella_in_primo_piano_anche_dopo_un_riquadro() -> Result<()> {
    for case in [
        "diretto",
        "altra foto",
        "riquadro",
        "rapido",
        "allineamento",
    ] {
        let mut t = image_test_pilot()?;
        let (original, canvas) = photo_drag_page(&mut t)?;
        let before = t.studio.engine.preview(&original, 0)?.items;
        assert_eq!(before.len(), 3);
        match case {
            "riquadro" => {
                t.studio
                    .action(&t.ctx, Action::Box([190., 380., 270., 430.]))?;
                assert_eq!(t.studio.selected.as_ref().unwrap().count(), 3);
            }
            "altra foto" => {
                t.studio.action(&t.ctx, Action::Pick(1, false))?;
                t.frame(vec![]);
                t.frame(vec![]);
            }
            _ => {}
        }
        let canvas = Canvas {
            origin: Vec2::ZERO,
            rotation: 0,
            rect: t.studio.ui.sheet_rect.unwrap(),
            ..canvas
        };
        let start = canvas.screen(before[2].bounds).center() + vec2(16., 0.);
        let end = start + vec2(60., -24.) * canvas.scale;
        if case == "rapido" {
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::ALT,
            };
            t.frame(vec![
                Event::PointerMoved(start),
                button(start, true),
                Event::PointerMoved(end),
                button(end, false),
                Event::PointerMoved(start),
            ]);
            t.frame(vec![]);
        } else if case == "allineamento" {
            t.drag(start, end);
        } else {
            t.drag_with_modifiers(start, end, Modifiers::ALT);
        }
        t.ok();
        let saved = t.studio.current().history.current().clone();
        let after = t.studio.engine.preview(&saved, 0)?.items;
        assert_eq!(after.len(), before.len());
        // Senza Opzione la guida allinea la foto a quella sottostante, a 2 pt.
        let dy = if case == "allineamento" { 22. } else { 24. };
        for (i, (old, new)) in before.iter().zip(&after).enumerate() {
            let delta = if i == 2 { [60., dy, 60., dy] } else { [0.; 4] };
            for ((a, b), d) in old.bounds.into_iter().zip(new.bounds).zip(delta) {
                assert!(
                    (b - a - d).abs() < 0.01,
                    "{case}, oggetto {i}: {:?} -> {:?}",
                    old.bounds,
                    new.bounds
                );
            }
        }
        assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[2]);
        assert_eq!(t.studio.ui.image_edit.as_ref().unwrap().object, 2);
        t.shortcut(Key::Z, Modifiers::COMMAND);
        t.ok();
        assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
        t.shortcut(Key::Y, Modifiers::COMMAND);
        t.ok();
        assert!(Arc::ptr_eq(&saved, t.studio.current().history.current()));
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn frecce_spostano_solo_la_selezione_e_la_mantengono_tra_due_pressioni() -> Result<()> {
    use Element::Item;
    let mut t = image_test_pilot()?;
    let text = t.studio.engine.insert_text(
        t.studio.current().history.current(),
        0,
        [72., 540.],
        "Titolo",
        TextStylePdf::default(),
    )?;
    let image =
        t.studio
            .engine
            .add_image(&text, 0, [180., 330., 340., 410.], &image_test_picture())?;
    let mut doc = lopdf::Document::load_mem(&image)?;
    let page = doc.get_pages()[&1];
    let mut content = doc.get_page_content(page)?;
    content.extend_from_slice(
        b"\nq 0 0 1 rg 360 200 50 50 re f 1 g 370 210 8 8 re f 388 230 8 8 re f Q",
    );
    let stream = doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), content));
    doc.get_dictionary_mut(page)?.set("Contents", stream);
    let mut bytes = vec![];
    doc.save_to(&mut bytes)?;
    let original: Snapshot = bytes.into();
    let before = t.studio.engine.preview(&original, 0)?;
    let badge = before.graphics[0].element();
    assert_eq!(before.items.len(), 5);
    for (selected, group) in [
        (vec![Item(0)], false),
        (vec![Item(1)], false),
        (vec![badge.clone()], false),
        (vec![Item(0), Item(1)], false),
        (vec![Item(1), badge.clone()], true),
    ] {
        t.studio.open_doc(&t.ctx, "Spostamento", original.clone())?;
        t.studio.action(&t.ctx, Action::Tab(3))?;
        t.studio
            .action(&t.ctx, Action::SelectElements(selected.clone()))?;
        if group {
            t.studio.action(&t.ctx, Action::Cmd("group-objects"))?;
        }
        t.frame(vec![]);
        t.frame(vec![]);
        for (key, modifiers, dy) in [
            (Key::ArrowRight, Modifiers::NONE, 0.),
            (Key::ArrowDown, Modifiers::SHIFT, -10.),
        ] {
            t.shortcut(key, modifiers);
            t.ok();
            assert_eq!(t.studio.current().page, 0);
            assert_eq!(t.studio.elements(), selected);
            assert_eq!(t.studio.group_selected(), group);
            let after = &t.studio.view.as_ref().unwrap().items;
            assert_eq!(after.len(), before.items.len());
            for (i, (a, b)) in before.items.iter().zip(after).enumerate() {
                let element = if i < 2 { Item(i) } else { badge.clone() };
                let delta = if selected.contains(&element) {
                    [1., dy, 1., dy]
                } else {
                    [0.; 4]
                };
                for ((x, y), d) in a.bounds.into_iter().zip(b.bounds).zip(delta) {
                    assert!(
                        (y - x - d).abs() < 0.01,
                        "{selected:?} {key:?} {i} {x} {y} {d}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn frecce_rispettano_editor_tavolozza_e_campi_delle_proprieta() -> Result<()> {
    for context in ["scrittura", "tavolozza", "misure"] {
        let mut t = image_test_pilot()?;
        let original = t.studio.engine.insert_text(
            t.studio.current().history.current(),
            0,
            [72., 540.],
            "Prova",
            TextStylePdf::default(),
        )?;
        t.studio.open_doc(&t.ctx, "Controlli", original.clone())?;
        t.studio.action(&t.ctx, Action::Tab(3))?;
        t.studio
            .action(&t.ctx, Action::Pick(0, context == "scrittura"))?;
        if context == "misure" {
            t.studio.action(&t.ctx, Action::Cmd("properties"))?;
        }
        t.frame(vec![]);
        t.frame(vec![]);
        match context {
            "tavolozza" => {
                t.tool("text-color");
                assert!(Popup::is_any_open(&t.ctx));
            }
            "misure" => {
                t.tool("Larghezza testo");
                assert!(t.ctx.wants_keyboard_input());
            }
            _ => assert!(t.studio.edit.is_some()),
        }
        t.shortcut(Key::ArrowLeft, Modifiers::NONE);
        t.ok();
        assert!(
            Arc::ptr_eq(&original, t.studio.current().history.current()),
            "{context}"
        );
        assert_eq!(t.studio.elements(), [Element::Item(0)], "{context}");
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn guide_dinamiche_allineano_un_solo_asse_e_opzione_lascia_libero_il_trascinamento() -> Result<()> {
    for (selected, dx, modifiers, expected_x) in [
        (false, 2., Modifiers::NONE, 0.),
        (true, -2., Modifiers::NONE, 0.),
        (true, -2., Modifiers::ALT, -2.),
        (false, 9., Modifiers::NONE, 9.),
    ] {
        let mut t = image_test_pilot()?;
        let original = t.studio.engine.add_image(
            t.studio.current().history.current(),
            0,
            [90., 460., 210., 520.],
            &image_test_picture(),
        )?;
        t.studio.open_doc(&t.ctx, "Guide", original.clone())?;
        if selected {
            t.studio.action(&t.ctx, Action::Pick(0, false))?;
        }
        t.frame(vec![]);
        t.frame(vec![]);
        let rect = t.studio.ui.sheet_rect.unwrap();
        let view = t.studio.view.as_ref().unwrap();
        let canvas = Canvas {
            origin: Vec2::ZERO,
            rotation: 0,
            rect,
            scale: rect.width() / view.points.x,
        };
        let source = canvas.screen(view.items[0].bounds);
        let start = source.center();
        let end = rect.center() + vec2(dx, 86.);
        t.drag_with_modifiers(start, end, modifiers);
        t.ok();
        // Il pannello foto può aprirsi dopo il rilascio, quindi il confronto
        // usa l'origine e la scala al momento del trascinamento.
        let target = canvas.screen(selected_image_bounds(&t));
        let offset = target.center() - rect.center();
        assert!(
            (offset.x - expected_x).abs() < 0.01,
            "{selected} {dx} {modifiers:?} {offset:?}"
        );
        assert!((offset.y - 86.).abs() < 0.01);
        assert!((source.size() - target.size()).length() < 0.01);
        t.shortcut(Key::Z, Modifiers::COMMAND);
        assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascinamento_foto_rispetta_un_gruppo_esplicito() -> Result<()> {
    let mut t = image_test_pilot()?;
    let (_, canvas) = photo_drag_page(&mut t)?;
    t.studio
        .action(&t.ctx, Action::Box([190., 420., 270., 430.]))?;
    t.studio.action(&t.ctx, Action::Cmd("group-objects"))?;
    t.studio.action(&t.ctx, Action::Clear)?;
    t.frame(vec![]);
    let initial = t.studio.current().history.current().clone();
    let items = t.studio.engine.preview(&initial, 0)?.items;
    let start = canvas.screen(items[2].bounds).center();
    t.drag(start, start + vec2(30., 0.) * canvas.scale);
    t.ok();
    let sel = t.studio.selected.as_ref().unwrap();
    assert!(sel.is_group());
    assert_eq!(sel.indices(), &[1, 2]);
    for (i, item) in t.studio.view.as_ref().unwrap().items.iter().enumerate() {
        let dx = if i == 0 { 0. } else { 30. };
        assert!((item.bounds[0] - items[i].bounds[0] - dx).abs() < 0.01);
    }
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert!(Arc::ptr_eq(&initial, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn trascinamento_della_foto_con_didascalia_lascia_fermo_il_testo() -> Result<()> {
    let mut t = image_test_pilot()?;
    let image = t.studio.engine.add_image(
        t.studio.current().history.current(),
        0,
        [100., 350., 300., 450.],
        &image_test_picture(),
    )?;
    let page = t.studio.engine.insert_text(
        &image,
        0,
        [157., 398.],
        "Didascalia",
        TextStylePdf::default(),
    )?;
    t.studio
        .open_doc(&t.ctx, "Immagine e testo", page.clone())?;
    t.frame(vec![]);
    t.frame(vec![]);
    let rect = t.studio.ui.sheet_rect.unwrap();
    let view = t.studio.view.as_ref().unwrap();
    let canvas = Canvas {
        origin: Vec2::ZERO,
        rotation: 0,
        rect,
        scale: rect.width() / view.points.x,
    };
    let label = view.items[1].bounds;
    let start = canvas.screen(label).center();
    t.drag(start, start + vec2(32., -16.));
    t.ok();
    assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[0]);
    assert_eq!(t.studio.view.as_ref().unwrap().items[1].bounds, label);
    assert!((selected_image_bounds(&t)[0] - 140.).abs() < 0.01);
    t.shortcut(Key::Z, Modifiers::COMMAND);
    t.ok();
    assert!(Arc::ptr_eq(&page, t.studio.current().history.current()));
    t.frame(vec![]);
    t.frame(vec![]);
    t.click(start.x, start.y);
    t.ok();
    assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[1]);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn selezione_con_modificatori_trascina_in_blocco_e_separa() -> Result<()> {
    let mut t = image_test_pilot()?;
    let (src, _) = photo_drag_page(&mut t)?;
    let spot = |t: &Pilot, x: f32| {
        let rect = t.studio.ui.sheet_rect.unwrap();
        let scale = rect.width() / t.studio.view.as_ref().unwrap().points.x;
        Canvas {
            origin: Vec2::ZERO,
            rotation: 0,
            rect,
            scale,
        }
        .screen([x, 401., x + 1., 402.])
        .center()
    };
    let click = |t: &mut Pilot, x, modifiers| {
        let pos = spot(t, x);
        for pressed in [true, false] {
            t.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ]);
        }
        for _ in 0..5 {
            t.frame(vec![]);
        }
        t.ok();
    };
    click(&mut t, 155., Modifiers::NONE);
    click(&mut t, 320., Modifiers::SHIFT);
    assert_eq!(t.studio.elements(), [Element::Item(1), Element::Item(2)]);
    click(&mut t, 320., Modifiers::COMMAND);
    assert_eq!(t.studio.elements(), [Element::Item(2)]);
    click(&mut t, 320., Modifiers::COMMAND);
    let xy = spot(&t, 155.);
    t.drag(xy, xy + vec2(16., 12.));
    t.ok();
    let before = t.studio.engine.preview(&src, 0)?;
    let after = t.studio.view.as_ref().unwrap();
    assert_eq!(before.items[0].bounds, after.items[0].bounds);
    let delta = |i: usize| after.items[i].bounds[0] - before.items[i].bounds[0];
    assert!(delta(1) > 1. && (delta(1) - delta(2)).abs() < 0.01);
    assert!(!t.studio.group_selected());
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert!(Arc::ptr_eq(&src, t.studio.current().history.current()));
    click(&mut t, 155., Modifiers::NONE);
    click(&mut t, 320., Modifiers::COMMAND);
    t.shortcut(Key::G, Modifiers::COMMAND);
    t.ok();
    assert!(t.studio.group_selected());
    t.shortcut(Key::Escape, Modifiers::NONE);
    click(&mut t, 320., Modifiers::NONE);
    assert!(t.studio.group_selected());
    t.shortcut(Key::G, Modifiers::COMMAND | Modifiers::SHIFT);
    t.ok();
    click(&mut t, 320., Modifiers::NONE);
    assert_eq!(t.studio.elements(), [Element::Item(1)]);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn impostazioni_e_divisione_isolano_scelte_e_tastiera() -> Result<()> {
    let mut t = gesture_pilot()?;
    let original = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::Cmd("settings"))?;
    for _ in 0..8 {
        t.frame(vec![]);
    }
    for (name, tab) in [
        ("Recupero automatico", 1usize),
        ("Versioni precedenti", 2),
        #[cfg(target_os = "macos")]
        ("Aggiornamenti", 3),
        ("Aspetto", 0),
    ] {
        t.tool(name);
        assert_eq!(
            t.ctx.data(|d| d.get_temp::<usize>(Id::new("settings-tab"))),
            Some(tab)
        );
    }
    let center = |label: &str| {
        t.ctx
            .data(|d| d.get_temp::<Pos2>(Id::new(("comando-testo", label))))
            .unwrap()
    };
    // 145 pt for the caption, 84 pt for a swatch, and the column gap.
    assert!(center("Ambra").x - center("Colore dei comandi").x >= 125.);
    assert!(center("Classico").x - center("Stile").x >= 118.);
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert!(!t.studio.ui.settings_open);
    t.studio.action(&t.ctx, Action::Cmd("split"))?;
    for _ in 0..12 {
        t.frame(vec![]);
    }
    for (choice, method) in [
        (1, "Parti di lunghezza fissa"),
        (2, "All’inizio di ogni segnalibro principale"),
        (0, "Dopo le pagine indicate"),
    ] {
        t.tool(method);
        assert_eq!(t.studio.ui.dialog.as_ref().unwrap().extra.choice, choice);
    }
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert!(t.studio.ui.dialog.is_none());
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.ok();
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn campo_firma_vuoto_si_sposta_si_rinomina_e_si_elimina_senza_perdere_altri_campi() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(7))?;
    for (name, y) in [("Firma del cliente", 515.), ("Firma del tecnico", 260.)] {
        t.studio.action(&t.ctx, Action::Cmd("sigfield"))?;
        t.studio
            .action(&t.ctx, Action::Paint("sigfield", [100., y, 270., y + 40.]))?;
        t.studio.ui.dialog.as_mut().unwrap().text = name.into();
        t.studio.action(&t.ctx, Action::Submit)?;
        assert!(!t.studio.view.as_ref().unwrap().read_only);
        t.frame(vec![]);
    }
    assert_eq!(t.studio.ui.signature_widget, Some(1));
    let rect = t.studio.ui.sheet_rect.unwrap();
    let scale = rect.width() / t.studio.view.as_ref().unwrap().points.x;
    let canvas = Canvas {
        origin: Vec2::ZERO,
        rotation: 0,
        rect,
        scale,
    };
    let fields = |t: &Pilot| t.studio.view.as_ref().unwrap().fields.clone();
    let check = |t: &Pilot, expected: [f32; 4]| {
        t.ok();
        let f = fields(t);
        assert_eq!(f.len(), 2);
        assert_eq!(f[1].rect, [100., 260., 270., 300.]);
        assert_eq!(f[1].name, "Firma del tecnico");
        assert_eq!(t.studio.ui.signature_widget, Some(0));
        for (x, y) in f[0].rect.into_iter().zip(expected) {
            assert!((x - y).abs() < 0.01, "{x} vs {y}");
        }
    };
    let a = canvas.screen(fields(&t)[0].rect).center();
    t.drag_with_modifiers(a, a + vec2(48., -30.) * scale, Modifiers::ALT);
    check(&t, [148., 545., 318., 585.]);
    let corner = canvas.screen(fields(&t)[0].rect).expand(3.).right_bottom();
    t.drag(corner, corner + vec2(15., 10.) * scale);
    check(&t, [148., 535., 333., 585.]);
    t.shortcut(Key::ArrowUp, Modifiers::NONE);
    t.shortcut(Key::ArrowRight, Modifiers::SHIFT);
    check(&t, [158., 536., 343., 586.]);
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert_eq!(t.studio.ui.signature_widget, None);
    let center = canvas.screen(fields(&t)[0].rect).center();
    t.click(center.x, center.y);
    check(&t, [158., 536., 343., 586.]);
    t.click(center.x, center.y);
    let dialog = t.studio.ui.dialog.as_mut().expect("Rinomina campo firma");
    assert_eq!(dialog.text, "Firma del cliente");
    dialog.text = "Firma della proprietà".into();
    t.studio.action(&t.ctx, Action::Submit)?;
    assert_eq!(fields(&t)[0].name, "Firma della proprietà");
    t.frame(vec![]);
    t.frame(vec![]);
    t.shortcut(Key::Backspace, Modifiers::NONE);
    t.ok();
    assert_eq!(fields(&t).len(), 1);
    assert_eq!(fields(&t)[0].name, "Firma del tecnico");
    t.shortcut(Key::Z, Modifiers::COMMAND);
    assert_eq!(fields(&t)[0].name, "Firma della proprietà");
    assert_eq!(fields(&t)[1].name, "Firma del tecnico");
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn doppio_clic_su_blocco_testo_condiviso_e_annulla() -> Result<()> {
    use lopdf::{dictionary, Stream};
    let mut t = image_test_pilot()?;
    let mut doc = lopdf::Document::load_mem(t.studio.current().history.current())?;
    let page = doc.get_pages()[&1];
    let font =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let block = doc.add_object(Stream::new(
        dictionary! {
        "Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),180.into(),24.into()],
        "Resources"=>dictionary!{"Font"=>dictionary!{"F"=>font}}},
        b"BT /F 14 Tf 0 6 Td (Dati) Tj ET".to_vec(),
    ));
    let content = doc.add_object(Stream::new(
        dictionary! {},
        b"q 1 0 0 1 80 620 cm /Box Do Q q 1 0 0 1 250 620 cm /Box Do Q".to_vec(),
    ));
    let p = doc.get_dictionary_mut(page)?;
    p.set(
        "Resources",
        dictionary! {"XObject"=>dictionary!{"Box"=>block}},
    );
    p.set("Contents", content);
    let mut pdf = vec![];
    doc.save_to(&mut pdf)?;
    let source: Snapshot = pdf.into();
    t.studio.open_doc(&t.ctx, "Modulo", source.clone())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let v = t.studio.view.as_ref().unwrap();
    let rect = t.studio.ui.sheet_rect.unwrap();
    let canvas = Canvas {
        origin: Vec2::ZERO,
        rotation: 0,
        rect,
        scale: rect.width() / v.points.x,
    };
    let at = canvas.screen(v.items[1].bounds).center();
    t.click(at.x, at.y);
    t.click(at.x, at.y);
    t.ok();
    assert_eq!(t.studio.edit.as_ref().unwrap().new, "Dati");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("Correzione".into())]);
    t.frame(vec![]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert!(t.studio.edit.is_none());
    let after = t.studio.view.as_ref().unwrap();
    assert!(matches!(&after.items[0].kind,Kind::Text(s) if s=="Dati"));
    assert!(matches!(&after.items[1].kind,Kind::Text(s) if s=="Correzione"));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(
        t.studio.current().history.current().as_ref(),
        source.as_ref()
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn firma_disegno_anteprima_annulla_ripeti_posiziona() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.ui.esign_directory =
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/firme-test-non-salvate"));
    t.studio.action(&t.ctx, Action::Tab(2))?;
    t.studio.action(&t.ctx, Action::Cmd("signature"))?;
    let original = t.studio.current().history.current().clone();
    for _ in 0..8 {
        t.frame(vec![]);
    }
    t.tool("Disegna");
    for _ in 0..4 {
        t.frame(vec![]);
    }
    let at = t
        .ctx
        .data(|data| data.get_temp::<Pos2>(Id::new(("comando-testo", "Riquadro della firma"))))
        .unwrap();
    t.drag(at - vec2(80., 17.), at + vec2(110., 13.));
    let strokes = |t: &Pilot| {
        t.studio
            .ui
            .dialog
            .as_ref()
            .unwrap()
            .extra
            .store
            .profile
            .strokes
            .len()
    };
    assert_eq!(strokes(&t), 1);
    t.tool("Annulla tratto");
    assert_eq!(strokes(&t), 0);
    t.tool("Ripeti tratto");
    assert_eq!(strokes(&t), 1);
    t.studio.action(&t.ctx, Action::Submit)?;
    assert_eq!(t.studio.current().history.current(), &original);
    t.frame(vec![]);
    let at = t.studio.ui.sheet_rect.unwrap().center();
    t.frame(vec![Event::PointerMoved(at)]);
    assert_eq!(t.studio.current().history.current(), &original);
    t.click(at.x, at.y);
    t.ok();
    assert_ne!(t.studio.current().history.current(), &original);
    assert!(t.studio.ui.signature.is_none());
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &original);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn firma_trackpad_riaperta_si_sposta_si_ridimensiona_e_si_elimina() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(2))?;
    let original = t.studio.current().history.current().clone();
    let profile = studio_pdf::esign::Profile {
        name: "Firma di prova".into(),
        mode: 1,
        aspect: 3.,
        pen_width: 2.,
        strokes: vec![
            vec![[0.0, 0.2], [0.2, 0.8], [0.4, 0.1], [0.9, 0.25]],
            vec![[0.5, 0.7], [1.0, 0.6]],
        ],
        ..Default::default()
    };
    t.studio.ui.signature = Some(profile);
    t.studio.action(
        &t.ctx,
        Action::Paint("quick-place", [100., 420., 280., 480.]),
    )?;
    t.frame(vec![]);
    let rect = |t: &Pilot| {
        let v = t.studio.view.as_ref().unwrap();
        let f = &v.fields[t.studio.ui.signature_widget.expect("firma selezionata")];
        assert!(f.ink_signature && !f.editable && !f.empty_signature);
        f.rect
    };
    let canvas = |t: &Pilot| {
        let rect = t.studio.ui.sheet_rect.unwrap();
        Canvas {
            origin: Vec2::ZERO,
            rotation: 0,
            rect,
            scale: rect.width() / t.studio.view.as_ref().unwrap().points.x,
        }
    };
    let assert_ratio = |t: &Pilot| {
        t.ok();
        let [l, b, r, top] = rect(t);
        assert!((((r - l) / (top - b)) - 3.).abs() < 0.001);
        r - l
    };
    assert_eq!(rect(&t), [100., 420., 280., 480.]);
    let saved = t.studio.current().history.current().to_vec();
    t.studio.open_doc(&t.ctx, "Copia sintetica", saved.into())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Zoom(0.6))?;
    for _ in 0..4 {
        t.frame(vec![]);
    }
    assert!(t.studio.ui.signature_widget.is_none());
    let c = canvas(&t);
    let at = c.screen([100., 420., 280., 480.]).center();
    t.click(at.x, at.y);
    assert_eq!(rect(&t), [100., 420., 280., 480.]);
    t.drag_with_modifiers(at, at + vec2(34., -18.) * c.scale, Modifiers::ALT);
    assert!((rect(&t)[0] - 134.).abs() < 0.02);
    let corner = c.screen(rect(&t)).expand(3.).right_bottom();
    t.drag(corner, corner + vec2(45., 9.) * c.scale);
    let w = assert_ratio(&t);
    assert!(w > 181.);
    t.studio.action(&t.ctx, Action::Cmd("ink-shrink"))?;
    assert!(assert_ratio(&t) < w);
    t.studio.action(&t.ctx, Action::Cmd("ink-grow"))?;
    assert!((assert_ratio(&t) - w).abs() < 0.01);
    let x = rect(&t)[0];
    t.shortcut(Key::ArrowRight, Modifiers::NONE);
    assert!((rect(&t)[0] - x - 1.).abs() < 0.01);
    let before_delete = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::Cmd("delete"))?;
    assert!(t.studio.view.as_ref().unwrap().fields.is_empty());
    assert_eq!(
        t.studio.engine.preview(&original, 0)?.rgba,
        t.studio
            .engine
            .preview(t.studio.current().history.current(), 0)?
            .rgba
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &before_delete);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pannello_immagine_frecce_invio_e_cambio_focus_sul_bordo() -> Result<()> {
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    let bounds = [0., 250., 412.532_07, 525.021_36];
    let blank = t.studio.current().history.current();
    let first = t.studio.engine.add_image(blank, 0, bounds, &image)?;
    let bytes = t
        .studio
        .engine
        .add_image(&first, 0, [480., 160., 560., 200.], &image)?;
    t.studio.change(&t.ctx, bytes, "")?;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    for _ in 0..5 {
        t.frame(vec![]);
    }
    let before = t.studio.current().history.current().clone();
    let revision = t.studio.current().revision;
    let check = |t: &Pilot, w: f32, h: f32, steps: u64| {
        t.ok();
        let [l, b, r, top] = selected_image_bounds(t);
        assert!(
            l.abs() < 0.01 && ((r - l) - w).abs() < 0.01 && ((top - b) - h).abs() < 0.01,
            "{:?}, {w} × {h}",
            [l, b, r, top]
        );
        assert_eq!(t.studio.current().revision, revision + steps);
        assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[0]);
        assert_eq!(
            t.studio.view.as_ref().unwrap().items[1].bounds,
            [480., 160., 560., 200.]
        );
    };
    let locate = |t: &Pilot, label: &str| {
        t.ctx
            .data(|d| d.get_temp::<Pos2>(Id::new(("comando-testo", label))))
            .unwrap()
    };
    let up = locate(&t, "Aumenta larghezza");
    let down = locate(&t, "Riduci larghezza");
    let field = locate(&t, "Larghezza immagine");
    assert!(up.x < field.x && up.x == down.x && up.y < field.y && down.y > field.y);
    t.tool("Aumenta larghezza");
    check(&t, bounds[2] + 1., (bounds[2] + 1.) / 1.5, 1);
    t.tool("Riduci altezza");
    check(&t, bounds[2] - 0.5, (bounds[2] - 0.5) / 1.5, 2);
    t.tool("Larghezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("300,75".into())]);
    assert_eq!(t.studio.current().revision, revision + 2);
    t.shortcut(Key::Enter, Modifiers::NONE);
    check(&t, 300.75, 200.5, 3);
    t.tool("Altezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("160".into())]);
    t.tool("Larghezza immagine");
    check(&t, 240., 160., 4);
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("275".into())]);
    t.tool("Aumenta larghezza");
    check(&t, 276., 184., 5);
    t.tool("Larghezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("150".into())]);
    t.tool("Applica immagine");
    check(&t, 150., 100., 6);
    t.tool("Mantieni proporzioni");
    t.tool("Aumenta altezza");
    check(&t, 150., 101., 7);
    t.tool("Blocca dimensioni");
    t.tool("Riduci altezza");
    check(&t, 150., 101., 7);
    t.tool("Blocca dimensioni");
    t.tool("Dimensioni iniziali");
    check(&t, bounds[2], bounds[3] - bounds[1], 8);
    for _ in 0..8 {
        t.studio.action(&t.ctx, Action::Undo)?;
    }
    assert!(Arc::ptr_eq(&before, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pannello_immagine_passo_unita_e_clic_su_altra_foto() -> Result<()> {
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    let blank = t.studio.current().history.current();
    let first = t
        .studio
        .engine
        .add_image(blank, 0, [0., 480., 80., 520.], &image)?;
    let next = t
        .studio
        .engine
        .add_image(&first, 0, [290., 150., 410., 210.], &image)?;
    t.studio.change(&t.ctx, next, "")?;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    for _ in 0..5 {
        t.frame(vec![]);
    }
    t.tool("Unità immagine");
    t.tool("Pixel (px)");
    t.tool("Aumenta larghezza");
    let [l, b, r, top] = selected_image_bounds(&t);
    assert!(((r - l) - 80.5).abs() < 0.005 && ((top - b) - 40.25).abs() < 0.005);
    t.tool("Unità immagine");
    t.tool("Centimetri (cm)");
    t.tool("Aumenta altezza");
    let [l, b, r, top] = selected_image_bounds(&t);
    let cm = 72. / 2.54;
    assert!(((r - l) - (80.5 + cm * 2.)).abs() < 0.005 && ((top - b) - (40.25 + cm)).abs() < 0.005);
    let prev = t.studio.current().history.current().clone();
    t.tool("Altezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("999".into())]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    assert!(Arc::ptr_eq(&prev, t.studio.current().history.current()));
    t.tool("Altezza immagine");
    t.shortcut(Key::A, Modifiers::COMMAND);
    t.frame(vec![Event::Text("2,54".into())]);
    let sheet = t.studio.ui.sheet_rect.unwrap();
    let scale = sheet.width() / t.studio.view.as_ref().unwrap().points.x;
    let at = Canvas {
        origin: Vec2::ZERO,
        rotation: 0,
        rect: sheet,
        scale,
    }
    .screen([290., 150., 410., 210.])
    .center();
    t.click(at.x, at.y);
    t.ok();
    assert_eq!(selected_image_bounds(&t), [290., 150., 410., 210.]);
    assert_eq!(t.studio.selected.as_ref().unwrap().indices(), &[1]);
    let [l, b, r, top] = t.studio.view.as_ref().unwrap().items[0].bounds;
    assert!(((r - l) - 144.).abs() < 0.005 && ((top - b) - 72.).abs() < 0.005);
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&prev, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn inserimenti_ripetuti_riga_invii_esc_e_secondo_clic() -> Result<()> {
    for mode in [appearance::ThemeMode::Classic, appearance::ThemeMode::Glass] {
        let mut t = image_test_pilot()?;
        t.studio.ui.appearance.set_appearance(mode, false)?;
        t.studio.action(&t.ctx, Action::Tab(3))?;
        t.frame(vec![]);
        t.frame(vec![]);
        let button = appearance::layout(&t.ctx)
            .into_iter()
            .find(|(name, _)| name == "Aggiungi testo")
            .unwrap()
            .1
            .center();
        t.click(button.x, button.y);
        let point = t.studio.ui.sheet_rect.unwrap().center();
        let initial = t.studio.current().history.current().clone();
        for n in 0..2 {
            assert_eq!(t.studio.ui.draw, "text");
            t.click(point.x, point.y + 55. * n as f32);
            t.frame(vec![Event::Text(format!("Prova {n}X"))]);
            t.shortcut(Key::Backspace, Modifiers::NONE);
            t.shortcut(Key::Enter, Modifiers::NONE);
            t.ok();
            assert!(t.studio.edit.is_none());
            assert_eq!(t.studio.ui.draw, "text");
            word_text_index(&t, &format!("Prova {n}"))?;
        }
        let two = t.studio.current().history.current().clone();
        t.click(point.x, point.y + 110.);
        t.frame(vec![Event::Text("Bozza da scartare".into())]);
        t.shortcut(Key::Escape, Modifiers::NONE);
        assert!(t.studio.ui.draw.is_empty() && t.studio.edit.is_none());
        assert_eq!(t.studio.current().history.current(), &two);
        t.click(button.x, button.y);
        t.click(point.x, point.y + 110.);
        t.frame(vec![Event::Text("Confermata".into())]);
        t.click(button.x, button.y);
        t.ok();
        assert!(t.studio.ui.draw.is_empty() && t.studio.edit.is_none());
        word_text_index(&t, "Confermata")?;
        t.studio.action(&t.ctx, Action::Undo)?;
        assert_eq!(t.studio.current().history.current(), &two);
        t.studio.action(&t.ctx, Action::Undo)?;
        t.studio.action(&t.ctx, Action::Undo)?;
        assert_eq!(t.studio.current().history.current(), &initial);
        t.click(button.x, button.y);
        t.click(button.x, button.y);
        assert!(t.studio.ui.draw.is_empty());
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn inserimenti_ripetuti_strumenti_e_moduli() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(5))?;
    for tool in [
        "line",
        "oval",
        "highlight",
        "strike",
        "underline",
        "ink",
        "white",
        "redact",
    ] {
        t.studio.action(&t.ctx, Action::Cmd(tool))?;
        for y in [10., 50.] {
            t.studio.ui.points = vec![[20., y], [100., y + 15.]];
            t.studio
                .action(&t.ctx, Action::Paint(tool, [20., y, 100., y + 15.]))?;
            assert_eq!(t.studio.ui.draw, tool);
            assert!(t.studio.ui.points.is_empty());
        }
        t.shortcut(Key::Escape, Modifiers::NONE);
        assert!(t.studio.ui.draw.is_empty());
    }
    t.studio.action(&t.ctx, Action::Tab(7))?;
    t.studio.action(&t.ctx, Action::Cmd("field"))?;
    for (name, y) in [("Campo", 220.), ("Campo 2", 270.)] {
        t.studio
            .action(&t.ctx, Action::Paint("field", [20., y, 200., y + 20.]))?;
        assert_eq!(t.studio.ui.dialog.as_ref().unwrap().text, name);
        t.studio.action(&t.ctx, Action::Submit)?;
        assert_eq!(t.studio.ui.draw, "field");
    }
    assert_eq!(t.studio.view.as_ref().unwrap().fields.len(), 2);
    t.studio.action(&t.ctx, Action::Tab(3))?;
    assert!(t.studio.ui.draw.is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn inserimenti_ripetuti_spazi_consecutivi_senza_errore() -> Result<()> {
    let mut t = image_test_pilot()?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Cmd("text"))?;
    t.studio.action(&t.ctx, Action::AddText([32., 640.]))?;
    t.frame(vec![]);
    let line = "13  2     7";
    for ch in line.chars() {
        t.frame(vec![Event::Text(ch.to_string())]);
        let edit = t.studio.edit.as_ref().unwrap();
        assert!(edit.problem().is_none(), "{:?}", edit.problem());
        assert!(edit.alternative().is_none());
    }
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    assert_eq!(t.studio.ui.draw, "text");
    t.shortcut(Key::Escape, Modifiers::NONE);
    let index = word_text_index(&t, line)?;
    t.studio.action(&t.ctx, Action::Pick(index, true))?;
    t.frame(vec![]);
    t.frame(vec![Event::Text("13    2".into())]);
    t.shortcut(Key::Enter, Modifiers::NONE);
    t.ok();
    word_text_index(&t, "13    2")?;
    assert!(t.studio.ui.draw.is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn font_pdf_sconosciuto_sostituito_solo_alla_scrittura() -> Result<()> {
    use lopdf::{dictionary, Stream};
    let mut t = image_test_pilot()?;
    let mut pdf = lopdf::Document::load_mem(t.studio.current().history.current())?;
    let page = pdf.get_pages()[&1];
    let font = pdf.add_object(dictionary! {
        "Type"=>"Font", "Subtype"=>"Type1", "BaseFont"=>"StudioProvaInesistente-Bold",
        "Encoding"=>"WinAnsiEncoding"
    });
    let content = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /F 14 Tf 50 640 Td (Prima) Tj ET BT /F 14 Tf 50 580 Td (Intatto) Tj ET".to_vec(),
    ));
    let p = pdf.get_dictionary_mut(page)?;
    p.set("Resources", dictionary! {"Font"=>dictionary!{"F"=>font}});
    p.set("Contents", content);
    let mut data = vec![];
    pdf.save_to(&mut data)?;
    let source: Snapshot = data.into();
    t.studio.open_doc(&t.ctx, "Font di prova", source.clone())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Pick(0, true))?;
    let style = t.studio.ui.style;
    assert!(
        matches!(style.face, Typeface::Original(_)),
        "{:?}",
        style.face
    );
    t.frame(vec![]);
    assert!(t.studio.edit.as_ref().unwrap().substitute().is_none());
    t.studio.action(&t.ctx, Action::Replace)?;
    assert_eq!(t.studio.current().history.current(), &source);
    t.studio.action(&t.ctx, Action::Pick(0, true))?;
    t.studio.edit.as_mut().unwrap().new = "Corretto".into();
    t.frame(vec![]);
    let edit = t.studio.edit.as_ref().unwrap();
    let face = edit.substitute().ok_or("Manca la sostituzione del font")?;
    if studio_pdf::fonts::installed()
        .iter()
        .any(|f| f.family == "Arial" && f.bold && !f.italic && f.unavailable.is_none())
    {
        assert_eq!(font_picker::family_name(face), "Arial");
        assert!(face.bold());
    }
    assert!(edit.problem().is_none());
    assert_eq!(t.studio.current().history.current(), &source);
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert_eq!(t.studio.current().history.current(), &source);
    t.studio.action(&t.ctx, Action::Pick(0, true))?;
    t.studio.edit.as_mut().unwrap().new = "Corretto".into();
    t.studio.action(&t.ctx, Action::Replace)?;
    let changed = t.studio.current().history.current();
    let index = word_text_index(&t, "Corretto")?;
    let other = word_text_index(&t, "Intatto")?;
    assert_eq!(
        t.studio.engine.style_at(changed, 0, index)?.face.label(),
        face.label()
    );
    assert_eq!(
        t.studio.engine.style_at(changed, 0, other)?.face,
        style.face
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &source);
    t.studio.action(&t.ctx, Action::Pick(0, true))?;
    t.studio.edit.as_mut().unwrap().new = "Esplicito".into();
    t.studio.ui.style.face = Typeface::Courier;
    t.frame(vec![]);
    assert!(t.studio.edit.as_ref().unwrap().substitute().is_none());
    t.studio.action(&t.ctx, Action::Replace)?;
    let changed = t.studio.current().history.current();
    let index = word_text_index(&t, "Esplicito")?;
    assert_eq!(
        t.studio.engine.style_at(changed, 0, index)?.face,
        Typeface::Courier
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn selezione_testo_non_copia_al_rilascio_e_rispetta_la_pagina() -> Result<()> {
    fn frame(t: &mut Pilot, events: Vec<Event>) -> Vec<String> {
        t.time += 0.035;
        let output = t.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                time: Some(t.time),
                events,
                ..Default::default()
            },
            |ctx| t.studio.draw(ctx),
        );
        output
            .platform_output
            .commands
            .into_iter()
            .filter_map(|cmd| match cmd {
                egui::OutputCommand::CopyText(value) => Some(value),
                _ => None,
            })
            .collect()
    }
    let mut t = image_test_pilot()?;
    let original = t.studio.current().history.current().clone();
    let line = t.studio.engine.insert_text(
        &original,
        0,
        [100., 580.],
        "Uno due tre",
        TextStylePdf {
            size: 22.,
            ..Default::default()
        },
    )?;
    let doc = t.studio.engine.insert_text(
        &line,
        0,
        [100., 510.],
        "Altra riga",
        TextStylePdf::default(),
    )?;
    t.studio.open_doc(&t.ctx, "Selezione", doc.clone())?;
    t.studio.action(&t.ctx, Action::Zoom(0.6))?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let button = appearance::layout(&t.ctx)
        .into_iter()
        .find(|(name, _)| name == "Seleziona testo")
        .unwrap()
        .1
        .center();
    t.click(button.x, button.y);
    t.ok();
    assert_eq!(t.studio.ui.draw, "select");
    let r = t.studio.ui.sheet_rect.unwrap();
    let scale = r.width() / t.studio.view.as_ref().unwrap().points.x;
    let layout = t.studio.engine.line_geometry(&doc, 0, 0)?;
    let xy = |i: usize| {
        r.left_bottom() + vec2((layout.stops[i] + layout.stops[i + 1]) * 0.5, -585.) * scale
    };
    let start = xy(4);
    let end = xy(6);
    let click = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for (a, b) in [(start, end), (end, start)] {
        assert!(frame(&mut t, vec![Event::PointerMoved(a), click(a, true)]).is_empty());
        assert!(frame(&mut t, vec![Event::PointerMoved(b)]).is_empty());
        assert!(frame(&mut t, vec![click(b, false)]).is_empty());
        assert!(frame(&mut t, vec![]).is_empty());
        assert!(t.studio.selected.is_none() && t.studio.clip.is_none());
        let selection = t.studio.ui.selected_text.as_ref().unwrap();
        assert_eq!(selection.spans().len(), 1);
        assert_eq!(selection.selected_text().as_deref(), Some("due"));
        assert_eq!(frame(&mut t, vec![Event::Copy]), vec!["due"]);
        t.ok();
        assert!(t.studio.ui.selected_text.as_ref().unwrap().has_selection());
    }
    t.click(start.x, start.y);
    t.click(start.x, start.y);
    assert_eq!(
        t.studio
            .ui
            .selected_text
            .as_ref()
            .unwrap()
            .selected_text()
            .as_deref(),
        Some("due")
    );
    assert_eq!(frame(&mut t, vec![Event::Copy]), vec!["due"]);
    t.studio.action(&t.ctx, Action::Cmd("select-all-text"))?;
    assert_eq!(
        frame(&mut t, vec![Event::Copy]),
        vec!["Uno due tre\nAltra riga"]
    );
    assert_eq!(t.studio.ui.selected_text.as_ref().unwrap().spans().len(), 2);
    t.studio.action(&t.ctx, Action::Zoom(1.0))?;
    assert!(t.studio.ui.selected_text.as_ref().unwrap().has_selection());
    t.shortcut(Key::Escape, Modifiers::NONE);
    assert!(t.studio.ui.selected_text.is_none() && t.studio.ui.draw.is_empty());
    assert!(Arc::ptr_eq(t.studio.current().history.current(), &doc));
    assert!(!t.studio.current().dirty());
    t.studio.action(&t.ctx, Action::Tab(0))?;
    t.studio.action(&t.ctx, Action::Cmd("select"))?;
    t.studio.action(&t.ctx, Action::Cmd("select-all-text"))?;
    assert!(!t.studio.modify);
    assert_eq!(
        frame(&mut t, vec![Event::Copy]),
        vec!["Uno due tre\nAltra riga"]
    );
    t.studio.action(&t.ctx, Action::Switch(0))?;
    assert!(t.studio.ui.selected_text.is_none() && t.studio.ui.draw.is_empty());
    assert!(Arc::ptr_eq(t.studio.current().history.current(), &original));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn selezione_testo_azzera_i_dati_tra_pagine_e_rispetta_i_permessi() -> Result<()> {
    use studio_pdf::crypto::{protect, Protection};
    let mut t = image_test_pilot()?;
    let engine = &t.studio.engine;
    let blank = engine.page_op(
        t.studio.current().history.current(),
        0,
        studio_pdf::PageOp::Blank,
    )?;
    let first = engine.insert_text(
        &blank,
        0,
        [100., 580.],
        "Prima pagina",
        TextStylePdf::default(),
    )?;
    let doc = engine.insert_text(
        &first,
        1,
        [100., 580.],
        "Seconda pagina",
        TextStylePdf::default(),
    )?;
    let locked = protect(
        &doc,
        &Protection {
            owner_password: "permessi-test".into(),
            allow_copying: false,
            ..Default::default()
        },
    )?;
    assert!(engine.selectable_text(&locked, 0).is_err());
    t.studio.open_doc(&t.ctx, "Pagine", doc)?;
    t.studio.action(&t.ctx, Action::Cmd("select"))?;
    t.studio.action(&t.ctx, Action::Cmd("select-all-text"))?;
    assert_eq!(
        t.studio
            .ui
            .selected_text
            .as_ref()
            .unwrap()
            .selected_text()
            .as_deref(),
        Some("Prima pagina")
    );
    t.studio.action(&t.ctx, Action::Page(1))?;
    assert!(t
        .studio
        .ui
        .selected_text
        .as_ref()
        .unwrap()
        .selected_text()
        .is_none());
    assert!(t.studio.action(&t.ctx, Action::Copy).is_err());
    t.studio.action(&t.ctx, Action::Cmd("select-all-text"))?;
    assert_eq!(
        t.studio
            .ui
            .selected_text
            .as_ref()
            .unwrap()
            .selected_text()
            .as_deref(),
        Some("Seconda pagina")
    );
    t.studio.action(&t.ctx, Action::Cmd("select"))?;
    assert!(t.studio.ui.selected_text.is_none() && t.studio.ui.draw.is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn riga_ricomposta_modifica_ripresa_e_annulla() -> Result<()> {
    let mut t = image_test_pilot()?;
    let engine = &t.studio.engine;
    let mut bytes = engine.blank()?;
    let style = TextStylePdf {
        face: Typeface::Courier,
        size: 10.,
        ..Default::default()
    };
    for (n, c) in "C'è vento".chars().enumerate() {
        if c != ' ' {
            bytes = engine.insert_text(
                &bytes,
                0,
                [60. + 6. * n as f32, 500.],
                &c.to_string(),
                style,
            )?;
        }
    }
    bytes = engine.insert_text(&bytes, 0, [220., 500.], "Riga separata", style)?;
    bytes = engine.annotate(
        &bytes,
        0,
        Mark::Check,
        [30., 497., 42., 509.],
        "Spunta",
        &[],
    )?;
    t.studio.open_doc(&t.ctx, "Prova", bytes.clone())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Pick(2, false))?;
    assert_eq!(t.studio.selected.as_ref().unwrap().count(), 8);
    t.studio.action(&t.ctx, Action::Pick(2, true))?;
    assert_eq!(t.studio.edit.as_ref().unwrap().new.trim(), "C'è vento");
    t.studio.action(&t.ctx, Action::Replace)?;
    assert_eq!(t.studio.current().history.current(), &bytes);
    t.studio.action(&t.ctx, Action::Pick(2, true))?;
    t.studio.edit.as_mut().unwrap().new = "C'è  il sole".into();
    let saved = t.studio.edit.as_ref().unwrap().persisted(t.studio.ui.style);
    let edit = Edit::resume(&saved, &t.studio.engine, t.studio.current())?;
    assert_eq!(edit.new, "C'è  il sole");
    t.studio.edit = Some(edit);
    t.studio.action(&t.ctx, Action::Replace)?;
    word_text_index(&t, "C'è  il sole")?;
    word_text_index(&t, "Riga separata")?;
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &bytes);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pagina_ruotata_coordinate_cursore_modifica_e_selezione() -> Result<()> {
    let mut t = image_test_pilot()?;
    let e = &t.studio.engine;
    let mut bytes = e.insert_text(
        &e.blank()?,
        0,
        [75., 521.],
        "Vento",
        TextStylePdf::default(),
    )?;
    for turn in 1..=4 {
        let engine = &t.studio.engine;
        bytes = engine.page_op(&bytes, 0, studio_pdf::PageOp::Rotate)?;
        let p = engine.preview(&bytes, 0)?;
        assert_eq!(p.rotation, turn % 4);
        assert!(!p.read_only);
        let c = Canvas {
            origin: p.origin.into(),
            rotation: p.rotation,
            rect: Rect::from_min_size(pos2(7., 23.), Vec2::from(p.points) * 1.5),
            scale: 1.5,
        };
        let ink = p.items[0].bounds;
        let display = c.screen(ink);
        for (u, v) in ink.into_iter().zip(c.pdf(display)) {
            assert!((u - v).abs() < 0.001);
        }
        let mut selected = engine.selectable_text(&bytes, 0)?;
        selected.word(c.unproject(display.center()));
        assert_eq!(selected.selected_text().as_deref(), Some("Vento"));
        let [w, h] = p.size;
        let hit = c.screen(ink).translate(-c.rect.min.to_vec2());
        assert!(p
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .any(|(i, pixel)| {
                let at = pos2(
                    (i % w) as f32 * c.rect.width() / w as f32,
                    (i / w) as f32 * c.rect.height() / h as f32,
                );
                pixel[0] < 100 && hit.contains(at)
            }));
        let mark = c.pdf(Rect::from_center_size(
            display.center() + vec2(80., 16.),
            vec2(25., 26.),
        ));
        let marked = engine.annotate(&bytes, 0, Mark::Highlight, mark, "", &[])?;
        assert_eq!(engine.preview(&marked, 0)?.rotation, p.rotation);
        t.studio.open_doc(&t.ctx, "Ruotato", bytes.clone())?;
        t.studio.action(&t.ctx, Action::Tab(3))?;
        t.studio.action(&t.ctx, Action::Pick(0, true))?;
        t.frame(vec![]);
        t.frame(vec![Event::Text("Sole  calmo".into())]);
        t.shortcut(Key::Enter, Modifiers::NONE);
        t.ok();
        word_text_index(&t, "Sole  calmo")?;
        assert_eq!(t.studio.view.as_ref().unwrap().rotation, turn % 4);
        t.studio.action(&t.ctx, Action::Undo)?;
        assert_eq!(&**t.studio.current().history.current(), &*bytes);
        t.studio.action(&t.ctx, Action::Cmd("upright"))?;
        let view = t.studio.view.as_ref().unwrap();
        assert_eq!((view.turn(t.studio.ui.upright, 0) + view.rotation) % 4, 0);
        t.frame(vec![]);
        t.studio.action(&t.ctx, Action::Cmd("upright"))?;
        assert_eq!(&**t.studio.current().history.current(), &*bytes);
    }
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn clic_rapidi_su_due_forme_distinte_non_aprono_editor_foto() -> Result<()> {
    let mut t = image_test_pilot()?;
    let mut pdf = lopdf::Document::load_mem(t.studio.current().history.current())?;
    let page = pdf.get_pages()[&1];
    let body = b"q 0 0 1 rg 50 430 84 32 re f 1 0 0 rg 136 430 84 32 re f Q";
    let stream = pdf.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), body.to_vec()));
    pdf.get_dictionary_mut(page)?.set("Contents", stream);
    let mut data = vec![];
    pdf.save_to(&mut data)?;
    t.studio.open_doc(&t.ctx, "Forme vicine", data.into())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let click = |t: &mut Pilot, x: f32| {
        let rect = t.studio.ui.sheet_rect.unwrap();
        let scale = rect.width() / t.studio.view.as_ref().unwrap().points.x;
        let pos = rect.left_bottom() + vec2(x, -446.) * scale;
        t.click(pos.x, pos.y);
    };
    click(&mut t, 132.);
    t.ok();
    assert_eq!(t.studio.ui.graphic.as_ref().unwrap().index, 0);
    click(&mut t, 138.);
    t.ok();
    assert_eq!(t.studio.ui.graphic.as_ref().unwrap().index, 1);
    assert!(t.studio.ui.photo_editor.is_none());
    t.time += 0.7;
    click(&mut t, 138.);
    click(&mut t, 138.);
    t.ok();
    assert!(t.studio.ui.photo_editor.is_some());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pagina_ritagliata_modifica_oggetti_con_rotazione_e_vista_raddrizzata() -> Result<()> {
    use studio_pdf::PageOp;
    let mut t = image_test_pilot()?;
    let e = &t.studio.engine;
    let source = e.insert_text(
        &e.blank()?,
        0,
        [148., 210.],
        "Invariato",
        TextStylePdf::default(),
    )?;
    let source = e.insert_text(&source, 0, [454., 694.], "Vento", TextStylePdf::default())?;
    let mut bytes = e.page_op(&source, 0, PageOp::Crop([60., 100., 535., 740.]))?;
    for turn in 0..4 {
        if turn != 0 {
            bytes = t.studio.engine.page_op(&bytes, 0, PageOp::Rotate)?;
        }
        t.studio.open_doc(&t.ctx, "Ritaglio", bytes.clone())?;
        t.studio.action(&t.ctx, Action::Tab(3))?;
        t.studio.action(&t.ctx, Action::Zoom(0.65))?;
        for upright in [false, true] {
            if t.studio.ui.upright != upright {
                t.studio.action(&t.ctx, Action::Cmd("upright"))?;
            }
            t.time += 0.7;
            t.frame(vec![]);
            t.frame(vec![]);
            let view = t.studio.view.as_ref().unwrap();
            assert!(!view.read_only);
            assert_eq!(view.origin, vec2(60., 100.));
            assert_eq!(view.logical_points(), vec2(475., 640.));
            assert_eq!(view.rotation, turn);
            let rot = (view.turn(upright, 0) + view.rotation) % 4;
            assert_eq!(rot, if upright { 0 } else { turn });
            let rect = t.studio.ui.sheet_rect.unwrap();
            let scale = rect.width() / if rot % 2 == 1 { 640. } else { 475. };
            let canvas = Canvas {
                origin: view.origin,
                rotation: rot,
                rect,
                scale,
            };
            let bounds = view.items[1].bounds;
            for (p, q) in canvas.pdf(rect).into_iter().zip([60., 100., 535., 740.]) {
                assert!((p - q).abs() < 0.001);
            }
            let at = canvas.screen(bounds).center();
            assert!(rect.contains(at));
            let mut selected = t.studio.engine.selectable_text(&bytes, 0)?;
            selected.word(canvas.unproject(at));
            assert_eq!(selected.selected_text().as_deref(), Some("Vento"));
            t.click(at.x, at.y);
            t.click(at.x, at.y);
            t.ok();
            assert_eq!(t.studio.edit.as_ref().unwrap().new, "Vento");
            t.shortcut(Key::A, Modifiers::COMMAND);
            t.frame(vec![Event::Text("Sole".into())]);
            t.shortcut(Key::Enter, Modifiers::NONE);
            t.ok();
            word_text_index(&t, "Sole")?;
            word_text_index(&t, "Invariato")?;
            let view = t.studio.view.as_ref().unwrap();
            assert_eq!(view.origin, vec2(60., 100.));
            assert_eq!(view.rotation, turn);
            t.studio.action(&t.ctx, Action::Undo)?;
            assert_eq!(&**t.studio.current().history.current(), &*bytes);
        }
    }
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn gruppo_di_tracciati_ritagliati_riselezionabile_solo_sulla_parte_visibile() -> Result<()> {
    let mut t = image_test_pilot()?;
    let mut pdf = lopdf::Document::load_mem(t.studio.current().history.current())?;
    let page = pdf.get_pages()[&1];
    // Due bande, una delle quali supera il ritaglio, e una cornice vuota.
    let content = b"q 120 350 m 320 350 l 320 520 l 300 530 l 120 530 l h W* n 135 430 170 80 re S
         0 0 1 rg 75 360 270 18 re f*
         1 0 0 rg 145 398 160 18 re f* Q";
    let stream = pdf.add_object(lopdf::Stream::new(
        lopdf::Dictionary::new(),
        content.to_vec(),
    ));
    pdf.get_dictionary_mut(page)?.set("Contents", stream);
    let mut data = vec![];
    pdf.save_to(&mut data)?;
    t.studio.open_doc(&t.ctx, "Ritagli", data.into())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Zoom(0.6))?;
    t.frame(vec![]);
    t.frame(vec![]);
    let rect = t.studio.ui.sheet_rect.unwrap();
    let scale = rect.width() / t.studio.view.as_ref().unwrap().points.x;
    let at = |x: f32, y: f32| rect.left_bottom() + vec2(x, -y) * scale;
    t.drag(at(60., 550.), at(365., 330.));
    t.ok();
    assert_eq!(t.studio.elements().len(), 3);
    t.shortcut(Key::G, Modifiers::COMMAND);
    t.ok();
    assert!(t.studio.group_selected());
    for (x, y, visible) in [
        (95., 369., false),
        (170., 460., false),
        (170., 369., true),
        (190., 407., true),
        (135., 470., true),
    ] {
        t.shortcut(Key::Escape, Modifiers::NONE);
        assert!(t.studio.elements().is_empty());
        let p = at(x, y);
        t.click(p.x, p.y);
        t.ok();
        assert_eq!(t.studio.group_selected(), visible, "({x}, {y})");
        assert_eq!(t.studio.elements().len(), if visible { 3 } else { 0 });
    }
    t.shortcut(Key::G, Modifiers::COMMAND | Modifiers::SHIFT);
    t.ok();
    assert!(t.studio.view.as_ref().unwrap().group_targets.is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn unita_fisiche_conservano_coordinate_zoom_e_calibrazione() -> Result<()> {
    use studio_pdf::measure::{Calibration, MeasureKind};
    let mut t = image_test_pilot()?;
    let e = &t.studio.engine;
    let blank = e.page_op(&e.blank()?, 0, studio_pdf::PageOp::Blank)?;
    let mut pdf = lopdf::Document::load_mem(&blank)?;
    let id = pdf.get_pages()[&1];
    let stream = pdf.add_object(lopdf::Stream::new(
        lopdf::Dictionary::new(),
        b"0 0 1 rg 20 30 40 50 re f".to_vec(),
    ));
    pdf.get_dictionary_mut(id)?.set("Contents", stream);
    pdf.get_dictionary_mut(id)?
        .set("UserUnit", lopdf::Object::Real(2.5));
    let mut buffer = vec![];
    pdf.save_to(&mut buffer)?;
    let data: Snapshot = buffer.into();
    let preview = e.preview(&data, 0)?;
    assert_eq!(preview.items[0].bounds, [20., 30., 60., 80.]);
    let sizes = e.page_sizes(&data)?;
    assert_eq!(sizes[0], preview.points.map(|x| x * 2.5));
    assert_eq!(sizes[1], preview.points);
    let measure = e.measure_annotation(
        &data,
        0,
        MeasureKind::Distance,
        &[[20., 30.], [92., 30.]],
        Calibration::default(),
    )?;
    let saved = lopdf::Document::load_mem(&measure)?;
    let contents = saved
        .get_page_annotations(saved.get_pages()[&1])?
        .last()
        .unwrap()
        .get(b"Contents")?
        .as_str()?;
    assert_eq!(
        lopdf::decode_text_string(&lopdf::Object::string_literal(contents.to_vec()))?,
        "63.50 mm"
    );
    assert!((e.measurement_calibration(&measure, 0)?.scale - 1.).abs() < 1e-5);
    t.studio.open_doc(&t.ctx, "Unità", data)?;
    for mode in ["spread", "continuous-vertical", "continuous-horizontal"] {
        t.studio.action(&t.ctx, Action::Cmd(mode))?;
        t.studio.action(&t.ctx, Action::Zoom(0.25))?;
        t.frame(vec![]);
        t.frame(vec![]);
        let rect = t.studio.ui.sheet_rect.unwrap();
        assert!(
            (rect.width() - sizes[0][0] / 3.).abs() < 0.01,
            "{mode}: {rect:?}"
        );
        assert!((t.studio.document_zoom() - 0.25).abs() < 0.0001);
        if mode == "spread" {
            assert_eq!(
                t.studio.ui.partner.as_ref().unwrap().1,
                Vec2::from(sizes[1])
            );
        }
    }
    Ok(())
}

fn viste_pilot(mode: &'static str, count: i32) -> Result<Pilot> {
    let mut t = image_test_pilot()?;
    let engine = &t.studio.engine;
    let mut bytes = engine.blank()?;
    for _ in 1..count {
        bytes = engine.page_op(&bytes, 0, studio_pdf::PageOp::Blank)?;
    }
    t.studio.open_doc(&t.ctx, "Fogli sintetici", bytes)?;
    t.studio.action(&t.ctx, Action::Tab(0))?;
    t.studio.action(&t.ctx, Action::Cmd(mode))?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Zoom(0.25))?;
    for _ in 0..4 {
        t.frame(vec![]);
    }
    t.ok();
    Ok(t)
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_scrittura_su_entrambi_i_fogli_primo_clic_e_annulla() -> Result<()> {
    for mode in ["spread", "continuous-vertical", "continuous-horizontal"] {
        let mut t = viste_pilot(mode, 3)?;
        let first = t.studio.ui.sheet_rect.unwrap();
        let delta = if mode == "continuous-vertical" {
            vec2(0., first.height() + 20.)
        } else {
            vec2(first.width() + 20., 0.)
        };
        let second = first.translate(delta);
        let point = |r: Rect| r.min + r.size() * 0.22;
        assert!(
            t.studio.ui.canvas_viewport.unwrap().contains(point(second)),
            "{mode} {second:?}"
        );
        t.studio.action(&t.ctx, Action::Cmd("text"))?;
        t.frame(vec![]);
        for (page, rect, text) in [(1, second, "Destra"), (0, first, "Sinistra")] {
            let p = point(rect);
            t.click(p.x, p.y);
            t.ok();
            assert_eq!(t.studio.current().page, page, "{mode}");
            assert!(
                t.studio.edit.is_some(),
                "{mode}: manca la casella a pagina {page}"
            );
            t.frame(vec![Event::Text(text.into())]);
            t.shortcut(Key::Enter, Modifiers::NONE);
            t.ok();
            assert_eq!(t.studio.ui.draw, "text", "{mode}");
            assert!(
                t.studio.ui.sheet_rect.unwrap().min.distance(rect.min) < 1.1,
                "{mode}: salto nella pagina {page}"
            );
        }
        let lines = |t: &Pilot, page| -> Result<Vec<String>> {
            let view = t
                .studio
                .engine
                .preview(t.studio.current().history.current(), page)?;
            Ok(view
                .items
                .into_iter()
                .filter_map(|i| {
                    if let Kind::Text(s) = i.kind {
                        Some(s)
                    } else {
                        None
                    }
                })
                .collect())
        };
        assert_eq!(lines(&t, 0)?, ["Sinistra"]);
        assert_eq!(lines(&t, 1)?, ["Destra"]);
        assert!(lines(&t, 2)?.is_empty());
        t.studio.action(&t.ctx, Action::Undo)?;
        t.frame(vec![]);
        assert!(lines(&t, 0)?.is_empty());
        assert_eq!(lines(&t, 1)?, ["Destra"]);
        t.studio.action(&t.ctx, Action::Redo)?;
        t.frame(vec![]);
        assert_eq!(lines(&t, 0)?, ["Sinistra"]);
        assert_eq!(t.studio.ui.facing, mode == "spread");
        assert_eq!(t.studio.ui.continuous.flow.is_some(), mode != "spread");
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_coppie_scorrono_di_una_pagina_anche_dopo_clic_a_destra() -> Result<()> {
    for count in [2, 3, 4, 5] {
        let mut t = viste_pilot("spread", count)?;
        let first = t.studio.ui.sheet_rect.unwrap();
        let at = first.center() + vec2(first.width() + 20., 0.);
        t.click(at.x, at.y);
        assert_eq!(t.studio.current().page, 1);
        assert!(t.studio.ui.sheet_rect.unwrap().center().distance(at) < 1.);
        assert!(t.studio.page_step(-1).is_none());
        for index in 1..count - 1 {
            t.time += 0.35;
            let wheel = || Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0., -50.),
                modifiers: Modifiers::NONE,
            };
            t.frame(vec![Event::PointerMoved(at), wheel()]);
            t.frame(vec![wheel()]);
            t.frame(vec![]);
            t.ok();
            assert_eq!(t.studio.current().page, index);
            assert!(
                t.studio.ui.sheet_rect.unwrap().min.distance(first.min) < 1.,
                "coppia {index}"
            );
        }
        assert!(t.studio.page_step(1).is_none());
        for i in (0..count - 2).rev() {
            t.shortcut(Key::ArrowLeft, Modifiers::NONE);
            assert_eq!(t.studio.current().page, i);
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_zoom_stabile_gia_nel_fotogramma_del_gesto() -> Result<()> {
    for mode in [
        "single",
        "spread",
        "continuous-vertical",
        "continuous-horizontal",
    ] {
        let mut t = viste_pilot(mode, 3)?;
        t.studio.action(&t.ctx, Action::Zoom(1.9))?;
        t.frame(vec![]);
        t.frame(vec![]);
        for (index, ratio) in [1.05, 1.04, 1.08, 0.96, 1.02, 0.91].into_iter().enumerate() {
            let pointer = t.studio.ui.canvas_viewport.unwrap().center()
                + vec2(if index % 2 == 0 { 197. } else { -196. }, -33.);
            // Lo spazio di 20 punti fra i fogli non viene ingrandito. Misuriamo
            // il punto rispetto al foglio effettivamente sotto il puntatore.
            let on_right = mode == "spread" && t.studio.ui.spread.other.unwrap().contains(pointer);
            let page = |t: &Pilot| {
                if on_right {
                    t.studio.ui.spread.other.unwrap()
                } else {
                    t.studio.ui.sheet_rect.unwrap()
                }
            };
            let old = page(&t);
            assert!(old.contains(pointer), "{mode} {index} {old:?}");
            let v = (pointer - old.min) / old.size();
            t.frame(vec![Event::PointerMoved(pointer), Event::Zoom(ratio)]);
            let after = page(&t);
            let drift = (after.min + after.size() * v).distance(pointer);
            assert!(drift < 0.75, "{mode} {index} scarto {drift}");
            let before = t.studio.ui.sheet_rect.unwrap();
            t.frame(vec![]);
            assert!(
                before.min.distance(t.studio.ui.sheet_rect.unwrap().min) < 0.75,
                "{mode}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_trascina_sul_foglio_vicino_senza_toccare_il_primo() -> Result<()> {
    for mode in ["spread", "continuous-horizontal", "continuous-vertical"] {
        let mut t = viste_pilot(mode, 3)?;
        let mut data = t.studio.current().history.current().clone();
        let bounds = [100., 550., 300., 650.];
        for page in [0, 1] {
            data = t
                .studio
                .engine
                .add_image(&data, page, bounds, &image_test_picture())?;
        }
        t.studio.change(&t.ctx, data.clone(), "Foto")?;
        for _ in 0..3 {
            t.frame(vec![]);
        }
        let before = t.studio.engine.preview(&data, 0)?;
        let start = |t: &Pilot| {
            let r = t.studio.ui.sheet_rect.unwrap();
            let scale = r.width() / t.studio.view.as_ref().unwrap().points.x;
            r.left_bottom() + vec2(200., -600.) * scale
        };
        let p = start(&t);
        t.click(p.x, p.y);
        t.ok();
        t.frame(vec![]);
        assert!(t.studio.ui.image_edit.is_some());
        let r = t.studio.ui.sheet_rect.unwrap();
        let next = start(&t)
            + if mode == "continuous-vertical" {
                vec2(0., r.height() + 20.)
            } else {
                vec2(r.width() + 20., 0.)
            };
        assert!(t.studio.ui.canvas_viewport.unwrap().contains(next));
        t.drag_with_modifiers(next, next + vec2(14., 10.), Modifiers::ALT);
        t.ok();
        assert_eq!(t.studio.current().page, 1, "{mode}");
        let after = t.studio.current().history.current();
        assert!(
            before.rgba == t.studio.engine.preview(after, 0)?.rgba,
            "{mode}"
        );
        let moved = t.studio.engine.preview(after, 1)?.items[0].bounds;
        assert!(
            (moved[0] - 142.).abs() < 0.1 && (moved[1] - 520.).abs() < 0.1,
            "{mode}: {moved:?}"
        );
        t.studio.action(&t.ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(&data, t.studio.current().history.current()));
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn rotate_clicks_in_image_and_text_properties_respect_lock_and_undo() -> Result<()> {
    use studio_pdf::image_layout::ImageInfo;
    let mut t = image_test_pilot()?;
    t.studio.insert_image(
        &t.ctx,
        &image_test_picture(),
        ImageInfo {
            pixels: [160, 80],
            dpi: 72.,
            dpi_from_file: true,
        },
    )?;
    for _ in 0..6 {
        t.frame(vec![]);
    }
    let before = t.studio.current().history.current().clone();
    t.tool("Blocca dimensioni");
    t.tool("+90°");
    assert!(Arc::ptr_eq(&before, t.studio.current().history.current()));
    t.tool("Blocca dimensioni");
    t.tool("+90°");
    t.ok();
    let [l, b, r, u] = selected_image_bounds(&t);
    assert!(((r - l) - 80.).abs() < 0.02 && ((u - b) - 160.).abs() < 0.02);
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&before, t.studio.current().history.current()));
    let data = t
        .studio
        .engine
        .insert_text(&before, 0, [162., 180.], "Test", Default::default())?;
    t.studio.open_doc(&t.ctx, "Rotazione", data.clone())?;
    t.studio.action(&t.ctx, Action::Pick(1, false))?;
    t.studio.action(&t.ctx, Action::Cmd("properties"))?;
    for _ in 0..6 {
        t.frame(vec![]);
    }
    t.tool("−90°");
    t.ok();
    let [l, b, r, u] = t.studio.view.as_ref().unwrap().items[1].bounds;
    assert!((r - l) < (u - b));
    t.studio.action(&t.ctx, Action::Undo)?;
    assert!(Arc::ptr_eq(&data, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_knob_rotates_once_undo_escape_and_resize() -> Result<()> {
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    t.studio.insert_image(
        &t.ctx,
        &image,
        studio_pdf::image_layout::ImageInfo::from_image(&image),
    )?;
    t.frame(vec![]);
    t.frame(vec![]);
    let knob = |t: &Pilot| {
        t.ctx
            .data(|d| d.get_temp::<Pos2>(Id::new(("comando-testo", "Ruota foto"))))
            .unwrap()
    };
    let before = t.studio.current().history.current().clone();
    let rect = selected_image_screen(&t);
    let at = knob(&t);
    assert!((rect.center_top() - vec2(0., 22.)).distance(at) < 0.1);
    let c = rect.center();
    let end = c + vec2(c.y - at.y, 0.);
    t.button(at, true);
    t.frame(vec![Event::PointerMoved(end)]);
    t.shortcut(Key::Escape, Modifiers::NONE);
    t.button(end, false);
    assert_eq!(t.studio.current().history.current(), &before);
    // Release just short of vertical. The actual PDF must land on the axis.
    let near = c + Vec2::angled(-3_f32.to_radians()) * (c.y - at.y);
    t.drag(at, near);
    t.ok();
    let turned = selected_image_screen(&t);
    assert!((turned.width() - rect.height()).abs() < 0.1 && turned.center().distance(c) < 0.1);
    assert!(knob(&t).distance(end) < 0.1);
    let corner = turned.right_bottom();
    t.drag(corner, corner + vec2(10., 20.));
    t.ok();
    let resized = selected_image_screen(&t);
    assert!(resized.width() > turned.width());
    assert!((resized.height() / resized.width() - 2.).abs() < 0.01);
    t.studio.action(&t.ctx, Action::Undo)?;
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &before);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_pasteboard_drag_and_recover() -> Result<()> {
    let mut t = image_test_pilot()?;
    let image = image_test_picture();
    t.studio.insert_image(
        &t.ctx,
        &image,
        studio_pdf::image_layout::ImageInfo::from_image(&image),
    )?;
    t.frame(vec![]);
    t.frame(vec![]);
    let rect = selected_image_screen(&t);
    let page = t.studio.ui.sheet_rect.unwrap();
    let outside = pos2(page.left() - rect.width(), rect.center().y);
    t.drag(rect.center(), outside);
    t.ok();
    assert!(
        t.studio.selected.is_some(),
        "outward drag failed: {}",
        t.studio.status
    );
    let bounds = selected_image_bounds(&t);
    assert!(bounds[2] < 0., "{bounds:?}");
    t.studio.nudge(&t.ctx, [-10., 22.])?;
    t.studio.action(&t.ctx, Action::Undo)?;
    t.studio.action(&t.ctx, Action::Cmd("outside-next"))?;
    assert_eq!(selected_image_bounds(&t), bounds);
    let doc = t.studio.current();
    let snapshot = doc.history.current().clone();
    let layer =
        t.studio
            .engine
            .workspace_layer(&snapshot, 0, &t.studio.elements(), bounds, false, None)?;
    assert!(layer.pixels().any(|pixel| pixel[3] > 240));
    t.click(page.center().x, page.top() + 50.);
    assert!(t.studio.selected.is_none());
    t.frame(vec![]);
    let shift = t.studio.ui.sheet_rect.unwrap().min - page.min;
    t.drag(outside + shift, rect.center() + shift);
    t.ok();
    assert!(
        t.studio.selected.is_some(),
        "recovery failed, shift={shift:?}, page={page:?} status={}",
        t.studio.status
    );
    assert!(selected_image_screen(&t).center().distance(rect.center()) < 1.);
    t.studio.open_doc(&t.ctx, "Riaperto", snapshot.clone())?;
    t.studio.action(&t.ctx, Action::Cmd("outside-next"))?;
    assert_eq!(selected_image_bounds(&t), bounds);
    assert_eq!(t.studio.current().history.current(), &snapshot);
    t.studio.action(&t.ctx, Action::Cmd("outside-return"))?;
    let [l, b, r, top] = selected_image_bounds(&t);
    assert!(l > 0. && b > 0. && r < 600. && top < 900.);
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &snapshot);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn english_interface_preserves_document_content() -> Result<()> {
    // Use a separate process because the desktop has one language per process.
    // Other interaction tests intentionally run in Italian in parallel.
    const CHILD: &str = "STUDIO_PDF_TEST_ENGLISH";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "interaction::english_interface_preserves_document_content",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .output()?;
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && log.contains("1 passed"),
            "{log}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return Ok(());
    }
    fn text(s: &Shape, out: &mut Vec<String>) {
        match s {
            Shape::Text(t) => out.push(t.galley.text().to_owned()),
            Shape::Vec(group) => group.iter().for_each(|s| text(s, out)),
            _ => {}
        }
    }
    fn labels(t: &mut Pilot) -> Vec<String> {
        for _ in 0..6 {
            t.frame(vec![]);
        }
        t.time += 0.035;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
            time: Some(t.time),
            ..Default::default()
        };
        let mut labels = vec![];
        for s in t.ctx.run(input, |ctx| t.studio.draw(ctx)).shapes {
            text(&s.shape, &mut labels);
        }
        labels
    }
    studio_pdf::localization::use_english(true);
    let mut t = image_test_pilot()?;
    t.studio.docs[0].name = "Firma".into();
    let image = image_test_picture();
    t.studio.insert_image(
        &t.ctx,
        &image,
        studio_pdf::image_layout::ImageInfo::from_image(&image),
    )?;
    let snapshot = t.studio.current().history.current().clone();
    let visible = labels(&mut t);
    assert!(visible.iter().any(|label| label == "Firma"), "{visible:?}");
    for expected in ["Edit Image", "Width", "Height", "Keep proportions"] {
        assert!(
            visible.iter().any(|s| s == expected),
            "{expected}: {visible:?}"
        );
    }
    t.studio.action(&t.ctx, Action::Cmd("settings"))?;
    let settings = labels(&mut t);
    for expected in [
        "Settings",
        "Appearance",
        "Auto Recovery",
        "English",
        "Classic",
    ] {
        assert!(
            settings.iter().any(|s| s == expected),
            "{expected}: {settings:?}"
        );
    }
    for it in [
        "Aggiungi testo",
        "Modifica immagine",
        "Altezza",
        "Mantieni proporzioni",
        "Impostazioni",
        "Aspetto",
        "Recupero automatico",
        "Aggiornamenti",
        "Stile",
    ] {
        assert!(!visible.iter().chain(&settings).any(|s| s == it), "{it}");
    }
    let mut untranslated = std::collections::BTreeSet::new();
    let mut check = |texts: Vec<String>| {
        for label in texts {
            let text = label.trim();
            if text != "Firma" && crate::language::tr(text) != text {
                untranslated.insert(text.to_string());
            }
        }
    };
    check(visible);
    check(settings);
    for tab in 1usize..(if cfg!(target_os = "macos") { 5 } else { 3 }) {
        t.ctx
            .data_mut(|d| d.insert_temp(Id::new("settings-tab"), tab));
        check(labels(&mut t));
    }
    t.studio.ui.settings_open = false;
    t.studio.open_photo_editor(&t.ctx)?;
    check(labels(&mut t));
    t.studio.ui.photo_editor = None;
    t.studio.action(&t.ctx, Action::Clear)?;
    for tab in 0..MODULES.len() {
        t.studio.action(&t.ctx, Action::Tab(tab))?;
        check(labels(&mut t));
    }
    t.studio.ui.esign_directory =
        Some(std::env::temp_dir().join(format!("studio-en-{}", std::process::id())));
    for command in [
        "permissions",
        "digital",
        "redapply",
        "redsearch",
        "sanitize",
        "my_signature",
        "signers",
        "esignrequest",
        "inbox",
        "esignsign",
        "advanced_convert",
        "advanced_comment",
        "measure_settings",
        "split",
        "batch",
        "help",
        "deletepage",
        "insert",
        "move",
        "margin",
        "background",
        "metadata",
        "unmark",
        "number",
        "footer",
        "watermark",
        "bates",
    ] {
        t.studio.command(&t.ctx, command)?;
        assert!(t.studio.ui.dialog.is_some(), "{command}");
        check(labels(&mut t));
        t.studio.ui.dialog = None;
    }
    assert!(untranslated.is_empty(), "{untranslated:?}");
    assert_eq!(t.studio.current().name, "Firma");
    assert_eq!(t.studio.current().history.current(), &snapshot);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn pasteboard_preserves_text_groups_and_neighbours() -> Result<()> {
    for group in [false, true] {
        let ctx = Context::default();
        let mut app = Studio::new(Engine::load(&library()?)?, false, None);
        let mut data = app.engine.blank()?;
        for (line, y) in [("First", 300.), ("Second", 240.), ("Untouched", 110.)] {
            data = app
                .engine
                .insert_text(&data, 0, [110., y], line, TextStylePdf::default())?;
        }
        app.open_doc(&ctx, "Pasteboard", data)?;
        let mut ids = vec![Element::Item(0)];
        if group {
            ids.push(Element::Item(1));
        }
        app.select_elements(&ctx, ids.clone())?;
        if group {
            app.set_group(&ctx, true)?;
        }
        let original = app.current().history.current().clone();
        let neighbour = app.view.as_ref().unwrap().items[2].bounds;
        let old = app.view.as_ref().unwrap().items[0].bounds;
        app.nudge(&ctx, [700., -600.])?;
        let moved = app.view.as_ref().unwrap().items[0].bounds;
        assert!(moved[0] > 600. && moved[3] < 0.);
        app.action(&ctx, Action::Clear)?;
        app.action(&ctx, Action::Cmd("outside-next"))?;
        assert_eq!(app.elements(), ids);
        app.action(&ctx, Action::Cmd("outside-return"))?;
        let view = app.view.as_ref().unwrap();
        let returned = view.items[0].bounds;
        assert!(returned[0] > 0. && returned[2] < 600. && returned[1] > 0. && returned[3] < 850.);
        assert!(((returned[2] - returned[0]) - (old[2] - old[0])).abs() < 0.01);
        assert_eq!(view.items[2].bounds, neighbour);
        assert_eq!(app.group_selected(), group);
        app.action(&ctx, Action::Undo)?;
        app.action(&ctx, Action::Undo)?;
        assert_eq!(app.current().history.current(), &original);
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_trasferimento_reale_fra_pagine_due_direzioni_e_annulla() -> Result<()> {
    photo_transfer(false)
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_trasferimento_in_background_nelle_tre_viste() -> Result<()> {
    photo_transfer(true)
}

fn large_photo_fixture(bytes: &[u8]) -> Result<Snapshot> {
    let mut pdf = lopdf::Document::load_mem(bytes)?;
    let padding = pdf.add_object(
        lopdf::Stream::new(lopdf::Dictionary::new(), vec![0; 4 << 20]).with_compression(false),
    );
    pdf.catalog_mut()?.set("TestPadding", padding);
    let mut data = Vec::new();
    pdf.save_to(&mut data)?;
    assert!(data.len() > 4 << 20);
    Ok(data.into())
}

fn wait_photo(t: &mut Pilot) {
    let start = std::time::Instant::now();
    while t.studio.photo_move.is_some() {
        assert!(
            start.elapsed().as_secs() < 30,
            "Verifica dello spostamento bloccata"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        t.frame(vec![]);
    }
    t.frame(vec![]);
}

fn live_photo_pilot(mode: &'static str) -> Result<Pilot> {
    let mut t = viste_pilot(mode, 3)?;
    let e = &t.studio.engine;
    let data = e.add_image(
        t.studio.current().history.current(),
        0,
        [100., 550., 300., 650.],
        &image_test_picture(),
    )?;
    let data = e.add_image(
        &data,
        0,
        [100., 250., 300., 350.],
        &image_test_picture().grayscale(),
    )?;
    let data = large_photo_fixture(&data)?;
    t.studio.change(&t.ctx, data, "")?;
    for _ in 0..4 {
        t.frame(vec![]);
    }
    Ok(t)
}

fn assert_photo_position(actual: [f32; 4], wanted: [f32; 4]) {
    assert!(
        actual
            .into_iter()
            .zip(wanted)
            .all(|(x, y)| (x - y).abs() < 0.1),
        "{actual:?} != {wanted:?}"
    );
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_guide_e_opzione_valgono_anche_per_il_secondo_trascinamento() -> Result<()> {
    for (modifiers, dx) in [(Modifiers::NONE, 0.), (Modifiers::ALT, 6.)] {
        let mut t = live_photo_pilot("spread")?;
        let r = t.studio.ui.sheet_rect.unwrap();
        let a = r.left_bottom() + vec2(164., -615.) / 3.;
        let b = a + vec2(27., 0.);
        t.drag(a, b);
        assert!(t.studio.photo_move.is_some());
        // The second image on this sheet has its left edge at x=100.
        t.drag_with_modifiers(b, a + vec2(2., 6.), modifiers);
        wait_photo(&mut t);
        t.ok();
        assert_photo_position(
            selected_image_bounds(&t),
            [100. + dx, 532., 300. + dx, 632.],
        );
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_ritorno_al_punto_iniziale_non_crea_una_revisione() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let original = t.studio.current().history.current().clone();
    let revision = t.studio.current().revision;
    let r = t.studio.ui.sheet_rect.unwrap();
    let a = r.left_bottom() + vec2(164., -615.) / 3.;
    let b = a + vec2(r.width() + 29., 6.);
    t.drag(a, b);
    t.drag(b, a);
    wait_photo(&mut t);
    t.ok();
    assert_eq!(t.studio.current().revision, revision);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_rilascio_successivo_sostituisce_un_risultato_gia_pronto() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let original = t.studio.current().history.current().clone();
    let r = t.studio.ui.sheet_rect.unwrap();
    let a = r.left_bottom() + vec2(164., -615.) / 3.;
    let b = a + vec2(40., 6.);
    t.drag(a, b);
    // Launch the real worker, then hold the picture while it completes.
    std::thread::sleep(std::time::Duration::from_millis(65));
    t.button(b, true);
    assert!(t
        .studio
        .photo_move
        .as_ref()
        .is_some_and(|job| job.dragging()));
    std::thread::sleep(std::time::Duration::from_millis(330));
    let c = b + vec2(9., 6.);
    t.frame(vec![Event::PointerMoved(c)]);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.button(c, false);
    wait_photo(&mut t);
    t.ok();
    assert_photo_position(selected_image_bounds(&t), [247., 514., 447., 614.]);
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &original);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_trascinamenti_ripetuti_e_frecce_prima_della_conferma() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let original = t.studio.current().history.current().clone();
    let r = t.studio.ui.sheet_rect.unwrap();
    let a = r.left_bottom() + vec2(164., -615.) / 3.;
    let b = a + vec2(52., 6.);
    let c = b + vec2(-9., 4.);
    t.drag(a, b);
    assert!(t.studio.photo_move.is_some());
    t.button(b, true);
    assert!(t.studio.photo_move.as_ref().is_some_and(|j| j.dragging()));
    t.frame(vec![Event::PointerMoved(c)]);
    t.button(c, false);
    t.shortcut(Key::ArrowRight, Modifiers::NONE);
    t.shortcut(Key::ArrowRight, Modifiers::NONE);
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    wait_photo(&mut t);
    t.ok();
    assert_photo_position(selected_image_bounds(&t), [231., 520., 431., 620.]);
    assert_eq!(
        t.studio.view.as_ref().unwrap().items[1].bounds,
        [100., 250., 300., 350.]
    );
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &original);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_ripresa_sulla_pagina_vicina_e_ritorno() -> Result<()> {
    for mode in ["spread", "continuous-horizontal", "continuous-vertical"] {
        let mut t = live_photo_pilot(mode)?;
        let r = t.studio.ui.sheet_rect.unwrap();
        let delta = if mode == "continuous-vertical" {
            vec2(0., r.height() + 20.)
        } else {
            vec2(r.width() + 20., 0.)
        };
        let a = r.left_bottom() + vec2(164., -615.) / 3.;
        let b = a + delta + vec2(8., 6.);
        let c = b + vec2(6., 6.);
        t.drag(a, b);
        assert!(t.studio.photo_move.is_some());
        t.drag(b, c);
        assert!(t.studio.photo_move.is_some());
        let back = mode == "spread";
        if back {
            t.drag(c, c - delta);
        }
        wait_photo(&mut t);
        t.ok();
        assert_eq!(t.studio.current().page, i32::from(!back), "{mode}");
        assert_photo_position(selected_image_bounds(&t), [142., 514., 342., 614.]);
        let now = t.studio.current().history.current();
        assert_eq!(
            t.studio.engine.object_count(now, 0)?,
            if back { 2 } else { 1 }
        );
        assert_eq!(
            t.studio.engine.object_count(now, 1)?,
            if back { 0 } else { 1 }
        );
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_due_foto_indipendenti_dopo_il_cambio_indici() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let r = t.studio.ui.sheet_rect.unwrap();
    let a = r.left_bottom() + vec2(164., -615.) / 3.;
    let b = a + vec2(r.width() + 29., 6.);
    let other = r.left_bottom() + vec2(164., -315.) / 3.;
    t.drag(a, b);
    assert!(t.studio.photo_move.is_some());
    t.drag(other, other + vec2(12., 6.));
    wait_photo(&mut t);
    t.ok();
    assert_eq!(t.studio.current().page, 0);
    assert_photo_position(selected_image_bounds(&t), [136., 232., 336., 332.]);
    let now = t.studio.current().history.current();
    assert_eq!(t.studio.engine.object_count(now, 0)?, 1);
    assert_eq!(t.studio.engine.object_count(now, 1)?, 1);
    t.studio.action(&t.ctx, Action::Page(1))?;
    assert_photo_position(
        t.studio.view.as_ref().unwrap().items[0].bounds,
        [127., 532., 327., 632.],
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_tap_changes_focus_only_after_validation() -> Result<()> {
    for mode in ["spread", "continuous-horizontal", "continuous-vertical"] {
        let mut t = live_photo_pilot(mode)?;
        let r = t.studio.ui.sheet_rect.unwrap();
        let a = r.left_bottom() + vec2(164., -615.) / 3.;
        let other = r.left_bottom() + vec2(164., -315.) / 3.;
        t.drag(a, a + vec2(12., 6.));
        assert!(t.studio.photo_move.is_some());
        t.click(other.x, other.y);
        wait_photo(&mut t);
        t.ok();
        assert_eq!(t.studio.current().page, 0);
        assert_photo_position(selected_image_bounds(&t), [100., 250., 300., 350.]);
        assert_photo_position(
            t.studio.view.as_ref().unwrap().items[0].bounds,
            [136., 532., 336., 632.],
        );
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_tap_on_visible_neighbour_keeps_the_spread_and_selects_the_right_photo() -> Result<()>
{
    let mut t = live_photo_pilot("spread")?;
    let data = t.studio.engine.add_image(
        t.studio.current().history.current(),
        1,
        [110., 360., 310., 460.],
        &image_test_picture(),
    )?;
    t.studio.change(&t.ctx, large_photo_fixture(&data)?, "")?;
    for _ in 0..5 {
        t.frame(vec![]);
    }
    let a = t.studio.ui.sheet_rect.unwrap().left_bottom() + vec2(164., -615.) / 3.;
    let partner = t.studio.ui.spread.other.unwrap();
    let b = partner.left_bottom() + vec2(180., -396.) / 3.;
    t.drag(a, a + vec2(12., 6.));
    assert!(t.studio.photo_move.is_some());
    t.frame(vec![
        Event::PointerMoved(b),
        Event::PointerButton {
            pos: b,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos: b,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]);
    wait_photo(&mut t);
    t.ok();
    assert_eq!(t.studio.current().page, 1);
    assert_eq!(t.studio.ui.spread.left, 0);
    assert_photo_position(selected_image_bounds(&t), [110., 360., 310., 460.]);
    t.studio.action(&t.ctx, Action::Page(0))?;
    assert_photo_position(
        t.studio.view.as_ref().unwrap().items[0].bounds,
        [136., 532., 336., 632.],
    );
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_salva_solo_la_revisione_verificata_e_rispetta_esc() -> Result<()> {
    let mut t = image_test_pilot()?;
    let bounds = [80., 200., 240., 280.];
    let next = [92., 210., 252., 290.];
    let blank = t.studio.engine.blank()?;
    let data = large_photo_fixture(&t.studio.engine.add_image(
        &blank,
        0,
        bounds,
        &image_test_picture(),
    )?)?;
    let file = std::env::temp_dir().join(format!(
        "studio-photo-action-{}-{}.pdf",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::write(&file, &data)?;
    t.studio.open_path(&t.ctx, file.clone())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    for cancel in [true, false] {
        let version = t.studio.current().history.current().clone();
        t.studio.action(&t.ctx, Action::Transform(bounds, next))?;
        assert!(t.studio.photo_move.is_some());
        t.studio.action(&t.ctx, Action::Save)?;
        assert!(Arc::ptr_eq(&version, t.studio.current().history.current()));
        assert!(std::fs::read(&file)? == data.as_ref());
        if cancel {
            t.studio.action(&t.ctx, Action::Clear)?;
        }
        wait_photo(&mut t);
        t.ok();
        assert_eq!(
            selected_image_bounds(&t),
            if cancel { bounds } else { next }
        );
        let now = t.studio.current().history.current();
        assert_eq!(Arc::ptr_eq(now, &version), cancel);
        assert!(std::fs::read(&file)? == now.as_ref());
        assert!(!t.studio.current().dirty());
    }
    std::fs::remove_file(file)?;
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn photo_move_rifiuta_verifica_di_revisione_superata() -> Result<()> {
    let mut t = image_test_pilot()?;
    let bounds = [80., 200., 240., 280.];
    let blank = t.studio.engine.blank()?;
    let data = large_photo_fixture(&t.studio.engine.add_image(
        &blank,
        0,
        bounds,
        &image_test_picture(),
    )?)?;
    t.studio.open_doc(&t.ctx, "Foto", data.clone())?;
    t.studio.action(&t.ctx, Action::Tab(3))?;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.studio
        .action(&t.ctx, Action::Transform(bounds, [92., 210., 252., 290.]))?;
    assert!(t.studio.photo_move.is_some());
    t.studio.docs[t.studio.active].revision += 1;
    let start = std::time::Instant::now();
    while t.studio.collect_photo_move(&t.ctx).is_ok() {
        assert!(t.studio.photo_move.is_some());
        assert!(start.elapsed().as_secs() < 30);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(Arc::ptr_eq(t.studio.current().history.current(), &data));
    assert!(!t.studio.current().dirty());
    assert_eq!(selected_image_bounds(&t), bounds);
    Ok(())
}

fn photo_transfer(large: bool) -> Result<()> {
    for mode in ["spread", "continuous-horizontal", "continuous-vertical"] {
        let mut t = viste_pilot(mode, 3)?;
        let e = &t.studio.engine;
        let old = t.studio.current().history.current();
        let data = e.add_image(old, 0, [100., 550., 300., 650.], &image_test_picture())?;
        let data = e.add_image(
            &data,
            1,
            [60., 250., 260., 350.],
            &image_test_picture().grayscale(),
        )?;
        let data = e.insert_text(&data, 2, [10., 90.], "Intatto", TextStylePdf::default())?;
        let data = if large {
            large_photo_fixture(&data)?
        } else {
            data
        };
        let third = e.render_page(&data, 2, 350)?;
        let dest = e.render_page(&data, 1, 350)?;
        t.studio.change(&t.ctx, data.clone(), "Foto")?;
        for _ in 0..4 {
            t.frame(vec![]);
        }
        let indicator = t.ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .iter()
                .any(|id| id.id == Id::new("indicatore"))
        });
        assert_eq!(indicator, mode == "spread", "{mode}");
        let delta = |r: Rect| {
            if mode == "continuous-vertical" {
                vec2(0., r.height() + 20.)
            } else {
                vec2(r.width() + 20., 0.)
            }
        };
        let r = t.studio.ui.sheet_rect.unwrap();
        // Non prendere la foto al centro. Anche il punto di presa deve restare fisso.
        let a = r.left_bottom() + vec2(164., -615.) / 3.;
        let b = a + delta(r) + vec2(9., 7.);
        assert!(
            t.studio.ui.canvas_viewport.unwrap().contains(b),
            "{mode} {b:?}"
        );
        t.drag(a, b);
        if large {
            wait_photo(&mut t);
        }
        t.ok();
        assert_eq!(t.studio.current().page, 1, "{mode}");
        let first = t.studio.current().history.current().clone();
        assert_eq!(t.studio.engine.object_count(&first, 0)?, 0);
        assert_eq!(t.studio.engine.object_count(&first, 1)?, 2);
        let after = selected_image_bounds(&t);
        for (x, wanted) in after.into_iter().zip([127., 529., 327., 629.]) {
            assert!((x - wanted).abs() < 0.1, "{mode} {after:?}");
        }
        let r = t.studio.ui.sheet_rect.unwrap();
        let center = selected_image_screen(&t).center();
        let goal = center - delta(r);
        assert!(
            t.studio.ui.canvas_viewport.unwrap().contains(goal),
            "{mode} {goal:?}"
        );
        t.drag(center, goal);
        if large {
            wait_photo(&mut t);
        }
        t.ok();
        let second = t.studio.current().history.current().clone();
        assert_eq!(t.studio.current().page, 0, "{mode}");
        assert_eq!(t.studio.engine.object_count(&second, 0)?, 1);
        assert_eq!(t.studio.engine.object_count(&second, 1)?, 1);
        assert!(t.studio.engine.render_page(&second, 1, 350)? == dest);
        assert!(t.studio.engine.render_page(&second, 2, 350)? == third);
        t.studio.action(&t.ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(t.studio.current().history.current(), &first));
        t.studio.action(&t.ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(t.studio.current().history.current(), &data));
        t.studio.action(&t.ctx, Action::Redo)?;
        assert!(Arc::ptr_eq(t.studio.current().history.current(), &first));
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_tocco_leggero_cambia_selezione_al_primo_tocco() -> Result<()> {
    for mode in ["spread", "continuous-horizontal", "continuous-vertical"] {
        let mut t = viste_pilot(mode, 3)?;
        let e = &t.studio.engine;
        let old = t.studio.current().history.current();
        let data = e.add_image(old, 0, [100., 550., 300., 650.], &image_test_picture())?;
        let data = e.add_image(
            &data,
            1,
            [100., 550., 300., 650.],
            &image_test_picture().grayscale(),
        )?;
        t.studio.change(&t.ctx, data.clone(), "Foto")?;
        for _ in 0..4 {
            t.frame(vec![]);
        }
        for page in [0, 1, 0, 1] {
            let r = t.studio.ui.sheet_rect.unwrap();
            let delta = if mode == "continuous-vertical" {
                vec2(0., r.height() + 20.)
            } else {
                vec2(r.width() + 20., 0.)
            };
            let pos = r.left_bottom()
                + vec2(200., -600.) / 3.
                + delta * (page - t.studio.current().page) as f32;
            assert!(t.studio.ui.canvas_viewport.unwrap().contains(pos));
            let tap = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            t.frame(vec![Event::PointerMoved(pos), tap(true), tap(false)]);
            t.frame(vec![]);
            t.ok();
            assert_eq!(t.studio.current().page, page, "{mode}");
            assert!(t.studio.selected.is_some(), "{mode} {page}");
            assert!(t.studio.ui.photo_editor.is_none());
            assert!(Arc::ptr_eq(t.studio.current().history.current(), &data));
        }
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn viste_precaricano_pagine_modificabili_senza_cambiare_selezione() -> Result<()> {
    for mode in ["spread", "continuous-vertical", "continuous-horizontal"] {
        let mut t = viste_pilot(mode, 4)?;
        let mut source = t.studio.current().history.current().clone();
        for page in 0..4 {
            source = t.studio.engine.insert_text(
                &source,
                page,
                [50., 550.],
                "Indice",
                TextStylePdf::default(),
            )?;
        }
        t.studio.change(&t.ctx, source.clone(), "Pagine")?;
        t.studio.action(&t.ctx, Action::Pick(0, false))?;
        let start = std::time::Instant::now();
        loop {
            t.frame(vec![]);
            t.ok();
            assert_eq!(t.studio.current().page, 0);
            assert!(t.studio.selected.is_some());
            if [1, 2]
                .iter()
                .all(|i| t.studio.ui.page_cache.ready(t.studio.current(), *i))
            {
                break;
            }
            assert!(start.elapsed().as_secs() < 10, "{mode}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let cached = t
            .studio
            .ui
            .page_cache
            .view(t.studio.current(), 2)
            .unwrap()
            .texture
            .id();
        t.studio.action(&t.ctx, Action::Page(2))?;
        assert_eq!(t.studio.view.as_ref().unwrap().texture.id(), cached);
        t.studio.action(&t.ctx, Action::Pick(0, true))?;
        assert_eq!(t.studio.edit.as_ref().unwrap().new, "Indice");
        assert!(Arc::ptr_eq(t.studio.current().history.current(), &source));
    }
    Ok(())
}

fn wait_geometry(t: &mut Pilot) {
    let start = std::time::Instant::now();
    while t.studio.editing_busy() {
        assert!(start.elapsed().as_secs() < 30);
        std::thread::sleep(std::time::Duration::from_millis(6));
        t.frame(vec![]);
    }
    t.frame(vec![]);
    t.ok();
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn geometry_large_resize_rotation_and_escape() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let original = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.studio.action(
        &t.ctx,
        Action::Transform([100., 550., 300., 650.], [100., 600., 200., 650.]),
    )?;
    assert!(t.studio.pending.is_some());
    t.studio.action(&t.ctx, Action::Clear)?;
    assert!(Arc::ptr_eq(&original, t.studio.current().history.current()));
    t.studio.action(&t.ctx, Action::ImageResize([100., 50.]))?;
    assert!(t.studio.pending.is_some());
    t.studio.action(&t.ctx, Action::RotateSelection(90.))?;
    wait_geometry(&mut t);
    assert_photo_position(selected_image_bounds(&t), [125., 575., 175., 675.]);
    for _ in 0..2 {
        t.studio.action(&t.ctx, Action::Undo)?;
    }
    assert_eq!(t.studio.current().history.current(), &original);
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn geometry_large_group_move_and_separate() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    t.studio.action(
        &t.ctx,
        Action::SelectElements(vec![Element::Item(0), Element::Item(1)]),
    )?;
    t.studio.action(&t.ctx, Action::Cmd("group-objects"))?;
    assert!(t.studio.pending.is_some());
    wait_geometry(&mut t);
    assert!(t.studio.group_selected());
    t.studio.action(&t.ctx, Action::Nudge([8., -3.]))?;
    assert!(t.studio.pending.is_some());
    wait_geometry(&mut t);
    assert!(t.studio.group_selected());
    let objects = &t.studio.view.as_ref().unwrap().items;
    assert_photo_position(objects[0].bounds, [108., 547., 308., 647.]);
    assert_photo_position(objects[1].bounds, [108., 247., 308., 347.]);
    t.studio.action(&t.ctx, Action::Cmd("ungroup-objects"))?;
    wait_geometry(&mut t);
    assert!(t.studio.view.as_ref().unwrap().groups.is_empty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn large_submission_superseded_then_repeat_text() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let data = large_photo_fixture(t.studio.current().history.current())?;
    t.studio.change(&t.ctx, data.clone(), "")?;
    t.studio.ui.draw = "text";
    t.studio.action(&t.ctx, Action::AddText([32., 720.]))?;
    t.studio.edit.as_mut().unwrap().new = "prima".into();
    t.studio.action(&t.ctx, Action::Replace)?;
    assert!(t.studio.submission.is_some());
    t.studio.edit.as_mut().unwrap().new = "13  2     7".into();
    wait_geometry(&mut t);
    assert!(Arc::ptr_eq(&data, t.studio.current().history.current()));
    assert_eq!(t.studio.edit.as_ref().unwrap().new, "13  2     7");
    t.studio.action(&t.ctx, Action::Replace)?;
    t.studio.action(&t.ctx, Action::AddText([32., 680.]))?;
    wait_geometry(&mut t);
    assert_eq!(t.studio.ui.draw, "text");
    assert!(t.studio.edit.is_some());
    assert!(t
        .studio
        .view
        .as_ref()
        .unwrap()
        .items
        .iter()
        .any(|o| matches!(&o.kind,Kind::Text(s) if s.contains("13") && s.contains("7"))));
    t.studio.action(&t.ctx, Action::Clear)?;
    t.studio.action(&t.ctx, Action::Undo)?;
    assert_eq!(t.studio.current().history.current(), &data);
    t.studio.action(&t.ctx, Action::AddText([32., 680.]))?;
    t.studio.edit.as_mut().unwrap().new = "annulla".into();
    t.studio.action(&t.ctx, Action::Replace)?;
    assert!(t.studio.submission.is_some());
    assert!(t.studio.delay_close(&t.ctx, true));
    assert!(t.studio.closing_after_edits);
    t.studio.action(&t.ctx, Action::Clear)?;
    assert!(t.studio.submission.is_none() && t.studio.edit.is_none());
    assert!(!t.studio.closing_after_edits);
    assert_eq!(t.studio.current().history.current(), &data);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn large_revision_paste_undo_redo_and_cancel() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let mut data = t.studio.current().history.current().clone();
    for _ in 0..3 {
        data = large_photo_fixture(&data)?;
    }
    t.studio.change(&t.ctx, data.clone(), "")?;
    assert!(data.len() > 16 << 20);
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.studio.action(&t.ctx, Action::Copy)?;
    t.studio.action(&t.ctx, Action::Paste)?;
    assert!(t.studio.travel.is_some());
    t.studio.action(&t.ctx, Action::Clear)?;
    assert!(Arc::ptr_eq(t.studio.current().history.current(), &data));
    t.studio.action(&t.ctx, Action::Paste)?;
    wait_geometry(&mut t);
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 3);
    t.studio.action(&t.ctx, Action::Undo)?;
    wait_geometry(&mut t);
    assert_eq!(t.studio.current().history.current(), &data);
    t.studio.action(&t.ctx, Action::Redo)?;
    assert!(t.studio.travel.is_some());
    t.studio.action(&t.ctx, Action::Undo)?;
    wait_geometry(&mut t);
    assert_eq!(t.studio.current().history.current(), &data);
    assert_eq!(t.studio.view.as_ref().unwrap().items.len(), 2);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn cache_keeps_only_pixels_of_unaffected_pages() -> Result<()> {
    for mode in ["continuous-vertical", "continuous-horizontal"] {
        let mut t = live_photo_pilot(mode)?;
        t.studio.action(&t.ctx, Action::Page(1))?;
        let neighbour = t.studio.view.as_ref().unwrap().texture.id();
        t.studio.action(&t.ctx, Action::Page(0))?;
        let original = t.studio.current().history.current().clone();
        assert!(t.studio.ui.page_cache.ready(t.studio.current(), 1));
        t.studio.action(&t.ctx, Action::Pick(0, false))?;
        t.studio.action(&t.ctx, Action::ImageResize([120., 60.]))?;
        assert!(t.studio.pending.is_some());
        let start = std::time::Instant::now();
        while t.studio.pending.is_some() {
            assert!(start.elapsed().as_secs() < 30);
            std::thread::sleep(std::time::Duration::from_millis(8));
            t.studio.poll_geometry(&t.ctx)?;
        }
        assert_eq!(t.studio.ui.continuous.cached_surface(1), Some(neighbour));
        assert!(t.studio.ui.continuous.cached_surface(0).is_none());
        assert!(!t.studio.ui.page_cache.ready(t.studio.current(), 1));
        assert!(t.studio.ui.page_cache.surfaces(&original).is_empty());
        t.studio.action(&t.ctx, Action::Undo)?;
        wait_geometry(&mut t);
        assert!(t.studio.ui.continuous.cached_surface(1) != Some(neighbour));
        assert_eq!(t.studio.current().history.current(), &original);
    }
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn large_save_keeps_later_changes_dirty_and_detects_conflicts() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let mut previous = t.studio.current().history.current().clone();
    for _ in 0..3 {
        previous = large_photo_fixture(&previous)?;
    }
    let revision = large_photo_fixture(&previous)?;
    let path = std::env::temp_dir().join(format!("studio-save-pilot-{}.pdf", std::process::id()));
    crate::saving::write_copy(&path, &previous)?;
    let i = t.studio.active;
    t.studio.docs[i].saved = previous.clone();
    t.studio.docs[i].path = Some(path.clone());
    t.studio.change(&t.ctx, revision.clone(), "")?;
    t.studio.action(&t.ctx, Action::Save)?;
    assert!(t.studio.writing.is_some());
    assert!(!t.studio.finish_normal_close(&t.ctx)?);
    let later = large_photo_fixture(&revision)?;
    t.studio.change(&t.ctx, later.clone(), "")?;
    wait_geometry(&mut t);
    assert_eq!(std::fs::read(&path)?.as_slice(), revision.as_ref());
    assert!(Arc::ptr_eq(&t.studio.current().saved, &revision));
    assert!(t.studio.current().dirty());
    assert!(Arc::ptr_eq(t.studio.current().history.current(), &later));
    std::fs::write(&path, &previous)?;
    t.studio.action(&t.ctx, Action::Save)?;
    let start = std::time::Instant::now();
    loop {
        assert!(start.elapsed().as_secs() < 30);
        if t.studio.poll_write(&t.ctx).is_err() {
            break;
        }
        assert!(t.studio.writing.is_some());
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    assert_eq!(std::fs::read(&path)?.as_slice(), previous.as_ref());
    std::fs::remove_file(path)?;
    assert!(Arc::ptr_eq(&t.studio.current().saved, &revision));
    assert!(t.studio.current().dirty());
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn background_copy_as_and_first_save_pin_the_requested_snapshot() -> Result<()> {
    use crate::saving::Mode;
    let mut t = live_photo_pilot("spread")?;
    let index = t.studio.active;
    let initial = t.studio.current().history.current().clone();
    let mut data = initial.clone();
    for _ in 0..3 {
        data = large_photo_fixture(&data)?;
    }
    t.studio.change(&t.ctx, data.clone(), "")?;
    t.studio.docs[index].path = None;
    let root = std::env::temp_dir().join(format!(
        "studio-as-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&root)?;
    let first = root.join("first.pdf");
    let copy = root.join("copy.pdf");
    let renamed = root.join("new.pdf");
    t.studio.start_write(&t.ctx, Mode::Save, first.clone())?;
    wait_geometry(&mut t);
    assert!(!t.studio.current().dirty());
    assert_eq!(t.studio.current().path.as_ref(), Some(&first));
    assert_eq!(t.studio.current().name, "first");
    let later = large_photo_fixture(&data)?;
    t.studio.change(&t.ctx, later.clone(), "")?;
    assert!(t
        .studio
        .start_write(&t.ctx, Mode::Copy, first.clone())
        .is_err());
    t.studio.start_write(&t.ctx, Mode::Copy, copy.clone())?;
    wait_geometry(&mut t);
    assert_eq!(t.studio.current().path.as_ref(), Some(&first));
    assert!(t.studio.current().dirty());
    assert!(Arc::ptr_eq(&t.studio.current().saved, &data));
    t.studio.start_write(&t.ctx, Mode::As, renamed.clone())?;
    t.studio.change(&t.ctx, initial.clone(), "")?;
    wait_geometry(&mut t);
    assert_eq!(t.studio.current().name, "new");
    assert_eq!(t.studio.current().path.as_ref(), Some(&renamed));
    assert!(Arc::ptr_eq(&t.studio.current().saved, &later));
    assert!(Arc::ptr_eq(&initial, t.studio.current().history.current()));
    assert!(t.studio.current().dirty());
    assert!(std::fs::read(&first)?.as_slice() == data.as_ref());
    for path in [copy, renamed] {
        assert!(std::fs::read(&path)?.as_slice() == later.as_ref());
        std::fs::remove_file(path)?;
    }
    std::fs::remove_file(first)?;
    std::fs::remove_dir(root)?;
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn chained_move_resize_rotate_and_history_on_one_selection() -> Result<()> {
    let mut t = live_photo_pilot("spread")?;
    let original = t.studio.current().history.current().clone();
    let other = t.studio.view.as_ref().unwrap().items[1].bounds;
    t.studio.action(&t.ctx, Action::Pick(0, false))?;
    t.studio.action(
        &t.ctx,
        Action::Transform([100., 550., 300., 650.], [115., 550., 315., 650.]),
    )?;
    assert!(t.studio.photo_move.is_some());
    t.studio.action(&t.ctx, Action::ImageResize([120., 60.]))?;
    t.studio.action(&t.ctx, Action::ImageResize([100., 50.]))?;
    t.studio.action(&t.ctx, Action::RotateSelection(90.))?;
    wait_geometry(&mut t);
    assert_photo_position(selected_image_bounds(&t), [140., 575., 190., 675.]);
    assert_photo_position(t.studio.view.as_ref().unwrap().items[1].bounds, other);
    for _ in 0..3 {
        t.studio.action(&t.ctx, Action::Undo)?;
        wait_geometry(&mut t);
    }
    assert_eq!(t.studio.current().history.current(), &original);
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn permanent_page_rotation_distinct_from_view_and_undoable() -> Result<()> {
    let mut t = image_test_pilot()?;
    let original = t.studio.current().history.current().clone();
    t.studio.action(&t.ctx, Action::Cmd("rotate"))?;
    assert_eq!(t.studio.ui.angle, 1);
    assert!(!t.studio.current().history.can_undo());
    assert_eq!(t.studio.engine.page_rotations(&original)?, [0]);
    t.studio.ui.upright = true;
    for (action, angle) in [
        (Action::Cmd("rotpage-left"), 3),
        (Action::Undo, 0),
        (Action::Redo, 3),
        (Action::Cmd("rotpage-half"), 1),
        (Action::Cmd("rotpage"), 2),
        (Action::Cmd("rotpage-half"), 0),
    ] {
        t.studio.action(&t.ctx, action)?;
        assert_eq!(t.studio.ui.angle, 0);
        assert!(!t.studio.ui.upright);
        assert_eq!(t.studio.view.as_ref().unwrap().rotation, angle);
        let bytes = t.studio.current().history.current();
        assert_eq!(t.studio.engine.page_rotations(bytes)?, [angle]);
    }
    let active = t.studio.active;
    t.studio.docs[active].locked = true;
    let before = t.studio.current().history.current().clone();
    assert!(t.studio.action(&t.ctx, Action::Cmd("rotpage")).is_err());
    assert!(t.studio.current().history.current() == &before);
    Ok(())
}
