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

fn recognize_lines(input: &image::DynamicImage, english: bool) -> Result<Vec<OcrLine>> {
    let mut buffer = Cursor::new(Vec::new());
    input.write_to(&mut buffer, image::ImageFormat::Png)?;
    let data = NSData::with_bytes(buffer.get_ref());
    let request = VNRecognizeTextRequest::new();
    let mut languages = [NSString::from_str("it-IT"), NSString::from_str("en-US")];
    if english {
        languages.reverse();
    }
    request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
    request.setUsesLanguageCorrection(true);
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
                let s = candidates.objectAtIndex(0).string().to_string();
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
fn worker(image: image::DynamicImage, english: bool) -> Result<Receiver<LinesResult>> {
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
                recognize_lines(&image, english).map_err(|e| e.to_string())
            });
            drop(permit);
            let _ = tx.send(lines);
        })?;
    Ok(rx)
}

pub(super) struct Job {
    input: Snapshot,
    pages: usize,
    english: bool,
    pub pdf: bool,
    rx: Option<Receiver<LinesResult>>,
    observations: Vec<Vec<OcrLine>>,
    pub output: Option<Snapshot>,
    pub message: String,
    failed: bool,
}
impl Job {
    pub fn new(engine: &Engine, input: Snapshot, english: bool, pdf: bool) -> Result<Self> {
        let pages = engine.check_ocr(&input, pdf)?;
        if pages < 1 {
            return Err("Documento senza pagine.".into());
        }
        Ok(Self {
            input,
            pages: pages as usize,
            english,
            pdf,
            rx: None,
            observations: Vec::new(),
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
        if done < self.pages {
            let image = if self.pdf {
                engine.ocr_image(&self.input, done as i32)?
            } else {
                // Keep the existing TXT path, including any visible form fields.
                image::DynamicImage::ImageRgba8(engine.render_page(
                    &self.input,
                    done as i32,
                    2050,
                )?)
            };
            self.rx = Some(worker(image, self.english)?);
            return Ok(());
        }
        let result = if self.pdf {
            let (pdf, pages) = engine.searchable_pdf(&self.input, &self.observations)?;
            if pages == 0 {
                return Err("Nessun nuovo testo riconosciuto. Le righe già selezionabili sono state escluse.".into());
            }
            self.message = format!(
                "Pagine con nuovo testo selezionabile: {pages} su {}.",
                self.pages
            );
            pdf
        } else {
            let mut out = String::new();
            for (i, page) in self.observations.iter().enumerate() {
                if i > 0 {
                    out.push('\x0c')
                }
                for line in page {
                    out.push_str(&line.text);
                    out.push('\n');
                }
            }
            if out.trim().is_empty() {
                return Err("Nessun testo riconosciuto.".into());
            }
            self.message = format!(
                "Pagine elaborate: {}. Il testo è pronto per il salvataggio.",
                self.pages
            );
            out.into_bytes().into()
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
            ui.label(&self.message);
            ui.small("Il documento originale è invariato. Chiudi il pannello per riprovare.");
        } else if self.output.is_some() {
            ui.strong(if self.pdf {
                "PDF ricercabile"
            } else {
                "Testo riconosciuto"
            });
            ui.label(&self.message);
            ui.small("Salva una nuova copia. Verifica nomi e numeri dopo il riconoscimento.");
        } else {
            let done = self.observations.len();
            ui.strong(format!(
                "Riconoscimento della pagina {} di {}",
                done + 1,
                self.pages
            ));
            ui.add(egui::ProgressBar::new(done as f32 / self.pages as f32).animate(true));
            ui.label("Il riconoscimento avviene sul Mac. Puoi annullare in qualsiasi momento.");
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

    #[test]
    #[ignore = "richiede PDFIUM_LIB e Vision su macOS"]
    fn esporta_sia_pdf_che_txt_su_worker() -> Result<()> {
        let engine = Engine::load(&crate::library()?)?;
        let image = engine.ocr_image(include_bytes!("../output/pdf/A-origine.pdf"), 0)?;
        let scan = engine.image_document(&image, [620., 480.])?;
        for pdf in [true, false] {
            let mut job = Job::new(&engine, scan.clone(), false, pdf)?;
            let start = std::time::Instant::now();
            let output = loop {
                assert!(start.elapsed() < Duration::from_secs(60));
                job.poll(&engine)?;
                if let Some(output) = job.output.take() {
                    break output;
                }
                std::thread::sleep(Duration::from_millis(20));
            };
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
        let lines = recognize_lines(&image, false)?;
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
