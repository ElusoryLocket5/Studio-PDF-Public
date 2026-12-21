//! An optional, bounded preview for dragging a photo. The page and all
//! objects here are disposable. No raster from this path is ever serialized
//! into the document, used for verification or sent to the clipboard.
use super::*;

const SIDE: i32 = 768;
const MAX_IMAGES: usize = 32;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct DragLayers {
    pub indices: Vec<usize>,
    pub size: [usize; 2],
    #[serde(skip)]
    pub below: Vec<u8>,
    #[serde(skip)]
    pub photos: Vec<u8>,
}

impl DragLayers {
    /// Temporary display only. Both surfaces share a size and the lower
    /// layer is opaque. Never use these pixels to verify or serialize a PDF.
    pub(crate) fn composite(&self) -> Vec<u8> {
        let mut frame = self.below.clone();
        for (dst, src) in frame
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.photos.as_chunks::<4>().0)
        {
            let a = u32::from(src[3]);
            for i in 0..3 {
                dst[i] =
                    ((u32::from(src[i]) * a + u32::from(dst[i]) * (255 - a) + 127) / 255) as u8;
            }
        }
        frame
    }

    pub(crate) fn length(&self, items: &[Item]) -> Option<usize> {
        if self.indices.is_empty()
            || self.indices.len() > MAX_IMAGES
            || !self
                .indices
                .iter()
                .all(|&i| items.get(i).is_some_and(|o| matches!(o.kind, Kind::Image)))
        {
            return None;
        }
        Self::frame_size(self.size)
    }

    pub(crate) fn frame_size(size: [usize; 2]) -> Option<usize> {
        if size.iter().any(|&v| v == 0 || v > SIDE as usize) {
            return None;
        }
        Some(size[0] * size[1] * 4)
    }

    pub(crate) fn single(
        doc: &PdfDocument<'_>,
        bytes: &[u8],
        page: i32,
        index: usize,
    ) -> Result<Self> {
        if !Engine::unprotected(doc, bytes) || !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Documento protetto.".into());
        }
        Self::render(doc, page, vec![index])
    }

    /// Non-overlapping photos share one pair of surfaces. Mixing the page
    /// texture into the foreground would move captions and form fields too.
    pub(crate) fn prepare(doc: &PdfDocument<'_>, page: i32, p: &Preview) -> Option<Self> {
        if p.read_only
            || p.encrypted
            || p.items.len() > 4096
            || !doc.permissions().can_extract_text_and_graphics().ok()?
        {
            return None;
        }
        let mut candidates: Vec<usize> = p
            .items
            .iter()
            .enumerate()
            .filter(|(_, o)| matches!(o.kind, Kind::Image) && operations::inside(o.bounds))
            .map(|(i, _)| i)
            .collect();
        let area = |i: usize| {
            let [l, b, r, t] = p.items[i].bounds;
            (r - l) * (t - b)
        };
        candidates.sort_by(|&a, &b| area(b).total_cmp(&area(a)));
        let gap = p.points[0].max(p.points[1]) * 3. / SIDE as f32;
        let mut indices: Vec<usize> = Vec::new();
        for i in candidates {
            let [l, b, r, t] = p.items[i].bounds;
            if indices.iter().all(|&j| {
                let [x, y, u, v] = p.items[j].bounds;
                u + gap <= l || r + gap <= x || v + gap <= b || t + gap <= y
            }) {
                indices.push(i);
                if indices.len() == MAX_IMAGES {
                    break;
                }
            }
        }
        if indices.is_empty() {
            return None;
        }
        Self::render(doc, page, indices).ok()
    }

    pub(crate) fn render(doc: &PdfDocument<'_>, page: i32, indices: Vec<usize>) -> Result<Self> {
        let mut p = doc.pages().get(page)?;
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        // A session can serve another request for this page. Restore every
        // object we toggled even if PDFium fails to render one of the layers.
        let mut hidden = Vec::new();
        let pixels = (|| -> Result<_> {
            for &i in &indices {
                let mut o = p.objects().get(i)?;
                if !o.is_active()? || (o.as_image_object().is_none() && !photo_form(&o)) {
                    return Err("Immagine non trovata.".into());
                }
                o.set_inactive()?;
                hidden.push(i);
            }
            let below = pdf_pixels::render(&p, SIDE, SIDE, true)?;
            while let Some(&i) = hidden.last() {
                p.objects().get(i)?.set_active()?;
                hidden.pop();
            }
            for i in p.objects().as_range() {
                if indices.contains(&i) {
                    continue;
                }
                let mut o = p.objects().get(i)?;
                if o.is_active()? {
                    o.set_inactive()?;
                    hidden.push(i);
                }
            }
            Ok((below, pdf_pixels::transparent_at(&p, SIDE)?))
        })();
        for i in hidden {
            p.objects().get(i)?.set_active()?;
        }
        let (below, photos) = pixels?;
        if below.dimensions() != photos.dimensions() || !photos.pixels().any(|p| p[3] != 0) {
            return Err("Immagine non trovata.".into());
        }
        Ok(Self {
            indices,
            size: [below.width() as usize, below.height() as usize],
            below: below.into_raw(),
            photos: photos.into_raw(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn temporary_photo_frame_keeps_clear_and_translucent_pixels() {
        let layers = DragLayers {
            indices: vec![0],
            size: [3, 1],
            below: vec![255; 12],
            photos: vec![17, 30, 0, 0, 255, 0, 0, 128, 0, 12, 72, 255],
        };
        assert_eq!(
            layers.composite(),
            [255, 255, 255, 255, 255, 127, 127, 255, 0, 12, 72, 255]
        );
        assert_eq!(layers.below, [255; 12]);
    }

    #[test]
    fn rejects_invalid_frames_before_allocation() {
        for size in [[0, 1], [769, 1], [1, 769], [usize::MAX, usize::MAX]] {
            assert!(DragLayers::frame_size(size).is_none());
        }
        assert_eq!(DragLayers::frame_size([768, 768]), Some(768 * 768 * 4));
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn separates_overlapping_photos_and_preserves_every_original_object() -> Result<()> {
        let path = std::env::var_os("PDFIUM_LIB").unwrap();
        let e = Engine::load(std::path::Path::new(&path))?;
        let image = |color| {
            ::image::DynamicImage::ImageRgb8(::image::RgbImage::from_pixel(
                100,
                50,
                ::image::Rgb(color),
            ))
        };
        let blank = e.blank()?;
        let first = e.add_image(&blank, 0, [100., 300., 300., 400.], &image([255, 0, 0]))?;
        let first_doc = e.open(&first)?;
        let info = pdf_index::Inspection::new(&first);
        let frame = Engine::preview_indexed(&first_doc, &info, 0, true)?;
        assert!(frame.size.iter().all(|n| *n <= SIDE as usize));
        assert_eq!(frame.drag_layers.as_ref().unwrap().composite(), frame.rgba);
        let detail = Engine::preview_indexed(&first_doc, &info, 0, false)?;
        assert!(detail.size.iter().any(|n| *n > SIDE as usize));
        assert_eq!(detail.items[0].bounds, frame.items[0].bounds);
        assert_eq!(detail.points, frame.points);
        drop(first_doc);
        let bytes = e.add_image(&first, 0, [200., 310., 360., 390.], &image([0, 0, 255]))?;
        let preview = e.preview(&bytes, 0)?;
        let doc = e.open(&bytes)?;
        let complex = Engine::preview_indexed(&doc, &pdf_index::Inspection::new(&bytes), 0, true)?;
        assert_eq!(complex.size, preview.size);
        assert!(complex.rgba == preview.rgba);
        let before = Engine::render_open_page(&doc, 0, 600)?;
        let common = DragLayers::prepare(&doc, 0, &preview).unwrap();
        assert_eq!(common.indices, [0]);
        let solo = DragLayers::single(&doc, &bytes, 0, 1)?;
        assert_eq!(solo.indices, [1]);
        assert_eq!(Some(solo.below.len()), solo.length(&preview.items));
        let [w, h] = solo.size;
        let sample = |data: &[u8], x: f32| -> [u8; 4] {
            let at = ((h - (350. * h as f32 / preview.points[1]) as usize) * w
                + (x * w as f32 / preview.points[0]) as usize)
                * 4;
            data[at..at + 4].try_into().unwrap()
        };
        assert_eq!(sample(&solo.photos, 150.)[3], 0);
        let back = sample(&solo.below, 250.);
        let front = sample(&solo.photos, 250.);
        assert!(back[0] > 245 && back[2] < 10 && front[2] > 245 && front[0] < 10);
        assert!(DragLayers::render(&doc, 0, vec![0, 20]).is_err());
        assert!(before == Engine::render_open_page(&doc, 0, 600)?);
        Ok(())
    }
}
