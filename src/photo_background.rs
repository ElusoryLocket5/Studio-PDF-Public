//! On-device Vision foreground matte. The UI calls this synchronous function in
//! its worker and discards results from obsolete editor generations. No source
//! image files or file IPC are created; no network transport is used.
use super::Result;
use ::image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_PIXELS: usize = 40_000_000;
static BACKGROUND_BUSY: AtomicBool = AtomicBool::new(false);

struct Permit<'a>(&'a AtomicBool);
impl<'a> Permit<'a> {
    fn acquire(busy: &'a AtomicBool) -> Result<Self> {
        busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| {
                crate::language::tr("È ancora in corso una rimozione dello sfondo. Attendi che termini, poi riprova.")
            })?;
        Ok(Self(busy))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn exclusive<T>(busy: &AtomicBool, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    let _permit = Permit::acquire(busy)?;
    operation()
}

fn pixel_count(width: u32, height: u32) -> Result<usize> {
    let count = (width as usize)
        .checked_mul(height as usize)
        .filter(|&count| count > 0 && count <= MAX_PIXELS);
    if width > 32_768 || height > 32_768 || count.is_none() {
        return Err("Immagine non valida o troppo grande (massimo 40 milioni di pixel).".into());
    }
    Ok(count.expect("validated pixel count"))
}

/// Returns one alpha byte per original pixel, in top-left row order. RGB and
/// original alpha are never modified here: Editor combines the matte with the
/// original alpha. Requires macOS 14+, otherwise returns a manual-tools hint.
pub(super) fn remove_background(image: &RgbaImage) -> Result<Vec<u8>> {
    let count = pixel_count(image.width(), image.height())?;
    // Cancel closes the editor immediately, while Vision may still be running.
    // The permit stays in that worker until the real native call returns: a new
    // editor cannot allocate another matte or start an orphaned inference.
    exclusive(&BACKGROUND_BUSY, || {
        #[cfg(target_os = "macos")]
        {
            native::remove(image, count)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = count;
            Err("Rimozione automatica dello sfondo disponibile su macOS 14 o successivo. Puoi usare gli strumenti manuali.".into())
        }
    })
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use std::{
        ffi::{c_char, c_int, c_void, CStr, CString},
        sync::OnceLock,
    };

    type Remove = unsafe extern "C" fn(
        *const u8,
        usize,
        usize,
        usize,
        *mut u8,
        usize,
        *mut c_char,
        usize,
    ) -> i32;
    #[derive(Clone, Copy)]
    struct Api {
        // Keep the successfully loaded, signed bundle library for process life.
        _library: usize,
        available: unsafe extern "C" fn() -> bool,
        remove: Remove,
        probe: unsafe extern "C" fn() -> bool,
    }
    static API: OnceLock<std::result::Result<Api, String>> = OnceLock::new();
    #[link(name = "System")]
    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    fn load() -> Result<Api> {
        let api = API.get_or_init(|| {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let contents = exe
                .parent()
                .and_then(|path| path.parent())
                .ok_or("Pacchetto macOS assente.")?;
            let path = contents.join("Frameworks/libStudioPhoto.dylib");
            let path = CString::new(path.as_os_str().as_encoded_bytes())
                .map_err(|_| "Percorso del componente foto non valido.")?;
            // SAFETY: fixed relative path inside the signed app, no user-chosen
            // library. The handle is retained while its function pointers live.
            let library = unsafe { dlopen(path.as_ptr(), 2) };
            if library.is_null() {
                return Err("Componente foto nativo assente. Puoi usare gli strumenti manuali.".into());
            }
            let symbol = |name: &'static CStr| -> std::result::Result<*mut c_void, String> {
                // SAFETY: valid dlopen handle and static NUL-terminated symbol.
                let address = unsafe { dlsym(library, name.as_ptr()) };
                if address.is_null() {
                    Err("Componente foto nativo incompatibile.".into())
                } else {
                    Ok(address)
                }
            };
            let result = (|| {
                // SAFETY: C ABI signatures are defined in PhotoBackground.swift,
                // built and architecture-checked with this same app bundle.
                unsafe {
                    let version = std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> u32>(
                        symbol(c"studio_photo_abi_version")?,
                    );
                    if version() != 1 {
                        return Err("Componente foto nativo incompatibile.".into());
                    }
                    Ok(Api {
                        _library: library as usize,
                        available: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> bool>(symbol(c"studio_photo_available")?),
                        remove: std::mem::transmute::<*mut c_void, Remove>(symbol(c"studio_photo_remove_background")?),
                        probe: std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> bool>(symbol(c"studio_photo_policy_probe")?),
                    })
                }
            })();
            if result.is_err() {
                // SAFETY: no symbol has escaped this unsuccessful load.
                unsafe { dlclose(library) };
            }
            result
        });
        api.as_ref()
            .copied()
            .map_err(|message| message.clone().into())
    }

    pub(super) fn remove(image: &RgbaImage, count: usize) -> Result<Vec<u8>> {
        let api = load()?;
        // SAFETY: retained bridge, no callbacks into UI and no mutable globals.
        if !unsafe { (api.available)() } {
            return Err("La rimozione automatica dello sfondo richiede macOS 14 o successivo. Puoi usare gli strumenti manuali.".into());
        }
        let mut output = vec![0; count];
        let mut error = [0 as c_char; 1024];
        // SAFETY: dimensions/count checked above, immutable input and independent
        // output/error buffers live for the complete synchronous native call.
        let status = unsafe {
            (api.remove)(
                image.as_ptr(),
                image.as_raw().len(),
                image.width() as usize,
                image.height() as usize,
                output.as_mut_ptr(),
                output.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if status != 0 {
            // SAFETY: initialized with zero and bridge always NUL-terminates.
            let error = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
            return Err(if error.is_empty() {
                crate::language::tr(
                    "Rimozione dello sfondo non riuscita; la foto non è stata modificata.",
                )
                .into()
            } else {
                error.into_owned().into()
            });
        }
        if !output.iter().any(|&value| value != 0) {
            return Err("Nessun soggetto riconosciuto. La foto non è stata modificata.".into());
        }
        Ok(output)
    }

    pub(super) fn probe() -> Result<()> {
        let api = load()?;
        // SAFETY: this deterministic probe uses synthetic pixel buffers only.
        if unsafe { (api.probe)() } {
            Ok(())
        } else {
            Err("Controllo maschere foto non riuscito.".into())
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn probe() -> Result<()> {
    native::probe()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_empty_overflow_and_oversize_without_model_or_dylib() {
        assert!(pixel_count(0, 10).is_err());
        assert!(pixel_count(u32::MAX, u32::MAX).is_err());
        assert!(pixel_count(10_000, 10_000).is_err());
        assert_eq!(pixel_count(432, 256).unwrap(), 110_592);
    }

    #[test]
    fn contention_rejects_before_backend_and_releases_after_worker_finishes() {
        use std::sync::{mpsc, Arc};
        let busy = Arc::new(AtomicBool::new(false));
        let worker_busy = busy.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            exclusive(&worker_busy, || {
                entered_tx.send(()).unwrap();
                finish_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
        });
        entered_rx.recv().unwrap();
        let mut backend_called = false;
        let result = exclusive(&busy, || {
            backend_called = true;
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("Attendi"));
        assert!(!backend_called);
        assert!(busy.load(Ordering::Acquire));
        finish_tx.send(()).unwrap();
        worker.join().unwrap();
        assert!(exclusive(&busy, || Ok(())).is_ok());
        assert!(!busy.load(Ordering::Acquire));
    }

    #[test]
    fn backend_error_and_panic_release_permit_for_retry() {
        let busy = AtomicBool::new(false);
        let failed = exclusive::<()>(&busy, || Err("synthetic backend error".into()));
        assert_eq!(failed.unwrap_err().to_string(), "synthetic backend error");
        assert!(!busy.load(Ordering::Acquire));
        let panicked = std::panic::catch_unwind(|| {
            let _ = exclusive::<()>(&busy, || panic!("synthetic worker panic"));
        });
        assert!(panicked.is_err());
        assert!(exclusive(&busy, || Ok(())).is_ok());
        assert!(!busy.load(Ordering::Acquire));
    }
}
