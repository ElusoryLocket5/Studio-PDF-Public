//! Image placement changes PDF geometry, never the source pixel grid.
use crate::Result;
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::Cursor;

/// Physical resolution is optional in PNG/JPEG. A missing resolution uses one
/// pixel per PDF point (72 ppi); unequal X/Y metadata never stretches the pixels.
pub const DEFAULT_DPI: f32 = 72.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageInfo {
    pub pixels: [u32; 2],
    pub dpi: f32,
    pub dpi_from_file: bool,
}

impl ImageInfo {
    pub fn from_image(image: &DynamicImage) -> Self {
        Self {
            pixels: [image.width(), image.height()],
            dpi: DEFAULT_DPI,
            dpi_from_file: false,
        }
    }

    pub fn natural_points(self) -> [f32; 2] {
        self.pixels.map(|v| v as f32 * 72. / valid_dpi(self.dpi))
    }

    pub fn aspect_ratio(self) -> f32 {
        self.pixels[0] as f32 / self.pixels[1] as f32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Unit {
    #[default]
    Points,
    Pixels,
    Centimetres,
}

impl Unit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Points => "pt",
            Self::Pixels => "px",
            Self::Centimetres => "cm",
        }
    }

    pub fn to_points(self, value: f32, dpi: f32) -> f32 {
        match self {
            Self::Points => value,
            Self::Pixels => value * 72. / valid_dpi(dpi),
            Self::Centimetres => value * 72. / 2.54,
        }
    }

    pub fn from_points(self, value: f32, dpi: f32) -> f32 {
        match self {
            Self::Points => value,
            Self::Pixels => value * valid_dpi(dpi) / 72.,
            Self::Centimetres => value * 2.54 / 72.,
        }
    }
}

fn usable_dpi(dpi: f32) -> Option<f32> {
    (dpi.is_finite() && (1. ..=1_000_000.).contains(&dpi)).then_some(dpi)
}

fn valid_dpi(dpi: f32) -> f32 {
    // Effective resolutions in existing PDFs can be below one ppi, for example
    // a one-pixel background covering the page. Unit conversions must use the
    // same positive resolution displayed by the inspector, not the stricter
    // plausibility filter used for untrusted file metadata.
    if dpi.is_finite() && dpi > 0. {
        dpi
    } else {
        DEFAULT_DPI
    }
}

/// Decode at the original pixel dimensions, applying only the camera's EXIF
/// orientation (a lossless permutation). Oversized images fail rather than being
/// silently downsampled. There is no compressed-byte identity promise for PDFs.
pub fn decode(bytes: &[u8]) -> Result<(DynamicImage, ImageInfo)> {
    if bytes.len() > 64 * 1024 * 1024 {
        return Err(
            "Immagine oltre il limite di 64 MB. Nessun ridimensionamento applicato.".into(),
        );
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_000);
    limits.max_image_height = Some(16_000);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 80_000_000 {
        return Err(
            "Immagine oltre il limite di 80 megapixel. Nessun ridimensionamento applicato.".into(),
        );
    }
    let orientation = decoder.orientation()?;
    let dpi = decoder
        .exif_metadata()?
        .as_deref()
        .and_then(exif_dpi)
        .or_else(|| container_dpi(bytes));
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let mut info = ImageInfo::from_image(&image);
    if let Some(dpi) = dpi {
        info.dpi = dpi;
        info.dpi_from_file = true;
    }
    Ok((image, info))
}

/// Place with a PDF top-left anchor. Native physical size is retained when it
/// fits; larger images are proportionally fitted, with every pixel still stored.
/// The position is clamped so no edge of the image is cropped by the page.
pub fn placement_at(info: ImageInfo, page: [f32; 2], top_left: [f32; 2]) -> Option<[f32; 4]> {
    if !page.iter().all(|v| v.is_finite() && *v > 0.)
        || !top_left.iter().all(|v| v.is_finite())
        || info.pixels.contains(&0)
    {
        return None;
    }
    let [width, height] = info.natural_points();
    let scale = (page[0] / width).min(page[1] / height).min(1.);
    let [width, height] = [width * scale, height * scale];
    let left = top_left[0].clamp(0., (page[0] - width).max(0.));
    let top = top_left[1].clamp(height.min(page[1]), page[1]);
    Some([left, (top - height).max(0.), left + width, top])
}

pub fn placement_center(info: ImageInfo, page: [f32; 2]) -> Option<[f32; 4]> {
    let [l, b, r, t] = placement_at(info, page, [0., page[1]])?;
    let width = r - l;
    let height = t - b;
    let left = (page[0] - width) / 2.;
    let bottom = (page[1] - height) / 2.;
    Some([left, bottom, left + width, bottom + height])
}

/// Resize any of the eight selection handles while preserving `ratio`. Handle
/// order is top-left, top, top-right, right, bottom-right, bottom, bottom-left,
/// left. Corners keep the opposite corner fixed; edges keep the opposite edge
/// and the perpendicular centre fixed. Crossing the anchor never flips pixels.
pub fn constrained_resize(
    [l, b, r, t]: [f32; 4],
    handle: usize,
    [x, y]: [f32; 2],
    ratio: f32,
) -> Option<[f32; 4]> {
    if ![l, b, r, t, x, y, ratio].iter().all(|v| v.is_finite()) || l >= r || b >= t || ratio <= 0. {
        return None;
    }
    let cx = (l + r) / 2.;
    let cy = (b + t) / 2.;
    let result = match handle {
        0 | 2 | 4 | 6 => {
            let left = matches!(handle, 0 | 6);
            let top = matches!(handle, 0 | 2);
            let ax = if left { r } else { l };
            let ay = if top { b } else { t };
            let dx = if left { ax - x } else { x - ax };
            let dy = if top { y - ay } else { ay - y };
            if dx <= 0. || dy <= 0. {
                return None;
            }
            // Orthogonal projection of the cursor onto the aspect-ratio line.
            // f64 avoids overflow for unusually wide or tall images.
            let q = f64::from(ratio);
            let height = ((f64::from(dx) * q + f64::from(dy)) / (q * q + 1.)) as f32;
            let width = height * ratio;
            [
                if left { ax - width } else { ax },
                if top { ay } else { ay - height },
                if left { ax } else { ax + width },
                if top { ay + height } else { ay },
            ]
        }
        1 | 5 => {
            let height = if handle == 1 { y - b } else { t - y };
            let width = height * ratio;
            [
                cx - width / 2.,
                if handle == 1 { b } else { y },
                cx + width / 2.,
                if handle == 1 { y } else { t },
            ]
        }
        3 | 7 => {
            let width = if handle == 3 { x - l } else { r - x };
            let height = width / ratio;
            [
                if handle == 3 { l } else { x },
                cy - height / 2.,
                if handle == 3 { x } else { r },
                cy + height / 2.,
            ]
        }
        _ => return None,
    };
    (result.iter().all(|v| v.is_finite()) && result[2] > result[0] && result[3] > result[1])
        .then_some(result)
}

fn container_dpi(bytes: &[u8]) -> Option<f32> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut offset = 8usize;
        while let Some(header) = bytes.get(offset..offset.checked_add(8)?) {
            let len = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
            let end = offset.checked_add(12)?.checked_add(len)?;
            let body = bytes.get(offset + 8..end.checked_sub(4)?)?;
            match &header[4..8] {
                b"pHYs" if body.len() == 9 && body[8] == 1 => {
                    let x = u32::from_be_bytes(body[..4].try_into().ok()?) as f32;
                    let y = u32::from_be_bytes(body[4..8].try_into().ok()?) as f32;
                    return usable_dpi(x * 0.0254).or_else(|| usable_dpi(y * 0.0254));
                }
                b"IDAT" | b"IEND" => break,
                _ => {}
            }
            offset = end;
        }
    } else if bytes.starts_with(b"\xff\xd8") {
        let mut offset = 2usize;
        while bytes.get(offset) == Some(&0xff) {
            while bytes.get(offset) == Some(&0xff) {
                offset += 1;
            }
            let marker = *bytes.get(offset)?;
            offset += 1;
            if matches!(marker, 0xd9 | 0xda) {
                break;
            }
            if matches!(marker, 0x01 | 0xd0..=0xd8) {
                continue;
            }
            let len = u16::from_be_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?) as usize;
            let body = bytes.get(offset + 2..offset.checked_add(len)?)?;
            if marker == 0xe0 && body.starts_with(b"JFIF\0") && body.len() >= 12 {
                let factor = match body[7] {
                    1 => 1.,
                    2 => 2.54,
                    _ => return None,
                };
                let x = u16::from_be_bytes(body[8..10].try_into().ok()?) as f32;
                let y = u16::from_be_bytes(body[10..12].try_into().ok()?) as f32;
                return usable_dpi(x * factor).or_else(|| usable_dpi(y * factor));
            }
            offset = offset.checked_add(len)?;
        }
    }
    None
}

// Resolution in TIFF/EXIF IFD0: unsigned rational X/YResolution and SHORT unit.
// All offsets refer to this bounded metadata slice; malformed fields fall back
// to container metadata or the explicitly labelled default.
fn exif_dpi(bytes: &[u8]) -> Option<f32> {
    let bytes = bytes.strip_prefix(b"Exif\0\0").unwrap_or(bytes);
    let little = match bytes.get(..4)? {
        b"II\x2a\0" => true,
        b"MM\0\x2a" => false,
        _ => return None,
    };
    let short = |at: usize| -> Option<u16> {
        let v = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(v)
        } else {
            u16::from_be_bytes(v)
        })
    };
    let long = |at: usize| -> Option<u32> {
        let v = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(v)
        } else {
            u32::from_be_bytes(v)
        })
    };
    let ifd = long(4)? as usize;
    let count = short(ifd)? as usize;
    let mut x = None;
    let mut y = None;
    let mut unit = 2;
    for i in 0..count {
        let at = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        let tag = short(at)?;
        let typ = short(at + 2)?;
        let count = long(at + 4)?;
        if matches!(tag, 0x011a | 0x011b) && typ == 5 && count == 1 {
            let data = long(at + 8)? as usize;
            let n = long(data)? as f32;
            let d = long(data.checked_add(4)?)? as f32;
            if tag == 0x011a {
                x = usable_dpi(n / d);
            } else {
                y = usable_dpi(n / d);
            }
        } else if tag == 0x0128 && typ == 3 && count == 1 {
            unit = short(at + 8)?;
        }
    }
    let factor = match unit {
        2 => 1.,
        3 => 2.54,
        _ => return None,
    };
    x.or(y).and_then(|v| usable_dpi(v * factor))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 0.002, "{a} != {b}");
    }

    #[test]
    fn native_size_fit_and_units_preserve_pixel_ratio() {
        let info = ImageInfo {
            pixels: [600, 300],
            dpi: 300.,
            dpi_from_file: true,
        };
        let rect = placement_at(info, [595., 842.], [590., 5.]).unwrap();
        near(rect[2] - rect[0], 144.);
        near(rect[3] - rect[1], 72.);
        near(rect[0], 451.);
        near(rect[1], 0.);
        near(Unit::Centimetres.from_points(144., 300.), 5.08);
        near(Unit::Pixels.from_points(144., 300.), 600.);
        for unit in [Unit::Points, Unit::Pixels, Unit::Centimetres] {
            near(unit.to_points(unit.from_points(144., 300.), 300.), 144.);
        }
        let big = ImageInfo {
            pixels: [6000, 3000],
            dpi: 72.,
            dpi_from_file: false,
        };
        let fitted = placement_center(big, [595., 842.]).unwrap();
        near(fitted[2] - fitted[0], 595.);
        near(fitted[3] - fitted[1], 297.5);
        assert_eq!(big.pixels, [6000, 3000]);
    }

    #[test]
    fn pixel_units_honour_sub_one_ppi_pdf_images() {
        // A 1-pixel image stretched to 100 points has an effective 0.72 ppi.
        near(Unit::Pixels.from_points(100., 0.72), 1.);
        near(Unit::Pixels.to_points(1., 0.72), 100.);
        near(Unit::Pixels.from_points(100., f32::NAN), 100.);
        near(Unit::Pixels.to_points(100., 0.), 100.);
    }

    #[test]
    fn all_eight_handles_keep_ratio_and_opposite_anchor() {
        let rect = [20., 30., 220., 130.];
        let points = [
            [-20., 180.],
            [120., 180.],
            [280., 180.],
            [280., 80.],
            [280., 0.],
            [120., 0.],
            [-20., 0.],
            [-20., 80.],
        ];
        for (i, point) in points.into_iter().enumerate() {
            let next = constrained_resize(rect, i, point, 2.).unwrap();
            near((next[2] - next[0]) / (next[3] - next[1]), 2.);
            if matches!(i, 0..=2) {
                near(next[1], rect[1]);
            }
            if matches!(i, 2..=4) {
                near(next[0], rect[0]);
            }
            if matches!(i, 4..=6) {
                near(next[3], rect[3]);
            }
            if matches!(i, 0 | 6 | 7) {
                near(next[2], rect[2]);
            }
            if matches!(i, 1 | 5) {
                near((next[0] + next[2]) / 2., 120.);
            }
            if matches!(i, 3 | 7) {
                near((next[1] + next[3]) / 2., 80.);
            }
        }
        assert!(constrained_resize(rect, 0, [230., 140.], 2.).is_none());
        assert!(constrained_resize(rect, 3, [0., 80.], 2.).is_none());
        assert!(constrained_resize(rect, 1, [120., f32::NAN], 2.).is_none());
    }

    fn exif(little: bool, dpi: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(if little { b"II\x2a\0" } else { b"MM\0\x2a" });
        let long = |v: u32| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        let short = |v: u16| {
            if little {
                v.to_le_bytes()
            } else {
                v.to_be_bytes()
            }
        };
        b.extend(long(8));
        b.extend(short(3));
        b.extend(short(0x011a));
        b.extend(short(5));
        b.extend(long(1));
        b.extend(long(50));
        b.extend(short(0x0128));
        b.extend(short(3));
        b.extend(long(1));
        b.extend(short(2));
        b.extend(short(0));
        b.extend(short(0x0112));
        b.extend(short(3));
        b.extend(long(1));
        b.extend(short(1));
        b.extend(short(0));
        b.extend(long(0));
        b.extend(long(dpi));
        b.extend(long(1));
        b
    }

    #[test]
    fn jpeg_exif_density_and_orientation_are_read_without_resampling() {
        use image::codecs::jpeg::{JpegEncoder, PixelDensity};
        use image::ImageEncoder;
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_fn(6, 3, |x, y| {
            image::Rgb([(x * 30) as u8, (y * 60) as u8, 20])
        }));
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 100);
        encoder.set_pixel_density(PixelDensity::dpi(144));
        encoder.set_exif_metadata(exif(true, 300)).unwrap();
        encoder
            .write_image(image.as_bytes(), 6, 3, image.color().into())
            .unwrap();
        let (decoded, info) = decode(&jpeg).unwrap();
        assert_eq!(info.pixels, [6, 3]);
        near(info.dpi, 300.); // Explicit EXIF wins over the generic JFIF density.
        assert!(info.dpi_from_file);
        assert_eq!(
            decoded.to_rgb8(),
            image::load_from_memory(&jpeg).unwrap().to_rgb8()
        );
        let mut rotated_metadata = exif(true, 300);
        rotated_metadata[42] = 6;
        let mut rotated_jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut rotated_jpeg, 100);
        encoder.set_exif_metadata(rotated_metadata).unwrap();
        encoder
            .write_image(image.as_bytes(), 6, 3, image.color().into())
            .unwrap();
        let (rotated, rotated_info) = decode(&rotated_jpeg).unwrap();
        assert_eq!(rotated_info.pixels, [3, 6]);
        assert_eq!(
            rotated.to_rgb8(),
            image::load_from_memory(&rotated_jpeg)
                .unwrap()
                .rotate90()
                .to_rgb8()
        );
        near(exif_dpi(&exif(false, 240)).unwrap(), 240.);
        assert!(exif_dpi(&exif(true, 0)).is_none());
        for n in 0..exif(true, 300).len() {
            let _ = exif_dpi(&exif(true, 300)[..n]);
        }
    }

    #[test]
    fn png_dpi_defaults_and_pixels_are_preserved() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(12, 8, |x, y| {
            image::Rgba([x as u8, y as u8, 20, 200])
        }));
        let mut no_density = Cursor::new(Vec::new());
        image
            .write_to(&mut no_density, image::ImageFormat::Png)
            .unwrap();
        let mut png = no_density.get_ref().clone();
        let mut phys = Vec::new();
        phys.extend(9u32.to_be_bytes());
        phys.extend(b"pHYs");
        phys.extend(11811u32.to_be_bytes());
        phys.extend(5906u32.to_be_bytes());
        phys.push(1);
        let mut crc = !0u32;
        for &v in &phys[4..] {
            crc ^= u32::from(v);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        phys.extend((!crc).to_be_bytes());
        png.splice(33..33, phys);
        let (decoded, info) = decode(&png).unwrap();
        assert_eq!(decoded.to_rgba8(), image.to_rgba8());
        assert_eq!(info.pixels, [12, 8]);
        near(info.dpi, 299.9994);
        near(info.aspect_ratio(), 1.5); // Anisotropic metadata must not distort pixels.
        let (_, info) = decode(no_density.get_ref()).unwrap();
        near(info.dpi, 72.);
        assert!(!info.dpi_from_file);
    }
}
