//! Livello OCR invisibile. Le coordinate di Vision sono normalizzate sul ritaglio
//! visualizzato, con origine in basso a sinistra. I flussi originali restano intatti.
use super::{overlays, Engine, Result, Snapshot};
use image::DynamicImage;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use pdfium_render::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct OcrLine {
    pub text: String,
    /// sinistra, basso, destra, alto
    pub bounds: [f32; 4],
}

/// Trasformazione affine dal piano visibile alla pagina PDF non ruotata.
#[derive(Clone, Copy)]
pub(super) struct Plane {
    u: [f32; 2],
    v: [f32; 2],
    xy: [f32; 2],
    width: f32,
    height: f32,
}
impl Plane {
    pub(super) fn new(p: &PdfPage<'_>) -> Result<Self> {
        let media = p.boundaries().media()?.bounds;
        let crop = p.boundaries().crop().map_or(media, |b| b.bounds);
        let l = media.left().value.max(crop.left().value);
        let r = media.right().value.min(crop.right().value);
        let b = media.bottom().value.max(crop.bottom().value);
        let t = media.top().value.min(crop.top().value);
        if ![l, r, b, t]
            .iter()
            .all(|n| n.is_finite() && n.abs() < 1_000_000.)
            || l >= r
            || b >= t
        {
            return Err("Ritaglio non valido per il posizionamento OCR.".into());
        }
        let (u, v, xy, width, height) = match p.rotation()? {
            PdfPageRenderRotation::None => ([1., 0.], [0., 1.], [l, b], r - l, t - b),
            PdfPageRenderRotation::Degrees90 => ([0., 1.], [-1., 0.], [r, b], t - b, r - l),
            PdfPageRenderRotation::Degrees180 => ([-1., 0.], [0., -1.], [r, t], r - l, t - b),
            PdfPageRenderRotation::Degrees270 => ([0., -1.], [1., 0.], [l, t], t - b, r - l),
        };
        Ok(Self {
            u,
            v,
            xy,
            width,
            height,
        })
    }
    // Rotate only the coordinate system of the OCR observations. The PDF
    // stays in its own coordinate system, including the original CropBox/Rotate.
    fn turned(mut self, quarter_turns: u8) -> Self {
        for _ in 0..quarter_turns % 4 {
            self = Self {
                u: self.v,
                v: [-self.u[0], -self.u[1]],
                xy: self.map(self.width, 0.),
                width: self.height,
                height: self.width,
            };
        }
        self
    }
    fn map(self, x: f32, y: f32) -> [f32; 2] {
        [
            self.xy[0] + x * self.u[0] + y * self.v[0],
            self.xy[1] + x * self.u[1] + y * self.v[1],
        ]
    }
    /// Area visibile dopo rotazione e ritaglio, con origine in alto a sinistra.
    pub(super) fn project(self, rect: PdfRect) -> Option<[f32; 4]> {
        let map = |x: f32, y: f32| {
            let (x, y) = (x - self.xy[0], y - self.xy[1]);
            [
                (x * self.u[0] + y * self.u[1]).clamp(0., self.width),
                (self.height - (x * self.v[0] + y * self.v[1])).clamp(0., self.height),
            ]
        };
        let [x1, y1] = map(rect.left().value, rect.bottom().value);
        let [x2, y2] = map(rect.right().value, rect.top().value);
        (x1 != x2 && y1 != y2 && [x1, x2, y1, y2].iter().all(|n| n.is_finite())).then_some([
            x1.min(x2),
            y1.min(y2),
            x1.max(x2),
            y1.max(y2),
        ])
    }
    fn occupied(self, [l, b, r, t]: [f32; 4], existing: &[[f32; 4]]) -> bool {
        let [x1, y1] = self.map(l, b);
        let [x2, y2] = self.map(r, t);
        existing.iter().any(|&[left, bottom, right, top]| {
            let w = right.min(x1.max(x2)) - left.max(x1.min(x2));
            let h = top.min(y1.max(y2)) - bottom.max(y1.min(y2));
            // Un frammento di testo già presente nello stesso punto è sufficiente.
            w > 0.
                && h > 0.
                && w * h >= 0.25 * ((r - l) * (t - b)).min((right - left) * (top - bottom))
        })
    }
}

// Larghezza fissa di Courier (600 unità su 1000). ToUnicode conserva anche
// accenti e punteggiatura tipografica senza dipendere dai font del computer.
fn ocr_font(d: &mut Document, lines: &[OcrLine]) -> Result<(ObjectId, BTreeMap<char, u8>)> {
    let chars: BTreeSet<_> = lines.iter().flat_map(|l| l.text.chars()).collect();
    let mut codes = BTreeMap::new();
    let mut spare = (33u8..=255)
        .rev()
        .filter(|v| *v != 127 && *v != 160 && *v != 173 && !chars.contains(&char::from(*v)));
    for &c in &chars {
        let code = match c as u32 {
            32..=126 | 161..=172 | 174..=255 => c as u8,
            _ => spare
                .next()
                .ok_or("Troppi simboli diversi nella stessa pagina. Esporta in TXT.")?,
        };
        codes.insert(c, code);
    }
    let mut map=String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /StudioOCR-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n");
    let entries: Vec<_> = codes.iter().collect();
    for batch in entries.chunks(100) {
        map.push_str(&format!("{} beginbfchar\n", batch.len()));
        for (c, code) in batch {
            let encoded: String = c
                .encode_utf16(&mut [0; 2])
                .iter()
                .map(|u| format!("{u:04X}"))
                .collect();
            map.push_str(&format!("<{code:02X}> <{encoded}>\n"));
        }
        map.push_str("endbfchar\n");
    }
    map.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    let to_unicode = d.add_object(Stream::new(Dictionary::new(), map.into_bytes()));
    let font=d.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Courier","Encoding"=>"WinAnsiEncoding","ToUnicode"=>to_unicode});
    Ok((font, codes))
}

/// PDFium expects unrotated user-space coordinates for bounded extraction.
/// Page width/height in the viewer can be swapped, or offset by the crop.
pub(super) fn visible_text(page: &PdfPage<'_>) -> Result<String> {
    let plane = Plane::new(page)?;
    let [x, y] = plane.xy;
    let [rx, ry] = plane.map(plane.width, plane.height);
    let bounds = PdfRect::new_from_values(y.min(ry), x.min(rx), y.max(ry), x.max(rx));
    Ok(page.text()?.inside_rect(bounds))
}

impl Engine {
    pub fn check_ocr(&self, bytes: &[u8], pdf: bool) -> Result<i32> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente l’estrazione del testo.".into());
        }
        if pdf
            && (!doc.signatures().is_empty()
                || doc
                    .permissions()
                    .security_handler_revision()
                    .map_or(true, |r| r != PdfSecurityHandlerRevision::Unprotected))
        {
            return Err(
                "Il PDF è firmato o protetto. Puoi esportare il testo o le tabelle se consentito."
                    .into(),
            );
        }
        Ok(doc.pages().len())
    }

    pub fn image_document(&self, image: &DynamicImage, points: [f32; 2]) -> Result<Snapshot> {
        let [w, h] = points;
        if !points.iter().all(|n| n.is_finite() && *n > 0.) {
            return Err("Dimensioni non valide per la scansione.".into());
        }
        let scale = (14_400. / w.max(h)).min(1.);
        let (width, height) = (PdfPoints::new(w * scale), PdfPoints::new(h * scale));
        let mut d = self.0.create_new_pdf()?;
        let mut page = d
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::Custom(width, height))?;
        page.objects_mut().create_image_object(
            PdfPoints::ZERO,
            PdfPoints::ZERO,
            image,
            Some(width),
            Some(height),
        )?;
        page.regenerate_content()?;
        drop(page);
        self.checked(d.save_to_bytes()?, 1)
    }

    /// Non acquisire annotazioni o widget come testo della scansione.
    pub fn ocr_image(&self, bytes: &[u8], page: i32) -> Result<DynamicImage> {
        self.ocr_scan(bytes, page, false, false)
    }

    pub fn ocr_scan(
        &self,
        bytes: &[u8],
        page: i32,
        fine: bool,
        widgets: bool,
    ) -> Result<DynamicImage> {
        let d = self.open(bytes)?;
        if !d.permissions().can_extract_text_and_graphics()? || page < 0 {
            return Err("Estrazione non consentita.".into());
        }
        let p = d.pages().get(page)?;
        let b = p.render_with_config(
            &PdfRenderConfig::new()
                .set_target_width(if fine { 3000 } else { 2050 })
                .set_maximum_height(if fine {
                    4500
                } else if widgets {
                    6150
                } else {
                    3200
                })
                .render_annotations(widgets)
                .render_form_data(widgets),
        )?;
        Ok(DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(b.width() as u32, b.height() as u32, b.as_rgba_bytes())
                .ok_or("Scansione non leggibile.")?,
        ))
    }

    pub fn searchable_pdf(
        &self,
        bytes: &[u8],
        observations: &[Vec<OcrLine>],
    ) -> Result<(Snapshot, usize)> {
        self.searchable_pdf_turned(bytes, observations, 0)
    }

    /// The recognition image has been turned clockwise for scanning only.
    pub fn searchable_pdf_turned(
        &self,
        bytes: &[u8],
        observations: &[Vec<OcrLine>],
        quarter_turns: u8,
    ) -> Result<(Snapshot, usize)> {
        let count = self.check_ocr(bytes, true)?;
        let original = self.open(bytes)?;
        let mut pdf = Document::load_mem(bytes)?;
        let pages = pdf.get_pages();
        if count <= 0 || observations.len() != count as usize || pages.len() != observations.len() {
            return Err(
                "Il numero di pagine del riconoscimento non corrisponde al documento.".into(),
            );
        }
        let mut checks = vec![];
        for ((num, id), candidates) in pages.into_iter().zip(observations) {
            if candidates.is_empty() {
                continue;
            }
            let index = num as i32 - 1;
            let p = original.pages().get(index)?;
            let plane = Plane::new(&p)?.turned(quarter_turns);
            let text = p.text()?;
            let mut covered: Vec<_> = text
                .segments()
                .iter()
                .map(|s| {
                    let r = s.bounds();
                    [
                        r.left().value,
                        r.bottom().value,
                        r.right().value,
                        r.top().value,
                    ]
                })
                .collect();
            if covered.is_empty() && !text.all().trim().is_empty() {
                // Il testo esiste ma i suoi limiti sono ignoti. Non duplicarlo.
                continue;
            }
            let mut lines = vec![];
            for candidate in candidates {
                let clean = candidate
                    .text
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                if clean.is_empty() {
                    continue;
                }
                let [x, y, r, t] = candidate.bounds.map(|n| n.clamp(0., 1.));
                let (l, b, r, t) = (
                    x * plane.width,
                    y * plane.height,
                    r * plane.width,
                    t * plane.height,
                );
                if ![l, b, r, t].iter().all(|v| v.is_finite()) || r - l < 0.01 || t - b < 0.01 {
                    return Err("Posizione di una riga OCR non valida.".into());
                }
                let bounds = [l, b, r, t];
                if plane.occupied(bounds, &covered) {
                    continue;
                }
                let [x1, y1] = plane.map(l, b);
                let [x2, y2] = plane.map(r, t);
                covered.push([x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)]);
                lines.push(OcrLine {
                    text: clean,
                    bounds,
                });
            }
            if lines.is_empty() {
                continue;
            }
            let mut res = overlays::resources(&pdf, id)?;
            let (font, codes) = ocr_font(&mut pdf, &lines)?;
            let name = overlays::resource(&pdf, &mut res, "Font", font)?;
            let mut stream = format!("q BT /{name} 1 Tf 3 Tr\n");
            for line in &lines {
                let [l, b, r, t] = line.bounds;
                let scale_x = (r - l) / (line.text.chars().count() as f32 * 0.6);
                let scale_y = (t - b) / 0.82;
                let [x, y] = plane.map(l, b + 0.22 * (t - b));
                let [a, b, c, d] = [
                    plane.u[0] * scale_x,
                    plane.u[1] * scale_x,
                    plane.v[0] * scale_y,
                    plane.v[1] * scale_y,
                ];
                let hex: String = line
                    .text
                    .chars()
                    .map(|ch| format!("{:02X}", codes[&ch]))
                    .collect();
                stream.push_str(&format!(
                    "{a:.6} {b:.6} {c:.6} {d:.6} {x:.5} {y:.5} Tm <{hex}> Tj\n"
                ));
            }
            stream.push_str("ET Q\n");
            let mut entries = overlays::streams(&pdf, id)?;
            let obj = pdf.add_object(Stream::new(
                dictionary! {"StudioOCR"=>true},
                stream.into_bytes(),
            ));
            // Prepend so we start with the default graphics state even if the
            // original content changes its transformation matrix without q/Q.
            entries.insert(0, Object::Reference(obj));
            let page = pdf.get_dictionary_mut(id)?;
            page.set("Contents", entries);
            page.set("Resources", res);
            checks.push((index, lines));
        }
        if checks.is_empty() {
            return Ok((bytes.into(), 0));
        }
        let saved = self.write_structured(pdf, count)?;
        let reopened = self.open(&saved)?;
        for (index, lines) in &checks {
            let page = reopened.pages().get(*index)?;
            let extracted = visible_text(&page)?;
            let compact: String = extracted.chars().filter(|c| !c.is_whitespace()).collect();
            for line in lines {
                let expected: String = line.text.chars().filter(|c| !c.is_whitespace()).collect();
                if !compact.contains(&expected) {
                    return Err(format!(
                        "Testo OCR non verificabile a pagina {}. Esporta il testo in TXT.",
                        index + 1
                    )
                    .into());
                }
            }
        }
        drop(reopened);
        Ok((saved, checks.len()))
    }
}
