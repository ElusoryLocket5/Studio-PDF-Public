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
    let data = NSData::with_bytes(bytes);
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
