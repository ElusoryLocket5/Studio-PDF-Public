//! Isolamento dei tracciati su una pagina PDFium temporanea, mai salvata.
use super::*;
use image::RgbaImage;

const INVALID: &str = "Impossibile isolare questo elemento grafico.";

// Le due viste sono complementari. Per verificare la pagina dietro al
// logo nascondiamo soltanto i tracciati scelti, mai l'intero Form.
pub(super) fn hidden(page: &mut PdfPage<'_>, graphic: &Graphic) -> Result<()> {
    isolate(page, graphic, false)
}

fn isolate(page: &mut PdfPage<'_>, graphic: &Graphic, show_selection: bool) -> Result<()> {
    if !operations::inside(graphic.bounds)
        || (show_selection && page.rotation()? != PdfPageRenderRotation::None)
        || graphic.indices.is_empty()
        || graphic.indices.iter().any(|&i| i >= page.objects().len())
        || (!graphic.children.is_empty() && graphic.indices.len() != 1)
    {
        return Err(INVALID.into());
    }
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    for i in page.objects().as_range() {
        let selected = graphic.indices.contains(&i);
        if !selected && !show_selection {
            continue;
        }
        let mut object = page.objects().get(i)?;
        if selected && !object.is_active()? {
            return Err(INVALID.into());
        }
        if selected && !graphic.children.is_empty() {
            let form = object.as_x_object_form_object().ok_or(INVALID)?;
            if graphic.children.iter().any(|&j| j >= form.len()) {
                return Err(INVALID.into());
            }
            for j in form.as_range() {
                let mut child = form.get(j)?;
                let included = graphic.children.contains(&j);
                if included && !child.is_active()? {
                    return Err(INVALID.into());
                }
                if included != show_selection {
                    child.set_inactive()?;
                }
            }
        } else if selected != show_selection {
            object.set_inactive()?;
        }
    }
    Ok(())
}

pub(super) fn raster(page: &mut PdfPage<'_>, graphic: &Graphic) -> Result<RgbaImage> {
    isolate(page, graphic, true)?;

    // PDFium capovolge già l'asse verticale della pagina prima di applicare
    // la matrice. Allochiamo soltanto il rettangolo scelto, fino a 576 dpi.
    let [x, y, right, top] = graphic.bounds;
    let (w, h) = (right - x, top - y);
    if ![x, y, right, top, w, h].iter().all(|n| n.is_finite()) || w <= 0. || h <= 0. {
        return Err(INVALID.into());
    }
    let scale = (2400. / w.max(h)).min(8.);
    let width = (w * scale).round().max(1.) as i32;
    let height = (h * scale).round().max(1.) as i32;
    let sx = width as f32 / w;
    let sy = height as f32 / h;
    if ![sx, sy, -x * sx, (top - page.height().value) * sy]
        .iter()
        .all(|n| n.is_finite())
    {
        return Err(INVALID.into());
    }
    let config = PdfRenderConfig::new()
        .set_fixed_size(width, height)
        .set_format(PdfBitmapFormat::BGRA)
        .set_clear_color(PdfColor::new(0, 0, 0, 0))
        .render_annotations(false)
        .render_form_data(false)
        .transform(sx, 0., 0., sy, -x * sx, (top - page.height().value) * sy)?;
    let image = crate::pdf_pixels::configured(page, &config, width, height)?;
    if !image.pixels().any(|p| p[3] > 0) {
        return Err("L’elemento grafico non contiene pixel visibili.".into());
    }
    Ok(image)
}
