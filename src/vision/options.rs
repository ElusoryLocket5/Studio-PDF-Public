use super::*;
use crate::{workflows::section_title, Dialog, Studio};

const LANGUAGES: [(&str, &str); 7] = [
    ("Italiano", "it-IT"),
    ("Inglese", "en-US"),
    ("Francese", "fr-FR"),
    ("Tedesco", "de-DE"),
    ("Spagnolo", "es-ES"),
    ("Portoghese", "pt-BR"),
    ("Automatico", ""),
];

#[derive(Clone, Copy, Default)]
pub(crate) struct Preferences {
    language: usize,
    raw: bool,
    contrast: bool,
    fine: bool,
}
impl Preferences {
    pub(super) fn configure(self, request: &VNRecognizeTextRequest) -> Result<()> {
        let (name, lang) = LANGUAGES[self.language];
        let name = crate::language::tr(name);
        if lang.is_empty() {
            request.setAutomaticallyDetectsLanguage(true);
        } else {
            // SAFETY: macOS 13+ provides the instance method on every request.
            let supported = unsafe { request.supportedRecognitionLanguagesAndReturnError() }
                .map_err(|e| e.to_string())?;
            let first = NSString::from_str(lang);
            if !supported.containsObject(&first) {
                return Err(studio_pdf::localized!("{name} non è disponibile con Vision su questo Mac. Scegli un’altra lingua." => "Vision doesn’t support {name} on this Mac. Choose another language."
                )
                .into());
            }
            let second = NSString::from_str(if lang == "en-US" { "it-IT" } else { "en-US" });
            if supported.containsObject(&second) {
                request.setRecognitionLanguages(&NSArray::from_retained_slice(&[first, second]));
            } else {
                request.setRecognitionLanguages(&NSArray::from_retained_slice(&[first]));
            }
        }
        request.setUsesLanguageCorrection(!self.raw);
        Ok(())
    }
    pub(super) fn contrast(self) -> bool {
        self.contrast
    }
    pub(super) fn fine(self) -> bool {
        self.fine
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Output {
    #[default]
    Pdf,
    Text,
    Excel,
}
impl Output {
    pub(crate) fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::Pdf => (crate::language::tr("Salva PDF ricercabile"), "pdf"),
            Self::Text => (crate::language::tr("Salva testo riconosciuto"), "txt"),
            Self::Excel => (crate::language::tr("Salva tabelle Excel"), "xlsx"),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Scope {
    #[default]
    All,
    Current,
    Range,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Options {
    pub prefs: Preferences,
    pub output: Output,
    pub area: bool,
    pub(super) turns: u8,
    pub(super) scope: Scope,
    pub(super) first: i32,
    pub(super) last: i32,
    pub(super) total: i32,
}
impl Options {
    pub fn new(prefs: Preferences, total: i32) -> Self {
        Self {
            prefs,
            first: 1,
            last: total,
            total,
            ..Default::default()
        }
    }

    pub(super) fn pages(self, total: i32, current: i32) -> Result<std::ops::Range<i32>> {
        match self.scope {
            Scope::All if total > 0 => Ok(0..total),
            Scope::Current if (0..total).contains(&current) => Ok(current..current + 1),
            Scope::Range if self.first >= 1 && self.last <= total && self.first <= self.last => {
                Ok(self.first - 1..self.last)
            }
            _ => Err("Scegli un intervallo valido di pagine.".into()),
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, cmd: &str) {
        section_title(ui, crate::language::tr("Lingua da riconoscere per prima"));
        crate::choices::popup(
            ui,
            "ocr-language",
            164.,
            &mut self.prefs.language,
            &LANGUAGES.map(|(name, _)| crate::language::tr(name)),
        );
        crate::preferences::check(
            ui,
            &mut self.prefs.raw,
            crate::language::tr("Disattiva la correzione linguistica per codici e numeri"),
        );
        crate::preferences::check(
            ui,
            &mut self.prefs.contrast,
            crate::language::tr("Aumenta il contrasto delle scansioni sbiadite"),
        );
        crate::preferences::check(
            ui,
            &mut self.prefs.fine,
            crate::language::tr("Alta risoluzione per caratteri piccoli (più lenta)"),
        );
        ui.small(crate::language::tr(
            "Le correzioni si applicano solo al riconoscimento. La scansione originale non cambia.",
        ));
        if cmd == "ocrsettings" {
            ui.small(crate::language::tr(
                "Le scelte valgono fino alla chiusura dell’app.",
            ));
            return;
        }
        ui.horizontal(|ui| {
            ui.label(crate::language::tr("Ruota per la lettura"));
            let choices = [
                crate::language::tr("Nessuna rotazione"),
                crate::language::tr("90° a destra"),
                "180°",
                crate::language::tr("90° a sinistra"),
            ];
            let mut turns = usize::from(self.turns);
            if crate::choices::popup(ui, "ocr-turns", 164., &mut turns, &choices).changed() {
                self.turns = turns as u8;
            }
        });
        if cmd == "ocr" {
            ui.separator();
            section_title(ui, crate::language::tr("Area da riconoscere"));
            ui.horizontal(|ui| {
                crate::preferences::radio(
                    ui,
                    &mut self.area,
                    false,
                    crate::language::tr("Pagina intera"),
                );
                if ui
                    .radio_value(
                        &mut self.area,
                        true,
                        crate::language::tr("Disegna un rettangolo"),
                    )
                    .changed()
                {
                    self.scope = Scope::Current;
                }
            });
            if self.total > 1 {
                ui.horizontal(|ui| {
                    crate::preferences::radio(
                        ui,
                        &mut self.scope,
                        Scope::All,
                        crate::language::tr("Tutte le pagine"),
                    );
                    crate::preferences::radio(
                        ui,
                        &mut self.scope,
                        Scope::Current,
                        crate::language::tr("Pagina corrente"),
                    );
                    crate::preferences::radio(
                        ui,
                        &mut self.scope,
                        Scope::Range,
                        crate::language::tr("Intervallo"),
                    );
                });
                if self.scope == Scope::Range {
                    ui.horizontal(|ui| {
                        ui.label(crate::language::tr("Da pagina"));
                        ui.add(egui::DragValue::new(&mut self.first).range(1..=self.total));
                        self.last = self.last.max(self.first);
                        ui.label(crate::language::tr("a pagina"));
                        ui.add(egui::DragValue::new(&mut self.last).range(self.first..=self.total));
                        ui.label(studio_pdf::localized!("di {}" => "of {}", self.total));
                    });
                }
            }
            if self.area {
                ui.small(crate::language::tr("Traccia l’area sulla pagina corrente. Per più pagine viene usata la stessa posizione in proporzione al foglio."));
            }
        } else if cmd == "ocrselected" {
            ui.label(crate::language::tr(
                "Verrà elaborata soltanto l’immagine selezionata.",
            ));
        }
        ui.separator();
        section_title(ui, crate::language::tr("Formato di esportazione"));
        crate::preferences::radio(
            ui,
            &mut self.output,
            Output::Pdf,
            crate::language::tr("PDF ricercabile"),
        );
        crate::preferences::radio(
            ui,
            &mut self.output,
            Output::Text,
            crate::language::tr("Solo testo (.txt)"),
        );
        crate::preferences::radio(
            ui,
            &mut self.output,
            Output::Excel,
            crate::language::tr("Tabelle Excel (.xlsx)"),
        );
        ui.small(match self.output {
            Output::Pdf=>crate::language::tr("La copia mantiene tutte le pagine. Viene aggiunto solo il testo riconosciuto che non era già selezionabile."),
            Output::Text=>crate::language::tr("Esporta il testo dell’area e delle pagine scelte in un file separato."),
            Output::Excel=>crate::language::tr("Il foglio Testo raccoglie tutte le righe. Il foglio Tabelle appare quando ci sono almeno due righe con colonne allineate.")
        });
    }
}

pub(crate) struct PendingArea {
    doc: u64,
    revision: u64,
    pub(crate) page: i32,
    options: Options,
}
impl Studio {
    pub(crate) fn begin_ocr(
        &mut self,
        source: Snapshot,
        options: Options,
        document: bool,
        area: Option<[f32; 4]>,
    ) -> Result<()> {
        let d = self.current();
        if options.area && area.is_none() {
            let count = self
                .engine
                .check_ocr(&source, options.output == Output::Pdf)?;
            options.pages(count, d.page)?;
            self.ui.pending_ocr = Some(PendingArea {
                doc: d.id,
                revision: d.revision,
                page: d.page,
                options,
            });
            self.ui.draw = "ocrarea";
            self.ui.angle = 0;
            self.ui.compare = false;
            self.selected = None;
            self.ui.dialog = None;
            self.status =
                crate::language::tr("Traccia un rettangolo sul testo da riconoscere. Esc annulla.")
                    .into();
            return Ok(());
        }
        let job = Job::new(&self.engine, source, options, d.page, area)?;
        let mut progress = Dialog::new(
            "ocrprogress",
            crate::language::tr("Riconoscimento testo"),
            "",
        );
        let stem = if document {
            d.name.as_str()
        } else {
            crate::language::tr("Immagine")
        };
        let suffix = if options.output == Output::Pdf {
            "ricercabile"
        } else {
            "OCR"
        };
        progress.text = format!("{stem} - {suffix}.{}", options.output.file().1);
        progress.extra.ocr = Some(job);
        self.ui.ocr_prefs = options.prefs;
        self.ui.dialog = Some(progress);
        self.ui.pending_ocr = None;
        self.ui.draw = "";
        self.status.clear();
        Ok(())
    }
    pub(crate) fn recognize_area(&mut self, rect: [f32; 4]) -> Result<()> {
        let d = self.current();
        let pending = self
            .ui
            .pending_ocr
            .as_ref()
            .filter(|p| {
                self.ui.draw == "ocrarea"
                    && p.doc == d.id
                    && p.revision == d.revision
                    && p.page == d.page
            })
            .ok_or("La pagina è cambiata. Seleziona di nuovo l’area OCR.")?;
        let size = self.view.as_ref().ok_or("Pagina assente.")?.points;
        let [l, b, r, t] = rect;
        let area = [l / size.x, b / size.y, r / size.x, t / size.y].map(|v| v.clamp(0., 1.));
        validate_area(area)?;
        self.begin_ocr(
            d.history.current().clone(),
            pending.options,
            true,
            Some(area),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intervallo_e_pagina_corrente() -> Result<()> {
        let mut options = Options::new(Preferences::default(), 10);
        assert_eq!(options.pages(10, 3)?, 0..10);
        options.scope = Scope::Current;
        assert_eq!(options.pages(10, 3)?, 3..4);
        options.scope = Scope::Range;
        options.first = 4;
        options.last = 6;
        assert_eq!(options.pages(10, 3)?, 3..6);
        options.last = 1;
        assert!(options.pages(10, 3).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn disegno_e_annullamento_area_in_lettura() -> Result<()> {
        use crate::Action;
        let engine = Engine::load(&crate::library()?)?;
        let mut studio = Studio::new(engine, true, None);
        let ctx = egui::Context::default();
        studio.refresh(&ctx, 0, 0)?;
        studio.modify = false;
        let source = studio.current().history.current().clone();
        for cancel in [true, false] {
            studio.action(&ctx, Action::Cmd("ocr"))?;
            let dialog = studio.ui.dialog.as_mut().unwrap();
            dialog.extra.recognition.area = true;
            dialog.extra.recognition.output = Output::Text;
            studio.action(&ctx, Action::Submit)?;
            assert_eq!(studio.ui.draw, "ocrarea");
            if cancel {
                studio.action(&ctx, Action::Clear)?;
                assert!(studio.ui.pending_ocr.is_none());
            } else {
                use egui::{vec2, Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
                ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
                let frame = |studio: &mut Studio, events| {
                    let _ = ctx.run(
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                            events,
                            ..Default::default()
                        },
                        |ctx| studio.draw(ctx),
                    );
                };
                frame(&mut studio, vec![]);
                frame(&mut studio, vec![]);
                let sheet = studio.ui.sheet_rect.unwrap();
                let a = sheet.left_top() + vec2(0.1 * sheet.width(), 0.15 * sheet.height());
                let b = sheet.left_top() + vec2(0.6 * sheet.width(), 0.42 * sheet.height());
                let button = |pos, pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                };
                frame(&mut studio, vec![Event::PointerMoved(a), button(a, true)]);
                frame(&mut studio, vec![Event::PointerMoved(a.lerp(b, 0.5))]);
                frame(&mut studio, vec![Event::PointerMoved(b)]);
                frame(&mut studio, vec![button(b, false)]);
                let dialog = studio.ui.dialog.as_ref().unwrap();
                assert_eq!(dialog.cmd, "ocrprogress");
                assert!(dialog.text.ends_with(".txt"));
                let bounds = dialog.extra.ocr.as_ref().unwrap().area.unwrap();
                for (value, expected) in bounds.into_iter().zip([0.1, 0.58, 0.6, 0.85]) {
                    assert!((value - expected).abs() < 0.005, "{bounds:?}");
                }
                assert!(studio.ui.pending_ocr.is_none());
            }
            assert!(studio.ui.draw.is_empty());
            assert!(std::sync::Arc::ptr_eq(
                &source,
                studio.current().history.current()
            ));
        }
        Ok(())
    }
}
