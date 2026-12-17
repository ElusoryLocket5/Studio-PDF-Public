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

// Render only explicitly moved objects in the grey work area. Never expose
// arbitrary bleed, hidden content or annotations from an imported document.
// Changes to the temporary PDFium page are discarded without serialization.
impl Engine {
    pub fn workspace_layer(
        &self,
        bytes: &[u8],
        page: i32,
        elements: &[Element],
        bounds: [f32; 4],
        background: bool,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<RgbaImage> {
        use std::collections::{BTreeMap, BTreeSet};
        if elements.is_empty() || elements.len() > 4096 || !operations::inside(bounds) {
            return Err(INVALID.into());
        }
        if let Some(mut session) = worker::Session::start(self, bytes, stop)? {
            return session.layer(page, elements, bounds, background);
        }
        let doc = self.editable(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err(INVALID.into());
        }
        let mut p = doc.pages().get(page)?;
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let mut selected = BTreeMap::<usize, BTreeSet<usize>>::new();
        for element in elements {
            match element {
                Element::Item(i) => {
                    selected.entry(*i).or_default();
                }
                Element::Graphic { indices, children } if children.is_empty() => {
                    for &i in indices {
                        selected.entry(i).or_default();
                    }
                }
                Element::Graphic { indices, children } if indices.len() == 1 => {
                    selected.entry(indices[0]).or_default().extend(children);
                }
                _ => return Err(INVALID.into()),
            }
        }
        if selected.is_empty() || selected.keys().any(|&i| i >= p.objects().len()) {
            return Err(INVALID.into());
        }
        for i in p.objects().as_range() {
            let mut object = p.objects().get(i)?;
            if let Some(children) = selected.get(&i).filter(|c| !c.is_empty()) {
                let form = object.as_x_object_form_object().ok_or(INVALID)?;
                if children.iter().any(|&j| j >= form.len()) {
                    return Err(INVALID.into());
                }
                for j in form.as_range() {
                    if children.contains(&j) == background {
                        form.get(j)?.set_inactive()?;
                    }
                }
            } else if selected.contains_key(&i) == background {
                object.set_inactive()?;
            }
        }
        if background {
            return pdf_pixels::render(&p, 1280, 1280, true);
        }
        let [l, b, r, t] = bounds;
        let area = PdfRect::new_from_values(b, l, t, r);
        p.set_rotation(PdfPageRenderRotation::None);
        p.boundaries_mut().set_media(area)?;
        p.boundaries_mut().set_crop(area)?;
        pdf_pixels::transparent(&p)
    }
}
