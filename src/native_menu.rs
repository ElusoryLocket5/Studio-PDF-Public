//! Menu AppKit e finestra documento. Tutte le chiamate native restano sul main thread.
//!
//! Le azioni AppKit vengono accodate: nessuna modifica al PDF avviene nel tracking
//! loop del menu. Il ciclo egui successivo le applica con lo stesso percorso della
//! ribbon. Gli editor egui ricevono eventi testo; gli editor Cocoa mantengono la
//! normale responder chain (per esempio nei pannelli Apri e Salva).
use block2::RcBlock;
use eframe::egui::{Context, Event, Key, Modifiers};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSAlertStyle, NSApplication,
    NSEvent, NSEventMask, NSEventModifierFlags, NSMenu, NSMenuDelegate, NSMenuItem,
    NSMenuItemImportFromDeviceIdentifier, NSPasteboard, NSPasteboardTypeString,
    NSTitlebarSeparatorStyle, NSUserInterfaceItemIdentification, NSWindowTitleVisibility,
};
use objc2_foundation::{NSPoint, NSString};
use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use studio_pdf::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    pub has_document: bool,
    pub editable: bool,
    pub selected: bool,
    pub clipboard: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub text_input: bool,
    pub modal: bool,
    pub sidebar: bool,
    pub properties: bool,
    pub grid: bool,
    pub rulers: bool,
    pub facing: bool,
    pub fullscreen: bool,
}

impl State {
    fn enabled(self, id: &str) -> bool {
        if matches!(
            id,
            "quit" | "about" | "help" | "settings" | "updates" | "updateaccess"
        ) {
            return true;
        }
        if self.modal || (!self.has_document && !matches!(id, "new" | "open")) {
            return self.text_input && is_text_command(id);
        }
        match id {
            "new" | "open" => true,
            "undo" => self.text_input || (self.editable && self.can_undo),
            "redo" => self.text_input || (self.editable && self.can_redo),
            "copy" => self.text_input || self.selected,
            "cut" | "delete" => self.text_input || (self.editable && self.selected),
            "paste" => self.text_input || (self.editable && self.clipboard),
            "selectall" => self.text_input || self.has_document,
            "character" => self.editable,
            _ => self.has_document,
        }
    }

    fn checked(self, id: &str) -> bool {
        match id {
            "sidebar" => self.sidebar,
            "properties" => self.properties,
            "grid" => self.grid,
            "ruler" => self.rulers,
            "spread" => self.facing,
            "single" => !self.facing,
            "full" => self.fullscreen,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Command {
    pub id: &'static str,
    pub text_input: bool,
}

/// Le etichette del menu contestuale sono quelle dei comandi già presenti.
/// Submenu consente di mantenere Ordina/Allinea/Capovolgi nel loro ordine abituale.
pub(super) enum MenuEntry<'a> {
    Item {
        title: &'a str,
        id: &'static str,
        enabled: bool,
        checked: bool,
    },
    Separator,
    Submenu {
        title: &'a str,
        items: &'a [MenuEntry<'a>],
    },
}

impl<'a> MenuEntry<'a> {
    pub fn item(title: &'a str, id: &'static str, enabled: bool) -> Self {
        Self::Item {
            title,
            id,
            enabled,
            checked: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Route {
    id: &'static str,
    // None = dynamic application-menu rule; Some = contextual availability.
    enabled: Option<bool>,
    // Context menus declare their editing scope; they must not inherit stale focus.
    text_input: Option<bool>,
}

struct TargetIvars {
    routes: RefCell<Vec<Route>>,
    pending: RefCell<Vec<Command>>,
    state: Cell<State>,
    context: Context,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StudioPDFMenuTarget"]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct Target;

    // SAFETY: NSObjectProtocol does not add invariants.
    unsafe impl NSObjectProtocol for Target {}

    // SAFETY: the retained target implements the documented menu delegate hooks.
    unsafe impl NSMenuDelegate for Target {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self,menu:&NSMenu) {
            crate::sharing::prepare(menu);
        }
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, menu: &NSMenu) {
            menu.update();
            crate::continuity::normalize_menu_label(menu);
        }
    }

    impl Target {
        #[unsafe(method(studioCommand:))]
        fn command(&self, sender: &NSMenuItem) {
            let Some(route) = self.route(sender) else { return };
            if !self.allowed(route) { return; }
            if crate::apple::reference_command(route.id){return;}
            // Cocoa modal fields keep their editing commands and native undo manager.
            if native_text_command(route.id) { return; }
            self.ivars().pending.borrow_mut().push(Command {
                id: route.id,
                text_input: route.text_input.unwrap_or_else(|| self.ivars().state.get().text_input),
            });
            self.ivars().context.request_repaint();
        }

        #[unsafe(method(validateMenuItem:))]
        fn validate(&self, item: &NSMenuItem) -> bool {
            self.route(item).is_some_and(|route| self.allowed(route))
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, context: &Context) -> Retained<Self> {
        let ivars = TargetIvars {
            routes: RefCell::new(Vec::new()),
            pending: RefCell::new(Vec::new()),
            state: Cell::new(State::default()),
            context: context.clone(),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSObject initializer with initialized Rust ivars.
        unsafe { msg_send![super(this), init] }
    }

    fn route(&self, item: &NSMenuItem) -> Option<Route> {
        usize::try_from(item.tag())
            .ok()
            .and_then(|tag| tag.checked_sub(1))
            .and_then(|index| self.ivars().routes.borrow().get(index).copied())
    }

    fn allowed(&self, route: Route) -> bool {
        if let Some(allowed) = crate::apple::reference_allowed(route.id) {
            return allowed;
        }
        if is_text_command(route.id) && native_text_editor() {
            return true;
        }
        route
            .enabled
            .unwrap_or_else(|| self.ivars().state.get().enabled(route.id))
    }
}

struct Controller {
    target: Retained<Target>,
    menu: Retained<NSMenu>,
    dynamic: Vec<(Retained<NSMenuItem>, &'static str)>,
    window_state: Option<(isize, String, bool)>,
    smart_zoom_monitor: Option<Retained<AnyObject>>,
}

thread_local! {
    static CONTROLLER: RefCell<Option<Controller>> = const { RefCell::new(None) };
}

fn text_selector(id: &str) -> Option<Sel> {
    match id {
        "cut" => Some(sel!(cut:)),
        "copy" => Some(sel!(copy:)),
        "paste" => Some(sel!(paste:)),
        "selectall" => Some(sel!(selectAll:)),
        "undo" => Some(sel!(undo:)),
        "redo" => Some(sel!(redo:)),
        "delete" => Some(sel!(delete:)),
        _ => None,
    }
}

fn is_text_command(id: &str) -> bool {
    text_selector(id).is_some()
}

fn native_text_editor() -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(responder) = app.keyWindow().and_then(|w| w.firstResponder()) else {
        return false;
    };
    let Some(class) = AnyClass::get(c"NSTextView") else {
        return false;
    };
    // SAFETY: every NSResponder inherits NSObject's isKindOfClass: contract.
    unsafe { msg_send![&*responder, isKindOfClass: class] }
}

fn native_text_command(id: &str) -> bool {
    let Some(selector) = text_selector(id) else {
        return false;
    };
    if !native_text_editor() {
        return false;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: these are standard no-argument editing actions with a sender.
    unsafe { app.sendAction_to_from(selector, None, None) }
}

fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    menu.setAutoenablesItems(true);
    menu
}

fn item(
    mtm: MainThreadMarker,
    title: &str,
    action: Option<Sel>,
    key: &str,
) -> Retained<NSMenuItem> {
    // SAFETY: all selectors are either standard AppKit actions or the owned Target method.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    }
}

fn submenu(mtm: MainThreadMarker, parent: &NSMenu, title: &str) -> Retained<NSMenu> {
    let menu = new_menu(mtm, title);
    let entry = item(mtm, title, None, "");
    entry.setSubmenu(Some(&menu));
    parent.addItem(&entry);
    menu
}

fn separator(mtm: MainThreadMarker, menu: &NSMenu) {
    menu.addItem(&NSMenuItem::separatorItem(mtm));
}

fn routed_item(
    mtm: MainThreadMarker,
    target: &Target,
    title: &str,
    id: &'static str,
    key: &str,
    modifiers: NSEventModifierFlags,
    route: Route,
) -> Retained<NSMenuItem> {
    let entry = item(mtm, title, Some(sel!(studioCommand:)), key);
    let mut routes = target.ivars().routes.borrow_mut();
    routes.push(route);
    entry.setTag(routes.len() as isize);
    // SAFETY: Controller retains Target for the entire menu lifetime. AppKit's target is assign.
    unsafe { entry.setTarget(Some(target)) };
    entry.setKeyEquivalentModifierMask(modifiers);
    entry.setEnabled(
        route
            .enabled
            .unwrap_or_else(|| target.ivars().state.get().enabled(id)),
    );
    entry
}

impl Controller {
    fn new(mtm: MainThreadMarker, context: &Context) -> Self {
        let app = NSApplication::sharedApplication(mtm);
        let target = Target::new(mtm, context);
        let menu = new_menu(mtm, "Studio PDF");
        let mut controller = Self {
            target,
            menu,
            dynamic: Vec::new(),
            window_state: None,
            smart_zoom_monitor: None,
        };
        let cmd = NSEventModifierFlags::Command;
        let shift = cmd | NSEventModifierFlags::Shift;
        let option = cmd | NSEventModifierFlags::Option;
        let application = submenu(mtm, &controller.menu, "Studio PDF");
        controller.add(
            mtm,
            &application,
            "Informazioni su Studio PDF",
            "about",
            "",
            cmd,
        );
        separator(mtm, &application);
        controller.add(mtm, &application, "Impostazioni…", "settings", ",", cmd);
        controller.add(
            mtm,
            &application,
            "Verifica aggiornamenti…",
            "updates",
            "",
            cmd,
        );
        controller.add(
            mtm,
            &application,
            "Accesso agli aggiornamenti…",
            "updateaccess",
            "",
            cmd,
        );
        separator(mtm, &application);
        let services = submenu(mtm, &application, "Servizi");
        app.setServicesMenu(Some(&services));
        separator(mtm, &application);
        Self::standard(
            mtm,
            &application,
            "Nascondi Studio PDF",
            sel!(hide:),
            "h",
            cmd,
        );
        Self::standard(
            mtm,
            &application,
            "Nascondi altre",
            sel!(hideOtherApplications:),
            "h",
            option,
        );
        Self::standard(
            mtm,
            &application,
            "Mostra tutte",
            sel!(unhideAllApplications:),
            "",
            cmd,
        );
        separator(mtm, &application);
        // Queue quit through the existing dirty-document confirmation, never terminate: directly.
        controller.add(mtm, &application, "Esci da Studio PDF", "quit", "q", cmd);

        let file = submenu(mtm, &controller.menu, "File");
        controller.add(mtm, &file, "Nuovo", "new", "n", cmd);
        controller.add(mtm, &file, "Apri…", "open", "o", cmd);
        separator(mtm, &file);
        controller.add(mtm, &file, "Chiudi documento", "close", "w", cmd);
        controller.add(mtm, &file, "Salva", "save", "s", cmd);
        controller.add(mtm, &file, "Salva con nome…", "saveas", "s", shift);
        controller.add(mtm, &file, "Salva una copia…", "savecopy", "s", option);
        separator(mtm, &file);
        controller.add(mtm, &file, "Stampa…", "print", "p", cmd);
        crate::sharing::placeholder(&file, mtm);
        controller.add(mtm, &file, "Versioni precedenti…", "versions", "", cmd);
        separator(mtm, &file);
        crate::continuity::append_menu_item(&file, mtm);
        file.setDelegate(Some(ProtocolObject::from_ref(&*controller.target)));

        let edit = submenu(mtm, &controller.menu, "Modifica");
        controller.add(mtm, &edit, "Annulla", "undo", "z", cmd);
        controller.add(mtm, &edit, "Ripeti", "redo", "z", shift);
        separator(mtm, &edit);
        controller.add(mtm, &edit, "Taglia", "cut", "x", cmd);
        controller.add(mtm, &edit, "Copia", "copy", "c", cmd);
        controller.add(mtm, &edit, "Incolla", "paste", "v", cmd);
        controller.add(mtm, &edit, "Seleziona tutto", "selectall", "a", cmd);
        controller.add(mtm, &edit, "Elimina", "delete", "", cmd);
        separator(mtm, &edit);
        controller.add(mtm, &edit, "Carattere…", "character", "d", cmd);
        separator(mtm, &edit);
        controller.add(mtm, &edit, "Trova…", "search", "f", cmd);

        let view = submenu(mtm, &controller.menu, "Vista");
        controller.add(mtm, &view, "Ingrandisci", "zoom-in", "+", cmd);
        controller.add(mtm, &view, "Riduci", "zoom-out", "-", cmd);
        controller.add(mtm, &view, "Dimensioni reali", "actual", "0", cmd);
        controller.add(mtm, &view, "Adatta pagina", "fit", "9", cmd);
        controller.add(mtm, &view, "Adatta larghezza", "width", "", cmd);
        separator(mtm, &view);
        controller.add(mtm, &view, "Pagina singola", "single", "", cmd);
        controller.add(mtm, &view, "Due pagine", "spread", "", cmd);
        separator(mtm, &view);
        controller.add(mtm, &view, "Miniature", "sidebar", "1", option);
        controller.add(mtm, &view, "Proprietà", "properties", "2", option);
        controller.add(mtm, &view, "Righello", "ruler", "", cmd);
        controller.add(mtm, &view, "Griglia", "grid", "", cmd);
        separator(mtm, &view);
        controller.add(
            mtm,
            &view,
            "Schermo intero",
            "full",
            "f",
            cmd | NSEventModifierFlags::Control,
        );

        let window = submenu(mtm, &controller.menu, "Finestra");
        controller.add(
            mtm,
            &window,
            "Apri istantanea in nuova finestra",
            "reference-window",
            "n",
            shift,
        );
        separator(mtm, &window);
        Self::standard(mtm, &window, "Contrai", sel!(performMiniaturize:), "m", cmd);
        Self::standard(mtm, &window, "Ridimensiona", sel!(performZoom:), "", cmd);
        separator(mtm, &window);
        Self::standard(
            mtm,
            &window,
            "Porta tutto in primo piano",
            sel!(arrangeInFront:),
            "",
            cmd,
        );
        app.setWindowsMenu(Some(&window));

        let help = submenu(mtm, &controller.menu, "Aiuto");
        controller.add(mtm, &help, "Aiuto di Studio PDF", "help", "?", cmd);
        app.setHelpMenu(Some(&help));
        app.setMainMenu(Some(&controller.menu));
        let zoom_target = controller.target.clone();
        let zoom_handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let state = zoom_target.ivars().state.get();
            // SAFETY: AppKit supplies a live event for the duration of this local callback.
            let gesture = unsafe { event.as_ref() };
            if state.has_document
                && !state.modal
                && !state.text_input
                && crate::apple::document_window()
                    .is_some_and(|window| window.windowNumber() == gesture.windowNumber())
            {
                zoom_target.ivars().pending.borrow_mut().push(Command {
                    id: "smartzoom",
                    text_input: false,
                });
                zoom_target.ivars().context.request_repaint();
            }
            // Do not swallow or transform the native event. winit can still observe it.
            event.as_ptr()
        });
        // SAFETY: handler returns the identical live event pointer; AppKit copies the block.
        controller.smart_zoom_monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::SmartMagnify,
                &zoom_handler,
            )
        };
        controller
    }

    fn add(
        &mut self,
        mtm: MainThreadMarker,
        menu: &NSMenu,
        title: &str,
        id: &'static str,
        key: &str,
        modifiers: NSEventModifierFlags,
    ) {
        let entry = routed_item(
            mtm,
            &self.target,
            title,
            id,
            key,
            modifiers,
            Route {
                id,
                enabled: None,
                text_input: None,
            },
        );
        menu.addItem(&entry);
        self.dynamic.push((entry, id));
    }

    fn standard(
        mtm: MainThreadMarker,
        menu: &NSMenu,
        title: &str,
        selector: Sel,
        key: &str,
        modifiers: NSEventModifierFlags,
    ) {
        let entry = item(mtm, title, Some(selector), key);
        entry.setKeyEquivalentModifierMask(modifiers);
        // A nil target intentionally delegates standard macOS actions to the responder chain.
        menu.addItem(&entry);
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Some(monitor) = self.smart_zoom_monitor.take() {
            // SAFETY: this token came from addLocalMonitor, owned by this controller.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
    }
}

/// The standard About panel displays the bundle icon, name and version.
pub(super) fn about() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).orderFrontStandardAboutPanel(None);
    }
}

/// Only an explicit second button discards changes. Esc and unknown responses cancel.
pub(super) fn confirm_close(name: &str) -> Result<super::saving::Decision> {
    use super::saving::Decision;
    let mtm =
        MainThreadMarker::new().ok_or("La conferma di chiusura richiede il thread principale.")?;
    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(&format!(
        "Salvare le modifiche a «{name}»?"
    )));
    alert.setInformativeText(&NSString::from_str(
        "Se scegli Non salvare, le modifiche a questo documento andranno perse.",
    ));
    let save = alert.addButtonWithTitle(&NSString::from_str("Salva"));
    save.setKeyEquivalent(&NSString::from_str("\r"));
    let discard = alert.addButtonWithTitle(&NSString::from_str("Non salvare"));
    discard.setKeyEquivalent(&NSString::from_str(""));
    let cancel = alert.addButtonWithTitle(&NSString::from_str("Annulla"));
    cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let result = alert.runModal();
    Ok(if result == NSAlertFirstButtonReturn {
        Decision::Save
    } else if result == NSAlertSecondButtonReturn {
        Decision::Discard
    } else {
        Decision::Cancel
    })
}

/// Idempotent; call from the first update after eframe has created its NSWindow.
pub(super) fn install(context: &Context) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or("I menu macOS richiedono il thread principale.")?;
    CONTROLLER.with(|controller| {
        let mut controller = controller.borrow_mut();
        if controller.is_none() {
            *controller = Some(Controller::new(mtm, context));
        }
    });
    Ok(())
}

pub(super) fn update(state: State) {
    CONTROLLER.with(|controller| {
        if let Some(controller) = controller.borrow().as_ref() {
            if controller.target.ivars().state.replace(state) == state {
                return;
            }
            for (item, id) in &controller.dynamic {
                item.setEnabled(state.enabled(id));
                item.setState(isize::from(state.has_document && state.checked(id)));
            }
        }
    });
}

/// Updates native close-button dirty indicator and transparent titlebar, without moving content.
pub(super) fn sync_window(title: &str, dirty: bool) {
    let Some(window) = crate::apple::document_window() else {
        return;
    };
    CONTROLLER.with(|controller| {
        let mut controller = controller.borrow_mut();
        let Some(controller) = controller.as_mut() else {
            return;
        };
        let key = (window.windowNumber(), title.to_owned(), dirty);
        if controller.window_state.as_ref() == Some(&key) {
            return;
        }
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
        window.setTitle(&NSString::from_str(title));
        window.setDocumentEdited(dirty);
        controller.window_state = Some(key);
    });
}

fn text_event(id: &str) -> Option<Event> {
    let key = match id {
        "cut" => return Some(Event::Cut),
        "copy" => return Some(Event::Copy),
        "paste" => {
            // SAFETY: the exported pasteboard-type constant has process lifetime.
            let text =
                unsafe { NSPasteboard::generalPasteboard().stringForType(NSPasteboardTypeString) }?;
            return Some(Event::Paste(text.to_string()));
        }
        "selectall" => Key::A,
        "undo" | "redo" => Key::Z,
        "delete" => Key::Delete,
        _ => return None,
    };
    Some(Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: if id == "delete" {
            Modifiers::NONE
        } else {
            Modifiers {
                command: true,
                mac_cmd: true,
                shift: id == "redo",
                ..Modifiers::NONE
            }
        },
    })
}

/// Text commands are consumed here; the remaining ids are document/window actions.
/// Call before shortcuts and before drawing text editors.
pub(super) fn drain(context: &Context) -> Vec<Command> {
    let pending = CONTROLLER.with(|controller| {
        controller
            .borrow()
            .as_ref()
            .map(|controller| std::mem::take(&mut *controller.target.ivars().pending.borrow_mut()))
            .unwrap_or_default()
    });
    let mut document = Vec::new();
    for command in pending {
        if command.text_input && is_text_command(command.id) {
            if let Some(event) = text_event(command.id) {
                context.input_mut(|input| {
                    if !input.events.contains(&event) {
                        input.events.push(event);
                    }
                });
            }
        } else {
            document.push(command);
        }
    }
    document
}

fn populate(
    mtm: MainThreadMarker,
    target: &Target,
    menu: &NSMenu,
    entries: &[MenuEntry<'_>],
    text_input: bool,
) {
    for entry in entries {
        match entry {
            MenuEntry::Separator => separator(mtm, menu),
            MenuEntry::Submenu { title, items } => {
                let child = submenu(mtm, menu, title);
                populate(mtm, target, &child, items, text_input);
            }
            MenuEntry::Item { id: "share", .. } => crate::sharing::append(menu, mtm),
            MenuEntry::Item {
                title,
                id,
                enabled,
                checked,
            } => {
                let item = routed_item(
                    mtm,
                    target,
                    title,
                    id,
                    "",
                    NSEventModifierFlags::empty(),
                    Route {
                        id,
                        enabled: Some(*enabled),
                        text_input: Some(text_input),
                    },
                );
                item.setState(isize::from(*checked));
                menu.addItem(&item);
            }
        }
    }
}

/// Real NSMenu at the current pointer. NSEvent.mouseLocation uses Cocoa screen points,
/// so it remains correct on Retina screens and monitors with different backing scales.
/// This synchronously tracks the menu, but only queues actions for the next egui frame.
pub(super) fn popup_at_cursor(entries: &[MenuEntry<'_>]) -> bool {
    popup(entries, false, false)
}

/// Editing and File menus may opt in to AppKit's Continuity augmentation.
pub(super) fn popup_at_cursor_with_continuity(entries: &[MenuEntry<'_>]) -> bool {
    popup(entries, false, true)
}

/// Text editing menus retain their scope even if focus is temporarily moved by AppKit.
pub(super) fn popup_text_at_cursor(entries: &[MenuEntry<'_>]) -> bool {
    popup(entries, true, true)
}

fn popup(entries: &[MenuEntry<'_>], text_input: bool, continuity: bool) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let pair = CONTROLLER.with(|controller| {
        controller.borrow().as_ref().map(|controller| {
            (
                controller.target.clone(),
                controller.target.ivars().routes.borrow().len(),
            )
        })
    });
    let Some((target, original_len)) = pair else {
        return false;
    };
    let menu = new_menu(mtm, "");
    populate(mtm, &target, &menu, entries, text_input);
    let point = NSEvent::mouseLocation();
    let selected = if continuity && crate::continuity::contextual_popup(&menu) {
        // The class context API lets AppKit insert its own Continuity actions.
        true
    } else {
        menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(point.x, point.y), None)
    };
    // Menu has stopped tracking and cannot dispatch after returning. Drop it before
    // discarding temporary routing entries so all targets remain valid during dealloc.
    drop(menu);
    target.ivars().routes.borrow_mut().truncate(original_len);
    target.ivars().context.request_repaint();
    selected
}

/// Runtime smoke check for main-thread diagnostic runs; it does not simulate a real click.
pub(super) fn diagnostic_report() -> Result<String> {
    CONTROLLER.with(|controller| {
        let controller = controller.borrow();
        let controller = controller.as_ref().ok_or("Menu non installato.")?;
        let mtm = MainThreadMarker::new().ok_or("Thread non principale.")?;
        let active = NSApplication::sharedApplication(mtm)
            .mainMenu()
            .ok_or("Menu di sistema assente.")?;
        if !std::ptr::eq(&*active, &*controller.menu) {
            return Err("Il menu di sistema non è quello di Studio PDF.".into());
        }
        let titles: Vec<_> = controller
            .menu
            .itemArray()
            .iter()
            .map(|item| item.title().to_string())
            .collect();
        if titles
            != [
                "Studio PDF",
                "File",
                "Modifica",
                "Vista",
                "Finestra",
                "Aiuto",
            ]
        {
            return Err("Struttura del menu inattesa.".into());
        }
        for (item, id) in &controller.dynamic {
            if item.tag() <= 0 || controller.target.route(item).map(|r| r.id) != Some(*id) {
                return Err("Instradamento del menu non valido.".into());
            }
        }
        Ok(format!(
            "{} menu, {} azioni native instradate, SmartZoom {}",
            titles.len(),
            controller.dynamic.len(),
            if controller.smart_zoom_monitor.is_some() {
                "registrato"
            } else {
                "non disponibile"
            }
        ))
    })
}

/// Verifies actual AppKit menu instances, key equivalents, validation and action
/// routing without automating a click. Intended only for --prova-menu diagnostics.
pub(super) fn probe(context: &Context) -> Result<String> {
    install(context)?;
    let report = diagnostic_report()?;
    CONTROLLER.with(|controller| -> Result<()> {
        let controller = controller.borrow();
        let controller = controller.as_ref().ok_or("Menu non installato.")?;
        let original = controller.target.ivars().state.get();
        let test = State {
            has_document: true,
            editable: true,
            selected: true,
            ..State::default()
        };
        controller.target.ivars().state.set(test);
        // Force AppKit's own validation path, not only our Rust availability predicate.
        for top in controller.menu.itemArray() {
            if let Some(menu) = top.submenu() {
                menu.update();
            }
        }
        let copy = controller
            .dynamic
            .iter()
            .find(|(_, id)| *id == "copy")
            .ok_or("Copia assente.")?;
        if !copy.0.isEnabled()
            || copy.0.keyEquivalent().to_string() != "c"
            || copy.0.keyEquivalentModifierMask() != NSEventModifierFlags::Command
        {
            controller.target.ivars().state.set(original);
            return Err("Scorciatoia Copia non valida.".into());
        }
        let pending_count = controller.target.ivars().pending.borrow().len();
        // SAFETY: target owns this selector and copy is a live NSMenuItem.
        let _: () = unsafe { msg_send![&*controller.target, studioCommand: &*copy.0] };
        let queued = controller.target.ivars().pending.borrow_mut().pop();
        controller.target.ivars().state.set(original);
        if queued
            != Some(Command {
                id: "copy",
                text_input: false,
            })
            || controller.target.ivars().pending.borrow().len() != pending_count
        {
            return Err("Azione Copia non instradata correttamente.".into());
        }
        let route_count = controller.target.ivars().routes.borrow().len();
        let context_menu = new_menu(MainThreadMarker::new().ok_or("Thread non principale.")?, "");
        let mtm = MainThreadMarker::new().ok_or("Thread non principale.")?;
        let arrange = [
            MenuEntry::item("Porta avanti", "front", true),
            MenuEntry::item("Porta indietro", "back", false),
        ];
        let entries = [
            MenuEntry::item("Copia", "copy", true),
            MenuEntry::Separator,
            MenuEntry::Submenu {
                title: "Ordina oggetti",
                items: &arrange,
            },
        ];
        populate(mtm, &controller.target, &context_menu, &entries, false);
        let items = context_menu.itemArray();
        let valid = items.count() == 3
            && items
                .objectAtIndex(2)
                .submenu()
                .is_some_and(|child| child.numberOfItems() == 2);
        // A prior text field must not redirect an object context action to that field.
        controller.target.ivars().state.set(State {
            text_input: true,
            ..test
        });
        let copy_item = items.objectAtIndex(0);
        // SAFETY: this live item has the target's known studioCommand: action.
        let _: () = unsafe { msg_send![&*controller.target, studioCommand: &*copy_item] };
        let object_scope_valid = controller.target.ivars().pending.borrow_mut().pop()
            == Some(Command {
                id: "copy",
                text_input: false,
            });
        // Conversely, a text context explicitly retains text scope when AppKit moves focus.
        controller.target.ivars().state.set(test);
        let text_menu = new_menu(mtm, "");
        populate(
            mtm,
            &controller.target,
            &text_menu,
            &[MenuEntry::item("Copia", "copy", true)],
            true,
        );
        let text_copy = text_menu.itemArray().objectAtIndex(0);
        // SAFETY: this live item has the target's known studioCommand: action.
        let _: () = unsafe { msg_send![&*controller.target, studioCommand: &*text_copy] };
        let text_scope_valid = controller.target.ivars().pending.borrow_mut().pop()
            == Some(Command {
                id: "copy",
                text_input: true,
            });
        controller.target.ivars().state.set(original);
        drop(context_menu);
        drop(text_menu);
        controller
            .target
            .ivars()
            .routes
            .borrow_mut()
            .truncate(route_count);
        if !valid || !object_scope_valid || !text_scope_valid {
            return Err("Sottomenu o ambito del menu contestuale non valido.".into());
        }
        if controller.smart_zoom_monitor.is_none() {
            return Err("Monitor SmartZoom non registrato.".into());
        }
        // Verify the real delegate wiring and Objective-C dispatch. Only the
        // unresolved AppKit placeholder may change; device titles stay intact.
        let file = controller
            .menu
            .itemAtIndex(1)
            .and_then(|item| item.submenu())
            .ok_or("Menu File assente.")?;
        let delegate = file.delegate().ok_or("Delegate del menu File assente.")?;
        if !std::ptr::eq(
            Retained::as_ptr(&delegate).cast::<()>(),
            Retained::as_ptr(&controller.target).cast::<()>(),
        ) {
            return Err("Delegate del menu File non corretto.".into());
        }
        let camera_menu = new_menu(mtm, "Prova Continuity");
        crate::continuity::append_menu_item(&camera_menu, mtm);
        let camera = camera_menu
            .itemAtIndex(0)
            .ok_or("Voce Continuity assente.")?;
        let camera_child = new_menu(mtm, "Dispositivi");
        camera.setSubmenu(Some(&camera_child));
        camera.setTitle(&NSString::from_str("<<Import From Device - unlocalized>>"));
        let camera_action_before = camera.action();
        let camera_target_before = camera.target();
        // SAFETY: this live target implements the documented NSMenuDelegate selector.
        let _: () = unsafe { msg_send![&*controller.target, menuWillOpen: &*camera_menu] };
        if camera.title().to_string() != "Inserisci da iPhone o iPad"
            // SAFETY: exported constant has process lifetime.
            || camera.identifier().as_deref() != Some(unsafe { NSMenuItemImportFromDeviceIdentifier })
            || camera
                .submenu()
                .is_none_or(|menu| !std::ptr::eq(&*menu, &*camera_child))
            || camera.action() != camera_action_before
            || camera.target().as_deref().map(|target| target as *const AnyObject)
                != camera_target_before.as_deref().map(|target| target as *const AnyObject)
        {
            return Err(format!("Normalizzazione della voce Continuity non corretta: titolo={}, id={}, sottomenu={}, azione={}, target={}",
                camera.title().to_string() == "Inserisci da iPhone o iPad",
                camera.identifier().as_deref() == Some(unsafe { NSMenuItemImportFromDeviceIdentifier }),
                camera.submenu().is_some_and(|menu| std::ptr::eq(&*menu, &*camera_child)),
                camera.action() == camera_action_before,
                camera.target().as_deref().map(|target| target as *const AnyObject) == camera_target_before.as_deref().map(|target| target as *const AnyObject),
            ).into());
        }
        camera.setTitle(&NSString::from_str("Inserisci da iPad"));
        // SAFETY: same retained target and menu as above.
        let _: () = unsafe { msg_send![&*controller.target, menuWillOpen: &*camera_menu] };
        if camera.title().to_string() != "Inserisci da iPad" {
            return Err("Il titolo Continuity già localizzato è stato sostituito.".into());
        }
        for top in controller.menu.itemArray() {
            if let Some(menu) = top.submenu() {
                menu.update();
            }
        }
        Ok(())
    })?;
    Ok(format!("{report}; scorciatoie, disponibilità e coda azioni verificate; menu contestuale e ambiti testo/oggetti verificati; etichetta Continuity localizzata al primo menuWillOpen (nessun clic simulato)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disponibilita_menu_rispetta_documento_e_campi_testo() {
        let state = State::default();
        assert!(state.enabled("open"));
        assert!(!state.enabled("save"));
        assert!(!state.enabled("cut"));
        assert!(!state.enabled("paste"));
        for id in ["new", "help", "settings", "updates", "updateaccess"] {
            assert!(state.enabled(id));
        }
        let closed = State {
            selected: true,
            editable: true,
            can_undo: true,
            clipboard: true,
            ..state
        };
        for id in ["search", "single", "copy", "paste", "undo", "character"] {
            assert!(!closed.enabled(id));
        }
        let text = State {
            text_input: true,
            modal: true,
            ..state
        };
        for id in ["cut", "copy", "paste", "undo", "redo", "selectall"] {
            assert!(text.enabled(id));
        }
        assert!(!text.enabled("open"));
        assert!(!text.enabled("save"));
        let doc = State {
            has_document: true,
            selected: true,
            ..state
        };
        assert!(doc.enabled("copy"));
        assert!(!doc.enabled("cut"));
        assert!(!doc.enabled("undo"));
        assert!(State {
            editable: true,
            can_undo: true,
            ..doc
        }
        .enabled("undo"));
        assert!(State {
            editable: true,
            clipboard: true,
            ..doc
        }
        .enabled("paste"));
    }

    #[test]
    fn comandi_testo_conservano_scorciatoie_mac() {
        let Some(Event::Key { key, modifiers, .. }) = text_event("redo") else {
            panic!("Ripeti non è un evento di tastiera")
        };
        assert_eq!(key, Key::Z);
        assert!(modifiers.command && modifiers.mac_cmd && modifiers.shift);
        assert_eq!(text_event("copy"), Some(Event::Copy));
        assert_eq!(text_event("cut"), Some(Event::Cut));
        assert!(text_event("save").is_none());
    }
}
