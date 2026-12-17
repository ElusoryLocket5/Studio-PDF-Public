//! Main-thread C ABI to the bundled native Sparkle bridge. No credentials enter
//! Rust, the PDF history, command-line arguments, logs or preference files.
use super::Result;
use std::{
    cell::RefCell,
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::PathBuf,
};

type Command = unsafe extern "C" fn();
type PrepareQuit = unsafe extern "C" fn() -> bool;
type Sync = unsafe extern "C" fn(bool);
type Status = unsafe extern "C" fn(*mut c_char, usize) -> usize;
#[derive(Clone, Copy)]
struct Api {
    _library: *mut c_void,
    start: Command,
    prepare_to_quit: PrepareQuit,
    #[cfg_attr(test, allow(dead_code))]
    install_pending: unsafe extern "C" fn() -> bool,
    check: Command,
    available: unsafe extern "C" fn() -> bool,
    settings: Command,
    sync: Sync,
    english: Sync,
    status: Status,
    probe: unsafe extern "C" fn() -> bool,
}
thread_local! {
    static API: RefCell<Option<Api>> = const { RefCell::new(None) };
    static STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[link(name = "System")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

fn library_path() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let contents = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or("Pacchetto macOS assente.")?;
    Ok(contents.join("Frameworks/libStudioUpdater.dylib"))
}

fn load() -> Result<Api> {
    objc2::MainThreadMarker::new().ok_or("Aggiornamenti disponibili dal thread principale.")?;
    API.with(|slot| -> Result<Api> {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            let path = library_path()?;
            let path = CString::new(path.as_os_str().as_encoded_bytes())?;
            // SAFETY: only the fixed, bundled library is loaded. It is included
            // in the application's verified signature and retained for process
            // lifetime; callbacks and symbols remain valid after this call.
            let library = unsafe { dlopen(path.as_ptr(), 2) };
            if library.is_null() {
                return Err("Componente aggiornamenti assente nel pacchetto macOS.".into());
            }
            let symbol = |name: &'static CStr| -> Result<*mut c_void> {
                // SAFETY: the retained handle came from dlopen above.
                let address = unsafe { dlsym(library, name.as_ptr()) };
                if address.is_null() {
                    Err("Componente aggiornamenti incompatibile.".into())
                } else {
                    Ok(address)
                }
            };
            // SAFETY: these names and C signatures are exported by the bundled
            // StudioUpdater.swift, compiled and architecture-checked together.
            let api = unsafe {
                Api {
                    start: std::mem::transmute::<*mut c_void, Command>(symbol(
                        c"studio_updater_start",
                    )?),
                    prepare_to_quit: std::mem::transmute::<*mut c_void, PrepareQuit>(symbol(
                        c"studio_updater_prepare_to_quit",
                    )?),
                    install_pending: std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn() -> bool,
                    >(symbol(
                        c"studio_updater_install_pending",
                    )?),
                    _library: library,
                    check: std::mem::transmute::<*mut c_void, Command>(symbol(
                        c"studio_updater_check",
                    )?),
                    available: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> bool>(
                        symbol(c"studio_updater_available")?,
                    ),
                    settings: std::mem::transmute::<*mut c_void, Command>(symbol(
                        c"studio_updater_settings",
                    )?),
                    english: std::mem::transmute::<*mut c_void, Sync>(symbol(
                        c"studio_updater_english",
                    )?),
                    sync: std::mem::transmute::<*mut c_void, Sync>(symbol(c"studio_updater_sync")?),
                    status: std::mem::transmute::<*mut c_void, Status>(symbol(
                        c"studio_updater_status",
                    )?),
                    probe: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> bool>(
                        symbol(c"studio_updater_policy_probe")?,
                    ),
                }
            };
            *slot = Some(api);
            return Ok(api);
        }
        Ok(slot.expect("API initialized"))
    })
}

fn call<T>(f: impl FnOnce(&Api) -> T) -> Result<T> {
    let api = load()?;
    // SAFETY: the retained bridge shares the same main thread as the UI.
    unsafe { (api.english)(crate::language::english()) };
    // Drop the RefCell borrow before calling AppKit: a native modal dialog runs
    // a nested main loop, which may call sync/status again from an egui frame.
    if !STARTED.with(|started| started.replace(true)) {
        // SAFETY: load() checks the main thread and retains the native ABI.
        unsafe { (api.start)() };
    }
    Ok(f(&api))
}

pub(super) fn initialize() -> Result<()> {
    call(|_| ())
}
pub(super) fn check() -> Result<()> {
    // SAFETY: call() initializes/retains the ABI and enforces the main thread.
    call(|api| unsafe { (api.check)() })
}
/// Only read the last signed check's result. Drawing the header must never
/// start Sparkle, run a network check or depend on localized status text.
pub(super) fn available() -> bool {
    if !STARTED.with(|started| started.get()) {
        return false;
    }
    let api = API.with(|slot| *slot.borrow());
    // SAFETY: STARTED and API are local to the initializing main thread.
    api.is_some_and(|api| unsafe { (api.available)() })
}

pub(super) fn settings() -> Result<()> {
    // SAFETY: call() initializes/retains the ABI and enforces the main thread.
    call(|api| unsafe { (api.settings)() })
}
/// Pass true only when the session is durably recoverable and no modal workflow
/// is open. An accepted installation waits for this gate.
pub(super) fn sync(ready_for_relaunch: bool) -> Result<()> {
    // SAFETY: call() initializes/retains the ABI and enforces the main thread.
    call(|api| unsafe { (api.sync)(ready_for_relaunch) })
}
pub(super) fn status() -> Result<String> {
    call(|api| {
        let mut buffer = vec![0 as c_char; 4096];
        // SAFETY: the writable buffer has the advertised capacity; the bridge
        // always NUL-terminates and never writes beyond capacity.
        unsafe { (api.status)(buffer.as_mut_ptr(), buffer.len()) };
        // SAFETY: initialized and terminated by the above C ABI contract.
        unsafe { CStr::from_ptr(buffer.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    })
}

/// Reports an explicitly requested installation, immediate or scheduled on Quit.
/// Querying never loads the bridge, starts Sparkle or touches the Keychain.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn install_pending() -> Result<bool> {
    objc2::MainThreadMarker::new().ok_or("Aggiornamenti disponibili dal thread principale.")?;
    if !STARTED.with(|started| started.get()) {
        return Ok(false);
    }
    let api = API.with(|slot| *slot.borrow());
    // SAFETY: the retained bridge was initialized on this main thread.
    Ok(api.is_some_and(|api| unsafe { (api.install_pending)() }))
}
pub(super) fn probe() -> Result<String> {
    // SAFETY: the retained native probe uses only synthetic URLs/headers and an
    // isolated relaunch gate. It never requests GitHub, credentials or updates.
    let api = load()?;
    if unsafe { (api.probe)() } {
        Ok(crate::language::tr("Aggiornamenti: repository limitato al canale pubblico, feed/archivi firmati e blocco riavvio verificati").into())
    } else {
        Err("Controllo sicurezza aggiornamenti non riuscito.".into())
    }
}

/// Called only after the actual quit was approved (including explicit discard).
/// A normal quit without an initialized updater neither loads nor starts it.
pub(super) fn prepare_to_quit() -> Result<()> {
    objc2::MainThreadMarker::new().ok_or("Uscita richiesta dal thread principale.")?;
    let api = API.with(|slot| *slot.borrow());
    if STARTED.with(|started| started.get()) {
        if let Some(api) = api {
            // SAFETY: the retained ABI was initialized on the main thread.
            if !unsafe { (api.prepare_to_quit)() } {
                return Err("Completa o annulla l’accesso agli aggiornamenti prima di chiudere. I documenti restano aperti.".into());
            }
        }
    }
    Ok(())
}
