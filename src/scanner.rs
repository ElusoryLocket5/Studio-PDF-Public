//! Scanner ICA reali nel pannello nativo di ImageKit. Nessuna scansione simulata da file.
//!
//! Il browser e la vista vivono sul main thread durante il modal loop AppKit.
//! In modalità memoria ImageKit consegna un TIFF finale per ogni pagina acquisita;
//! PDFKit ne conserva dimensioni e orientamento nel documento da importare.
use crate::Result;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, extern_class, extern_methods, extern_protocol, msg_send, sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAlert, NSButton, NSImage, NSPopUpButton, NSTextField, NSView};
use objc2_foundation::{NSData, NSError, NSPoint, NSRect, NSSize, NSString, NSURL};
use objc2_pdf_kit::{PDFDocument, PDFPage};
use std::cell::RefCell;

#[link(name = "Quartz", kind = "framework")]
unsafe extern "C" {}
#[link(name = "ImageCaptureCore", kind = "framework")]
unsafe extern "C" {}

extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "ICDevice"]
    #[thread_kind = MainThreadOnly]
    struct Device;
);
extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "ICDeviceBrowser"]
    #[thread_kind = MainThreadOnly]
    struct DeviceBrowser;
);
extern_class!(
    #[unsafe(super(NSView, objc2_app_kit::NSResponder, NSObject))]
    #[name = "IKScannerDeviceView"]
    #[thread_kind = MainThreadOnly]
    struct ScannerView;
);
extern_protocol!(
    /// # Safety
    /// Implementations must use the declared Objective-C signatures and keep
    /// browser/device objects valid for the duration of each main-thread callback.
    #[allow(clippy::missing_safety_doc)]
    #[name = "ICDeviceBrowserDelegate"]
    unsafe trait BrowserDelegate: NSObjectProtocol {
        #[unsafe(method(deviceBrowser:didAddDevice:moreComing:))]
        unsafe fn added(&self, browser: &DeviceBrowser, device: &Device, more: bool);

        #[unsafe(method(deviceBrowser:didRemoveDevice:moreGoing:))]
        unsafe fn removed(&self, browser: &DeviceBrowser, device: &Device, more: bool);

        #[optional]
        #[unsafe(method(deviceBrowserDidEnumerateLocalDevices:))]
        unsafe fn enumerated(&self, browser: &DeviceBrowser);
    }
);
extern_protocol!(
    /// # Safety
    /// Implementations must not retain borrowed scan data without retaining the
    /// Objective-C object, and must perform AppKit/PDFKit UI work on the main thread.
    #[allow(clippy::missing_safety_doc)]
    #[name = "IKScannerDeviceViewDelegate"]
    unsafe trait ScanDelegate: NSObjectProtocol {
        #[optional]
        #[unsafe(method(scannerDeviceView:didScanToURL:fileData:error:))]
        unsafe fn scanned(
            &self,
            view: &ScannerView,
            url: Option<&NSURL>,
            data: Option<&NSData>,
            error: Option<&NSError>,
        );

        #[optional]
        #[unsafe(method(scannerDeviceView:didEncounterError:))]
        unsafe fn failed(&self, view: &ScannerView, error: &NSError);
    }
);
impl DeviceBrowser {
    extern_methods!(
        #[unsafe(method(new))]
        fn new(mtm: MainThreadMarker) -> Retained<Self>;
        #[unsafe(method(setDelegate:))]
        unsafe fn set_delegate(&self, delegate: Option<&ProtocolObject<dyn BrowserDelegate>>);
        #[unsafe(method(setBrowsedDeviceTypeMask:))]
        unsafe fn set_mask(&self, mask: usize);
        #[unsafe(method(start))]
        unsafe fn start(&self);
        #[unsafe(method(stop))]
        unsafe fn stop(&self);
    );
}
impl ScannerView {
    extern_methods!(
        #[unsafe(method(initWithFrame:))]
        fn init_with_frame(this: objc2::rc::Allocated<Self>, frame: NSRect) -> Retained<Self>;
        #[unsafe(method(setDelegate:))]
        unsafe fn set_delegate(&self, delegate: Option<&ProtocolObject<dyn ScanDelegate>>);
        #[unsafe(method(setScannerDevice:))]
        unsafe fn set_device(&self, device: Option<&Device>);
    );
}

struct Ivars {
    devices: RefCell<Vec<Retained<Device>>>,
    view: Retained<ScannerView>,
    popup: Retained<NSPopUpButton>,
    status: Retained<NSTextField>,
    import: Retained<NSButton>,
    pages: RefCell<Vec<Retained<PDFPage>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StudioPDFScannerDelegate"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl BrowserDelegate for Delegate {
        #[unsafe(method(deviceBrowser:didAddDevice:moreComing:))]
        unsafe fn added(&self, _browser: &DeviceBrowser, device: &Device, _more: bool) {
            let mut devices = self.ivars().devices.borrow_mut();
            if !devices.iter().any(|d| std::ptr::eq(&**d, device)) {
                // SAFETY: ImageCapture guarantees the callback device is live.
                devices.push(unsafe { Retained::retain(device as *const Device as *mut Device) }.unwrap());
                self.add_device_title(device);
                self.ivars().popup.setEnabled(true);
                if devices.len() == 1 {
                    self.ivars().popup.selectItemAtIndex(0);
                    unsafe { self.ivars().view.set_device(Some(device)) };
                    self.message(crate::language::tr("Scegli le impostazioni e premi Scansiona. Puoi acquisire più pagine."));
                }
            }
        }

        #[unsafe(method(deviceBrowser:didRemoveDevice:moreGoing:))]
        unsafe fn removed(&self, _browser: &DeviceBrowser, device: &Device, _more: bool) {
            // Clear the assign property before releasing a removed device.
            unsafe { self.ivars().view.set_device(None) };
            let mut devices = self.ivars().devices.borrow_mut();
            devices.retain(|d| !std::ptr::eq(&**d, device));
            self.ivars().popup.removeAllItems();
            for device in devices.iter() {
                self.add_device_title(device);
            }
            if let Some(device) = devices.first() {
                self.ivars().popup.selectItemAtIndex(0);
                unsafe { self.ivars().view.set_device(Some(device)) };
            } else {
                self.ivars().popup.setEnabled(false);
                self.message(crate::language::tr("Nessuno scanner disponibile. Collega o accendi uno scanner compatibile con macOS."));
            }
        }

        #[unsafe(method(deviceBrowserDidEnumerateLocalDevices:))]
        unsafe fn enumerated(&self, _browser: &DeviceBrowser) {
            if self.ivars().devices.borrow().is_empty() {
                self.message(crate::language::tr("Nessuno scanner locale trovato. Collega uno scanner o attendi la ricerca in rete."));
            }
        }
    }

    unsafe impl ScanDelegate for Delegate {
        #[unsafe(method(scannerDeviceView:didScanToURL:fileData:error:))]
        unsafe fn scanned(
            &self,
            _view: &ScannerView,
            _url: Option<&NSURL>,
            data: Option<&NSData>,
            error: Option<&NSError>,
        ) {
            if let Some(error) = error {
                self.message(&studio_pdf::localized!("Scansione non riuscita: {}" => "Scan failed. {}", error.localizedDescription()));
                return;
            }
            let Some(data) = data else {
                self.message(crate::language::tr("Lo scanner non ha restituito la pagina acquisita."));
                return;
            };
            match page_from_scan(data) {
                Ok(page) => {
                    let mut pages = self.ivars().pages.borrow_mut();
                    pages.push(page);
                    self.ivars().import.setEnabled(true);
                    self.message(&studio_pdf::localized!("Pagine acquisite: {}. Continua a scansionare oppure scegli Importa scansioni." => "{} pages scanned. Continue scanning or choose Import Scans.", pages.len()));
                }
                Err(error) => self.message(&studio_pdf::localized!("Impossibile importare la scansione: {}" => "Couldn’t import the scan. {}", crate::language::message(&error))),
            }
        }

        #[unsafe(method(scannerDeviceView:didEncounterError:))]
        unsafe fn failed(&self, _view: &ScannerView, error: &NSError) {
            self.message(&format!("Scanner: {}", error.localizedDescription()));
        }
    }

    impl Delegate {
        #[unsafe(method(chooseScanner:))]
        fn choose_scanner(&self, _sender: &AnyObject) {
            let index = self.ivars().popup.indexOfSelectedItem();
            let devices = self.ivars().devices.borrow();
            if let Some(device) = usize::try_from(index).ok().and_then(|i| devices.get(i)) {
                // SAFETY: devices owns a retained instance for the modal session.
                unsafe { self.ivars().view.set_device(Some(device)) };
            }
        }
    }
);

impl Delegate {
    fn add_device_title(&self, device: &Device) {
        // NSPopUpButton replaces an existing item with the same title, so two
        // identical scanner models need distinct menu labels to retain index order.
        let name: Option<Retained<NSString>> = unsafe { msg_send![device, name] };
        let base = name.map_or_else(|| "Scanner".into(), |name| name.to_string());
        let mut title = base.clone();
        let mut number = 2;
        while self
            .ivars()
            .popup
            .indexOfItemWithTitle(&NSString::from_str(&title))
            >= 0
        {
            title = format!("{base} ({number})");
            number += 1;
        }
        self.ivars()
            .popup
            .addItemWithTitle(&NSString::from_str(&title));
    }

    fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSObject's designated initializer, with initialized Rust ivars.
        unsafe { msg_send![super(this), init] }
    }

    fn message(&self, text: &str) {
        self.ivars()
            .status
            .setStringValue(&NSString::from_str(text));
    }
}

/// Checks availability without opening a scanner or starting hardware acquisition.
pub fn frameworks_available() -> bool {
    AnyClass::get(c"ICDeviceBrowser").is_some() && AnyClass::get(c"IKScannerDeviceView").is_some()
}

fn page_from_scan(data: &NSData) -> Result<Retained<PDFPage>> {
    let image = NSImage::initWithData(NSImage::alloc(), data)
        .ok_or("Il formato dell'immagine acquisita non è riconosciuto.")?;
    // SAFETY: NSImage owns decoded scanner data; PDFPage retains its image.
    unsafe { PDFPage::initWithImage(PDFPage::alloc(), &image) }
        .ok_or_else(|| "PDFKit non può creare la pagina acquisita.".into())
}

/// Opens the real macOS scanner controls, accumulating acquired pages until Import.
/// Returns None only when the user cancels. Must be called from the app's main thread.
pub fn scan() -> Result<Option<Vec<u8>>> {
    let mtm = MainThreadMarker::new().ok_or("Avvia la scansione dalla finestra principale.")?;
    if !frameworks_available() {
        return Err("I componenti scanner di macOS non sono disponibili.".into());
    }
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(crate::language::tr("Scansione in PDF")));
    alert.setInformativeText(&NSString::from_str(
        crate::language::tr("Seleziona lo scanner, scegli anteprima, risoluzione e formato del foglio. Le pagine acquisite verranno aperte in un nuovo PDF."),
    ));
    let import = alert.addButtonWithTitle(&NSString::from_str(crate::language::tr(
        "Importa scansioni",
    )));
    import.setEnabled(false);
    alert.addButtonWithTitle(&NSString::from_str(crate::language::tr("Annulla")));
    let content = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(NSPoint::new(0., 0.), NSSize::new(860., 550.)),
    );
    let popup = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(mtm),
        NSRect::new(NSPoint::new(0., 516.), NSSize::new(860., 28.)),
        false,
    );
    popup.setEnabled(false);
    let view = ScannerView::init_with_frame(
        ScannerView::alloc(mtm),
        NSRect::new(NSPoint::new(0., 42.), NSSize::new(860., 468.)),
    );
    let status = NSTextField::wrappingLabelWithString(
        &NSString::from_str(crate::language::tr(
            "Ricerca degli scanner locali e di rete…",
        )),
        mtm,
    );
    status.setFrame(NSRect::new(NSPoint::new(0., 0.), NSSize::new(860., 36.)));
    // SAFETY: native controls and all delegates remain retained until the modal loop ends.
    unsafe {
        let _: () = msg_send![&*view, setTransferMode: 1_isize];
        let _: () = msg_send![&*view, setDisplaysDownloadsDirectoryControl: false];
        let _: () = msg_send![&*view, setDisplaysPostProcessApplicationControl: false];
        let _: () = msg_send![&*view, setHasDisplayModeSimple: true];
        let _: () = msg_send![&*view, setHasDisplayModeAdvanced: true];
        let _: () = msg_send![&*view, setMode: 1_isize];
        let _: () = msg_send![&*view, setScanControlLabel: &*NSString::from_str(crate::language::tr("Scansiona"))];
        let _: () = msg_send![&*view, setOverviewControlLabel: &*NSString::from_str(crate::language::tr("Anteprima"))];
        content.addSubview(&popup);
        content.addSubview(&view);
        content.addSubview(&status);
    }
    alert.setAccessoryView(Some(&content));
    let delegate = Delegate::new(
        mtm,
        Ivars {
            devices: RefCell::new(Vec::new()),
            view: view.clone(),
            popup: popup.clone(),
            status,
            import,
            pages: RefCell::new(Vec::new()),
        },
    );
    let browser = DeviceBrowser::new(mtm);
    // SAFETY: delegates and device instances are owned through the whole modal loop.
    unsafe {
        popup.setTarget(Some(&delegate));
        popup.setAction(Some(sel!(chooseScanner:)));
        view.set_delegate(Some(ProtocolObject::from_ref(&*delegate)));
        browser.set_delegate(Some(ProtocolObject::from_ref(&*delegate)));
        // ICDeviceTypeMaskScanner | local | remote (shared/Bonjour/Bluetooth).
        browser.set_mask(0x0002 | 0x0100 | 0xfe00);
        browser.start();
    }
    let accepted = alert.runModal() == 1000;
    // Stop callbacks and clear assign references before retained delegates/devices drop.
    unsafe {
        view.set_device(None);
        view.set_delegate(None);
        browser.stop();
        browser.set_delegate(None);
        popup.setTarget(None);
        popup.setAction(None);
    }
    if !accepted {
        return Ok(None);
    }
    let pages = delegate.ivars().pages.borrow();
    if pages.is_empty() {
        return Err("Nessuna pagina acquisita dallo scanner.".into());
    }
    // SAFETY: all pages are valid PDFKit instances, retained while inserted.
    let document = unsafe { PDFDocument::init(PDFDocument::alloc()) };
    for (index, page) in pages.iter().enumerate() {
        unsafe { document.insertPage_atIndex(page, index) };
    }
    let data = unsafe { document.dataRepresentation() }
        .ok_or("Impossibile completare il PDF delle scansioni.")?;
    Ok(Some(data.to_vec()))
}
