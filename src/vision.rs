//! Lettura locale, disponibile solo nell'app per macOS.
use crate::{Engine, Result, Snapshot};
use eframe::egui;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest};
use std::io::{Cursor, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;
use studio_pdf::OcrLine;

mod options;
mod review;
mod scan;
pub(crate) use options::{Options, Output, PendingArea, Preferences};
use scan::{validate_area, Scan};

fn recognize_lines(
    input: &image::DynamicImage,
    prefs: Preferences,
    excel: bool,
) -> Result<Vec<OcrLine>> {
    let mut buffer = Cursor::new(Vec::new());
    input.write_to(&mut buffer, image::ImageFormat::Png)?;
    let data = NSData::with_bytes(buffer.get_ref());
    let request = VNRecognizeTextRequest::new();
    prefs.configure(&request)?;
    let handler = VNImageRequestHandler::initWithData_options(
        VNImageRequestHandler::alloc(),
        &data,
        &NSDictionary::new(),
    );
    let requests = NSArray::<VNRequest>::from_slice(&[&request]);
    handler
        .performRequests_error(&requests)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(results) = request.results() {
        for n in 0..results.count() {
            let obs = results.objectAtIndex(n);
            let candidates = obs.topCandidates(1);
            if candidates.count() > 0 {
                let candidate = candidates.objectAtIndex(0);
                let s = candidate.string().to_string();
                if excel && s.split_whitespace().nth(1).is_some() {
                    if let Some(words) = scan::words(&candidate, &s) {
                        out.extend(words);
                        continue;
                    }
                }
                // SAFETY: observations returned by VNRecognizeTextRequest inherit
                // VNDetectedObjectObservation and use the CGRect ABI.
                let rect = unsafe { obs.boundingBox() };
                let x = rect.origin.x as f32;
                let y = rect.origin.y as f32;
                out.push(OcrLine {
                    text: s,
                    bounds: [
                        x,
                        y,
                        x + rect.size.width as f32,
                        y + rect.size.height as f32,
                    ],
                });
            }
        }
    }
    Ok(out)
}

type LinesResult = std::result::Result<Vec<OcrLine>, String>;
static RECOGNIZING: AtomicBool = AtomicBool::new(false);

// Keep one page in flight. Cancelling drops the receiver, so a late reply can
// never change an open document or write a file. No password crosses threads.
fn worker(
    scan: Scan,
    prefs: Preferences,
    format: Output,
    turns: u8,
) -> Result<Receiver<LinesResult>> {
    let (tx, rx) = mpsc::channel();
    if RECOGNIZING.swap(true, Ordering::AcqRel) {
        return Err("Attendi la fine della pagina OCR appena annullata.".into());
    }
    struct Permit;
    impl Drop for Permit {
        fn drop(&mut self) {
            RECOGNIZING.store(false, Ordering::Release)
        }
    }
    let permit = Permit;
    std::thread::Builder::new()
        .name("OCR".into())
        .spawn(move || {
            let lines = objc2::rc::autoreleasepool(|_| {
                scan.recognize(prefs, format, turns)
                    .map_err(|e| e.to_string())
            });
            drop(permit);
            let _ = tx.send(lines);
        })?;
    Ok(rx)
}

pub(super) struct Job {
    input: Snapshot,
    pages: std::ops::Range<i32>,
    total: usize,
    prefs: Preferences,
    turns: u8,
    pub format: Output,
    area: Option<[f32; 4]>,
    aspects: Vec<f32>,
    sample: Vec<Vec<String>>,
    rx: Option<Receiver<LinesResult>>,
    observations: Vec<Vec<OcrLine>>,
    review: Option<review::Review>,
    pub output: Option<Snapshot>,
    pub message: String,
    failed: bool,
}
impl Job {
    pub fn new(
        engine: &Engine,
        input: Snapshot,
        options: Options,
        current: i32,
        area: Option<[f32; 4]>,
    ) -> Result<Self> {
        let total = engine.check_ocr(&input, options.output == Output::Pdf)?;
        let pages = options.pages(total, current)?;
        if options.area != area.is_some() {
            return Err("Indica l’area da riconoscere.".into());
        }
        if let Some(area) = area {
            validate_area(area)?;
        }
        Ok(Self {
            input,
            pages,
            prefs: options.prefs,
            turns: options.turns,
            format: options.output,
            area,
            aspects: Vec::new(),
            sample: Vec::new(),
            total: total as usize,
            rx: None,
            observations: Vec::new(),
            review: None,
            output: None,
            message: String::new(),
            failed: false,
        })
    }

    fn poll(&mut self, engine: &Engine) -> Result<()> {
        if let Some(rx) = &self.rx {
            let result = match rx.try_recv() {
                Ok(lines) => lines?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => return Err("Riconoscimento interrotto.".into()),
            };
            self.observations.push(result);
            self.rx = None;
        }
        let done = self.observations.len();
        if done < self.pages.len() {
            // PDF does not acquire annotations/widgets as permanent text.
            let page = self.pages.start + done as i32;
            let source = engine.ocr_scan(
                &self.input,
                page,
                self.prefs.fine(),
                self.format != Output::Pdf,
            )?;
            let scan = Scan::new(source, self.area)?;
            let aspect = scan.image.width() as f32 / scan.image.height() as f32;
            self.aspects.push(if self.turns % 2 == 1 {
                1. / aspect
            } else {
                aspect
            });
            self.rx = Some(worker(scan, self.prefs, self.format, self.turns)?);
            return Ok(());
        }
        let result = if self.format == Output::Pdf {
            let mut selected = vec![Vec::new(); self.total];
            for (page, lines) in self.pages.clone().zip(self.observations.drain(..)) {
                selected[page as usize] = lines;
            }
            let (pdf, pages) = engine.searchable_pdf_turned(&self.input, &selected, self.turns)?;
            if pages == 0 {
                return Err("Nessun nuovo testo riconosciuto. Le righe già selezionabili sono state escluse.".into());
            }
            self.message = studio_pdf::localized!("Pagine con nuovo testo selezionabile: {pages} su {}." => "Pages with new selectable text · {pages} of {}",
                self.pages.len()
            );
            pdf
        } else if self.format == Output::Excel {
            let studio_pdf::OcrWorkbook {
                file,
                count,
                sample,
            } = Engine::ocr_workbook(
                self.pages
                    .clone()
                    .zip(&self.aspects)
                    .zip(&self.observations)
                    .map(|((page, aspect), lines)| (page, *aspect, lines.as_slice())),
            )?;
            self.sample = sample;
            self.message = if count > 0 {
                studio_pdf::localized!("Tabelle riconosciute: {count}. Il foglio Testo contiene tutte le righe lette." => "Detected {count} tables. The Text sheet contains all recognized lines."
                )
            } else {
                crate::language::tr(
                    "Nessuna tabella riconoscibile. Il foglio Testo contiene le righe lette.",
                )
                .into()
            };
            file
        } else {
            let review =
                review::Review::new(self.pages.start, std::mem::take(&mut self.observations));
            let text = review.export();
            if text.is_empty() {
                return Err("Nessun testo riconosciuto.".into());
            }
            self.review = Some(review);
            text
        };
        self.output = Some(result);
        self.observations.clear();
        Ok(())
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, engine: &Engine) {
        if !self.failed && self.output.is_none() {
            if let Err(e) = self.poll(engine) {
                self.failed = true;
                self.message = e.to_string();
            }
        }
        if self.failed {
            ui.label(crate::language::tr(&self.message));
            ui.small(crate::language::tr(
                "Il documento originale è invariato. Chiudi il pannello per riprovare.",
            ));
        } else if self.output.is_some() {
            ui.strong(match self.format {
                Output::Pdf => crate::language::tr("PDF ricercabile"),
                Output::Text => "Testo riconosciuto",
                Output::Excel => crate::language::tr("Tabelle Excel"),
            });
            if !self.sample.is_empty() {
                ui.small(crate::language::tr("Anteprima della prima tabella"));
                egui::ScrollArea::horizontal()
                    .id_salt("ocr-sample")
                    .show(ui, |ui| {
                        egui::Grid::new("ocr-preview")
                            .striped(true)
                            .spacing([14., 6.])
                            .max_col_width(180.)
                            .show(ui, |ui| {
                                for row in &self.sample {
                                    for cell in row {
                                        ui.add(egui::Label::new(cell).truncate())
                                            .on_hover_text(cell);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            }
            if let Some(review) = &mut self.review {
                if review.draw(ui) {
                    self.output = Some(review.export());
                }
                if let Some(bytes) = self.output.as_deref() {
                    if bytes.is_empty() {
                        ui.label(crate::language::tr(
                            "Testo vuoto. Ripristina almeno una riga per salvare.",
                        ));
                    } else if ui
                        .button(crate::language::tr("Copia tutto il testo"))
                        .clicked()
                    {
                        ui.ctx()
                            .copy_text(String::from_utf8_lossy(bytes).into_owned());
                    }
                }
                return;
            }
            ui.label(crate::language::tr(&self.message));
            ui.small(crate::language::tr(
                "Salva una nuova copia. Verifica nomi e numeri dopo il riconoscimento.",
            ));
        } else {
            let done = self.observations.len();
            ui.strong(studio_pdf::localized!("Pagina {} · Riconoscimento {} di {}" => "Page {} · Recognizing {} of {}",
                self.pages.start as usize + done + 1,
                done + 1,
                self.pages.len()
            ));
            ui.add(
                egui::ProgressBar::new(done as f32 / self.pages.len() as f32)
                    .animate(crate::appearance::can_animate(ui.ctx())),
            );
            ui.label(crate::language::tr(
                "Il riconoscimento avviene sul Mac. Puoi annullare in qualsiasi momento.",
            ));
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
}

pub struct Speech(Child);
impl Drop for Speech {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Speech {
    pub fn start(text: String) -> Result<Self> {
        let mut child = Command::new("/usr/bin/say").stdin(Stdio::piped()).spawn()?;
        let mut input = child
            .stdin
            .take()
            .ok_or("Impossibile iniziare la lettura.")?;
        std::thread::spawn(move || {
            let _ = input.write_all(text.as_bytes());
        });
        Ok(Self(child))
    }
    pub fn finished(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(Some(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static WORKERS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn complete(engine: &Engine, mut job: Job) -> Result<Snapshot> {
        let start = std::time::Instant::now();
        loop {
            assert!(start.elapsed() < Duration::from_secs(60));
            job.poll(engine)?;
            if let Some(output) = job.output.take() {
                return Ok(output);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB e Vision su macOS"]
    fn area_sulla_seconda_pagina_senza_alterare_il_resto() -> Result<()> {
        let _guard = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let engine = Engine::load(&crate::library()?)?;
        let image = engine.ocr_image(include_bytes!("../output/pdf/A-origine.pdf"), 0)?;
        let scan = engine.image_document(&image, [620., 480.])?;
        let input = engine.import_pages(&scan, &scan, 1, false)?;
        let options = Options {
            area: true,
            scope: options::Scope::Range,
            first: 2,
            last: 2,
            ..Default::default()
        };
        let output = complete(
            &engine,
            Job::new(
                &engine,
                input.clone(),
                options,
                0,
                Some([0.025, 0.59, 0.82, 0.762]),
            )?,
        )?;
        assert_eq!(engine.page_count(&output)?, 2);
        assert!(engine.readable_text(&output, 0)?.trim().is_empty());
        let extracted = engine.readable_text(&output, 1)?;
        assert!(extracted.contains("Città di Forlì"), "{extracted:?}");
        assert!(!extracted.contains("SENTINELLA") && !extracted.contains("trasferire"));
        assert!(engine
            .text_at(&output, 1, [30., 296., 190., 333.])?
            .contains("Città"));
        for page in [0, 1] {
            assert_eq!(
                engine.render_page(&input, page, 600)?,
                engine.render_page(&output, page, 600)?
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB e Vision su macOS"]
    fn girare_solo_la_lettura_ocr_di_una_pagina_di_lato() -> Result<()> {
        let _guard = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let engine = Engine::load(&crate::library()?)?;
        let image = engine.ocr_image(include_bytes!("../output/pdf/A-origine.pdf"), 0)?;
        let input = engine.image_document(&image.rotate270(), [480., 620.])?;
        let options = Options {
            area: true,
            turns: 1,
            ..Default::default()
        };
        let output = complete(
            &engine,
            Job::new(
                &engine,
                input.clone(),
                options,
                0,
                Some([0.238, 0.025, 0.41, 0.82]),
            )?,
        )?;
        let text = engine.readable_text(&output, 0)?;
        assert!(
            text.contains("Città di Forlì") && !text.contains("SENTINELLA"),
            "{text}"
        );
        assert!(engine
            .text_at(&output, 0, [145., 30., 182., 200.])?
            .contains("Città"));
        assert_eq!(
            engine.render_page(&input, 0, 640)?,
            engine.render_page(&output, 0, 640)?
        );
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB e Vision su macOS"]
    fn tabella_scansionata_in_excel() -> Result<()> {
        use std::io::Read;
        let _guard = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let engine = Engine::load(&crate::library()?)?;
        let mut pdf = engine.blank()?;
        for (i, (a, b)) in [
            ("Città italiana", "Numero"),
            ("Verona", "12345"),
            ("Torino", "34567"),
        ]
        .into_iter()
        .enumerate()
        {
            for (x, text) in [(55., a), (290., b)] {
                pdf = engine.insert_text(
                    &pdf,
                    0,
                    [x, 650. - (i as f32) * 31.],
                    text,
                    Default::default(),
                )?;
            }
        }
        let image = engine.ocr_image(&pdf, 0)?;
        let input = engine.image_document(&image, [595., 842.])?;
        let options = Options {
            output: Output::Excel,
            ..Default::default()
        };
        let output = complete(&engine, Job::new(&engine, input, options, 0, None)?)?;
        let mut zip = zip::ZipArchive::new(Cursor::new(&output[..]))?;
        let mut all = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")?
            .read_to_string(&mut all)?;
        let mut data = String::new();
        zip.by_name("xl/worksheets/sheet2.xml")
            .unwrap_or_else(|_| panic!("Nessuna tabella: {all}"))
            .read_to_string(&mut data)?;
        assert!(
            data.contains(">Verona<") && data.contains(">34567<"),
            "{data}"
        );
        assert!(all.contains("italiana"), "{all}");
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB e Vision su macOS"]
    fn esporta_sia_pdf_che_txt_su_worker() -> Result<()> {
        let _guard = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let engine = Engine::load(&crate::library()?)?;
        let image = engine.ocr_image(include_bytes!("../output/pdf/A-origine.pdf"), 0)?;
        let scan = engine.image_document(&image, [620., 480.])?;
        for pdf in [true, false] {
            let job = Job::new(
                &engine,
                scan.clone(),
                Options {
                    output: if pdf { Output::Pdf } else { Output::Text },
                    ..Default::default()
                },
                0,
                None,
            )?;
            let output = complete(&engine, job)?;
            let text = if pdf {
                engine.readable_text(&output, 0)?
            } else {
                String::from_utf8(output.to_vec())?
            };
            assert!(text.contains("Città di Forlì"));
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB e Vision su macOS"]
    fn ocr_italiano_sulla_pagina_di_prova() -> Result<()> {
        let engine = crate::Engine::load(&crate::library()?)?;
        let bytes: crate::Snapshot =
            std::sync::Arc::from(&include_bytes!("../output/pdf/A-origine.pdf")[..]);
        let image = image::DynamicImage::ImageRgba8(engine.render_page(&bytes, 0, 2050)?);
        let lines = recognize_lines(&image, Preferences::default(), false)?;
        let text = lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let scan = engine.image_document(&image, [600., 450.])?;
        let (searchable, count) = engine.searchable_pdf(&scan, &[lines])?;
        assert_eq!(count, 1);
        assert!(engine
            .readable_text(&searchable, 0)?
            .contains("Città di Forlì"));
        for expected in ["Elementi da trasferire", "Città di Forlì", "SENTINELLA-47"] {
            assert!(
                text.contains(expected),
                "OCR: manca {expected:?} in {text:?}"
            );
        }
        Ok(())
    }
}
