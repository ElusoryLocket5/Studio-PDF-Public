//! Caselle di testo modificabili su una copia raster della sola grafica.
//! In caso di dubbi sulla visibilità resta l'immagine fedele della pagina.
use super::*;

struct Caption {
    index: usize,
    bounds: [f32; 4],
    text: String,
    size: f32,
    color: PdfColor,
    family: String,
    bold: bool,
    italic: bool,
}

fn intersects([l, t, r, b]: [f32; 4], other: &[f32; 4]) -> bool {
    l < other[2] && t < other[3] && r > other[0] && b > other[1]
}

impl Caption {
    fn collect(page: &PdfPage<'_>) -> Result<Vec<Self>> {
        if page.objects().len() > 4096 || page.rotation()? != PdfPageRenderRotation::None {
            return Ok(vec![]);
        }
        let plane = super::super::searchable::Plane::new(page)?;
        let mut result = Vec::new();
        let mut front = Vec::new();
        for annotation in page.annotations().iter() {
            if let Some(bounds) = plane.project(annotation.bounds()?) {
                front.push(bounds);
            }
        }
        for index in (0..page.objects().len()).rev() {
            let item = page.objects().get(index)?;
            let rect = item.bounds()?.to_rect();
            let Some(bounds) = plane.project(rect) else {
                continue;
            };
            let overlaps = front.iter().any(|other| intersects(bounds, other));
            front.push(bounds);
            let Some(run) = item.as_text_object() else {
                continue;
            };
            if overlaps
                || run.render_mode() != PdfPageTextRenderMode::FilledUnstroked
                || !item.is_active()?
                || item.get_clip_path().is_some_and(|p| !p.is_empty())
            {
                continue;
            }
            let m = run.matrix()?;
            let [l, t, r, b] = bounds;
            let size = run.scaled_font_size().value.abs();
            // Niente testo OCR invisibile, tagliato ai margini, deformato o coperto.
            if !(1.0..=512.).contains(&size)
                || m.a() <= 0.
                || m.d() <= 0.
                || m.b().abs() > 0.001
                || m.c().abs() > 0.001
                || (m.a() / m.d() - 1.).abs() > 0.08
                || (r - l - rect.width().value).abs() > 0.1
                || (b - t - rect.height().value).abs() > 0.1
            {
                continue;
            }
            let color = item.fill_color()?;
            if color.alpha() != 255 {
                continue;
            }
            let text = run.text().trim().to_owned();
            if text.is_empty()
                || text.len() > 16384
                || text
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '\u{fffd}' | '\u{fffe}' | '\u{ffff}'))
            {
                continue;
            }
            let name = run.font().name();
            let lower = name.to_ascii_lowercase();
            result.push(Caption {
                index,
                bounds,
                text,
                size,
                color,
                family: family_name(&name),
                bold: lower.contains("bold") || lower.contains("black"),
                italic: lower.contains("italic") || lower.contains("oblique"),
            });
            if result.len() > 1024 {
                return Ok(vec![]);
            }
        }
        result.reverse();
        Ok(result)
    }

    fn shape(&self, id: usize, origin: [i64; 2], scale: f64) -> String {
        let [left, top, right, bottom] = self.bounds;
        let size = self.size as f64 * scale;
        let hundredths = (size / 127.).round().clamp(100., 400000.) as u32;
        let w = (((right - left) as f64) * scale + 0.12 * size)
            .round()
            .max(1.) as i64;
        let h = (1.25 * size).round().max(1.) as i64;
        let x = origin[0] + (left as f64 * scale).round() as i64;
        let y = origin[1] + (((top + bottom) as f64 * 0.5) * scale).round() as i64 - h / 2;
        let (r, g, b) = (self.color.red(), self.color.green(), self.color.blue());
        let (bold, italic) = (u8::from(self.bold), u8::from(self.italic));
        let content = escape(&self.text);
        let family = &self.family;
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Testo {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr wrap="none" lIns="0" tIns="0" rIns="0" bIns="0" anchor="ctr"><a:noAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr algn="l"><a:buNone/></a:pPr><a:r><a:rPr lang="it-IT" sz="{hundredths}" b="{bold}" i="{italic}"><a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:solidFill><a:latin typeface="{family}"/></a:rPr><a:t>{content}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    }
}

// Il documento PDFium è riservato a questa esportazione. La disattivazione
// riguarda soltanto la pagina in memoria, mai il documento su disco.
pub(super) fn editable(
    page: &PdfPage<'_>,
    original: &image::RgbaImage,
    origin: [i64; 2],
    width: i64,
) -> Result<Option<(image::RgbaImage, String)>> {
    let captions = Caption::collect(page)?;
    if captions.is_empty() {
        return Ok(None);
    }
    for caption in &captions {
        page.objects().get(caption.index)?.set_inactive()?;
    }
    let bitmap = page.render_with_config(
        &PdfRenderConfig::new()
            .set_target_width(1680)
            .set_maximum_height(5040)
            .render_form_data(true),
    )?;
    let Some(background) = image::RgbaImage::from_raw(
        bitmap.width() as u32,
        bitmap.height() as u32,
        bitmap.as_rgba_bytes(),
    ) else {
        return Ok(None);
    };
    if original.dimensions() != background.dimensions() {
        return Ok(None);
    }
    let sx = original.width() as f32 / page.width().value;
    let sy = original.height() as f32 / page.height().value;
    let scale = width as f64 / page.width().value as f64;
    let mut shapes = String::new();
    for (i, caption) in captions.iter().enumerate() {
        let [l, t, r, b] = caption.bounds;
        let x = (l * sx).floor() as u32..((r * sx).ceil() as u32).min(original.width());
        let mut y = (t * sy).floor() as u32..((b * sy).ceil() as u32).min(original.height());
        // Un livello nascosto o bianco su bianco deve restare fuori dal PPTX.
        if !y.any(|yy| {
            x.clone()
                .any(|xx| original.get_pixel(xx, yy) != background.get_pixel(xx, yy))
        }) {
            return Ok(None);
        }
        shapes.push_str(&caption.shape(i + 3, origin, scale));
    }
    Ok(Some((background, shapes)))
}
