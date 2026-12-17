//! Modifica una sola occorrenza. I flussi del PDF non passano attraverso
//! GenerateContent: tracciati, colori, testo e maschere restano in posizione.
use super::*;
use crate::image_move::{content, draw_index, draw_ranges, PageDraw};
use image::RgbaImage;
use lopdf::{dictionary, Dictionary, Document, ObjectId, Stream};
use std::ops::Range;

const UNSAFE: &str = "Non è possibile isolare questa foto. Il PDF è rimasto invariato.";

struct Frame {
    stream: Stream,
    data: Vec<u8>,
    call: Range<usize>,
    name: Vec<u8>,
    resources: Dictionary,
}

struct Target {
    pdf: Document,
    page: ObjectId,
    resources: Dictionary,
    draw: PageDraw,
    frame: Option<Frame>,
    raster: ObjectId,
}

pub(super) fn xobject(
    pdf: &Document,
    resources: &Dictionary,
    call: &[u8],
) -> Result<(Vec<u8>, ObjectId)> {
    let c = crate::pdf_depth::content(call)?;
    let [op] = c.operations.as_slice() else {
        return Err(UNSAFE.into());
    };
    let [name] = op.operands.as_slice() else {
        return Err(UNSAFE.into());
    };
    if op.operator != "Do" {
        return Err(UNSAFE.into());
    }
    let table = pdf.dereference(resources.get(b"XObject")?)?.1.as_dict()?;
    let key = name.as_name()?;
    Ok((key.to_vec(), table.get(key)?.as_reference()?))
}

impl Target {
    fn locate(sel: &Selection, page: &PdfPage<'_>, obj: &PdfPageObject<'_>) -> Result<Self> {
        let pdf = crate::pdf_index::load(&sel.snapshot)?;
        let (ordinal, count) = draw_index(page, sel.indices[0]);
        let page = structure::page_id(&pdf, sel.page)?;
        let resources = overlays::resources(&pdf, page)?;
        let draw = PageDraw::locate(&pdf, page, ordinal, count)?;
        let (_, outer) = xobject(&pdf, &resources, &draw.data[draw.draw.call.clone()])?;
        let (frame, raster) = if photo_form(obj) {
            let stream = pdf.get_object(outer)?.as_stream()?.clone();
            if stream.dict.get(b"Subtype")?.as_name()? != b"Form" {
                return Err(UNSAFE.into());
            }
            let inner = match stream.dict.get(b"Resources") {
                Ok(r) => pdf.dereference(r)?.1.as_dict()?.clone(),
                Err(_) => resources.clone(),
            };
            let data = content(&stream)?;
            let draws = draw_ranges(&data)?;
            let [child] = draws.as_slice() else {
                return Err(UNSAFE.into());
            };
            let call = child.call.clone();
            let (name, raster) = xobject(&pdf, &inner, &data[call.clone()])?;
            (
                Some(Frame {
                    stream,
                    data,
                    call,
                    name,
                    resources: inner,
                }),
                raster,
            )
        } else {
            (None, outer)
        };
        let dict = &pdf.get_object(raster)?.as_stream()?.dict;
        let [w, h] = photo_size(obj)?;
        if dict.get(b"Subtype")?.as_name()? != b"Image"
            || dict
                .get(b"ImageMask")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            || pdf.dereference(dict.get(b"Width")?)?.1.as_i64()? != i64::from(w)
            || pdf.dereference(dict.get(b"Height")?)?.1.as_i64()? != i64::from(h)
        {
            return Err(UNSAFE.into());
        }
        Ok(Self {
            pdf,
            page,
            resources,
            draw,
            frame,
            raster,
        })
    }

    // Leggi il raster completo in una copia in memoria, con il suo profilo
    // colore e la sua SMask. Non incorporare nei pixel ritagli, opacità o
    // matrici che il documento originale applicherà di nuovo alla foto.
    fn isolated(mut self, [w, h]: [u32; 2]) -> Result<Vec<u8>> {
        let resources = self.frame.map_or(self.resources, |f| f.resources);
        let mut isolated = dictionary! {"XObject"=>dictionary!{"Photo"=>self.raster}};
        if let Ok(colors) = resources.get(b"ColorSpace") {
            isolated.set("ColorSpace", colors.clone());
        }
        let stream = self.pdf.add_object(Stream::new(
            Dictionary::new(),
            format!("q {w} 0 0 {h} 0 0 cm /Photo Do Q\n").into_bytes(),
        ));
        let page = self.pdf.get_dictionary_mut(self.page)?;
        page.set("Contents", stream);
        page.set("Resources", isolated);
        let mut bytes = Vec::new();
        self.pdf.save_to(&mut bytes)?;
        Ok(bytes)
    }

    fn replace(mut self, image: &RgbaImage, placement: Option<&str>) -> Result<Document> {
        let dict = &self.pdf.get_object(self.raster)?.as_stream()?.dict;
        let mut rgb = pixels(image, false);
        for key in ["Interpolate", "Intent", "OC", "StructParent", "Metadata"] {
            if let Ok(value) = dict.get(key.as_bytes()) {
                rgb.dict.set(key, value.clone());
            }
        }
        if image.pixels().any(|p| p[3] != 255) {
            let mut mask = pixels(image, true);
            mask.compress()?;
            rgb.dict.set("SMask", self.pdf.add_object(mask));
        }
        rgb.compress()?;
        let raster = self.pdf.add_object(rgb);
        // Neppure una seconda invocazione dello stesso Form nella pagina
        // deve ricevere i pixel modificati. Cloniamo anche le risorse indirette.
        let (outer, transform) = if let Some(mut f) = self.frame {
            let mut table = self
                .pdf
                .dereference(f.resources.get(b"XObject")?)?
                .1
                .as_dict()?
                .clone();
            table.set(f.name, raster);
            f.resources.set("XObject", table);
            f.stream.dict.set("Resources", f.resources);
            if let Some(matrix) = placement {
                let call = f.call;
                f.data.splice(call.end..call.end, b"\nQ\n".iter().copied());
                f.data
                    .splice(call.start..call.start, format!("\nq {matrix} cm\n").bytes());
                f.stream.set_plain_content(f.data);
                f.stream.compress()?;
            }
            (self.pdf.add_object(f.stream), None)
        } else {
            (raster, placement)
        };
        let name = overlays::resource(&self.pdf, &mut self.resources, "XObject", outer)?;
        replace_call(
            &mut self.draw.data,
            self.draw.draw.call.clone(),
            &name,
            transform,
        );
        self.pdf
            .get_dictionary_mut(self.page)?
            .set("Resources", self.resources);
        self.draw.commit(&mut self.pdf, self.page)?;
        Ok(self.pdf)
    }
}

pub(super) fn pixels(image: &RgbaImage, alpha: bool) -> Stream {
    let (w, h) = image.dimensions();
    let mut bytes = Vec::with_capacity(image.as_raw().len() / 4 * if alpha { 1 } else { 3 });
    for p in image.pixels() {
        if alpha {
            bytes.push(p[3]);
        } else {
            bytes.extend_from_slice(&p.0[..3]);
        }
    }
    Stream::new(
        dictionary! {
            "Type"=>"XObject","Subtype"=>"Image","Width"=>w as i64,"Height"=>h as i64,
            "BitsPerComponent"=>8,"ColorSpace"=>if alpha {"DeviceGray"} else {"DeviceRGB"}
        },
        bytes,
    )
}

fn replace_call(data: &mut Vec<u8>, range: Range<usize>, name: &str, placement: Option<&str>) {
    let replacement = match placement {
        None => format!(" /{name} Do "),
        Some(m) => format!("\nq {m} cm /{name} Do Q\n"),
    };
    data.splice(range, replacement.bytes());
}

fn matrix_of(object: &PdfPageObject<'_>) -> Result<[f32; 6]> {
    let m = if photo_form(object) {
        photo_child(object)?.matrix()?.multiply(object.matrix()?)
    } else {
        object.matrix()?
    };
    Ok([m.a(), m.b(), m.c(), m.d(), m.e(), m.f()])
}

// Da coordinate di pagina a coordinate della singola chiamata Do. Il
// ritaglio mantiene la densità e la posizione dei pixel conservati.
fn relative(old: [f32; 6], new: [f32; 6]) -> Result<Option<String>> {
    if old == new {
        return Ok(None);
    }
    let [a, b, c, d, e, f] = old.map(f64::from);
    let [u, v, w, h, x, y] = new.map(f64::from);
    let det = a * d - b * c;
    if det.abs() < 1e-12 {
        return Err(UNSAFE.into());
    }
    let components = [
        d * u - c * v,
        a * v - b * u,
        d * w - c * h,
        a * h - b * w,
        d * (x - e) - c * (y - f),
        a * (y - f) - b * (x - e),
    ]
    .map(|v| v / det);
    if !components.iter().all(|v| v.is_finite()) {
        return Err(UNSAFE.into());
    }
    Ok(Some(components.map(|v| format!("{v:.12}")).join(" ")))
}

impl Engine {
    pub(super) fn isolated_photo(
        &self,
        sel: &Selection,
        page: &PdfPage<'_>,
        obj: &PdfPageObject<'_>,
    ) -> Result<RgbaImage> {
        let pixels = photo_size(obj)?;
        crate::pdf_pixels::input(pixels[0], pixels[1])?;
        let bytes = Target::locate(sel, page, obj)?.isolated(pixels)?;
        let doc = self.open(&bytes)?;
        let p = doc.pages().get(sel.page)?;
        let mut raster = p.objects().get(0)?;
        Self::read_photo(&doc, &mut raster)
    }

    pub(super) fn save_photo_object(
        &self,
        sel: &Selection,
        image: &RgbaImage,
        editor: Option<&photo::Editor>,
    ) -> Result<Snapshot> {
        if !self.allows_replacement(&sel.snapshot)? {
            return Err("Documento firmato o protetto. Salvataggio non supportato.".into());
        }
        let (target, pages, old) = {
            let doc = self.open(&sel.snapshot)?;
            let p = doc.pages().get(sel.page)?;
            let obj = p.objects().get(sel.indices[0])?;
            (
                Target::locate(sel, &p, &obj)?,
                doc.pages().len(),
                matrix_of(&obj)?,
            )
        };
        let expected = editor.map_or(Ok(old), |ed| ed.placement(old))?;
        let matrix = relative(old, expected)?;
        let pdf = target.replace(image, matrix.as_deref())?;
        let next = self.write_structured(pdf, pages)?;
        let next = self.carry_groups(&sel.snapshot, next, sel.page, None)?;
        self.verify_photo_change(
            &sel.snapshot,
            &next,
            sel,
            PhotoChange::Edit {
                matrix: expected,
                pixels: [image.width(), image.height()],
            },
        )?;
        Ok(next)
    }
}

pub(super) fn verify_edit(
    original: &PdfPageObject<'_>,
    saved: &PdfPageObject<'_>,
    matrix: [f32; 6],
) -> Result<()> {
    let aligned = |m: [f32; 6]| {
        m.into_iter()
            .zip(matrix)
            .all(|(a, b)| (a - b).abs() <= 0.01)
    };
    if !aligned(matrix_of(saved)?) || photo_bounds(saved).is_err() {
        return Err("Geometria della foto non valida. Modifica annullata.".into());
    }
    let unchanged = matrix_of(original)? == matrix;
    let check_clip = |a: &PdfPageObject<'_>, b: &PdfPageObject<'_>| -> Result<bool> {
        // PDFium può omettere il ritaglio diventato superfluo dopo un taglio.
        let after = clip_paths(b, PdfMatrix::IDENTITY)?;
        Ok((!unchanged && after.is_empty())
            || clip_matches(
                &clip_paths(a, PdfMatrix::IDENTITY)?,
                &after,
                PdfMatrix::IDENTITY,
            ))
    };
    if !check_clip(original, saved)?
        || (photo_form(original)
            && (original.matrix()? != saved.matrix()?
                || !check_clip(&photo_child(original)?, &photo_child(saved)?)?))
    {
        return Err("Il ritaglio della foto è cambiato. Modifica annullata.".into());
    }
    Ok(())
}
