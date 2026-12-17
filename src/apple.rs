//! Integrazioni con il sistema sul thread principale della finestra.
use crate::{Item, Kind, Result};
use objc2::{
    runtime::{AnyClass, AnyObject},
    AnyThread, MainThreadMarker,
};
use objc2_app_kit::{NSApplication, NSPrintInfo, NSSpellChecker, NSWindow};
use objc2_foundation::{NSData, NSString};
use objc2_pdf_kit::{PDFDocument, PDFPrintScalingMode};

/// Prefer the document even when an updater, alert or panel is main/key.
/// The fallback also covers startup before the document becomes main/key.
fn choose_document_window<T>(
    main: Option<T>,
    key: Option<T>,
    visible: impl IntoIterator<Item = T>,
    is_document: impl Fn(&T) -> bool,
) -> Option<T> {
    main.filter(&is_document)
        .or_else(|| key.filter(&is_document))
        .or_else(|| visible.into_iter().find(is_document))
}

/// Only winit's actual content view identifies our document window. AppKit's
/// main/key window can belong to Sparkle, a save panel or an alert instead.
pub(super) fn document_window() -> Option<objc2::rc::Retained<NSWindow>> {
    let mtm = MainThreadMarker::new()?;
    // The class is registered by winit. CLI probes without a winit window have
    // no document to decorate; never substitute an unrelated native window.
    let document_class = AnyClass::get(c"WinitView")?;
    let app = NSApplication::sharedApplication(mtm);
    choose_document_window(
        app.mainWindow(),
        app.keyWindow(),
        app.windows().iter().filter(|window| window.isVisible()),
        |window| {
            window.contentView().is_some_and(|view| {
                let object: &AnyObject = (*view).as_ref();
                // Read class identity only. No cast, wrapper or responder change:
                // winit retains ownership of its original WinitView and NSWindow.
                std::ptr::eq(object.class(), document_class)
            })
        },
    )
}

/// PDFKit riceve la revisione corrente in memoria, comprese le modifiche non salvate.
pub fn print(bytes: &[u8]) -> Result<bool> {
    let main =
        MainThreadMarker::new().ok_or("Stampa disponibile solo dalla finestra principale.")?;
    let data = NSData::with_bytes(&studio_pdf::security::passive_pdfkit_copy(bytes)?);
    // SAFETY: NSData possiede una copia dei byte e il documento resta vivo fino
    // al termine sincrono dell'operazione. Le chiamate PDFKit sono sul main thread.
    let doc = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
        .ok_or("PDFKit non ha potuto leggere questa revisione.")?;
    // SAFETY: il documento è inizializzato e posseduto localmente.
    if !unsafe { doc.allowsPrinting() } {
        return Err("La stampa del documento non è consentita.".into());
    }
    let info = NSPrintInfo::sharedPrintInfo();
    // SAFETY: il pannello usa le impostazioni di sistema e un token del thread principale.
    let op = unsafe {
        doc.printOperationForPrintInfo_scalingMode_autoRotate(
            Some(&info),
            PDFPrintScalingMode::PageScaleDownToFit,
            true,
            main,
        )
    }
    .ok_or("Impossibile preparare la stampa.")?;
    op.setShowsPrintPanel(true);
    Ok(op.runOperation())
}

pub struct Spelling {
    pub index: usize,
    pub word: String,
    pub line: String,
    pub suggestions: Vec<(String, String)>,
}

/// Gli intervalli di NSString sono espressi in unità UTF-16, anche per accenti ed emoji.
pub fn spelling(items: &[Item]) -> Result<Vec<Spelling>> {
    let _main = MainThreadMarker::new().ok_or("Avvia la correzione dalla finestra principale.")?;
    let checker = NSSpellChecker::sharedSpellChecker();
    let mut list = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Kind::Text(line) = &item.kind else {
            continue;
        };
        let string = NSString::from_str(line);
        let utf: Vec<_> = line.encode_utf16().collect();
        let mut start = 0;
        while start < utf.len() && list.len() < 100 {
            let range = checker.checkSpellingOfString_startingAt(&string, start as isize);
            let Some(end) = range.location.checked_add(range.length) else {
                break;
            };
            if range.location < start || range.length == 0 || end > utf.len() {
                break;
            }
            let word = String::from_utf16_lossy(&utf[range.location..end]);
            let mut suggestions = vec![];
            if let Some(words) = checker
                .guessesForWordRange_inString_language_inSpellDocumentWithTag(
                    range, &string, None, 0,
                )
            {
                for k in 0..words.count().min(4) {
                    let suggestion = words.objectAtIndex(k).to_string();
                    let mut fixed = utf.clone();
                    fixed.splice(range.location..end, suggestion.encode_utf16());
                    if let Ok(value) = String::from_utf16(&fixed) {
                        suggestions.push((suggestion, value));
                    }
                }
            }
            list.push(Spelling {
                index,
                word,
                line: line.clone(),
                suggestions,
            });
            start = end;
        }
        if list.len() >= 100 {
            break;
        }
    }
    Ok(list)
}

// A reference window displays the exact current revision via PDFKit. It is
// independent of the Winit editor and never writes or stores the PDF on disk.
mod reference {
    use super::*;
    use objc2::{rc::Retained, MainThreadOnly};
    use objc2_app_kit::{NSBackingStoreType, NSWindowStyleMask as Style};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use objc2_pdf_kit::PDFView;
    use std::cell::RefCell;

    struct Reference {
        window: Retained<NSWindow>,
        view: Retained<PDFView>,
        _document: Retained<PDFDocument>,
    }
    thread_local! {
        static WINDOWS:RefCell<Vec<Reference>>=const{RefCell::new(Vec::new())};
    }

    pub(super) fn open(name: &str, bytes: &[u8], page: i32) -> Result<()> {
        let mtm = MainThreadMarker::new().ok_or("Apri la finestra dal menu Finestra.")?;
        prune();
        let count = WINDOWS.with(|list| list.borrow().len());
        if count >= 5 {
            return Err("Chiudi una finestra di consultazione per aprirne un’altra.".into());
        }
        let data = NSData::with_bytes(&studio_pdf::security::passive_pdfkit_copy(bytes)?);
        // SAFETY: all AppKit and PDFKit objects stay on the main thread.
        let doc = unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) }
            .ok_or("PDF non leggibile in una seconda finestra.")?;
        if unsafe { doc.isLocked() } {
            return Err("Questo PDF protetto non consente una seconda vista.".into());
        }
        let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(640., 670.));
        let style = Style::Titled | Style::Closable | Style::Resizable | Style::Miniaturizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // We retain each window until it is no longer visible.
        unsafe {
            window.setReleasedWhenClosed(false);
        }
        let view = unsafe { PDFView::initWithFrame(PDFView::alloc(mtm), rect) };
        unsafe {
            view.setDocument(Some(&doc));
            view.setAutoScales(true);
            if let Some(page) = doc.pageAtIndex(page.max(0) as usize) {
                view.goToPage(&page);
            }
        }
        window.setTitle(&NSString::from_str(&studio_pdf::localized!("{name}.pdf — Istantanea in sola lettura" => "{name}.pdf — Read-Only Snapshot"
        )));
        window.setContentView(Some(&view));
        window.center();
        let top = window.frame();
        let offset = 24. * count as f64;
        window.cascadeTopLeftFromPoint(NSPoint::new(
            top.origin.x + offset,
            top.origin.y + top.size.height - offset,
        ));
        window.makeKeyAndOrderFront(None);
        WINDOWS.with(|refs| {
            refs.borrow_mut().push(Reference {
                window,
                view,
                _document: doc,
            })
        });
        Ok(())
    }

    pub(crate) fn prune() {
        WINDOWS.with(|refs| {
            let removed = {
                let mut refs = refs.borrow_mut();
                let mut removed = Vec::new();
                for i in (0..refs.len()).rev() {
                    if !refs[i].window.isVisible()
                        && !refs[i].window.isMiniaturized()
                        && !refs[i].window.isKeyWindow()
                    {
                        removed.push(refs.remove(i));
                    }
                }
                removed
            };
            drop(removed);
        });
    }
    pub(crate) fn probe() -> Result<()> {
        open(
            crate::language::tr("Prova Studio PDF"),
            include_bytes!("../output/pdf/A-origine.pdf"),
            0,
        )?;
        let (w, v) = WINDOWS.with(|list| {
            let refs = list.borrow();
            let r = refs.last().unwrap();
            (r.window.clone(), r.view.clone())
        });
        // The isolated diagnostic owns this window and its synthetic document.
        let loaded = unsafe { v.document().is_some_and(|doc| doc.pageCount() > 0) };
        w.close();
        prune();
        if !loaded || !WINDOWS.with(|list| list.borrow().is_empty()) {
            return Err("Errore nella prova della finestra PDFKit.".into());
        }
        Ok(())
    }
    fn active() -> Option<(Retained<NSWindow>, Retained<PDFView>)> {
        WINDOWS.with(|list| {
            list.try_borrow()
                .ok()?
                .iter()
                .find(|r| r.window.isKeyWindow())
                .map(|r| (r.window.clone(), r.view.clone()))
        })
    }
    pub(crate) fn allowed(id: &str) -> Option<bool> {
        active()?;
        Some(matches!(
            id,
            "close"
                | "zoom-in"
                | "zoom-out"
                | "selectall"
                | "copy"
                | "quit"
                | "help"
                | "about"
                | "updates"
        ))
    }
    pub(crate) fn handle(id: &str) -> bool {
        let Some((w, v)) = active() else {
            return false;
        };
        // SAFETY: command dispatch occurs on the main thread with both objects retained.
        unsafe {
            match id {
                "close" => w.close(),
                "zoom-in" => v.zoomIn(None),
                "zoom-out" => v.zoomOut(None),
                "selectall" => v.selectAll(None),
                "copy" => v.copy(None),
                _ => return false,
            }
        }
        true
    }
}
pub(super) fn reference_window(name: &str, bytes: &[u8], page: i32) -> Result<()> {
    reference::open(name, bytes, page)
}
pub(super) use reference::{
    allowed as reference_allowed, handle as reference_command, probe as probe_reference,
    prune as prune_references,
};

#[cfg(test)]
mod tests {
    use super::choose_document_window;

    #[test]
    fn document_selection_never_uses_an_updater_panel_or_alert() {
        // Pure policy test: no fake Objective-C WinitView is registered, since
        // winit may later cast every instance of that real class to its ivars.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        struct Window {
            id: u8,
            content_class: &'static str,
        }
        let document = Window {
            id: 1,
            content_class: "WinitView",
        };
        let second_document = Window {
            id: 2,
            content_class: "WinitView",
        };
        let updater = Window {
            id: 3,
            content_class: "SPUStatusView",
        };
        let alert = Window {
            id: 4,
            content_class: "NSAlertContentView",
        };
        let save_panel = Window {
            id: 5,
            content_class: "NSView",
        };
        let wrapper = Window {
            id: 6,
            content_class: "WinitViewContainer",
        };
        let is_document = |window: &Window| window.content_class == "WinitView";

        assert_eq!(
            choose_document_window(
                Some(updater),
                Some(alert),
                [save_panel, wrapper, document],
                is_document
            ),
            Some(document),
        );
        assert_eq!(
            choose_document_window(
                Some(updater),
                Some(document),
                [save_panel, second_document],
                is_document
            ),
            Some(document),
        );
        assert_eq!(
            choose_document_window(
                Some(document),
                Some(second_document),
                [updater],
                is_document
            ),
            Some(document),
        );
        assert_eq!(
            choose_document_window(None, None, [save_panel, document], is_document),
            Some(document),
        );
        assert_eq!(
            choose_document_window(
                Some(updater),
                Some(alert),
                [save_panel, wrapper],
                is_document
            ),
            None,
        );
    }
}
