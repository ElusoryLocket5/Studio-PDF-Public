//! Condivisione tramite il menu standard AppKit. Nessun servizio selezionato
//! dall'app, nessun invio automatico e nessun PDF temporaneo persistente.
use super::{Snapshot, Studio};
use block2::{DynBlock, RcBlock};
use objc2::{rc::Retained, runtime::AnyObject, AnyThread, MainThreadMarker};
use objc2_app_kit::{NSMenu, NSMenuItem, NSSharingServicePicker};
use objc2_foundation::{
    NSArray, NSData, NSError, NSItemProvider, NSItemProviderRepresentationVisibility, NSProgress,
    NSString,
};
use std::{
    cell::RefCell,
    ptr::{self, NonNull},
    sync::Arc,
};

const SHARE_TAG: isize = -9301;
const PDF: &str = "com.adobe.pdf";

#[derive(Clone)]
struct Source {
    name: String,
    bytes: Snapshot,
}

fn filename(name: &str) -> String {
    let safe: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':'))
        .collect();
    let name = safe.trim().trim_matches('.');
    let stem = if name.is_empty() {
        crate::language::tr("Documento")
    } else {
        name.get(name.len().saturating_sub(4)..)
            .filter(|s| s.eq_ignore_ascii_case(".pdf"))
            .map_or(name, |_| &name[..name.len() - 4])
    };
    format!("{}.pdf", stem.chars().take(60).collect::<String>())
}

fn provider(source: Source) -> Retained<NSItemProvider> {
    let provider = NSItemProvider::new();
    provider.setSuggestedName(Some(&NSString::from_str(&filename(&source.name))));
    // Keep an immutable revision. AppKit only requests the payload when needed.
    let load = RcBlock::new(
        move |completion: NonNull<DynBlock<dyn Fn(*mut NSData, *mut NSError)>>| -> *mut NSProgress {
            let data = NSData::with_bytes(&source.bytes);
            // SAFETY: Foundation supplies the completion block for the duration
            // of this call. The retained NSData stays alive through its invocation.
            unsafe { completion.as_ref() }
                .call((Retained::as_ptr(&data).cast_mut(), ptr::null_mut()));
            ptr::null_mut()
        },
    );
    // SAFETY: the block captures only Arc<[u8]>, safe even for concurrent loads.
    unsafe {
        provider.registerDataRepresentationForTypeIdentifier_visibility_loadHandler(
            &NSString::from_str(PDF),
            NSItemProviderRepresentationVisibility::All,
            &load,
        );
    }
    provider
}

#[derive(Default)]
struct State {
    source: Option<Source>,
    pending: bool,
    picker: Option<Retained<NSSharingServicePicker>>,
    popup: Option<Retained<NSSharingServicePicker>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn current(studio: &Studio) -> Option<Source> {
    if studio.ui.empty
        || studio.ui.home
        || studio.ui.dialog.is_some()
        || studio.ui.settings_open
        || studio.ui.photo_editor.is_some()
        || studio.edit.is_some()
    {
        return None;
    }
    let doc = studio.current();
    if doc.locked || doc.pending_edit.is_some() {
        return None;
    }
    Some(Source {
        name: doc.name.clone(),
        bytes: doc.history.current().clone(),
    })
}

pub(super) fn sync(studio: &Studio) {
    if cfg!(test) || studio.ui.capture.is_some() {
        return;
    }
    let next = current(studio);
    let old_popup = STATE.with_borrow_mut(|state| {
        let changed = match (&state.source, &next) {
            (Some(a), Some(b)) => a.name != b.name || !Arc::ptr_eq(&a.bytes, &b.bytes),
            (None, None) => false,
            _ => true,
        };
        if changed {
            state.source = next;
            state.pending = true;
            return state.popup.take();
        }
        None
    });
    drop(old_popup);
}

fn item(mtm: MainThreadMarker, picker: Option<&NSSharingServicePicker>) -> Retained<NSMenuItem> {
    let item = match picker {
        Some(p) => p.standardShareMenuItem(mtm),
        None => {
            let disabled = NSMenuItem::new(mtm);
            disabled.setEnabled(false);
            disabled
        }
    };
    item.setTitle(&NSString::from_str(crate::language::tr("Condividi…")));
    item
}

fn picker(source: Source) -> Retained<NSSharingServicePicker> {
    let provider = provider(source);
    let objects = NSArray::<AnyObject>::from_slice(&[&*provider]);
    // SAFETY: NSSharingServicePicker accepts an array of NSItemProvider objects.
    unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &objects) }
}

/// The envelope opens the system chooser. It does not choose a service,
/// recipient or account, and the user may close the picker without sharing.
pub(super) fn show(studio: &Studio) -> studio_pdf::Result<()> {
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSPoint, NSRect, NSRectEdge, NSSize};
    let source =
        current(studio).ok_or("Apri un PDF e termina la modifica prima di condividerlo.")?;
    if cfg!(test) || studio.ui.capture.is_some() {
        return Ok(());
    }
    let mtm =
        MainThreadMarker::new().ok_or("Condivisione disponibile nella finestra principale.")?;
    let view = NSApplication::sharedApplication(mtm)
        .keyWindow()
        .and_then(|w| w.contentView())
        .ok_or("Finestra non disponibile.")?;
    let bounds = view.bounds();
    let (top, edge) = if view.isFlipped() {
        (4., NSRectEdge::MaxY)
    } else {
        (bounds.size.height - 44., NSRectEdge::MinY)
    };
    let anchor = NSRect::new(NSPoint::new(374., top), NSSize::new(40., 40.));
    let active = picker(source);
    active.showRelativeToRect_ofView_preferredEdge(anchor, &view, edge);
    STATE.with_borrow_mut(|s| s.popup = Some(active));
    Ok(())
}

pub(super) fn placeholder(menu: &NSMenu, mtm: MainThreadMarker) {
    let entry = item(mtm, None);
    entry.setTag(SHARE_TAG);
    menu.addItem(&entry);
}

/// Called before AppKit validates the File menu. Replace at a fixed index
/// only when the document, revision or availability has changed.
pub(super) fn prepare(menu: &NSMenu) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let index = menu.indexOfItemWithTag(SHARE_TAG);
    if index < 0 || index >= menu.numberOfItems() {
        return;
    }
    let next = STATE.with_borrow_mut(|s| std::mem::take(&mut s.pending).then(|| s.source.clone()));
    let Some(source) = next else {
        return;
    };
    let active = source.map(picker);
    let entry = item(mtm, active.as_deref());
    entry.setTag(SHARE_TAG);
    menu.removeItemAtIndex(index);
    menu.insertItem_atIndex(&entry, index);
    STATE.with_borrow_mut(|s| s.picker = active);
}

pub(super) fn append(menu: &NSMenu, mtm: MainThreadMarker) {
    let active = STATE.with_borrow(|s| s.source.clone()).map(picker);
    let entry = item(mtm, active.as_deref());
    menu.addItem(&entry);
    STATE.with_borrow_mut(|s| s.popup = active);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library, Engine};
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn private_snapshot_served_only_to_local_test_consumer() -> studio_pdf::Result<()> {
        let engine = Engine::load(&library()?)?;
        let source = engine.blank()?;
        let p = provider(Source {
            name: "Prova è.pdf".to_owned(),
            bytes: source.clone(),
        });
        let pdf = NSString::from_str(PDF);
        assert!(p.hasItemConformingToTypeIdentifier(&pdf));
        assert_eq!(p.suggestedName().unwrap().to_string(), "Prova è.pdf");
        let (send, recv) = mpsc::channel();
        let done = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
            // SAFETY: data and error are borrowed only during this callback.
            let bytes = unsafe { data.as_ref() }
                .filter(|_| error.is_null())
                .map(NSData::to_vec);
            let _ = send.send(bytes);
        });
        // SAFETY: sendable handler; no picker or service is launched.
        let _progress =
            unsafe { p.loadDataRepresentationForTypeIdentifier_completionHandler(&pdf, &done) };
        let bytes = recv
            .recv_timeout(Duration::from_secs(5))?
            .ok_or("PDF non fornito")?;
        assert_eq!(bytes.as_slice(), &*source);
        Ok(())
    }

    #[test]
    fn safe_name_and_no_share_when_blocked() -> studio_pdf::Result<()> {
        assert_eq!(filename("..//\\:."), "Documento.pdf");
        assert_eq!(filename("Fi/le:è.PDF"), "Fileè.pdf");
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        studio.ui.empty = false;
        studio.ui.home = false;
        let source = current(&studio).unwrap();
        assert!(Arc::ptr_eq(
            &source.bytes,
            studio.current().history.current()
        ));
        studio.ui.settings_open = true;
        assert!(current(&studio).is_none());
        studio.ui.settings_open = false;
        studio.docs[studio.active].locked = true;
        assert!(current(&studio).is_none());
        studio.docs[studio.active].locked = false;
        studio.ui.empty = true;
        assert!(current(&studio).is_none());
        Ok(())
    }
}
