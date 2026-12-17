//! Finder/Apri con e trascinamento convergono nella stessa coda di documenti.
//! L'handler Apple Events non sostituisce il delegate NSApplication di winit.
use super::*;
use std::{cell::RefCell, collections::VecDeque, ffi::OsString};

enum Request {
    File(PathBuf),
    Convert(PathBuf, &'static str),
    Merge(Vec<PathBuf>),
    #[cfg(target_os = "macos")]
    Batch(Vec<PathBuf>),
    Error(String),
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Request>,
    quit_requested: bool,
    choosing: bool,
    context: Option<Context>,
}

thread_local! {
    static QUEUE: RefCell<Queue> = RefCell::new(Queue::default());
}

pub(super) fn bind_context(context: &Context) {
    QUEUE.with(|queue| queue.borrow_mut().context = Some(context.clone()));
}

fn enqueue(requests: impl IntoIterator<Item = Request>) {
    let wake = QUEUE.with(|queue| {
        let mut queue = queue.borrow_mut();
        let before = queue.pending.len();
        queue.pending.extend(requests);
        (queue.pending.len() != before)
            .then(|| queue.context.clone())
            .flatten()
    });
    if let Some(ctx) = wake {
        ctx.request_repaint();
    }
}

pub(super) fn choosing() -> bool {
    QUEUE.with(|queue| queue.borrow().choosing)
}

pub(crate) enum Picker {
    Open,
    Convert(&'static str),
    Merge,
    Batch(std::sync::mpsc::Sender<Vec<PathBuf>>),
}

impl Picker {
    fn multiple(&self) -> bool {
        !matches!(self, Self::Convert(_))
    }

    fn deliver(&self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        match self {
            Self::Open => enqueue_paths(files),
            Self::Convert(cmd) => {
                enqueue(files.into_iter().take(1).map(|p| Request::Convert(p, cmd)))
            }
            Self::Merge => enqueue([Request::Merge(files)]),
            Self::Batch(sender) => {
                // A dismissed batch dialog cannot change any other one.
                let _ = sender.send(files);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn select_pdf(picker: Picker) -> Result<()> {
    let chooser = rfd::FileDialog::new().add_filter("PDF", &["pdf"]);
    if picker.multiple() {
        if let Some(files) = chooser.pick_files() {
            picker.deliver(files);
        }
    } else if let Some(file) = chooser.pick_file() {
        picker.deliver(vec![file]);
    }
    Ok(())
}

pub(super) fn enqueue_paths(paths: impl IntoIterator<Item = PathBuf>) {
    enqueue(paths.into_iter().map(Request::File));
}

#[cfg(target_os = "macos")]
fn enqueue_batch(paths: Vec<PathBuf>) -> Result<()> {
    if paths.iter().any(|path| !path.is_absolute()) {
        return Err("Il Finder non ha fornito percorsi completi.".into());
    }
    automation::selection(&paths)?;
    if QUEUE.with(|q| {
        q.borrow()
            .pending
            .iter()
            .filter(|r| matches!(r, Request::Batch(_)))
            .count()
            >= 8
    }) {
        return Err("Completa prima i lotti in attesa.".into());
    }
    enqueue([Request::Batch(paths)]);
    Ok(())
}

fn request_quit() {
    QUEUE.with(|queue| {
        let mut queue = queue.borrow_mut();
        queue.quit_requested = true;
        if let Some(context) = &queue.context {
            context.request_repaint();
        }
    });
}

#[cfg(target_os = "macos")]
fn request_update_frame() {
    // A changed updater state requests fresh validation, never permission to
    // quit. In particular it must not bypass the native credential-dialog gate.
    let context = QUEUE.with(|queue| queue.borrow().context.clone());
    if let Some(context) = context {
        context.request_repaint();
    }
}

pub(super) fn argument_paths(args: impl IntoIterator<Item = OsString>) -> Vec<PathBuf> {
    let mut files_only = false;
    args.into_iter()
        .filter_map(|arg| {
            if arg == "--" && !files_only {
                files_only = true;
                None
            } else if files_only || !arg.to_string_lossy().starts_with('-') {
                Some(PathBuf::from(arg))
            } else {
                None
            }
        })
        .collect()
}

impl Studio {
    pub(super) fn receive_open_requests(&mut self, ctx: &Context, allow_apply: bool) {
        bind_context(ctx);
        // Quitting is not an edit or a document replacement. Send the exact
        // viewport-close request used by the app menu; the next frame's real
        // unsaved-document guard decides whether it may proceed. Keep all
        // current drafts, dialogs and pending files intact while it decides.
        if QUEUE.with(|queue| std::mem::take(&mut queue.borrow_mut().quit_requested)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            ctx.request_repaint();
            return;
        }
        if !allow_apply
            || self.opening_busy()
            || self.ui.settings_open
            || self.ui.photo_editor.is_some()
            || self.edit.is_some()
            || self.ui.dialog.is_some()
            || self.session_restore_pending()
            || self.ui.update_close_approved
            || self.pending_placement()
            || self.drag_start.is_some()
        {
            return;
        }
        let request = QUEUE.with(|queue| queue.borrow_mut().pending.pop_front());
        let Some(request) = request else { return };
        self.ui.diagnostics.discard();
        let result = match request {
            Request::File(path) => self.action(ctx, Action::Load(path)),
            Request::Convert(path, cmd) => self.start_open(ctx, path, Some(cmd)),
            Request::Merge(paths) => self.merge_selected(ctx, &paths),
            #[cfg(target_os = "macos")]
            Request::Batch(paths) => {
                self.pause_update_installation();
                let mut dialog = Dialog::new("batch", crate::language::tr("In lotto · Finder"), "");
                dialog.extra.batch_files = paths;
                self.ui.dialog = Some(dialog);
                self.ui.menu = false;
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                Ok(())
            }
            Request::Error(message) => Err(message.into()),
        };
        if let Err(error) = result {
            self.ui
                .diagnostics
                .offer(error.as_ref(), ctx.input(|i| i.time));
            self.status = studio_pdf::localized!("Impossibile aprire il documento: {}" => "Couldn’t open the document. {}", crate::language::message(&error));
            self.error = true;
        } else {
            self.error = false;
        }
        self.ui.tip = Some(ctx.input(|i| i.time) + 8.);
        ctx.request_repaint();
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use objc2::encode::{Encoding, RefEncode};
    use objc2::rc::Retained;
    use objc2::{
        define_class, msg_send, sel, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationDidFinishLaunchingNotification,
        NSApplicationWillFinishLaunchingNotification, NSPasteboard, NSPasteboardWriting,
    };
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventManager, NSArray, NSNotification, NSNotificationCenter,
        NSObject, NSObjectProtocol, NSString, NSURL,
    };
    use std::{cell::Cell, ffi::CStr, os::unix::ffi::OsStringExt, os::unix::fs::MetadataExt, ptr};

    const CORE: u32 = u32::from_be_bytes(*b"aevt");
    const OPEN: u32 = u32::from_be_bytes(*b"odoc");
    const QUIT: u32 = u32::from_be_bytes(*b"quit");
    const DIRECT: u32 = u32::from_be_bytes(*b"----");
    const FILE_URL: u32 = u32::from_be_bytes(*b"furl");
    const UPDATE_QUIT: &str = "StudioPDFUpdateQuitRequested";
    const UPDATE_STATE: &str = "StudioPDFUpdateStateChanged";

    // Opaque pointer to the SDK's AEDesc, used only by the native probe.
    // We never access its fields; preserving its Objective-C type encoding also
    // lets objc2 verify the public aeDesc/dispatchRawAppleEvent signatures.
    #[repr(C)]
    struct AppleEvent {
        _opaque: [u8; 0],
    }
    unsafe impl RefEncode for AppleEvent {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct(
            "AEDesc",
            &[
                Encoding::UInt,
                Encoding::Pointer(&Encoding::Pointer(&Encoding::Struct(
                    "OpaqueAEDataStorageType",
                    &[],
                ))),
            ],
        ));
    }

    #[derive(Default)]
    struct ReceiverIvars {
        will_launch: Cell<bool>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "StudioPDFOpenDocumentsReceiver"]
        #[thread_kind = MainThreadOnly]
        #[ivars = ReceiverIvars]
        struct Receiver;

        // SAFETY: NSObjectProtocol introduces no extra invariants.
        unsafe impl NSObjectProtocol for Receiver {}

        impl Receiver {
            #[unsafe(method(installOpenDocuments:))]
            fn will_launch(&self, _notification: &NSNotification) {
                self.ivars().will_launch.set(true);
                self.register();
            }

            #[unsafe(method(reinstallOpenDocuments:))]
            fn did_launch(&self, _notification: &NSNotification) {
                self.register();
                let app=NSApplication::sharedApplication(self.mtm());
                // SAFETY: the retained receiver implements the exact selector
                // declared in NSServices and does not replace winit's delegate.
                unsafe { app.setServicesProvider(Some(self)); }
            }

            #[unsafe(method(studioPDFBatch:userData:error:))]
            fn studio_batch(&self, board:&NSPasteboard, _user_data:Option<&NSString>, error:*mut *mut NSString) {
                if let Err(problem)=batch_paths(board).and_then(enqueue_batch) {
                    if !error.is_null() {
                        // SAFETY: AppKit supplies an optional NSString ** out
                        // parameter. The returned error has autoreleased lifetime.
                        unsafe { *error=Retained::autorelease_ptr(NSString::from_str(&crate::language::message(&problem))); }
                    }
                }
            }

            #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
            fn open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                enqueue(parse_event(event));
            }

            #[unsafe(method(handleQuitApplication:withReplyEvent:))]
            fn quit_application(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                request_quit();
            }

            #[unsafe(method(handleUpdateQuitRequested:))]
            fn update_quit(&self, _notification: &NSNotification) {
                request_quit();
            }

            #[unsafe(method(handleUpdateStateChanged:))]
            fn update_state(&self, _notification: &NSNotification) {
                request_update_frame();
            }
        }
    );

    impl Receiver {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(ReceiverIvars::default());
            // SAFETY: NSObject initializer follows initialization of Rust ivars.
            unsafe { msg_send![super(this), init] }
        }

        fn register(&self) {
            // SAFETY: public NSAppleEventManager selector; AEEventClass/ID are
            // UInt32. This handler has Apple's required two-descriptor signature.
            // We only own Open Documents and Quit Application events; all winit
            // delegate callbacks stay intact, and no terminate: call is made.
            unsafe {
                let _: () = msg_send![&*NSAppleEventManager::sharedAppleEventManager(),
                    setEventHandler: self,
                    andSelector: sel!(handleOpenDocuments:withReplyEvent:),
                    forEventClass: CORE,
                    andEventID: OPEN];
                let _: () = msg_send![&*NSAppleEventManager::sharedAppleEventManager(),
                    setEventHandler: self,
                    andSelector: sel!(handleQuitApplication:withReplyEvent:),
                    forEventClass: CORE,
                    andEventID: QUIT];
            }
        }
    }

    thread_local! {
        static RECEIVER: RefCell<Option<Retained<Receiver>>> = const { RefCell::new(None) };
    }

    /// Called before eframe creates/runs its event loop. AppKit installs its
    /// defaults during startup, so repeat our registration at WillFinishLaunching,
    /// which precedes the first Finder Open Documents event.
    pub(crate) fn install() -> Result<()> {
        let mtm =
            MainThreadMarker::new().ok_or("Apertura Finder richiesta sul thread principale.")?;
        RECEIVER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                let receiver = Receiver::new(mtm);
                receiver.register();
                // SAFETY: receiver is retained for process lifetime; selector
                // takes the NSNotification sent by this notification center.
                unsafe {
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                        &receiver,
                        sel!(installOpenDocuments:),
                        Some(NSApplicationWillFinishLaunchingNotification),
                        None,
                    );
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                        &receiver,
                        sel!(reinstallOpenDocuments:),
                        Some(NSApplicationDidFinishLaunchingNotification),
                        None,
                    );
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                        &receiver,
                        sel!(handleUpdateQuitRequested:),
                        Some(&NSString::from_str(UPDATE_QUIT)),
                        None,
                    );
                    NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                        &receiver,
                        sel!(handleUpdateStateChanged:),
                        Some(&NSString::from_str(UPDATE_STATE)),
                        None,
                    );
                }
                *slot = Some(receiver);
            }
        });
        Ok(())
    }

    // AppKit può completare la registrazione dei servizi dopo la notifica di avvio.
    // Imposta nuovamente il provider anche quando la prima finestra è pronta.
    pub(crate) fn bind_services() {
        RECEIVER.with(|slot| {
            let slot = slot.borrow();
            if let Some(receiver) = slot.as_ref() {
                let app = NSApplication::sharedApplication(receiver.mtm());
                // SAFETY: retained for the process lifetime, implements the NSServices selector.
                unsafe { app.setServicesProvider(Some(&**receiver)) }
            }
        });
    }

    fn file_path(descriptor: &NSAppleEventDescriptor) -> std::result::Result<PathBuf, String> {
        let url = descriptor
            .fileURLValue()
            .or_else(|| {
                // SAFETY: Apple's public coercion resolves legacy file aliases and
                // file references into the same NSURL path as a modern file URL.
                let converted: Option<Retained<NSAppleEventDescriptor>> =
                    unsafe { msg_send![descriptor, coerceToDescriptorType: FILE_URL] };
                converted.and_then(|converted| converted.fileURLValue())
            })
            .ok_or("Il Finder non ha fornito un riferimento a un file locale valido.")?;
        local_url_path(&url)
    }

    // runModal called from a winit event handler starts a nested AppKit
    // loop. A pending gesture can then re-enter the same handler. Return
    // immediately and do no PDF work in the AppKit completion callback.
    pub(crate) fn select_pdf(picker: Picker) -> Result<()> {
        use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
        let mtm = MainThreadMarker::new().ok_or("Apri richiede il thread principale.")?;
        if choosing() {
            return Ok(());
        }
        let app = NSApplication::sharedApplication(mtm);
        let window = app.mainWindow().or_else(|| app.keyWindow());
        let panel = NSOpenPanel::openPanel(mtm);
        panel.setAllowsMultipleSelection(picker.multiple());
        panel.setCanChooseDirectories(false);
        panel.setCanChooseFiles(true);
        #[allow(deprecated)]
        panel.setAllowedFileTypes(Some(&NSArray::from_slice(&[&*NSString::from_str("pdf")])));
        let selected = panel.clone();
        let done = block2::RcBlock::new(move |response: isize| {
            let wake = QUEUE.with(|q| {
                let mut queue = q.borrow_mut();
                queue.choosing = false;
                queue.context.clone()
            });
            if response == NSModalResponseOK {
                let urls = selected.URLs();
                match urls
                    .iter()
                    .map(|url| local_url_path(&url))
                    .collect::<std::result::Result<Vec<_>, _>>()
                {
                    Ok(paths) => picker.deliver(paths),
                    Err(message) => enqueue([Request::Error(message)]),
                }
            }
            if let Some(ctx) = wake {
                ctx.request_repaint();
            }
        });
        QUEUE.with(|q| q.borrow_mut().choosing = true);
        if let Some(parent) = window {
            panel.beginSheetModalForWindow_completionHandler(&parent, &done);
        } else {
            panel.beginWithCompletionHandler(&done);
        }
        Ok(())
    }

    fn local_url_path(url: &NSURL) -> std::result::Result<PathBuf, String> {
        if !url.isFileURL() {
            return Err("Sono supportati solo documenti PDF locali, non indirizzi web.".into());
        }
        let path = url.fileSystemRepresentation();
        // SAFETY: NSURL owns this NUL-terminated representation until the next
        // mutation; we copy it immediately. No percent/Unicode decoding by hand.
        let bytes = unsafe { CStr::from_ptr(path.as_ptr()) }.to_bytes().to_vec();
        if bytes.is_empty() {
            return Err("Il percorso del documento è vuoto.".into());
        }
        Ok(PathBuf::from(OsString::from_vec(bytes)))
    }

    fn batch_paths(board: &NSPasteboard) -> Result<Vec<PathBuf>> {
        let classes = NSArray::from_slice(&[NSURL::class()]);
        // SAFETY: NSURL conforms to NSPasteboardReading. Request only this
        // class and validate every result. Never look at the general clipboard.
        let objects = unsafe { board.readObjectsForClasses_options(&classes, None) }
            .ok_or("Seleziona uno o più PDF nel Finder.")?;
        if objects.count() > commands::batch::MAX_FILES {
            return Err("Seleziona al massimo 500 PDF.".into());
        }
        objects
            .iter()
            .map(|object| {
                let url = object
                    .downcast_ref::<NSURL>()
                    .ok_or("Riferimento non valido.")?;
                if url.host().is_some_and(|host| {
                    !host.is_empty() && !host.to_string().eq_ignore_ascii_case("localhost")
                }) {
                    return Err("Seleziona file PDF locali.".into());
                }
                Ok(local_url_path(url)?)
            })
            .collect()
    }

    fn parse_event(event: &NSAppleEventDescriptor) -> Vec<Request> {
        // SAFETY: AEKeyword is UInt32; returned descriptor is retained locally.
        let direct: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT] };
        let Some(direct) = direct else {
            return vec![Request::Error("Richiesta Finder senza documenti.".into())];
        };
        let count = direct.numberOfItems();
        let descriptors = if count > 0 {
            (1..=count)
                .filter_map(|i| direct.descriptorAtIndex(i))
                .collect::<Vec<_>>()
        } else {
            vec![direct]
        };
        descriptors
            .iter()
            .map(|descriptor| match file_path(descriptor) {
                Ok(path) => Request::File(path),
                Err(error) => Request::Error(error),
            })
            .collect()
    }

    pub(crate) fn diagnostic_report() -> Result<String> {
        let mtm = MainThreadMarker::new().ok_or("Thread non principale.")?;
        let seen = RECEIVER.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|r| r.ivars().will_launch.get())
        });
        if !seen {
            return Err("Ricevitore Finder non confermato prima della fine dell’avvio.".into());
        }
        let app = NSApplication::sharedApplication(mtm);
        let delegate = app.delegate().ok_or("Delegate di winit assente.")?;
        let object: &objc2::runtime::AnyObject = (*delegate).as_ref();
        if object.class().name().to_bytes() != b"WinitApplicationDelegate" {
            return Err("Il delegate originale di winit non è conservato.".into());
        }
        Ok("Finder/Dock: Open Documents e Quit registrati prima degli eventi iniziali; uscita instradata alla conferma documenti, delegate winit conservato".into())
    }

    fn probe_service(app: &NSApplication, paths: &[PathBuf]) -> Result<()> {
        use objc2::runtime::ProtocolObject;
        let provider = app
            .servicesProvider()
            .ok_or("Provider dei servizi Finder non installato.")?;
        if provider.downcast_ref::<Receiver>().is_none() {
            return Err("Provider dei servizi Finder non valido.".into());
        }
        let board = NSPasteboard::pasteboardWithUniqueName();
        let urls = paths
            .iter()
            .map(|path| NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())))
            .collect::<Vec<_>>();
        let writing = urls
            .iter()
            .map(|url| ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&**url))
            .collect::<Vec<_>>();
        board.clearContents();
        let sent = board.writeObjects(&NSArray::from_slice(&writing));
        let mut error = ptr::null_mut::<NSString>();
        // SAFETY: Dispatch the registered public service selector on our own
        // Receiver and release the private pasteboard after synchronous delivery.
        unsafe {
            let _: () = msg_send![&*provider,studioPDFBatch:&*board,userData:ptr::null::<NSString>(),error: &raw mut error];
            let _: () = msg_send![&*board, releaseGlobally];
        }
        if !sent || !error.is_null() {
            return Err("Il servizio In lotto non ha ricevuto la selezione.".into());
        }
        let Some(Request::Batch(actual)) = QUEUE.with(|q| q.borrow_mut().pending.pop_front())
        else {
            return Err("La selezione del servizio non è stata accodata come lotto.".into());
        };
        if actual.len() != paths.len()
            || !actual.iter().zip(paths).all(|(a, b)| {
                fs::metadata(a)
                    .ok()
                    .zip(fs::metadata(b).ok())
                    .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino())
            })
        {
            return Err("Il servizio ha alterato i percorsi selezionati.".into());
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede un pasteboard diretto di macOS"]
    fn automation_private_finder_pasteboard() -> Result<()> {
        use objc2::runtime::ProtocolObject;
        let board = NSPasteboard::pasteboardWithUniqueName();
        let first = NSURL::fileURLWithPath(&NSString::from_str("/private/tmp/Prova %20.pdf"));
        let second = NSURL::fileURLWithPath(&NSString::from_str("/private/tmp/Prova 2.pdf"));
        let writing = NSArray::from_slice(&[
            ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*first),
            ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*second),
        ]);
        board.clearContents();
        assert!(board.writeObjects(&writing));
        let paths = batch_paths(&board)?;
        assert_eq!(
            paths,
            [
                PathBuf::from("/private/tmp/Prova %20.pdf"),
                PathBuf::from("/private/tmp/Prova 2.pdf")
            ]
        );
        board.clearContents();
        assert!(board.setString_forType(
            &NSString::from_str("file:///private/tmp/notfile.pdf"),
            &NSString::from_str("public.utf8-plain-text")
        ));
        assert!(batch_paths(&board).is_err() || batch_paths(&board)?.is_empty());
        // SAFETY: this test created the unique temporary pasteboard.
        unsafe {
            let _: () = msg_send![&*board, releaseGlobally];
        }
        Ok(())
    }

    pub(crate) fn finder_only() -> Result<String> {
        use objc2_app_kit::NSApplicationActivationPolicy;
        let mtm = MainThreadMarker::new().ok_or("Probe Finder sul thread principale.")?;
        install()?;
        let app = NSApplication::sharedApplication(mtm);
        // The CLI is normally already Prohibited. AppKit only allows an
        // existing regular app to switch to Accessory, not to Prohibited.
        if app.activationPolicy() == NSApplicationActivationPolicy::Regular
            && !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory)
        {
            return Err("Avvio senza interfaccia non disponibile.".into());
        }
        probe(&Context::default())
    }

    fn verify_first_pages(context: &Context, paths: Vec<PathBuf>, directory: &Path) -> Result<()> {
        let engine = Engine::load(&library()?)?;
        let mut studio = Studio::new(engine, false, Some(directory.to_owned()));
        let count = paths.len();
        enqueue_paths(paths);
        for n in 1..=count {
            studio.receive_open_requests(context, true);
            if studio.opening.is_none() {
                return Err("Lettura Finder non avviata.".into());
            }
            let start = std::time::Instant::now();
            while studio.opening.is_some() {
                if start.elapsed().as_secs() > 30 {
                    return Err("Tempo di apertura Finder superato.".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                studio.finish_open(context)?;
            }
            if studio.docs.len() != n
                || studio.view.is_none()
                || studio.current().dirty()
                || &**studio.current().history.current()
                    != include_bytes!("../output/pdf/B-destinazione.pdf")
            {
                return Err("Anteprima Finder diversa dal documento di prova.".into());
            }
        }
        Ok(())
    }

    /// Dispatch an actual Apple Event through Foundation's registered handler.
    /// It never sends events to another process or opens a personal document.
    pub(crate) fn probe(context: &Context) -> Result<String> {
        let mtm = MainThreadMarker::new().ok_or("Probe Finder sul thread principale.")?;
        install()?;
        let app = NSApplication::sharedApplication(mtm);
        // The command-line probe installs before NSApplication is initialized.
        // Completing real AppKit startup verifies our notification registration
        // survives the framework's default Apple Event handlers.
        if !RECEIVER.with(|slot| {
            slot.borrow()
                .as_ref()
                .is_some_and(|r| r.ivars().will_launch.get())
        }) {
            app.finishLaunching();
        }
        bind_services();
        let previous_delegate = app.delegate();
        let target = NSAppleEventDescriptor::currentProcessDescriptor();
        // SAFETY: public constructor; the native AE types are UInt32, SInt16,
        // SInt32 respectively, as declared by the macOS SDK.
        let event: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![NSAppleEventDescriptor::class(), appleEventWithEventClass: CORE, eventID: OPEN,
                targetDescriptor: &*target, returnID: -1i16, transactionID: 0i32]
        };
        let list = NSAppleEventDescriptor::listDescriptor();
        let directory = env::temp_dir().join(format!(
            "studio-pdf-finder-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&directory)?;
        let expected = [
            directory.join("Prima copia à è.pdf"),
            directory.join("Seconda %20 copia.pdf"),
        ];
        for (i, path) in expected.iter().enumerate() {
            fs::write(path, include_bytes!("../output/pdf/B-destinazione.pdf"))?;
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            list.insertDescriptor_atIndex(
                &NSAppleEventDescriptor::descriptorWithFileURL(&url),
                i as isize + 1,
            );
        }
        // SAFETY: public Apple Event parameter and raw dispatch API. `aeDesc`
        // pointers stay valid while their retained descriptors are alive.
        unsafe {
            let _: () = msg_send![&*event, setParamDescriptor: &*list, forKeyword: DIRECT];
            let reply = NSAppleEventDescriptor::nullDescriptor();
            let raw_event: *const AppleEvent = msg_send![&*event, aeDesc];
            let raw_reply: *mut AppleEvent = msg_send![&*reply, aeDesc];
            let status: i16 = msg_send![&*NSAppleEventManager::sharedAppleEventManager(),
                dispatchRawAppleEvent: raw_event, withRawReply: raw_reply, handlerRefCon: ptr::null_mut::<std::ffi::c_void>()];
            if status != 0 {
                return Err(studio_pdf::localized!("Dispatch Finder rifiutato: {status}" => "Finder dispatch rejected. {status}").into());
            }
        }
        bind_context(context);
        let received = QUEUE.with(|queue| queue.borrow_mut().pending.drain(..).collect::<Vec<_>>());
        let paths = received
            .into_iter()
            .map(|r| match r {
                Request::File(p) => Ok(p),
                Request::Convert(..) | Request::Merge(..) => Err("Conversione inattesa.".into()),
                Request::Error(e) => Err(e),
                Request::Batch(_) => Err("Il servizio ha ricevuto un'apertura normale.".into()),
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        // macOS may return canonically decomposed Unicode (NFD). File identity
        // verifies the real destination without rejecting an equivalent spelling.
        let same_files = paths.len() == expected.len()
            && paths.iter().zip(&expected).all(|(received, expected)| {
                fs::metadata(received)
                    .ok()
                    .zip(fs::metadata(expected).ok())
                    .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino())
            });
        let result = if same_files {
            verify_first_pages(context, paths, &directory)
                .and_then(|()| probe_service(&app, &expected))
        } else {
            Err("Il ricevitore Finder ha alterato o perso i percorsi.".into())
        };
        fs::remove_dir_all(&directory)?;
        result?;
        // This is a real registered Quit Apple Event, but the handler must only
        // queue the request. The probe deliberately never drains it into a live
        // window and must continue running with the same application delegate.
        let quit: Retained<NSAppleEventDescriptor> = unsafe {
            msg_send![NSAppleEventDescriptor::class(), appleEventWithEventClass: CORE, eventID: QUIT,
                targetDescriptor: &*target, returnID: -1i16, transactionID: 0i32]
        };
        unsafe {
            let reply = NSAppleEventDescriptor::nullDescriptor();
            let raw_event: *const AppleEvent = msg_send![&*quit, aeDesc];
            let raw_reply: *mut AppleEvent = msg_send![&*reply, aeDesc];
            let status: i16 = msg_send![&*NSAppleEventManager::sharedAppleEventManager(),
                dispatchRawAppleEvent: raw_event, withRawReply: raw_reply, handlerRefCon: ptr::null_mut::<std::ffi::c_void>()];
            if status != 0 {
                return Err(studio_pdf::localized!("Dispatch Quit rifiutato: {status}" => "Quit dispatch rejected. {status}").into());
            }
        }
        if !QUEUE.with(|queue| std::mem::take(&mut queue.borrow_mut().quit_requested)) {
            return Err("L’Apple Event Quit non è arrivato alla coda protetta.".into());
        }
        // The updater uses a process-local notification, never terminate:.
        // Verify the real observer dispatch, then consume the request here so
        // this synthetic probe cannot close a window or invoke an installer.
        unsafe {
            NSNotificationCenter::defaultCenter()
                .postNotificationName_object(&NSString::from_str(UPDATE_QUIT), None);
        }
        if !QUEUE.with(|queue| std::mem::take(&mut queue.borrow_mut().quit_requested)) {
            return Err(
                "La richiesta di uscita dell’updater non è arrivata alla coda protetta.".into(),
            );
        }
        // Verify a real state-change notification wakes an idle egui context
        // without requesting Quit or altering the file queue. Use a separate
        // context so this probe never replaces the live integration callback.
        let wake_result = (|| -> Result<()> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let idle = Context::default();
            for _ in 0..4 {
                let _ = idle.run(RawInput::default(), |_| {});
            }
            let repaints = Arc::new(AtomicUsize::new(0));
            let counter = repaints.clone();
            idle.set_request_repaint_callback(move |_| {
                counter.fetch_add(1, Ordering::SeqCst);
            });
            bind_context(&idle);
            let queued_files = QUEUE.with(|queue| queue.borrow().pending.len());
            unsafe {
                NSNotificationCenter::defaultCenter()
                    .postNotificationName_object(&NSString::from_str(UPDATE_STATE), None);
            }
            if repaints.load(Ordering::SeqCst) == 0 || !idle.has_requested_repaint() {
                return Err("Il cambio stato updater non ha risvegliato egui inattivo.".into());
            }
            if QUEUE.with(|queue| {
                let queue = queue.borrow();
                queue.quit_requested || queue.pending.len() != queued_files
            }) {
                return Err(
                    "Il cambio stato updater ha richiesto uscita o alterato i documenti accodati."
                        .into(),
                );
            }
            Ok(())
        })();
        bind_context(context);
        wake_result?;
        let unchanged = match (previous_delegate, app.delegate()) {
            (Some(before), Some(after)) => ptr::eq(&*before, &*after),
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            return Err("Il ricevitore Finder ha sostituito il delegate.".into());
        }
        Ok("Finder/Dock/updater: due PDF aperti con anteprime verificate, servizio In lotto, Open Documents, Quit e notifiche reali; cambio stato risveglia egui senza Quit, uscita separata accodata senza terminare e delegate originale verificati".into())
    }
}

#[cfg(target_os = "macos")]
pub(super) use native::{
    bind_services, diagnostic_report, finder_only, install, probe, select_pdf,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn automation_finder_defers_until_safe_and_never_starts_conversion() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("output/pdf/B-destinazione.pdf");
        let ctx = Context::default();
        for demo in [false, true] {
            let mut studio = Studio::new(Engine::load(&library()?)?, demo, None);
            let before = studio.current().history.current().clone();
            let files = vec![path.clone()];
            enqueue_batch(files.clone())?;
            studio.ui.settings_open = true;
            studio.receive_open_requests(&ctx, true);
            assert!(studio.ui.dialog.is_none());
            studio.ui.settings_open = false;
            if demo {
                studio.refresh(&ctx, 1, 0)?;
                studio.action(&ctx, Action::AddText([50., 150.]))?;
                studio.edit.as_mut().unwrap().new = "Bozza intatta".into();
                studio.receive_open_requests(&ctx, true);
                assert!(studio.ui.dialog.is_none());
                assert_eq!(studio.edit.take().unwrap().new, "Bozza intatta");
            }
            studio.receive_open_requests(&ctx, true);
            let dialog = studio.ui.dialog.as_ref().unwrap();
            assert_eq!(dialog.cmd, "batch");
            assert_eq!(dialog.extra.batch_files, files);
            assert!(dialog.extra.batch.is_none() && dialog.extra.file.is_none());
            assert_eq!(studio.ui.empty, !demo);
            assert!(Arc::ptr_eq(&before, studio.current().history.current()));
            assert!(QUEUE.with(|q| q.borrow().pending.is_empty()));
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn apertura_password_da_home_con_invio_riprova_e_altri_file_in_coda() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let options = studio_pdf::crypto::Protection {
            owner_password: "solo-prova-permessi".into(),
            opening_password: "Prova è  2026".into(),
            ..Default::default()
        };
        let plain = studio.engine.blank()?;
        let encrypted = studio_pdf::crypto::protect(&plain, &options)?;
        let dir = env::temp_dir().join(format!(
            "studio-pdf-password-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let first = dir.join("Protetto.pdf");
        let next = dir.join("Normale.pdf");
        fs::write(&first, &encrypted)?;
        fs::write(&next, &plain)?;
        enqueue_paths([first.clone(), next.clone()]);
        let mut time = 0.;
        let mut frame = |studio: &mut Studio, events| {
            time += 0.04;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| studio.draw(ctx),
            );
        };
        let enter = |pressed| Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        frame(&mut studio, vec![]);
        let settle = |studio: &mut Studio, frame: &mut dyn FnMut(&mut Studio, Vec<Event>)| {
            let start = std::time::Instant::now();
            while studio.opening.is_some() {
                assert!(start.elapsed().as_secs() < 30);
                std::thread::sleep(std::time::Duration::from_millis(5));
                frame(studio, vec![]);
            }
        };
        settle(&mut studio, &mut frame);
        frame(&mut studio, vec![]);
        assert!(studio.ui.empty);
        assert!(ctx.wants_keyboard_input());
        assert_eq!(studio.ui.dialog.as_ref().unwrap().cmd, "openpassword");
        frame(&mut studio, vec![Event::Text("errata".into()), enter(true)]);
        settle(&mut studio, &mut frame);
        assert!(studio.ui.empty && studio.error);
        assert!(
            studio.status.contains("Password rifiutata"),
            "{}",
            studio.status
        );
        assert!(!studio.status.contains("errata"));
        assert!(studio.ui.dialog.as_ref().unwrap().extra.secret.is_empty());
        assert!(studio.engine.read_access(&encrypted).is_none());
        assert_eq!(QUEUE.with(|q| q.borrow().pending.len()), 1);
        frame(&mut studio, vec![enter(false)]);
        // Una sostituzione del file non deve dirottare la password su altri byte.
        fs::write(&first, &plain)?;
        frame(
            &mut studio,
            vec![Event::Text(options.opening_password), enter(true)],
        );
        settle(&mut studio, &mut frame);
        assert!(!studio.ui.empty && !studio.error, "{}", studio.status);
        assert!(studio.ui.dialog.is_none());
        assert_eq!(studio.current().history.current(), &encrypted);
        assert!(studio
            .view
            .as_ref()
            .is_some_and(|v| v.encrypted && v.read_only));
        assert!(studio.engine.read_access(&plain).is_none());
        let background = Engine::load(&library()?)?;
        studio
            .engine
            .read_access(&encrypted)
            .unwrap()
            .attach(&background);
        assert!(background.preview(&encrypted, 0)?.read_only);
        frame(&mut studio, vec![enter(false)]);
        settle(&mut studio, &mut frame);
        assert_eq!(studio.docs.len(), 2);
        assert_eq!(studio.current().path.as_ref(), Some(&next));
        studio.action(&ctx, Action::Close)?;
        studio.action(&ctx, Action::Close)?;
        assert!(studio.ui.empty);
        assert!(studio.engine.read_access(&encrypted).is_none());
        assert_eq!(fs::read(&first)?, &*plain);
        fs::remove_file(first)?;
        fs::remove_file(next)?;
        fs::remove_dir(dir)?;
        Ok(())
    }

    #[test]
    fn picker_routes_results_once_and_cancel_preserves_selection() {
        let paths = vec![PathBuf::from("a.pdf"), PathBuf::from("b.pdf")];
        let (tx, rx) = std::sync::mpsc::channel();
        let batch = Picker::Batch(tx);
        batch.deliver(vec![]);
        assert!(rx.try_recv().is_err());
        batch.deliver(paths.clone());
        assert_eq!(rx.try_recv().unwrap(), paths);
        drop(rx);
        batch.deliver(paths.clone());
        Picker::Merge.deliver(paths.clone());
        Picker::Convert("docx").deliver(paths.clone());
        Picker::Open.deliver(paths.clone());
        QUEUE.with(|q| {
            let mut queue = q.borrow_mut();
            assert!(matches!(queue.pending.pop_front(), Some(Request::Merge(p)) if p == paths));
            assert!(matches!(queue.pending.pop_front(), Some(Request::Convert(p, "docx")) if p == paths[0]));
            for path in &paths {
                assert!(matches!(queue.pending.pop_front(), Some(Request::File(p)) if &p == path));
            }
            assert!(queue.pending.is_empty());
        });
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn picker_merge_creates_one_new_unsaved_document() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("output/pdf/B-destinazione.pdf");
        let pages = studio.engine.page_count(&fs::read(&path)?)?;
        Picker::Merge.deliver(vec![path.clone(), path]);
        studio.receive_open_requests(&ctx, true);
        assert!(!studio.error, "{}", studio.status);
        assert_eq!(studio.docs.len(), 1);
        assert!(studio.current().dirty() && studio.current().path.is_none());
        assert_eq!(studio.view.unwrap().pages, 2 * pages);
        Ok(())
    }

    #[test]
    fn argomenti_documenti_preservano_percorsi_e_ignorano_opzioni() {
        let paths = argument_paths(
            [
                "--esempi",
                "-psn_0_123",
                "Una copia à.pdf",
                "--",
                "-Nome.pdf",
            ]
            .map(OsString::from),
        );
        assert_eq!(
            paths,
            [PathBuf::from("Una copia à.pdf"), PathBuf::from("-Nome.pdf")]
        );
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn quit_accodato_richiede_la_chiusura_senza_perdere_bozza_o_documenti() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        studio.refresh(&ctx, 1, 0)?;
        let original = studio.current().history.current().clone();
        studio.action(&ctx, Action::AddText([50., 150.]))?;
        studio.edit.as_mut().unwrap().new = "Bozza non confermata".into();
        studio.ui.settings_open = true;
        enqueue_paths([PathBuf::from("/private/tmp/in-attesa.pdf")]);
        request_quit();
        request_quit();
        let output = ctx.run(RawInput::default(), |ctx| {
            studio.receive_open_requests(ctx, false)
        });
        let commands = &output.viewport_output[&ViewportId::ROOT].commands;
        assert_eq!(
            commands
                .iter()
                .filter(|command| **command == ViewportCommand::Close)
                .count(),
            1
        );
        assert!(Arc::ptr_eq(&original, studio.current().history.current()));
        assert_eq!(studio.edit.as_ref().unwrap().new, "Bozza non confermata");
        assert!(studio.ui.settings_open);
        assert_eq!(QUEUE.with(|queue| queue.borrow().pending.len()), 1);
        let output = ctx.run(RawInput::default(), |ctx| {
            studio.receive_open_requests(ctx, false)
        });
        assert!(!output.viewport_output[&ViewportId::ROOT]
            .commands
            .contains(&ViewportCommand::Close));
        QUEUE.with(|queue| queue.borrow_mut().pending.clear());
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn apertura_multipla_accodata_preserva_il_documento_modificato_e_attende_la_bozza() -> Result<()>
    {
        let ctx = Context::default();
        let engine = Engine::load(&library()?)?;
        let mut studio = Studio::new(engine, true, None);
        studio.refresh(&ctx, 1, 0)?;
        let modified = studio.engine.insert_text(
            studio.current().history.current(),
            0,
            [40., 100.],
            "Bozza sintetica",
            TextStylePdf::default(),
        )?;
        studio.change(&ctx, modified, "Documento modificato")?;
        let previous_id = studio.current().id;
        let previous = studio.current().history.current().clone();
        let count = studio.docs.len();
        let directory = env::temp_dir().join(format!(
            "studio-pdf-open-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&directory)?;
        let paths = [
            directory.join("Prima copia à.pdf"),
            directory.join("Seconda copia %20.pdf"),
        ];
        for path in &paths {
            fs::write(path, include_bytes!("../output/pdf/B-destinazione.pdf"))?;
        }
        studio.action(&ctx, Action::AddText([50., 150.]))?;
        enqueue_paths(paths.clone());
        studio.receive_open_requests(&ctx, true);
        assert_eq!(studio.docs.len(), count);
        assert!(studio.edit.is_some());
        studio.action(&ctx, Action::Clear)?;
        for _ in 0..2 {
            studio.receive_open_requests(&ctx, true);
            studio.wait_for_open(&ctx)?;
        }
        assert_eq!(studio.docs.len(), count + 2);
        assert_eq!(studio.docs[count].name, "Prima copia à");
        assert_eq!(studio.docs[count + 1].name, "Seconda copia %20");
        let retained = studio
            .docs
            .iter()
            .find(|doc| doc.id == previous_id)
            .ok_or("Scheda precedente persa")?;
        assert!(Arc::ptr_eq(&previous, retained.history.current()));
        assert!(retained.dirty());
        fs::remove_dir_all(directory)?;
        Ok(())
    }
}
