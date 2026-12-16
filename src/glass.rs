//! Materiali AppKit sotto la superficie OpenGL, solo nelle aree dell'interfaccia.
//! Il contentView di winit, il delegate e la catena dei responder restano intatti.
//! Il testo egui usa contrasto esplicito: non si dichiara vibrancy adattiva dei glifi.
//! Il backing della finestra e delle piastre è opaco: il desktop non è una sorgente visibile.
use eframe::egui::{Context, Rect};
use studio_pdf::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MaterialKind {
    LiquidGlass,
    Vibrancy,
    Opaque,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Capabilities {
    pub kind: MaterialKind,
    pub reduce_transparency: bool,
    pub increase_contrast: bool,
    pub reduce_motion: bool,
}

impl Capabilities {
    fn opaque() -> Self {
        Self {
            kind: MaterialKind::Opaque,
            reduce_transparency: false,
            increase_contrast: false,
            reduce_motion: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    Toolbar,
    Sidebar,
    Floating,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Region {
    pub rect: Rect,
    pub radius: f32,
    pub role: Role,
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol};
    use objc2::{
        define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly, Message,
    };
    use objc2_app_kit::{NSApplication, NSAutoresizingMaskOptions, NSView, NSWindow};
    use objc2_core_graphics::CGColor;
    use objc2_foundation::{
        NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString,
    };
    use std::{cell::RefCell, ptr};

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification: &'static NSString;
        static NSAppearanceNameAqua: &'static NSString;
        static NSAppearanceNameDarkAqua: &'static NSString;
    }

    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {
        static kCACornerCurveContinuous: &'static NSString;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorGetAlpha(color: *const CGColor) -> f64;
    }

    // NSGlassEffectView.h in the macOS 26 SDK: Regular = 0, Clear = 1.
    // Resolve the view class at runtime so older supported systems use vibrancy.
    const GLASS_STYLE_CLEAR: isize = 1;

    define_class!(
        #[unsafe(super(NSView))]
        #[name = "StudioPDFMaterialBackground"]
        #[thread_kind = MainThreadOnly]
        struct Background;

        // SAFETY: NSObjectProtocol does not add invariants.
        unsafe impl NSObjectProtocol for Background {}

        impl Background {
            #[unsafe(method(hitTest:))]
            fn hit_test(&self, _point: NSPoint) -> *mut NSView { ptr::null_mut() }

            #[unsafe(method(acceptsFirstResponder))]
            fn accepts_first_responder(&self) -> bool { false }

            #[unsafe(method(isOpaque))]
            fn opaque(&self) -> bool { false }
        }
    );

    impl Background {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(());
            // SAFETY: ordinary NSView initializer after Rust ivars initialization.
            unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
        }
    }

    struct ObserverIvars {
        context: RefCell<Context>,
    }
    define_class!(
        #[unsafe(super(objc2_foundation::NSObject))]
        #[name = "StudioPDFMaterialAccessibilityObserver"]
        #[thread_kind = MainThreadOnly]
        #[ivars = ObserverIvars]
        struct AccessibilityObserver;

        // SAFETY: NSObjectProtocol does not add invariants.
        unsafe impl NSObjectProtocol for AccessibilityObserver {}

        impl AccessibilityObserver {
            #[unsafe(method(displayOptionsChanged:))]
            fn changed(&self, _notification: &NSNotification) {
                self.ivars().context.borrow().request_repaint();
            }
        }
    );

    impl AccessibilityObserver {
        fn new(mtm: MainThreadMarker, context: &Context) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(ObserverIvars {
                context: RefCell::new(context.clone()),
            });
            // SAFETY: ordinary NSObject initializer after initializing Rust ivars.
            unsafe { msg_send![super(this), init] }
        }
    }

    struct Observation {
        receiver: Retained<AccessibilityObserver>,
        center: Retained<NSNotificationCenter>,
    }
    impl Drop for Observation {
        fn drop(&mut self) {
            // SAFETY: this is the exact retained observer registered on this center.
            unsafe {
                self.center.removeObserver(&self.receiver);
            }
        }
    }

    struct Plate {
        host: Retained<Background>,
        effect: Retained<NSView>,
        _content: Option<Retained<Background>>,
        frame: NSRect,
        radius: f32,
        role: Role,
    }

    impl Drop for Plate {
        fn drop(&mut self) {
            self.host.removeFromSuperview();
        }
    }

    struct Bridge {
        window: Retained<NSWindow>,
        original: Retained<NSView>,
        parent: Retained<NSView>,
        kind: MaterialKind,
        dark: bool,
        plates: Vec<Plate>,
    }

    thread_local! {
        static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
        static OBSERVER: RefCell<Option<Observation>> = const { RefCell::new(None) };
    }

    fn workspace() -> Option<Retained<AnyObject>> {
        let class = AnyClass::get(c"NSWorkspace")?;
        // SAFETY: public class method, available on all supported macOS versions.
        Some(unsafe { msg_send![class, sharedWorkspace] })
    }

    pub(crate) fn availability() -> Capabilities {
        if MainThreadMarker::new().is_none() {
            return Capabilities::opaque();
        }
        let Some(workspace) = workspace() else {
            return Capabilities::opaque();
        };
        // SAFETY: standard display accessibility preferences on the AppKit thread.
        let (reduce_transparency, increase_contrast, reduce_motion): (bool, bool, bool) = unsafe {
            (
                msg_send![&*workspace, accessibilityDisplayShouldReduceTransparency],
                msg_send![&*workspace, accessibilityDisplayShouldIncreaseContrast],
                msg_send![&*workspace, accessibilityDisplayShouldReduceMotion],
            )
        };
        let kind = if reduce_transparency || increase_contrast {
            MaterialKind::Opaque
        } else if AnyClass::get(c"NSGlassEffectView").is_some() {
            // The class is resolved at runtime; no macOS 26 symbol is linked.
            MaterialKind::LiquidGlass
        } else if AnyClass::get(c"NSVisualEffectView").is_some() {
            MaterialKind::Vibrancy
        } else {
            MaterialKind::Opaque
        };
        Capabilities {
            kind,
            reduce_transparency,
            increase_contrast,
            reduce_motion,
        }
    }

    fn observe(mtm: MainThreadMarker, context: &Context) {
        OBSERVER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if let Some(observation) = slot.as_ref() {
                *observation.receiver.ivars().context.borrow_mut() = context.clone();
                return;
            }
            let Some(workspace) = workspace() else { return };
            let receiver = AccessibilityObserver::new(mtm, context);
            // SAFETY: public NSWorkspace center, observer and matching notification selector.
            let center: Retained<NSNotificationCenter> =
                unsafe { msg_send![&*workspace, notificationCenter] };
            unsafe {
                center.addObserver_selector_name_object(
                    &receiver,
                    sel!(displayOptionsChanged:),
                    Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                    None,
                );
            }
            *slot = Some(Observation { receiver, center });
        });
    }

    fn opaque_plate_color(dark: bool) -> Result<Retained<AnyObject>> {
        let color = AnyClass::get(c"NSColor").ok_or("Colori AppKit non disponibili.")?;
        let rgb = crate::appearance::Palette::for_appearance(
            crate::appearance::ThemeMode::Glass,
            false,
            dark,
        )
        .panel;
        let [red, green, blue] = [rgb.r(), rgb.g(), rgb.b()].map(|v| f64::from(v) / 255.);
        // SAFETY: an app-owned, non-dynamic sRGB colour with alpha exactly one.
        Ok(unsafe {
            msg_send![color,
            colorWithSRGBRed: red, green: green, blue: blue, alpha: 1.0f64]
        })
    }

    fn window_material(window: &NSWindow, glass: bool, dark: bool) {
        let Some(color) = AnyClass::get(c"NSColor") else {
            return;
        };
        // SAFETY: public NSColor/NSWindow methods; only the window background and
        // compositing flag change. The OpenGL view/layer are never reparented.
        unsafe {
            let background: Retained<AnyObject> = if glass || dark {
                let Ok(color) = opaque_plate_color(dark) else {
                    return;
                };
                color
            } else {
                msg_send![color, windowBackgroundColor]
            };
            let _: () = msg_send![window, setBackgroundColor: &*background];
        }
        // Glass is now the appearance of controls, not transparency through the app.
        window.setOpaque(true);
    }

    /// Opaque app-owned backing, native rim and shadow; no wallpaper bitmap.
    /// Together with opaque egui surfaces this prevents desktop/window bleed-through.
    /// Layers remain on the decorative sibling, never on the winit content view.
    fn plate_edge(host: &Background, radius: f32, role: Role, dark: bool) -> Result<()> {
        host.setWantsLayer(true);
        let color = AnyClass::get(c"NSColor").ok_or("Colori AppKit non disponibili.")?;
        // SAFETY: wantsLayer creates an ordinary public CALayer. NSColor's
        // CGColors are retained by CALayer's border/shadow properties.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![host, layer];
            let layer = layer.ok_or("Bordo del materiale non disponibile.")?;
            let border: Retained<AnyObject> = msg_send![color,
                colorWithSRGBRed: 1.0f64, green: 1.0f64, blue: 1.0f64, alpha: 0.34f64];
            let shadow: Retained<AnyObject> = msg_send![color, blackColor];
            let backing = opaque_plate_color(dark)?;
            let border_color: *const CGColor = msg_send![&*border, CGColor];
            let shadow_color: *const CGColor = msg_send![&*shadow, CGColor];
            let backing_color: *const CGColor = msg_send![&*backing, CGColor];
            let _: () = msg_send![&*layer, setBackgroundColor: backing_color];
            let _: () = msg_send![&*layer, setCornerRadius: f64::from(radius.max(0.))];
            let _: () = msg_send![&*layer, setCornerCurve: kCACornerCurveContinuous];
            let _: () = msg_send![&*layer, setMasksToBounds: false];
            let _: () = msg_send![&*layer, setAllowsEdgeAntialiasing: true];
            let _: () = msg_send![&*layer, setBorderWidth: 0.6f64];
            let _: () = msg_send![&*layer, setBorderColor: border_color];
            let _: () = msg_send![&*layer, setShadowColor: shadow_color];
            let opacity = if role == Role::Floating {
                0.15f32
            } else {
                0.08f32
            };
            let _: () = msg_send![&*layer, setShadowOpacity: opacity];
            let _: () = msg_send![&*layer, setShadowRadius: if role == Role::Floating { 15.0f64 } else { 9.0f64 }];
            let _: () = msg_send![&*layer, setShadowOffset: NSSize::new(0., -3.)];
        }
        Ok(())
    }

    fn vibrancy_corner(effect: &NSView, radius: f32) -> Result<()> {
        effect.setWantsLayer(true);
        // SAFETY: this is the fallback's own layer, not any winit layer.
        unsafe {
            let layer: Option<Retained<AnyObject>> = msg_send![effect, layer];
            let layer = layer.ok_or("Contorno del materiale non disponibile.")?;
            let _: () = msg_send![&*layer, setCornerRadius: f64::from(radius.max(0.))];
            let _: () = msg_send![&*layer, setCornerCurve: kCACornerCurveContinuous];
            let _: () = msg_send![&*layer, setMasksToBounds: true];
        }
        Ok(())
    }

    fn effect(
        mtm: MainThreadMarker,
        kind: MaterialKind,
        region: Region,
        dark: bool,
    ) -> Result<Plate> {
        let class = AnyClass::get(if kind == MaterialKind::LiquidGlass {
            c"NSGlassEffectView"
        } else {
            c"NSVisualEffectView"
        })
        .ok_or("Materiale AppKit non disponibile.")?;
        let host = Background::new(mtm);
        // SAFETY: these runtime classes are NSView subclasses. NSView owns their
        // frame/lifetime; no subclass ivars are accessed through a cast.
        let effect: Retained<NSView> = unsafe { msg_send![class, new] };
        // Only the decorative views follow the in-app appearance.
        let name = unsafe {
            if dark {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        let appearance_class =
            AnyClass::get(c"NSAppearance").ok_or("Aspetto AppKit non disponibile.")?;
        let appearance: Option<Retained<AnyObject>> =
            unsafe { msg_send![appearance_class, appearanceNamed: name] };
        let appearance = appearance.ok_or("Aspetto AppKit non disponibile.")?;
        unsafe {
            let _: () = msg_send![&*host, setAppearance: &*appearance];
            let _: () = msg_send![&*effect, setAppearance: &*appearance];
        }
        effect.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        let content = if kind == MaterialKind::LiquidGlass {
            let content = Background::new(mtm);
            // The native Clear effect remains decorative. Its own content is
            // app-backed and opaque; egui also paints opaque control surfaces.
            // We do not expose the desktop or claim adaptive foreground vibrancy.
            content.setWantsLayer(true);
            unsafe {
                let layer: Option<Retained<AnyObject>> = msg_send![&*content, layer];
                let layer = layer.ok_or("Fondo opaco del materiale non disponibile.")?;
                let backing = opaque_plate_color(dark)?;
                let backing_color: *const CGColor = msg_send![&*backing, CGColor];
                let _: () = msg_send![&*layer, setBackgroundColor: backing_color];
                let _: () = msg_send![&*effect, setContentView: &*content];
                let _: () = msg_send![&*effect, setStyle: GLASS_STYLE_CLEAR];
                // Reflections use Clear; opacity is guaranteed by the backing,
                // rather than by a tint that could still transmit other windows.
                let _: () = msg_send![&*effect, setTintColor: ptr::null::<AnyObject>()];
                let _: () = msg_send![&*effect, setCornerRadius: f64::from(region.radius.max(0.))];
            }
            Some(content)
        } else {
            unsafe {
                let material = match region.role {
                    Role::Toolbar => 3isize,
                    Role::Sidebar => 7,
                    Role::Floating => 6,
                };
                let _: () = msg_send![&*effect, setMaterial: material];
                let _: () = msg_send![&*effect, setBlendingMode: 1isize]; // WithinWindow.
                let _: () = msg_send![&*effect, setState: 0isize];
            }
            vibrancy_corner(&effect, region.radius)?;
            None
        };
        host.addSubview(&effect);
        plate_edge(&host, region.radius, region.role, dark)?;
        Ok(Plate {
            host,
            effect,
            _content: content,
            frame: NSRect::ZERO,
            radius: region.radius,
            role: region.role,
        })
    }

    fn native_rect(content: &NSView, parent: &NSView, ui: Rect, region: Rect) -> NSRect {
        let bounds = content.bounds();
        let sx = bounds.size.width / f64::from(ui.width().max(1.));
        let sy = bounds.size.height / f64::from(ui.height().max(1.));
        let x = bounds.origin.x + f64::from(region.left() - ui.left()) * sx;
        let y = if content.isFlipped() {
            f64::from(region.top() - ui.top()) * sy
        } else {
            bounds.size.height - f64::from(region.bottom() - ui.top()) * sy
        } + bounds.origin.y;
        content.convertRect_toView(
            NSRect::new(
                NSPoint::new(x, y),
                NSSize::new(
                    f64::from(region.width()) * sx,
                    f64::from(region.height()) * sy,
                ),
            ),
            Some(parent),
        )
    }

    pub(crate) fn sync(
        context: &Context,
        enabled: bool,
        regions: &[Region],
    ) -> Result<MaterialKind> {
        let mtm =
            MainThreadMarker::new().ok_or("Materiali macOS richiesti sul thread principale.")?;
        observe(mtm, context);
        let Some(window) = crate::apple::document_window() else {
            return Ok(MaterialKind::Opaque);
        };
        sync_window(context, &window, enabled, regions)
    }

    fn identity(window: &NSWindow, mtm: MainThreadMarker) -> [usize; 5] {
        let content = window.contentView();
        [
            content
                .as_ref()
                .map_or(0, |view| Retained::as_ptr(view) as usize),
            window.delegate().map_or(0, |delegate| {
                Retained::as_ptr(&delegate) as *const () as usize
            }),
            NSApplication::sharedApplication(mtm)
                .delegate()
                .map_or(0, |delegate| {
                    Retained::as_ptr(&delegate) as *const () as usize
                }),
            window
                .firstResponder()
                .map_or(0, |responder| Retained::as_ptr(&responder) as usize),
            // SAFETY: the retained view and its window stay alive while this
            // identity snapshot is immediately compared around sync_window().
            content
                .and_then(|view| unsafe { view.nextResponder() })
                .map_or(0, |next| Retained::as_ptr(&next) as usize),
        ]
    }

    fn sync_window(
        context: &Context,
        window: &NSWindow,
        enabled: bool,
        regions: &[Region],
    ) -> Result<MaterialKind> {
        let mtm =
            MainThreadMarker::new().ok_or("Materiali macOS richiesti sul thread principale.")?;
        let kind = if enabled {
            availability().kind
        } else {
            MaterialKind::Opaque
        };
        let Some(content) = window.contentView() else {
            return Ok(MaterialKind::Opaque);
        };
        // SAFETY: the content view/window stay retained while their parent is used.
        let Some(parent) = (unsafe { content.superview() }) else {
            return Ok(MaterialKind::Opaque);
        };
        let before = identity(window, mtm);
        let dark = crate::appearance::dark(context);
        let changed = context.data_mut(|data| {
            let key = eframe::egui::Id::new("studio-window-dark");
            let changed = data.get_temp::<bool>(key) != Some(dark);
            if changed {
                data.insert_temp(key, dark);
            }
            changed
        });
        let result = BRIDGE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let reset = slot.as_ref().is_some_and(|bridge| bridge.kind != kind || bridge.dark != dark
                || !ptr::eq(&*bridge.original, &*content) || !ptr::eq(&*bridge.parent, &*parent));
            if reset || kind == MaterialKind::Opaque {
                if let Some(bridge) = slot.take() { window_material(&bridge.window, false, dark); }
            }
            if kind == MaterialKind::Opaque {
                if changed || !window.isOpaque() { window_material(window, false, dark); }
                return Ok(kind);
            }
            if slot.is_none() {
                window_material(window, true, dark);
                *slot = Some(Bridge { window: window.retain(), original: content.clone(), parent: parent.clone(), kind, dark, plates: Vec::new() });
            }
            let bridge = slot.as_mut().unwrap();
            let regions = regions.iter().copied().map(|mut region| { region.rect = region.rect.intersect(context.content_rect()); region })
                .filter(|region| region.rect.is_finite() && region.rect.is_positive()).collect::<Vec<_>>();
            bridge.plates.truncate(regions.len());
            for (index, region) in regions.into_iter().enumerate() {
                if index == bridge.plates.len() {
                    let plate = effect(mtm, kind, region, dark)?;
                    // SAFETY: public ordering API, NSWindowBelow=-1. Neither
                    // the original view nor its responder/superview is changed.
                    unsafe { let _: () = msg_send![&*parent, addSubview: &*plate.host,
                        positioned: -1isize, relativeTo: &*content]; }
                    bridge.plates.push(plate);
                }
                let plate = &mut bridge.plates[index];
                let frame = native_rect(&content, &parent, context.content_rect(), region.rect);
                if frame != plate.frame {
                    plate.host.setFrame(frame);
                    plate.effect.setFrame(plate.host.bounds());
                    plate.frame = frame;
                }
                if region.radius != plate.radius {
                    if kind == MaterialKind::LiquidGlass {
                        unsafe { let _: () = msg_send![&*plate.effect, setCornerRadius: f64::from(region.radius.max(0.))]; }
                    } else {
                        vibrancy_corner(&plate.effect, region.radius)?;
                    }
                    plate_edge(&plate.host, region.radius, region.role, dark)?;
                    plate.radius = region.radius;
                }
                if kind == MaterialKind::Vibrancy && region.role != plate.role {
                    let material = match region.role { Role::Toolbar => 3isize, Role::Sidebar => 7, Role::Floating => 6 };
                    unsafe { let _: () = msg_send![&*plate.effect, setMaterial: material]; }
                }
                if region.role != plate.role {
                    plate_edge(&plate.host, region.radius, region.role, dark)?;
                    plate.role = region.role;
                }
            }
            Ok(kind)
        });
        if identity(window, mtm) != before {
            return Err("Il materiale ha alterato la vista o i responder originali. Attiva l’aspetto Classico.".into());
        }
        result
    }

    pub(crate) fn diagnostic_report() -> String {
        BRIDGE.with(|slot| match slot.borrow().as_ref() {
            Some(bridge) => format!(
                "Materiale {:?}{}: {} regioni native; riflesso bordo 0,6 pt e ombra nativa; contentView originale {}",
                bridge.kind,
                if bridge.kind == MaterialKind::LiquidGlass { " Clear (1), tint nil, fondo app opaco" } else { " interno alla finestra, fondo app opaco" },
                bridge.plates.len(),
                bridge
                    .window
                    .contentView()
                    .is_some_and(|view| ptr::eq(&*view, &*bridge.original))
            ),
            None => "Materiale opaco: nessuna vista nativa aggiunta".into(),
        })
    }

    /// Isolated native window: no live application or personal document is used.
    /// The actual application repeats identity checks on every sync() call.
    pub(crate) fn probe() -> Result<String> {
        let mtm = MainThreadMarker::new().ok_or("Probe materiali sul thread principale.")?;
        let _app = NSApplication::sharedApplication(mtm);
        // SAFETY: ordinary private test window initialized on the main thread.
        let window = unsafe { NSWindow::new(mtm) };
        window.setContentSize(NSSize::new(800., 600.));
        let original = NSView::new(mtm);
        window.setContentView(Some(&original));
        let before = identity(&window, mtm);
        let context = Context::default();
        observe(mtm, &context);
        let region = Region {
            rect: Rect::from_min_size(eframe::egui::Pos2::ZERO, eframe::egui::vec2(800., 178.)),
            radius: 8.,
            role: Role::Toolbar,
        };
        let mut outcome = None;
        let _ = context.run(
            eframe::egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    eframe::egui::Pos2::ZERO,
                    eframe::egui::vec2(800., 600.),
                )),
                ..Default::default()
            },
            |ctx| {
                outcome = Some(sync_window(ctx, &window, true, &[region]));
            },
        );
        let kind = outcome.ok_or("Probe materiali senza fotogramma.")??;
        if identity(&window, mtm) != before {
            return Err("Il materiale ha cambiato l’identità della vista di prova.".into());
        }
        if kind != MaterialKind::Opaque {
            // SAFETY: sync_window installed an app-owned opaque sRGB colour.
            let background: Retained<AnyObject> = unsafe { msg_send![&*window, backgroundColor] };
            let alpha: f64 = unsafe { msg_send![&*background, alphaComponent] };
            if !window.isOpaque() || (alpha - 1.).abs() > 0.001 {
                return Err(
                    "La finestra non nasconde il desktop con un fondo completamente opaco.".into(),
                );
            }
        }
        BRIDGE.with(|slot| -> Result<()> {
            let bridge = slot.borrow();
            if let Some(bridge) = bridge.as_ref() {
                let plate = bridge.plates.first().ok_or("Piastra nativa non creata.")?;
                if plate.host.hitTest(NSPoint::new(4., 4.)).is_some() {
                    return Err("La piastra nativa intercetta il mouse.".into());
                }
                if (plate.frame.size.width - 800.).abs() > 0.1
                    || (plate.frame.size.height - 178.).abs() > 0.1
                {
                    return Err("Le misure native non coincidono con i punti egui.".into());
                }
                let siblings = bridge.parent.subviews();
                let background = siblings
                    .iter()
                    .position(|view| ptr::eq(&*view, &*plate.host as &NSView))
                    .ok_or("Piastra scollegata.")?;
                let foreground = siblings
                    .iter()
                    .position(|view| ptr::eq(&*view, &*original))
                    .ok_or("Vista originale scollegata.")?;
                if background >= foreground {
                    return Err("Il materiale è davanti al contenuto.".into());
                }
                let class = AnyClass::get(if kind == MaterialKind::LiquidGlass {
                    c"NSGlassEffectView"
                } else {
                    c"NSVisualEffectView"
                })
                .ok_or("Classe nativa assente.")?;
                if !plate.effect.isKindOfClass(class) {
                    return Err("La piastra non usa il materiale AppKit dichiarato.".into());
                }
                if kind == MaterialKind::LiquidGlass {
                    // SAFETY: only NSGlassEffectView exposes these SDK-verified properties.
                    let style: isize = unsafe { msg_send![&*plate.effect, style] };
                    let tint: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&*plate.effect, tintColor] };
                    if style != GLASS_STYLE_CLEAR || tint.is_some() {
                        return Err(
                            "Il vetro nativo non usa lo stile Clear privo di tinta opaca.".into(),
                        );
                    }
                    let content = plate._content.as_ref().ok_or("Fondo del vetro assente.")?;
                    let layer: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&**content, layer] };
                    let layer = layer.ok_or("Backing opaco del vetro assente.")?;
                    let fill: *const CGColor = unsafe { msg_send![&*layer, backgroundColor] };
                    if fill.is_null() || (unsafe { CGColorGetAlpha(fill) } - 1.).abs() > 0.001 {
                        return Err("Il contenuto decorativo del vetro non è opaco.".into());
                    }
                } else {
                    let blending: isize = unsafe { msg_send![&*plate.effect, blendingMode] };
                    if blending != 1 {
                        return Err(
                            "Il materiale compatibile campiona fuori dalla finestra.".into()
                        );
                    }
                }
                let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*plate.host, layer] };
                let layer = layer.ok_or("Bordo nativo della piastra assente.")?;
                let width: f64 = unsafe { msg_send![&*layer, borderWidth] };
                let opacity: f32 = unsafe { msg_send![&*layer, shadowOpacity] };
                let fill: *const CGColor = unsafe { msg_send![&*layer, backgroundColor] };
                let masks: bool = unsafe { msg_send![&*layer, masksToBounds] };
                if (width - 0.6).abs() > 0.001 || opacity <= 0. || fill.is_null() || masks {
                    return Err("La piastra non conserva bordo, ombra e fondo opaco.".into());
                }
                if (unsafe { CGColorGetAlpha(fill) } - 1.).abs() > 0.001 {
                    return Err("Il fondo nativo della piastra lascia vedere il desktop.".into());
                }
                let appearance: Retained<AnyObject> =
                    unsafe { msg_send![&*plate.effect, effectiveAppearance] };
                let name: Retained<NSString> = unsafe { msg_send![&*appearance, name] };
                if *name != *unsafe { NSAppearanceNameAqua } {
                    return Err("Il materiale non mantiene il contrasto della UI chiara.".into());
                }
            } else if kind != MaterialKind::Opaque {
                return Err("Materiale nativo assente.".into());
            }
            Ok(())
        })?;
        sync_window(&context, &window, false, &[])?;
        if identity(&window, mtm) != before || !window.isOpaque() {
            return Err("Il ritorno a Classico non ha ripristinato la finestra.".into());
        }
        Ok(format!("Materiale {kind:?}: Clear 1 decorativo con fondo app opaco alpha 1, bordo/ombra nativi, nessun materiale compatibile dietro finestra, geometria in punti, z-order, mouse passante e ritorno Classico verificati; contentView/delegate/responder invariati"))
    }
}

#[cfg(target_os = "macos")]
pub(super) use native::{availability, diagnostic_report, probe, sync};

#[cfg(not(target_os = "macos"))]
pub(super) fn availability() -> Capabilities {
    Capabilities::opaque()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn sync(
    _context: &Context,
    _enabled: bool,
    _regions: &[Region],
) -> Result<MaterialKind> {
    Ok(MaterialKind::Opaque)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn diagnostic_report() -> String {
    "Materiale opaco: AppKit non disponibile".into()
}
