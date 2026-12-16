use super::*;
use image::DynamicImage;
use objc2::rc::Retained;
use objc2_foundation::{NSError, NSRange};
use objc2_vision::{VNRecognizedText, VNRectangleObservation};

pub(super) fn validate_area(area: [f32; 4]) -> Result<()> {
    let [l, b, r, t] = area;
    if !area.into_iter().all(|v| (0.0..=1.0).contains(&v)) || l >= r || b >= t {
        return Err("Traccia un rettangolo all’interno della pagina.".into());
    }
    Ok(())
}

pub(super) struct Scan {
    pub image: DynamicImage,
    pub bounds: [f32; 4],
}
impl Scan {
    pub fn new(image: DynamicImage, area: Option<[f32; 4]>) -> Result<Self> {
        let Some(area) = area else {
            return Ok(Self {
                image,
                bounds: [0., 0., 1., 1.],
            });
        };
        validate_area(area)?;
        let [l, b, r, t] = area;
        let (w, h) = (image.width(), image.height());
        let (wf, hf) = (w as f32, h as f32);
        let x0 = (l * wf).floor() as u32;
        let y0 = h - (t * hf).ceil() as u32;
        let x1 = (r * wf).ceil() as u32;
        let y1 = h - (b * hf).floor() as u32;
        if x1 - x0 < 12 || y1 - y0 < 12 {
            return Err("Area troppo piccola. Traccia un rettangolo più grande.".into());
        }
        Ok(Self {
            image: image.crop_imm(x0, y0, x1 - x0, y1 - y0),
            // Preserve pixel-aligned coordinates. Vision uses a bottom-left origin.
            bounds: [
                x0 as f32 / wf,
                (h - y1) as f32 / hf,
                x1 as f32 / wf,
                (h - y0) as f32 / hf,
            ],
        })
    }

    pub fn recognize(self, prefs: Preferences, format: Output, turns: u8) -> Result<Vec<OcrLine>> {
        let image = if prefs.contrast() {
            normalize(self.image)
        } else {
            self.image
        };
        let image = match turns {
            1 => image.rotate90(),
            2 => image.rotate180(),
            3 => image.rotate270(),
            _ => image,
        };
        let mut lines = recognize_lines(&image, prefs, format == Output::Excel)?;
        if format == Output::Pdf {
            let mut bounds = self.bounds;
            for _ in 0..turns {
                let [l, b, r, t] = bounds;
                bounds = [b, 1. - r, t, 1. - l];
            }
            for line in &mut lines {
                line.bounds = map_bounds(bounds, line.bounds);
            }
        }
        Ok(lines)
    }
}

fn map_bounds([l, b, r, t]: [f32; 4], [x0, y0, x1, y1]: [f32; 4]) -> [f32; 4] {
    let x = |v: f32| l + (r - l) * v.clamp(0., 1.);
    let y = |v: f32| b + (t - b) * v.clamp(0., 1.);
    [x(x0), y(y0), x(x1), y(y1)]
}

// Ignore a few outliers at either end of the histogram, but never divide by
// zero or create text from uniform greys. Only the worker copy is changed.
fn normalize(image: DynamicImage) -> DynamicImage {
    let mut gray = image.into_luma8();
    let mut bins = [0_usize; 256];
    for v in gray.as_raw() {
        bins[*v as usize] += 1;
    }
    let cut = gray.len() / 1000;
    let mut sum = 0;
    let lo = bins
        .iter()
        .position(|v| {
            sum += v;
            sum > cut
        })
        .unwrap_or(0);
    sum = 0;
    let hi = bins
        .iter()
        .rposition(|v| {
            sum += v;
            sum > cut
        })
        .unwrap_or(255);
    if hi > lo + 5 {
        for v in gray.as_mut() {
            *v = (((*v as usize).clamp(lo, hi) - lo) * 255 / (hi - lo)) as u8;
        }
    }
    DynamicImage::ImageLuma8(gray)
}

// In a wide scan one Vision observation can contain several columns. Obtain
// the box of each word, falling back atomically to the original observation
// whenever a range cannot be resolved.
pub(super) fn words(text: &VNRecognizedText, string: &str) -> Option<Vec<OcrLine>> {
    let mut out = Vec::new();
    let mut offset = 0;
    let mut tail = string;
    if text.string().length() != string.encode_utf16().count() {
        return None;
    }
    for word in string.split_whitespace() {
        let prefix = tail.find(word)?;
        offset += tail[..prefix].encode_utf16().count();
        let length = word.encode_utf16().count();
        let range = NSRange::new(offset, length);
        // SAFETY: this is Vision's -boundingBoxForRange:error: (macOS 10.15+).
        // The range counts UTF-16 code units within the candidate NSString.
        // Its return is a nullable VNRectangleObservation; NSError** is optional.
        let error = std::ptr::null_mut::<*mut NSError>();
        let bounds: Option<Retained<VNRectangleObservation>> =
            unsafe { objc2::msg_send![text, boundingBoxForRange: range, error: error] };
        // SAFETY: VNRectangleObservation inherits the CGRect-valued getter.
        let rect = unsafe { bounds?.boundingBox() };
        let l = rect.origin.x as f32;
        let b = rect.origin.y as f32;
        let r = l + rect.size.width as f32;
        let t = b + rect.size.height as f32;
        if !(l < r && b < t) {
            return None;
        }
        out.push(OcrLine {
            text: word.into(),
            bounds: [l, b, r, t],
        });
        tail = &tail[prefix + word.len()..];
        offset += length;
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma};
    #[test]
    fn ritaglio_con_origine_pdf_e_rimappatura_della_parola() -> Result<()> {
        let image = GrayImage::from_fn(200, 100, |x, y| {
            Luma([if x == 20 && y == 10 { 10 } else { 200 }])
        });
        let crop = Scan::new(
            DynamicImage::ImageLuma8(image),
            Some([0.101, 0.51, 0.49, 0.899]),
        )?;
        assert_eq!(crop.image.width(), 78);
        assert_eq!(crop.image.height(), 39);
        assert_eq!(crop.image.to_luma8().get_pixel(0, 0)[0], 10);
        assert_eq!(crop.bounds, [0.1, 0.51, 0.49, 0.9]);
        let result = map_bounds(crop.bounds, [0., 0., 0.5, 0.5]);
        for (x, y) in result.iter().zip([0.1, 0.51, 0.295, 0.705]) {
            assert!((x - y).abs() < 0.00001);
        }
        assert!(Scan::new(crop.image, Some([0., 0., 0.01, 1.])).is_err());
        assert!(validate_area([f32::NAN, 0., 1., 1.]).is_err());
        Ok(())
    }
    #[test]
    fn contrasto_espanso_solo_se_la_scansione_contiene_toni_distinti() {
        let gray = GrayImage::from_fn(200, 100, |x, _| Luma([if x < 20 { 140 } else { 180 }]));
        let result = normalize(DynamicImage::ImageLuma8(gray)).to_luma8();
        assert_eq!(result.get_pixel(0, 0)[0], 0);
        assert_eq!(result.get_pixel(40, 0)[0], 255);
        let gray = GrayImage::from_pixel(100, 50, Luma([170]));
        assert_eq!(
            normalize(DynamicImage::ImageLuma8(gray.clone())).to_luma8(),
            gray
        );
    }
}
