//! Il filtro riguarda soltanto la vista. Le correzioni rimangono in memoria
//! e confluiscono nel TXT completo, mai nel PDF da cui è partita la lettura.
use super::{egui, OcrLine, Snapshot};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Numbers,
    Edited,
}

struct Line {
    original: String,
    text: String,
}

impl Line {
    fn accepts(&self, query: &str, filter: Filter) -> bool {
        let matches = match filter {
            Filter::All => true,
            Filter::Numbers => self
                .original
                .chars()
                .chain(self.text.chars())
                .any(char::is_numeric),
            Filter::Edited => self.original != self.text,
        };
        matches
            && (query.is_empty()
                || self.original.to_lowercase().contains(query)
                || self.text.to_lowercase().contains(query))
    }

    fn normalize(&mut self) {
        // Un incolla da un altro documento non può introdurre nuove pagine.
        self.text = self
            .text
            .chars()
            .map(|ch| {
                if ch.is_control() && ch != '\t' {
                    ' '
                } else {
                    ch
                }
            })
            .collect();
    }
}

pub(super) struct Review {
    id: u64,
    first: i32,
    page: usize,
    pages: Vec<Vec<Line>>,
    filter: Filter,
    query: String,
    visible: Vec<Vec<usize>>,
    count: usize,
}

impl Review {
    pub(super) fn new(first: i32, pages: Vec<Vec<OcrLine>>) -> Self {
        // Identità di sessione distinta anche a parità di documento, per non
        // recuperare il cursore o la cronologia di un riconoscimento chiuso.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut review = Self {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            first,
            page: 0,
            pages: pages
                .into_iter()
                .map(|rows| {
                    rows.into_iter()
                        .map(|row| Line {
                            original: row.text.clone(),
                            text: row.text,
                        })
                        .collect()
                })
                .collect(),
            filter: Filter::All,
            query: String::new(),
            visible: Vec::new(),
            count: 0,
        };
        review.refresh();
        review
    }

    fn refresh(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.visible = self
            .pages
            .iter()
            .map(|page| {
                page.iter()
                    .enumerate()
                    .filter_map(|(i, line)| line.accepts(&query, self.filter).then_some(i))
                    .collect()
            })
            .collect();
        self.count = self.visible.iter().map(Vec::len).sum();
        if self.count > 0 && self.visible[self.page].is_empty() {
            if let Some(first) = self.visible.iter().position(|indices| !indices.is_empty()) {
                self.page = first;
            }
        }
    }

    pub(super) fn export(&self) -> Snapshot {
        let mut out = String::new();
        for (page, lines) in self.pages.iter().enumerate() {
            if page != 0 {
                out.push('\x0c');
            }
            for line in lines {
                out.push_str(&line.text);
                out.push('\n');
            }
        }
        if out.trim().is_empty() {
            out.clear();
        }
        out.into_bytes().into()
    }

    pub(super) fn draw(&mut self, ui: &mut egui::Ui) -> bool {
        ui.small(crate::language::tr("Correggi le righe prima di salvare il TXT. I filtri non escludono testo dal file e il PDF resta invariato."));
        let changed = ui
            .horizontal_wrapped(|ui| {
                let mut changed = ui
                    .add(
                        egui::TextEdit::singleline(&mut self.query)
                            .id_salt(("ocr-cerca", self.id))
                            .hint_text(crate::language::tr("Cerca in tutte le pagine"))
                            .desired_width(176.),
                    )
                    .changed();
                for (filter, title) in [
                    (Filter::All, crate::language::tr("Tutte")),
                    (Filter::Numbers, crate::language::tr("Con numeri")),
                    (Filter::Edited, crate::language::tr("Modificate")),
                ] {
                    changed |= ui
                        .selectable_value(&mut self.filter, filter, title)
                        .changed();
                }
                changed
            })
            .inner;
        if changed {
            self.refresh();
        }
        if self.count == 0 {
            ui.label(crate::language::tr("Nessuna riga corrisponde ai filtri."));
            if ui
                .button(crate::language::tr("Mostra tutte le righe"))
                .clicked()
            {
                self.query.clear();
                self.filter = Filter::All;
                self.refresh();
            }
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            let prev = (0..self.page).rev().find(|&p| !self.visible[p].is_empty());
            let next = (self.page + 1..self.pages.len()).find(|&p| !self.visible[p].is_empty());
            if ui
                .add_enabled(prev.is_some(), egui::Button::new(crate::language::tr("Precedente")))
                .clicked()
            {
                self.page = prev.unwrap_or(self.page);
            }
            if ui
                .add_enabled(next.is_some(), egui::Button::new(crate::language::tr("Successiva")))
                .clicked()
            {
                self.page = next.unwrap_or(self.page);
            }
            ui.strong(studio_pdf::localized!("Pagina {}" => "Page {}", self.first as usize + self.page + 1));
            ui.small(studio_pdf::localized!("Righe mostrate: {} di {}" => "Showing {} of {} lines",
                self.visible[self.page].len(),
                self.count
            ));
        });
        let mut corrected = false;
        let page = self.page;
        let indices = &self.visible[page];
        egui::ScrollArea::vertical()
            .id_salt(("ocr-righe", self.id, page))
            .max_height(240.)
            .auto_shrink([false, true])
            .show_rows(ui, 26., indices.len(), |ui, rows| {
                for &i in &indices[rows] {
                    let line = &mut self.pages[page][i];
                    ui.horizontal(|ui| {
                        ui.set_height(26.);
                        ui.add_sized([34., 24.], egui::Label::new((i + 1).to_string()));
                        let width = (ui.available_width() - 100.).max(96.);
                        let response = ui.add(
                            egui::TextEdit::singleline(&mut line.text)
                                .id(egui::Id::new(("ocr-riga", self.id, page, i)))
                                .desired_width(width),
                        );
                        if response.changed() {
                            line.normalize();
                            corrected = true;
                        }
                        if ui
                            .add_enabled(
                                line.text != line.original,
                                egui::Button::new(crate::language::tr("Ripristina")),
                            )
                            .on_hover_text(&line.original)
                            .clicked()
                        {
                            line.text.clone_from(&line.original);
                            corrected = true;
                        }
                    });
                }
            });
        if corrected {
            self.refresh();
        }
        corrected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(text: &str) -> OcrLine {
        OcrLine {
            text: text.into(),
            bounds: [0.; 4],
        }
    }

    #[test]
    #[ignore = "richiede Vision e PDFIUM_LIB su macOS"]
    fn correzione_egui_dopo_vision_modifica_il_solo_txt() -> crate::Result<()> {
        use super::super::{recognize_lines, Preferences};
        let engine = crate::Engine::load(&crate::library()?)?;
        let source = include_bytes!("../../output/pdf/A-origine.pdf");
        let image = engine.ocr_image(source, 0)?;
        let lines = recognize_lines(&image, Preferences::default(), false)?;
        let mut r = Review::new(0, vec![lines]);
        r.query = "CITTÀ DI FORLÌ".into();
        r.refresh();
        assert_eq!(r.count, 1);
        let index = r.visible[0][0];
        let before = r.pages[0][index].original.clone();
        let original_txt = String::from_utf8(r.export().to_vec())?;
        let id = egui::Id::new(("ocr-riga", r.id, 0_usize, index));
        let ctx = egui::Context::default();
        for events in [vec![], vec![egui::Event::Text("!".into())]] {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(460., 530.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ctx.memory_mut(|m| m.request_focus(id));
                        r.draw(ui);
                    });
                },
            );
        }
        let after = &r.pages[0][index].text;
        assert_ne!(&before, after);
        assert!(after.contains('!'));
        assert_eq!(
            &*r.export(),
            original_txt.replacen(&before, after, 1).as_bytes()
        );
        assert_eq!(engine.ocr_image(source, 0)?, image);
        Ok(())
    }

    #[test]
    fn filtri_non_escludono_righe_dal_file_e_ripristina_conserva_le_pagine() {
        let mut r = Review::new(
            2,
            vec![
                vec![row("Nome"), row("Città")],
                vec![],
                vec![row("Quantità 13")],
            ],
        );
        let original = r.export();
        assert_eq!(&*original, "Nome\nCittà\n\x0c\x0cQuantità 13\n".as_bytes());
        r.filter = Filter::Numbers;
        r.query = "TITÀ".into();
        r.refresh();
        assert_eq!((r.page, r.count), (2, 1));
        r.pages[2][0].text = "Quantità 18".into();
        r.filter = Filter::Edited;
        r.refresh();
        assert_eq!((r.page, r.count), (2, 1));
        assert_eq!(
            &*r.export(),
            "Nome\nCittà\n\x0c\x0cQuantità 18\n".as_bytes()
        );
        let line = &mut r.pages[2][0];
        line.text.clone_from(&line.original);
        r.refresh();
        assert_eq!(r.count, 0);
        assert_eq!(r.export(), original);
    }

    #[test]
    fn filtro_vuoto_non_perde_testo_e_incolla_non_crea_pagine() {
        let mut r = Review::new(0, vec![vec![row("Prima")]]);
        r.query = "Seconda".into();
        r.refresh();
        assert_eq!(r.count, 0);
        assert_eq!(&*r.export(), b"Prima\n");
        let line = &mut r.pages[0][0];
        line.text = "Tre\x0cquattro\ncinque".into();
        line.normalize();
        assert_eq!(&*r.export(), b"Tre quattro cinque\n");
        r.pages[0][0].text.clear();
        assert!(r.export().is_empty());
    }
}
