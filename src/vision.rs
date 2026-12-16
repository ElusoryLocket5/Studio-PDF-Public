//! Lettura locale, disponibile solo nell'app per macOS.
use crate::Result;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest};
use std::io::{Cursor, Write};
use std::process::{Child, Command, Stdio};

pub fn recognize(input: &image::DynamicImage, english: bool) -> Result<String> {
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
    let mut out = String::new();
    if let Some(results) = request.results() {
        for n in 0..results.count() {
            let candidates = results.objectAtIndex(n).topCandidates(1);
            if candidates.count() > 0 {
                let s = candidates.objectAtIndex(0).string().to_string();
                out.push_str(&s);
                out.push('\n');
            }
        }
    }
    Ok(out)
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
    fn ocr_italiano_sulla_pagina_di_prova() -> Result<()> {
        let engine = crate::Engine::load(&crate::library()?)?;
        let bytes: crate::Snapshot =
            std::sync::Arc::from(&include_bytes!("../output/pdf/A-origine.pdf")[..]);
        let image = image::DynamicImage::ImageRgba8(engine.render_page(&bytes, 0, 2050)?);
        let text = recognize(&image, false)?;
        for expected in ["Elementi da trasferire", "Città di Forlì", "SENTINELLA-47"] {
            assert!(
                text.contains(expected),
                "OCR: manca {expected:?} in {text:?}"
            );
        }
        Ok(())
    }
}
