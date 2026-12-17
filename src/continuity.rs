//! Continuity Camera usa esclusivamente il requestor e i menu pubblici AppKit.
//! AppKit scopre i dispositivi e consegna dati in memoria; nessun file URL viene aperto.
use eframe::egui::Context;
use image::{DynamicImage, RgbaImage};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem,
    NSMenuItemImportFromDeviceIdentifier, NSPasteboard, NSResponder, NSServicesMenuRequestor,
    NSUserInterfaceItemIdentification, NSView,
};
use objc2_foundation::{NSData, NSString};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;
use studio_pdf::Result;

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_EDGE: usize = 16_000;
const MAX_SOURCE_PIXELS: usize = 80_000_000;
const TYPES: &[&str] = &[
    "com.adobe.pdf",
    "public.png",
    "public.jpeg",
    "public.tiff",
    "public.heic",
    "public.heif",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub document: u64,
    pub page: i32,
    pub revision: u64,
}

pub(super) enum Payload {
    Image(DynamicImage),
    Pdf(Vec<u8>),
}

pub(super) struct Delivery {
    pub target: Target,
    pub result: std::result::Result<Payload, String>,
}

// Il menu di Firma è un servizio di sola ricezione. AppKit può trattenere
// il requestor fino a quando il disegno arriva dal dispositivo. Destinare
// ogni tentativo a un oggetto diverso evita di riusare la coda del documento
// se si annulla, si cambia scheda o si riapre la finestra nel frattempo.
struct SignatureRequest {
    session: u64,
    receiver: Retained<Receiver>,
}

impl Drop for SignatureRequest {
    fn drop(&mut self) {
        let state = self.receiver.ivars();
        state.requested.set(None);
        state.target.set(None);
        state.pending.borrow_mut().clear();
    }
}

struct ReceiverIvars {
    signature: RefCell<Option<SignatureRequest>>,
    enabled: Cell<bool>,
    target: Cell<Option<Target>>,
    requested: Cell<Option<Target>>,
    pending: RefCell<Vec<Delivery>>,
    context: Context,
}

define_class!(
    #[unsafe(super(NSResponder))]
    #[name = "StudioPDFContinuityReceiver"]
    #[thread_kind = MainThreadOnly]
    #[ivars = ReceiverIvars]
    struct Receiver;

    // SAFETY: NSObjectProtocol does not add invariants.
    unsafe impl NSObjectProtocol for Receiver {}

    impl Receiver {
        #[unsafe(method_id(validRequestorForSendType:returnType:))]
        fn valid_requestor(&self, send: Option<&NSString>, returned: Option<&NSString>) -> Option<Retained<AnyObject>> {
            if let Some(receiver) = self.import_requestor(send, returned) {
                Some(receiver)
            } else {
                // SAFETY: this is NSResponder's documented method and argument contract.
                unsafe { msg_send![super(self), validRequestorForSendType: send, returnType: returned] }
            }
        }
    }

    // SAFETY: the receiver implements the optional reading method and never exports data.
    unsafe impl NSServicesMenuRequestor for Receiver {
        #[unsafe(method(readSelectionFromPasteboard:))]
        fn read_selection(&self, pasteboard: &NSPasteboard) -> bool {
            if let Some(target) = self.ivars().requested.take() {
                if self.ivars().pending.borrow().len() >= 2 { false } else {
                    let result = read_payload(pasteboard);
                    let accepted = result.is_ok();
                    self.ivars().pending.borrow_mut().push(Delivery { target, result });
                    self.ivars().context.request_repaint();
                    accepted
                }
            } else { false }
        }
    }
);

impl Receiver {
    fn new(mtm: MainThreadMarker, context: &Context) -> Retained<Self> {
        let ivars = ReceiverIvars {
            signature: RefCell::new(None),
            enabled: Cell::new(false),
            target: Cell::new(None),
            requested: Cell::new(None),
            pending: RefCell::new(Vec::new()),
            context: context.clone(),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSResponder initializer after initializing Rust ivars.
        unsafe { msg_send![super(this), init] }
    }
}

impl Receiver {
    fn import_requestor(
        &self,
        send: Option<&NSString>,
        returned: Option<&NSString>,
    ) -> Option<Retained<AnyObject>> {
        if send.is_none() && returned.is_some_and(|kind| TYPES.contains(&kind.to_string().as_str()))
        {
            let state = self.ivars();
            if let Some(request) = state.signature.borrow().as_ref() {
                let child = request.receiver.ivars();
                if child.target.get().is_some() && child.pending.borrow().is_empty() {
                    child.requested.set(child.target.get());
                    // SAFETY: Receiver is an NSObject subclass implementing NSServicesMenuRequestor.
                    return Some(unsafe { Retained::cast_unchecked(request.receiver.clone()) });
                }
                return None;
            }
            if state.enabled.get() && state.target.get().is_some() {
                state.requested.set(state.target.get());
                // SAFETY: self is a live NSObject subclass. AppKit gets a retained
                // requestor without changing ownership of the responder chain.
                let this = unsafe { Retained::retain(self as *const Self as *mut Self) };
                return this.map(|this| unsafe { Retained::cast_unchecked(this) });
            }
        }
        None
    }

    fn begin_signature(&self, mtm: MainThreadMarker, session: u64, target: Target) {
        let receiver = Receiver::new(mtm, &self.ivars().context);
        receiver.ivars().target.set(Some(target));
        self.ivars()
            .signature
            .replace(Some(SignatureRequest { session, receiver }));
    }

    fn take_signature(&self, current: Option<(u64, Target)>) -> Option<Delivery> {
        let mut slot = self.ivars().signature.borrow_mut();
        let request = slot.as_ref()?;
        let state = request.receiver.ivars();
        if current != state.target.get().map(|t| (request.session, t)) {
            slot.take();
            return None;
        }
        let delivery = state.pending.borrow_mut().pop()?;
        slot.take();
        Some(delivery)
    }
}

struct Attachment {
    view: Retained<NSView>,
    previous: Option<Retained<NSResponder>>,
}
struct Controller {
    receiver: Retained<Receiver>,
    attached: Option<Attachment>,
}
impl Controller {
    fn detach(&mut self) {
        if let Some(attached) = self.attached.take() {
            // SAFETY: controller retains both the installed bridge and original
            // responder. Only restore our own link; do not overwrite another owner.
            unsafe {
                if attached
                    .view
                    .nextResponder()
                    .is_some_and(|next| ptr::eq(&*next, &*self.receiver as &NSResponder))
                {
                    attached.view.setNextResponder(attached.previous.as_deref());
                }
                self.receiver.setNextResponder(None);
            }
        }
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.detach();
    }
}
thread_local! {
    static CONTROLLER: RefCell<Option<Controller>> = const { RefCell::new(None) };
}

/// Must be called on the window thread before menu validation. Targets must use
/// stable document ids; the consumer revalidates the document/page upon delivery.
pub(super) fn sync(context: &Context, enabled: bool, target: Option<Target>) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("Continuity Camera richiede il thread principale.")?;
    CONTROLLER.with(|controller| {
        let mut controller = controller.borrow_mut();
        let controller = controller.get_or_insert_with(|| Controller {
            receiver: Receiver::new(mtm, context),
            attached: None,
        });
        controller.receiver.ivars().enabled.set(enabled);
        controller.receiver.ivars().target.set(target);
        if let Some(view) = crate::apple::document_window().and_then(|window| window.contentView())
        {
            if controller
                .attached
                .as_ref()
                .is_none_or(|attached| !ptr::eq(&*attached.view, &*view))
            {
                controller.detach();
                // SAFETY: a retained receiver and previous link live for the
                // lifetime of this attachment. No app delegate is replaced.
                let previous = unsafe { view.nextResponder() };
                unsafe {
                    controller.receiver.setNextResponder(previous.as_deref());
                    view.setNextResponder(Some(&controller.receiver));
                }
                controller.attached = Some(Attachment { view, previous });
            }
        }
    });
    Ok(())
}

pub(super) fn drain() -> Vec<Delivery> {
    CONTROLLER.with(|controller| {
        controller
            .borrow()
            .as_ref()
            .map(|controller| {
                std::mem::take(&mut *controller.receiver.ivars().pending.borrow_mut())
            })
            .unwrap_or_default()
    })
}

/// Verifies the actual window responder chain, not only a standalone receiver.
/// If a modal context disables acquisition it remains installed but unavailable.
pub(super) fn diagnostic_report() -> Result<String> {
    let _main = MainThreadMarker::new().ok_or("Thread non principale.")?;
    CONTROLLER.with(|controller| {
        let controller = controller.borrow();
        let controller = controller.as_ref().ok_or("Ricevitore Continuity non installato.")?;
        let attached = controller.attached.as_ref().ok_or("Ricevitore Continuity non collegato alla finestra.")?;
        let linked = unsafe { attached.view.nextResponder() }
            .is_some_and(|next| ptr::eq(&*next, &*controller.receiver as &NSResponder));
        if !linked { return Err("La responder chain Continuity è stata sostituita.".into()); }
        if controller.receiver.ivars().enabled.get() {
            let window = crate::apple::document_window().ok_or("Nessuna finestra documento per Continuity Camera.")?;
            let responder = window.firstResponder().ok_or("Nessun responder attivo per Continuity Camera.")?;
            for kind in ["public.png", "com.adobe.pdf"] {
                let requestor = responder.validRequestorForSendType_returnType(None, Some(&NSString::from_str(kind)));
                if requestor.is_none_or(|object| !ptr::eq(&*object, &*controller.receiver as &AnyObject)) {
                    return Err(studio_pdf::localized!("Il responder attivo non raggiunge l’importazione di immagini/PDF: responder={:?}, vista={:?}, visibile={}, key={}" => "The active responder can’t import images or PDF files. Responder={:?}, view={:?}, visible={}, key={}", responder.class(), attached.view.class(), window.isVisible(), window.isKeyWindow()).into());
                }
            }
        }
        Ok(studio_pdf::localized!("Continuity Camera: responder installato nella finestra, PNG/PDF {}; dispositivi gestiti da macOS" => "Continuity Camera receiver installed in window, PNG/PDF {}. macOS manages devices.", if controller.receiver.ivars().enabled.get() {crate::language::tr("abilitati")} else {crate::language::tr("disabilitati nel contesto corrente")}))
    })
}

/// AppKit replaces this public identifier with its own device menu. Device
/// names, connection state and capture UI are never simulated by Studio PDF.
pub(super) fn append_menu_item(menu: &NSMenu, mtm: MainThreadMarker) {
    // SAFETY: nil target/action are required by the documented system placeholder.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(crate::language::tr("Inserisci da iPhone o iPad")),
            None,
            &NSString::from_str(""),
        )
    };
    // SAFETY: exported constant has process lifetime and AppKit copies identifiers.
    unsafe {
        item.setIdentifier(Some(NSMenuItemImportFromDeviceIdentifier));
    }
    menu.addItem(&item);
}

/// AppKit may expose this unresolved title before its device submenu is opened
/// for the first time. Translate only that placeholder, leaving localized device
/// names, identifiers, actions and the system-owned submenu untouched.
pub(super) fn normalize_menu_label(menu: &NSMenu) {
    for item in menu.itemArray() {
        if item.title().to_string().starts_with("<<Import From Device") {
            item.setTitle(&NSString::from_str(crate::language::tr(
                "Inserisci da iPhone o iPad",
            )));
        }
    }
}

/// The class context-menu API is what asks AppKit to augment this menu with
/// Continuity Camera. The instance positioning API alone does not do that.
pub(super) fn contextual_popup(menu: &NSMenu) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(window) = crate::apple::document_window() else {
        return false;
    };
    let Some(view) = window.contentView() else {
        return false;
    };
    let current = app.currentEvent();
    let event = current.as_ref().filter(|event| event.windowNumber() == window.windowNumber()
        && matches!(event.r#type(), NSEventType::LeftMouseDown | NSEventType::LeftMouseUp | NSEventType::RightMouseDown | NSEventType::RightMouseUp)).cloned()
        .or_else(|| NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::RightMouseDown, window.convertPointFromScreen(NSEvent::mouseLocation()),
            current.as_ref().map_or_else(NSEventModifierFlags::empty, |event| event.modifierFlags()),
            current.as_ref().map_or(0., |event| event.timestamp()), window.windowNumber(), None, 0, 1, 1.,
        ));
    let Some(event) = event else { return false };
    let attached = CONTROLLER.with(|controller| {
        controller.borrow().as_ref().is_some_and(|controller| {
            (controller.receiver.ivars().enabled.get()
                || controller.receiver.ivars().signature.borrow().is_some())
                && controller
                    .attached
                    .as_ref()
                    .is_some_and(|attached| ptr::eq(&*attached.view, &*view))
        })
    });
    if !attached {
        return false;
    }
    NSMenu::popUpContextMenu_withEvent_forView(menu, &event, &view);
    true
}

/// AppKit aggiunge al menu contestuale i propri dispositivi e le azioni
/// disponibili, fra cui Aggiungi disegno, Scatta foto e Scansiona documenti.
pub(super) fn signature_popup(context: &Context, session: u64, target: Target) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("Apri Firma dalla finestra del Mac.")?;
    sync(context, false, None)?;
    let receiver = CONTROLLER
        .with(|controller| controller.borrow().as_ref().map(|c| c.receiver.clone()))
        .ok_or("Ricevitore Continuity non disponibile.")?;
    receiver.begin_signature(mtm, session, target);
    let menu = NSMenu::new(mtm);
    // SAFETY: this non-actionable heading only gives context when no device
    // is reachable. AppKit inserts and owns the real import commands.
    let title = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(crate::language::tr("Firma con iPhone o iPad")),
            None,
            &NSString::from_str(""),
        )
    };
    title.setEnabled(false);
    menu.addItem(&title);
    if !contextual_popup(&menu) {
        receiver.take_signature(None);
        return Err("Menu Continuity non disponibile. Riprova con la finestra attiva.".into());
    }
    context.request_repaint();
    Ok(())
}

pub(super) fn take_signature(current: Option<(u64, Target)>) -> Option<Delivery> {
    CONTROLLER.with(|controller| {
        controller
            .borrow()
            .as_ref()?
            .receiver
            .take_signature(current)
    })
}

fn read_payload(pasteboard: &NSPasteboard) -> std::result::Result<Payload, String> {
    for kind in TYPES {
        let Some(data) = pasteboard.dataForType(&NSString::from_str(kind)) else {
            continue;
        };
        if data.length() == 0 || data.length() > MAX_BYTES {
            return Err("Il contenuto ricevuto è vuoto o supera 64 MB.".into());
        }
        // SAFETY: NSPasteboard returns an owned immutable NSData. The copy is
        // completed before any callback can modify the pasteboard again.
        let bytes = unsafe { data.as_bytes_unchecked() };
        if *kind == "com.adobe.pdf" {
            if !bytes.starts_with(b"%PDF-") {
                return Err("La scansione ricevuta non è un PDF valido.".into());
            }
            return Ok(Payload::Pdf(bytes.to_vec()));
        }
        return decode_image(&data).map(Payload::Image);
    }
    Err("Il dispositivo non ha restituito un’immagine o un PDF supportato.".into())
}

#[repr(C)]
struct Size {
    width: f64,
    height: f64,
}
#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
struct Rect {
    origin: Point,
    size: Size,
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithData(data: *const c_void, options: *const c_void) -> *const c_void;
    fn CGImageSourceGetCount(source: *const c_void) -> usize;
    fn CGImageSourceGetPrimaryImageIndex(source: *const c_void) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(
        source: *const c_void,
        index: usize,
        options: *const c_void,
    ) -> *const c_void;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: *const c_void,
        index: usize,
        options: *const c_void,
    ) -> *const c_void;
    static kCGImagePropertyPixelWidth: *const c_void;
    static kCGImagePropertyPixelHeight: *const c_void;
    static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
    static kCGImageSourceCreateThumbnailWithTransform: *const c_void;
    static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: *const c_void);
    fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFGetTypeID(value: *const c_void) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> bool;
    fn CFNumberCreate(allocator: *const c_void, kind: isize, value: *const c_void)
        -> *const c_void;
    static kCFBooleanTrue: *const c_void;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGImageGetWidth(image: *const c_void) -> usize;
    fn CGImageGetHeight(image: *const c_void) -> usize;
    fn CGImageRelease(image: *const c_void);
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: *mut c_void,
        flags: u32,
    ) -> *mut c_void;
    fn CGContextDrawImage(context: *const c_void, rect: Rect, image: *const c_void);
    fn CGContextRelease(context: *mut c_void);
}
struct Cf(*const c_void);
impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) }
        }
    }
}

/// Header properties are checked before decoding. ImageIO applies EXIF
/// orientation while retaining the source resolution; only PDF placement is scaled.
fn decode_image(data: &NSData) -> std::result::Result<DynamicImage, String> {
    decode_source(data, false)
}

/// Nei contenitori HEIF del selettore file si inserisce la foto principale.
/// Il lettore Continuity continua a rifiutare documenti multipagina.
pub(super) fn heif_from_file(bytes: &[u8]) -> Result<DynamicImage> {
    if bytes.len() > MAX_BYTES || bytes.get(4..8) != Some(b"ftyp") {
        return Err("File HEIC/HEIF non valido o più grande di 64 MB.".into());
    }
    Ok(decode_source(&NSData::with_bytes(bytes), true)?)
}

fn decode_source(data: &NSData, primary: bool) -> std::result::Result<DynamicImage, String> {
    let error = || {
        crate::language::tr("L’immagine ricevuta non è leggibile o ha dimensioni non supportate.")
            .to_string()
    };
    // SAFETY: all Create/Copy results are released locally; NSData is toll-free
    // bridged with CFData. CGFloat is f64 on both supported 64-bit architectures.
    unsafe {
        let source = Cf(CGImageSourceCreateWithData(
            data as *const NSData as *const c_void,
            ptr::null(),
        ));
        if source.0.is_null() {
            return Err(error());
        }
        let count = CGImageSourceGetCount(source.0);
        let index = if primary {
            CGImageSourceGetPrimaryImageIndex(source.0)
        } else {
            0
        };
        if index >= count {
            return Err(error());
        }
        if count != 1 && !primary {
            return Err("Il contenuto contiene più immagini: richiedi una scansione PDF per conservare tutte le pagine.".into());
        }
        let properties = Cf(CGImageSourceCopyPropertiesAtIndex(
            source.0,
            index,
            ptr::null(),
        ));
        if properties.0.is_null() {
            return Err(error());
        }
        let dimension = |key| {
            let value = CFDictionaryGetValue(properties.0, key);
            let mut size = 0i64;
            (!value.is_null()
                && CFGetTypeID(value) == CFNumberGetTypeID()
                && CFNumberGetValue(value, 4, (&mut size as *mut i64).cast())
                && size > 0)
                .then_some(size as usize)
        };
        let width = dimension(kCGImagePropertyPixelWidth).ok_or_else(error)?;
        let height = dimension(kCGImagePropertyPixelHeight).ok_or_else(error)?;
        if width > MAX_EDGE
            || height > MAX_EDGE
            || width
                .checked_mul(height)
                .is_none_or(|pixels| pixels > MAX_SOURCE_PIXELS)
        {
            return Err(error());
        }
        // CreateThumbnailWithTransform is the ImageIO path that applies EXIF
        // orientation. With a limit equal to the full source edge it does not
        // downsample supported captures, including photos larger than 4096 px.
        let maximum_edge = width.max(height) as i64;
        let maximum = Cf(CFNumberCreate(
            ptr::null(),
            4,
            (&maximum_edge as *const i64).cast(),
        ));
        if maximum.0.is_null() {
            return Err(error());
        }
        let keys = [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
        ];
        let values = [kCFBooleanTrue, kCFBooleanTrue, maximum.0];
        let options = Cf(CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            3,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        ));
        if options.0.is_null() {
            return Err(error());
        }
        let image = CGImageSourceCreateThumbnailAtIndex(source.0, index, options.0);
        if image.is_null() {
            return Err(error());
        }
        let w = CGImageGetWidth(image);
        let h = CGImageGetHeight(image);
        if w == 0
            || h == 0
            || w > MAX_EDGE
            || h > MAX_EDGE
            || w.checked_mul(h)
                .is_none_or(|pixels| pixels > MAX_SOURCE_PIXELS)
        {
            CGImageRelease(image);
            return Err(error());
        }
        let mut rgba = vec![0u8; w * h * 4];
        let space = CGColorSpaceCreateDeviceRGB();
        if space.is_null() {
            CGImageRelease(image);
            return Err(error());
        }
        let context =
            CGBitmapContextCreate(rgba.as_mut_ptr().cast(), w, h, 8, w * 4, space, 0x4001);
        CGColorSpaceRelease(space);
        if context.is_null() {
            CGImageRelease(image);
            return Err(error());
        }
        CGContextDrawImage(
            context,
            Rect {
                origin: Point { x: 0., y: 0. },
                size: Size {
                    width: w as f64,
                    height: h as f64,
                },
            },
            image,
        );
        CGContextRelease(context);
        CGImageRelease(image);
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let a = u32::from(pixel[3]);
            if a > 0 && a < 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((u32::from(*channel) * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        let image = RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or_else(error)?;
        Ok(DynamicImage::ImageRgba8(image))
    }
}

/// Native smoke check. It uses a private pasteboard with synthetic data and
/// checks actual Objective-C dispatch, without claiming a physical iOS capture.
pub(super) fn probe(context: &Context) -> Result<String> {
    use image::{ImageEncoder, Rgba};
    let mtm =
        MainThreadMarker::new().ok_or("Il probe Continuity richiede il thread principale.")?;
    let receiver = Receiver::new(mtm, context);
    let first = Target {
        document: 123,
        page: 2,
        revision: 7,
    };
    let second = Target {
        document: 124,
        page: 0,
        revision: 8,
    };
    receiver.ivars().target.set(Some(first));
    let png = NSString::from_str("public.png");
    if receiver
        .validRequestorForSendType_returnType(None, Some(&png))
        .is_some()
    {
        return Err("Continuity disponibile mentre il documento è disabilitato.".into());
    }
    receiver.ivars().enabled.set(true);
    if receiver
        .validRequestorForSendType_returnType(Some(&NSString::from_str("public.png")), Some(&png))
        .is_some()
    {
        return Err("Continuity non deve esportare la selezione a servizi esterni.".into());
    }
    let view = NSView::new(mtm);
    // SAFETY: this local receiver outlives the local view attachment.
    unsafe {
        view.setNextResponder(Some(&receiver));
    }
    let selected = view.validRequestorForSendType_returnType(None, Some(&png));
    if !selected.is_some_and(|object| ptr::eq(&*object, &*receiver as &AnyObject)) {
        unsafe {
            view.setNextResponder(None);
        }
        return Err("La responder chain non raggiunge Continuity Camera.".into());
    }
    receiver.ivars().target.set(Some(second));
    let image = RgbaImage::from_fn(8, 4, |_, y| {
        if y < 2 {
            Rgba([255, 0, 0, 255])
        } else {
            Rgba([0, 0, 255, 255])
        }
    });
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes).write_image(
        image.as_raw(),
        8,
        4,
        image::ExtendedColorType::Rgba8,
    )?;
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let wrote = pasteboard.setData_forType(Some(&NSData::with_bytes(&bytes)), &png);
    let read = wrote && receiver.readSelectionFromPasteboard(&pasteboard);
    unsafe {
        view.setNextResponder(None);
    }
    // SAFETY: documented NSPasteboard method omitted by the binding (oneway void).
    let _: () = unsafe { msg_send![&*pasteboard, releaseGlobally] };
    if !read {
        return Err("La consegna dell’immagine di prova non è riuscita.".into());
    }
    let delivered = receiver
        .ivars()
        .pending
        .borrow_mut()
        .pop()
        .ok_or("Nessun risultato Continuity.")?;
    if delivered.target != first {
        return Err("Il risultato Continuity ha cambiato destinazione.".into());
    }
    match delivered
        .result
        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?
    {
        Payload::Image(image) if image.width() == 8 && image.height() == 4 => {
            let rgba = image.to_rgba8();
            if rgba.get_pixel(0, 0)[0] < 240 || rgba.get_pixel(0, 3)[2] < 240 {
                return Err("Orientamento o colore del risultato Continuity non corretto.".into());
            }
        }
        _ => return Err("Tipo o dimensione del risultato Continuity non corretti.".into()),
    }
    let pdf_type = NSString::from_str("com.adobe.pdf");
    if receiver
        .validRequestorForSendType_returnType(None, Some(&pdf_type))
        .is_none()
    {
        return Err("Il ricevitore non accetta le scansioni PDF.".into());
    }
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let pdf_bytes = include_bytes!("../output/pdf/B-destinazione.pdf");
    pasteboard.setData_forType(Some(&NSData::with_bytes(pdf_bytes)), &pdf_type);
    let read = receiver.readSelectionFromPasteboard(&pasteboard);
    let delivered = receiver.ivars().pending.borrow_mut().pop();
    let repeated = receiver.readSelectionFromPasteboard(&pasteboard);
    // SAFETY: documented NSPasteboard method omitted by the binding (oneway void).
    let _: () = unsafe { msg_send![&*pasteboard, releaseGlobally] };
    if !read
        || repeated
        || !delivered.is_some_and(|result| {
            result.target == second
                && matches!(result.result, Ok(Payload::Pdf(bytes)) if bytes==pdf_bytes)
        })
    {
        return Err("Consegna PDF o richiesta singola Continuity non corretta.".into());
    }
    if receiver
        .validRequestorForSendType_returnType(None, Some(&NSString::from_str("public.file-url")))
        .is_some()
    {
        return Err("Il ricevitore Continuity non deve accettare file URL.".into());
    }
    let menu = NSMenu::new(mtm);
    append_menu_item(&menu, mtm);
    let item = menu.itemAtIndex(0).ok_or("Voce Continuity assente.")?;
    // SAFETY: exported constant has process lifetime.
    if item.identifier().as_deref() != Some(unsafe { NSMenuItemImportFromDeviceIdentifier }) {
        return Err("Identificatore Continuity Camera non corretto.".into());
    }
    // Come nell’app, con la finestra Firma in primo piano la ricezione su
    // pagina è disabilitata. Verificare anche la consegna fuori ordine.
    receiver.ivars().enabled.set(false);
    let request = |session| -> Result<Retained<Receiver>> {
        receiver.begin_signature(mtm, session, first);
        receiver
            .validRequestorForSendType_returnType(None, Some(&png))
            .and_then(|object| object.downcast::<Receiver>().ok())
            .filter(|child| !ptr::eq(&**child, &*receiver))
            .ok_or_else(|| "Ricevitore Firma assente o condiviso con il documento.".into())
    };
    let pasteboard = NSPasteboard::pasteboardWithUniqueName();
    pasteboard.clearContents();
    let wrote = pasteboard.setData_forType(Some(&NSData::with_bytes(&bytes)), &png);
    let obsolete = request(1)?;
    let active = request(1)?;
    let valid = wrote
        && !obsolete.readSelectionFromPasteboard(&pasteboard)
        && active.readSelectionFromPasteboard(&pasteboard)
        && !active.readSelectionFromPasteboard(&pasteboard)
        && receiver
            .take_signature(Some((1, first)))
            .is_some_and(|d| d.target == first && matches!(d.result, Ok(Payload::Image(_))))
        && receiver.take_signature(Some((1, first))).is_none();
    let closed = request(2)?;
    let closed_safe =
        receiver.take_signature(None).is_none() && !closed.readSelectionFromPasteboard(&pasteboard);
    let different_dialog = request(3)?;
    let dialog_safe = different_dialog.readSelectionFromPasteboard(&pasteboard)
        && receiver.take_signature(Some((4, first))).is_none()
        && receiver.take_signature(Some((3, first))).is_none();
    let changed = request(5)?;
    let changed_safe = changed.readSelectionFromPasteboard(&pasteboard)
        && receiver.take_signature(Some((5, second))).is_none();
    // SAFETY: private pasteboard created solely for this smoke check.
    let _: () = unsafe { msg_send![&*pasteboard, releaseGlobally] };
    if !valid
        || !closed_safe
        || !dialog_safe
        || !changed_safe
        || !receiver.ivars().pending.borrow().is_empty()
    {
        return Err("Il disegno della firma non è rimasto isolato nella sua finestra.".into());
    }
    Ok("Continuity Camera: identificatore pubblico, responder chain, consegna PNG/PDF e destinazione immutabile verificati. Firma: ricevitore isolato, sostituzione, annullamento e ritardi verificati su dati sintetici.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;

    #[test]
    fn immagine_ricevuta_decodificata_e_limitata() {
        let pixels = vec![255; 4 * 3 * 4];
        let mut bytes = vec![];
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(&pixels, 4, 3, image::ExtendedColorType::Rgba8)
            .unwrap();
        let image = decode_image(&NSData::with_bytes(&bytes)).unwrap();
        assert_eq!((image.width(), image.height()), (4, 3));
        assert!(decode_image(&NSData::with_bytes(b"not an image")).is_err());
        let pixels = vec![255; 16_385 * 4];
        let mut too_wide = vec![];
        image::codecs::png::PngEncoder::new(&mut too_wide)
            .write_image(&pixels, 16_385, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert!(
            decode_image(&NSData::with_bytes(&too_wide)).is_err(),
            "Il limite viene controllato prima di decodificare l’immagine"
        );
    }

    #[test]
    fn foto_oltre_4096_pixel_conserva_risoluzione_e_dettagli() {
        let pixels = image::RgbaImage::from_fn(5001, 3, |x, y| {
            image::Rgba([
                (x % 251) as u8,
                (y * 41) as u8,
                ((x / 251) % 251) as u8,
                255,
            ])
        });
        let mut bytes = vec![];
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(pixels.as_raw(), 5001, 3, image::ExtendedColorType::Rgba8)
            .unwrap();
        let decoded = decode_image(&NSData::with_bytes(&bytes)).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (5001, 3));
        assert_eq!(decoded.to_rgba8(), pixels);
    }

    #[test]
    fn orientamento_exif_ruota_la_foto_senza_cambiare_risoluzione() {
        // TIFF little-endian con un solo tag Orientation=6 (90° in senso orario).
        let exif = vec![
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let pixels = image::RgbImage::from_pixel(5001, 3, image::Rgb([30, 120, 210]));
        let mut bytes = vec![];
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .encode(pixels.as_raw(), 5001, 3, image::ExtendedColorType::Rgb8)
            .unwrap();
        let decoded = decode_image(&NSData::with_bytes(&bytes)).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3, 5001));
    }

    #[test]
    #[ignore = "richiede accesso ai servizi pasteboard di macOS"]
    fn pasteboard_non_legge_file_url_e_conserva_pdf_multipagina() {
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        pasteboard.clearContents();
        pasteboard.setString_forType(
            &NSString::from_str("file:///private/secret.pdf"),
            &NSString::from_str("public.file-url"),
        );
        assert!(read_payload(&pasteboard).is_err());
        pasteboard.clearContents();
        let pdf = include_bytes!("../output/pdf/B-destinazione.pdf");
        pasteboard.setData_forType(
            Some(&NSData::with_bytes(pdf)),
            &NSString::from_str("com.adobe.pdf"),
        );
        let result = read_payload(&pasteboard).unwrap();
        // SAFETY: documented NSPasteboard method omitted by the binding (oneway void).
        let _: () = unsafe { msg_send![&*pasteboard, releaseGlobally] };
        assert!(matches!(result, Payload::Pdf(bytes) if bytes==pdf));
    }

    #[test]
    fn heif_rejects_empty_or_invalid_payloads() {
        assert!(heif_from_file(&[]).is_err());
        assert!(heif_from_file(b"this is not a HEIC image").is_err());
    }

    #[test]
    #[ignore = "richiede encoder HEIC macOS"]
    fn heic_principale_da_file_conserva_pixel_e_orientamento() -> Result<()> {
        use objc2_foundation::NSMutableData;
        #[link(name = "ImageIO", kind = "framework")]
        unsafe extern "C" {
            fn CGImageDestinationCreateWithData(
                output: *mut c_void,
                kind: *const c_void,
                count: usize,
                options: *const c_void,
            ) -> *const c_void;
            fn CGImageDestinationAddImageFromSource(
                dest: *const c_void,
                source: *const c_void,
                index: usize,
                options: *const c_void,
            );
            fn CGImageDestinationFinalize(dest: *const c_void) -> bool;
        }
        let pixels = image::RgbImage::from_fn(160, 120, |_, y| {
            if y < 60 {
                image::Rgb([250, 8, 2])
            } else {
                image::Rgb([12, 40, 248])
            }
        });
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes).write_image(
            pixels.as_raw(),
            160,
            120,
            image::ExtendedColorType::Rgb8,
        )?;
        let data = NSData::with_bytes(&bytes);
        let output = NSMutableData::new();
        let kind = NSString::from_str("public.heic");
        // SAFETY: i dati restano vivi durante la codifica. CFData e CFString
        // hanno gli stessi riferimenti delle rispettive classi Foundation.
        unsafe {
            let source = Cf(CGImageSourceCreateWithData(
                (&*data as *const NSData).cast(),
                ptr::null(),
            ));
            assert!(!source.0.is_null());
            let dest = Cf(CGImageDestinationCreateWithData(
                (&*output as *const NSMutableData).cast_mut().cast(),
                (&*kind as *const NSString).cast(),
                1,
                ptr::null(),
            ));
            assert!(!dest.0.is_null());
            CGImageDestinationAddImageFromSource(dest.0, source.0, 0, ptr::null());
            assert!(CGImageDestinationFinalize(dest.0));
        }
        let photo = heif_from_file(&output.to_vec())?.to_rgba8();
        assert_eq!(photo.dimensions(), (160, 120));
        assert!(photo.get_pixel(30, 10)[0] > 200);
        assert!(photo.get_pixel(30, 86)[2] > 200);
        Ok(())
    }
}
