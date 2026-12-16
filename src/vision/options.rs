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
        if lang.is_empty() {
            request.setAutomaticallyDetectsLanguage(true);
        } else {
            // SAFETY: macOS 13+ provides the instance method on every request.
            let supported = unsafe { request.supportedRecognitionLanguagesAndReturnError() }
                .map_err(|e| e.to_string())?;
            let first = NSString::from_str(lang);
            if !supported.containsObject(&first) {
                return Err(format!(
                    "{name} non è disponibile con Vision su questo Mac. Scegli un’altra lingua."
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
            Self::Pdf => ("Salva PDF ricercabile", "pdf"),
            Self::Text => ("Salva testo riconosciuto", "txt"),
            Self::Excel => ("Salva tabelle Excel", "xlsx"),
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
        section_title(ui, "Lingua da riconoscere per prima");
        egui::ComboBox::from_id_salt("ocr-language")
            .selected_text(LANGUAGES[self.prefs.language].0)
            .width(164.)
            .show_ui(ui, |ui| {
                for (i, (name, _)) in LANGUAGES.iter().enumerate() {
                    ui.selectable_value(&mut self.prefs.language, i, *name);
                }
            });
        ui.checkbox(
            &mut self.prefs.raw,
            "Disattiva la correzione linguistica per codici e numeri",
        );
        ui.checkbox(
            &mut self.prefs.contrast,
            "Aumenta il contrasto delle scansioni sbiadite",
        );
        ui.checkbox(
            &mut self.prefs.fine,
            "Alta risoluzione per caratteri piccoli (più lenta)",
        );
        ui.small(
            "Le correzioni si applicano solo al riconoscimento. La scansione originale non cambia.",
        );
        if cmd == "ocrsettings" {
            ui.small("Le scelte valgono fino alla chiusura dell’app.");
            return;
        }
        ui.horizontal(|ui| {
            ui.label("Ruota per la lettura");
            let choices = [
                "Nessuna rotazione",
                "90° a destra",
                "180°",
                "90° a sinistra",
            ];
            egui::ComboBox::from_id_salt("ocr-turns")
                .selected_text(choices[self.turns as usize])
                .width(164.)
                .show_ui(ui, |ui| {
                    for (i, name) in choices.into_iter().enumerate() {
                        ui.selectable_value(&mut self.turns, i as u8, name);
                    }
                });
        });
        if cmd == "ocr" {
            ui.separator();
            section_title(ui, "Area da riconoscere");
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.area, false, "Pagina intera");
                if ui
                    .radio_value(&mut self.area, true, "Disegna un rettangolo")
                    .changed()
                {
                    self.scope = Scope::Current;
                }
            });
            if self.total > 1 {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.scope, Scope::All, "Tutte le pagine");
                    ui.radio_value(&mut self.scope, Scope::Current, "Pagina corrente");
                    ui.radio_value(&mut self.scope, Scope::Range, "Intervallo");
                });
                if self.scope == Scope::Range {
                    ui.horizontal(|ui| {
                        ui.label("Da pagina");
                        ui.add(egui::DragValue::new(&mut self.first).range(1..=self.total));
                        self.last = self.last.max(self.first);
                        ui.label("a pagina");
                        ui.add(egui::DragValue::new(&mut self.last).range(self.first..=self.total));
                        ui.label(format!("di {}", self.total));
                    });
                }
            }
            if self.area {
                ui.small("Traccia l’area sulla pagina corrente. Per più pagine viene usata la stessa posizione in proporzione al foglio.");
            }
        } else if cmd == "ocrselected" {
            ui.label("Verrà elaborata soltanto l’immagine selezionata.");
        }
        ui.separator();
        section_title(ui, "Formato di esportazione");
        ui.radio_value(&mut self.output, Output::Pdf, "PDF ricercabile");
        ui.radio_value(&mut self.output, Output::Text, "Solo testo (.txt)");
        ui.radio_value(&mut self.output, Output::Excel, "Tabelle Excel (.xlsx)");
        ui.small(match self.output {
            Output::Pdf=>"La copia mantiene tutte le pagine. Viene aggiunto solo il testo riconosciuto che non era già selezionabile.",
            Output::Text=>"Esporta il testo dell’area e delle pagine scelte in un file separato.",
            Output::Excel=>"Il foglio Testo raccoglie tutte le righe. Il foglio Tabelle appare quando ci sono almeno due righe con colonne allineate."
        });
    }
}

pub(crate) struct PendingArea {
    doc: u64,
    revision: u64,
    page: i32,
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
            self.ui.facing = false;
            self.ui.compare = false;
            self.selected = None;
            self.ui.dialog = None;
            self.status = "Traccia un rettangolo sul testo da riconoscere. Esc annulla.".into();
            return Ok(());
        }
        let job = Job::new(&self.engine, source, options, d.page, area)?;
        let mut progress = Dialog::new("ocrprogress", "Riconoscimento testo", "");
        let stem = if document {
            d.name.as_str()
        } else {
            "Immagine"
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
