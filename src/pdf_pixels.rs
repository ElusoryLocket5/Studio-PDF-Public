//! Tutti i raster richiesti a PDFium passano da qui. Le anteprime hanno
//! un riquadro massimo, le esportazioni a DPI espliciti una misura esatta.
use super::*;
use image::{DynamicImage, RgbaImage};

pub(crate) const SIDE: i32 = 4096;
const PIXELS: usize = 16_000_000;
const LIMIT: &str = "Immagine oltre i limiti di sicurezza (4.096 pixel per lato, 16 megapixel). Riduci la risoluzione.";
const INVALID: &str = "Dimensioni o dati dell’immagine non validi.";

pub(crate) fn checked(w: i32, h: i32) -> Result<usize> {
    if !(1..=SIDE).contains(&w) || !(1..=SIDE).contains(&h) {
        return Err(LIMIT.into());
    }
    Ok((w as usize)
        .checked_mul(h as usize)
        .filter(|n| *n <= PIXELS)
        .and_then(|n| n.checked_mul(4))
        .ok_or(LIMIT)?)
}
pub(crate) fn input(w: u32, h: u32) -> Result<usize> {
    checked(w.try_into()?, h.try_into()?)
}

fn fit([w, h]: [f32; 2], width: i32, height: i32) -> Result<([i32; 2], f32)> {
    if ![w, h].into_iter().all(|v| v.is_finite() && v > 0.) || width <= 0 || height <= 0 {
        return Err(INVALID.into());
    }
    // Compute the same f32 scale on both axes as PdfRenderConfig. Using
    // independent rounded targets changes subpixel accents in rotated scans.
    let max_area = (PIXELS as f64 / (f64::from(w) * f64::from(h))).sqrt() as f32;
    let mut scale = (width.min(SIDE) as f32 / w)
        .min(height.min(SIDE) as f32 / h)
        .min(max_area);
    if !scale.is_finite() || scale <= 0. {
        return Err(INVALID.into());
    }
    for _ in 0..3 {
        let x = (w * scale).round() as i32;
        let y = (h * scale).round() as i32;
        if checked(x, y).is_ok() {
            return Ok(([x, y], scale));
        }
        if x < 1 || y < 1 {
            return Err(INVALID.into());
        }
        // Rounding can overshoot the area budget by part of one row.
        scale *= 1.0 - 1.0 / x.min(y) as f32;
    }
    Err(LIMIT.into())
}
pub(crate) fn render(
    page: &PdfPage<'_>,
    width: i32,
    height: i32,
    annotations: bool,
) -> Result<RgbaImage> {
    let ([x, y], scale) = fit([page.width().value, page.height().value], width, height)?;
    let config = PdfRenderConfig::new()
        .limit_render_image_cache_size(true)
        .scale_page_by_factor(scale)
        .render_annotations(annotations)
        .render_form_data(annotations);
    configured(page, &config, x, y)
}
pub(crate) fn transparent(page: &PdfPage<'_>) -> Result<RgbaImage> {
    transparent_at(page, 1280)
}
pub(crate) fn transparent_at(page: &PdfPage<'_>, side: i32) -> Result<RgbaImage> {
    let ([x, y], scale) = fit([page.width().value, page.height().value], side, side)?;
    let config = PdfRenderConfig::new()
        .limit_render_image_cache_size(true)
        .scale_page_by_factor(scale)
        .set_format(PdfBitmapFormat::BGRA)
        .set_clear_color(PdfColor::new(0, 0, 0, 0))
        .render_annotations(false)
        .render_form_data(false);
    configured(page, &config, x, y)
}

pub(crate) fn exact(page: &PdfPage<'_>, w: i32, h: i32, annotations: bool) -> Result<RgbaImage> {
    checked(w, h)?;
    let config = PdfRenderConfig::new()
        .limit_render_image_cache_size(true)
        .set_target_width(w)
        .set_target_height(h)
        .render_annotations(annotations)
        .render_form_data(annotations);
    configured(page, &config, w, h)
}

pub(crate) fn configured(
    page: &PdfPage<'_>,
    config: &PdfRenderConfig,
    w: i32,
    h: i32,
) -> Result<RgbaImage> {
    let bytes = checked(w, h)?;
    for (n, points) in [(w, page.width().value), (h, page.height().value)] {
        if !points.is_finite() || points <= 0. || !(n as f32 / points).is_finite() {
            return Err(INVALID.into());
        }
    }
    let bitmap = page.render_with_config(config)?;
    if (bitmap.width(), bitmap.height()) != (w, h) {
        return Err(INVALID.into());
    }
    let data = bitmap.as_rgba_bytes();
    if data.len() != bytes {
        return Err(INVALID.into());
    }
    Ok(RgbaImage::from_raw(w as u32, h as u32, data).ok_or(INVALID)?)
}

pub(crate) fn raw(image: &PdfPageImageObject<'_>) -> Result<DynamicImage> {
    let (w, h) = (image.width()?, image.height()?);
    checked(w, h)?;
    let bitmap = image.get_raw_bitmap()?;
    decoded(&bitmap, w, h)
}

/// Le immagini incorporate possono usare righe in scala di grigio
/// allineate a quattro byte. Il padding non rappresenta nuovi pixel.
pub(crate) fn decoded(bitmap: &PdfBitmap<'_>, w: i32, h: i32) -> Result<DynamicImage> {
    let bytes = checked(w, h)?;
    if (bitmap.width(), bitmap.height()) != (w, h) {
        return Err(INVALID.into());
    }
    let data = bitmap.as_rgba_bytes();
    if matches!(bitmap.format()?, PdfBitmapFormat::Gray) {
        let (width, height) = (w as usize, h as usize);
        let stride = data.len() / height;
        if !(stride == width || stride == width.next_multiple_of(4))
            || stride.checked_mul(height) != Some(data.len())
        {
            return Err(INVALID.into());
        }
        let mut packed = Vec::with_capacity(bytes / 4);
        for row in data.chunks_exact(stride) {
            packed.extend_from_slice(&row[..width]);
        }
        return Ok(DynamicImage::ImageLuma8(
            image::GrayImage::from_raw(w as u32, h as u32, packed).ok_or(INVALID)?,
        ));
    }
    if data.len() != bytes {
        return Err(INVALID.into());
    }
    Ok(DynamicImage::ImageRgba8(
        RgbaImage::from_raw(w as u32, h as u32, data).ok_or(INVALID)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limiti_e_proporzioni_del_raster() {
        assert_eq!(checked(4000, 4000).unwrap(), 64_000_000);
        assert!(checked(4096, 4096).is_err());
        assert!(checked(4097, 1).is_err());
        assert!(checked(-1, i32::MAX).is_err());
        assert_eq!(fit([10_000., 10_000.], 5000, 5000).unwrap().0, [4000, 4000]);
        for bad in [0., f32::NAN, f32::INFINITY, -1., f32::MAX] {
            assert!(fit([bad, 1.], 250, 250).is_err());
        }
        assert_eq!(fit([1684., 2384.], 3000, 4500).unwrap().0, [2893, 4096]);
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn pagina_a1_anteprima_ocr_miniature_e_dpi_esatti() -> Result<()> {
        let e = Engine::load(std::path::Path::new(
            &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
        ))?;
        let mut pdf = lopdf::Document::load_mem(&e.blank()?)?;
        let page = pdf.get_pages()[&1];
        let media = lopdf::Object::Array(vec![0.into(), 0.into(), 1684.into(), 2384.into()]);
        let d = pdf.get_dictionary_mut(page)?;
        d.set("MediaBox", media.clone());
        d.set("CropBox", media);
        let mut bytes = vec![];
        pdf.save_to(&mut bytes)?;
        let p = e.preview(&bytes, 0)?;
        assert_eq!(p.points, [1684., 2384.]);
        assert!(p.size[0] < p.size[1] && p.size[1] <= 2048);
        assert_eq!(p.rgba.len(), p.size[0] * p.size[1] * 4);
        let mut miniature = None;
        e.thumbnails(&bytes, &[0], |_, image| {
            miniature = image;
            true
        })?;
        assert_eq!(miniature.unwrap().width(), 174);
        let image = e.ocr_scan(&bytes, 0, true, false)?;
        assert_eq!([image.width(), image.height()], [2893, 4096]);
        assert_eq!(
            image.as_bytes().len(),
            input(image.width(), image.height())?
        );
        drop(image);
        assert!(e.comparison_image(&bytes, 0)?.height() <= 4096);
        assert!(e.archive_copy(&bytes, 300, |_, _| true).is_err());
        assert!(e.render_page(&bytes, 0, 4097).is_err());
        let source = image::RgbImage::from_pixel(19, 7, image::Rgb([13, 87, 244]));
        let inserted = e.add_image(
            &bytes,
            0,
            [10., 10., 60., 20.],
            &DynamicImage::ImageRgb8(source.clone()),
        )?;
        assert_eq!(e.images(&inserted, 0)?[0].to_rgb8(), source);
        let oversized = DynamicImage::new_rgba8(4097, 1);
        assert!(e
            .add_image(&bytes, 0, [10., 10., 60., 20.], &oversized)
            .is_err());
        assert!(e.image_document(&oversized, [100., 50.]).is_err());
        Ok(())
    }
}
