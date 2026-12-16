//! Inserimento atomico di un profilo grafico: non produce una firma crittografica.
use super::*;
use crate::esign::Profile;
use image::ImageReader;
use lopdf::{Document, Object};
use std::io::Cursor;

impl Engine {
    pub fn place_signature_profile(
        &self,
        bytes: &[u8],
        page: i32,
        rect: [f32; 4],
        profile: &Profile,
    ) -> Result<Snapshot> {
        profile.validate()?;
        if !crate::operations::inside(rect) {
            return Err("Riquadro della firma non valido.".into());
        }
        let before = self.preview(bytes, page)?;
        if before.read_only
            || rect[0] < 0.
            || rect[1] < 0.
            || rect[2] > before.points[0]
            || rect[3] > before.points[1]
        {
            return Err("Inserisci la firma in una pagina modificabile e dentro il foglio.".into());
        }
        let [l, b, r, t] = rect;
        match profile.mode {
            0 => {
                let mut style = Style {
                    face: Typeface::Italic,
                    size: ((r - l) / (profile.name.chars().count().max(1) as f32 * 0.6))
                        .min(t - b)
                        .clamp(4., 72.),
                    rgb: profile.color,
                };
                // La larghezza reale del corsivo dipende dai glifi, non dal numero di lettere.
                let index = self.object_count(bytes, page)?;
                let draft = self.insert_text(bytes, page, [l, b], &profile.name, style)?;
                let geometry = self
                    .preview(&draft, page)?
                    .items
                    .get(index)
                    .ok_or("Firma non riletta.")?
                    .bounds;
                let scale = ((r - l) / (geometry[2] - geometry[0]))
                    .min((t - b) / (geometry[3] - geometry[1]))
                    .min(1.);
                style.size *= scale;
                if !style.size.is_finite() || style.size < 4. {
                    return Err("Allarga il riquadro per contenere il nome della firma.".into());
                }
                let at = [l - (geometry[0] - l) * scale, b - (geometry[1] - b) * scale];
                let result = self.insert_text(bytes, page, at, &profile.name, style)?;
                let actual = self
                    .preview(&result, page)?
                    .items
                    .get(index)
                    .ok_or("Firma non riletta.")?
                    .bounds;
                if actual[0] < l - 0.1
                    || actual[1] < b - 0.1
                    || actual[2] > r + 0.1
                    || actual[3] > t + 0.1
                {
                    return Err("Il testo della firma non rientra nel riquadro. Nessuna modifica applicata.".into());
                }
                Ok(result)
            }
            1 => {
                if profile.strokes.iter().flatten().count() > 20_000
                    || profile
                        .strokes
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
                {
                    return Err("Coordinate del disegno della firma non valide.".into());
                }
                let strokes: Vec<Vec<[f32; 2]>> = profile
                    .strokes
                    .iter()
                    .filter(|line| line.len() >= 2 && line.windows(2).any(|p| p[0] != p[1]))
                    .map(|line| {
                        line.iter()
                            .map(|p| [l + p[0] * (r - l), b + p[1] * (t - b)])
                            .collect()
                    })
                    .collect();
                let first = strokes
                    .first()
                    .ok_or("Disegna almeno un tratto di firma con due punti distinti.")?;
                let result = self.annotate(bytes, page, Mark::Ink, rect, "Firma grafica", first)?;
                let mut d = Document::load_mem(&result)?;
                let page_id = *d
                    .get_pages()
                    .get(&(u32::try_from(page)? + 1))
                    .ok_or("Pagina non valida.")?;
                let annotations = d.get_dictionary(page_id)?.get(b"Annots")?.clone();
                let annotations = d.dereference(&annotations)?.1.as_array()?;
                let id = annotations
                    .last()
                    .ok_or("Annotazione di firma assente.")?
                    .as_reference()?;
                let ink = d.get_dictionary_mut(id)?;
                if ink.get(b"Subtype")?.as_name()? != b"Ink" {
                    return Err("Annotazione di firma inattesa.".into());
                }
                ink.set(
                    "C",
                    profile
                        .color
                        .map(|c| Object::Real(c as f32 / 255.))
                        .to_vec(),
                );
                ink.set(
                    "InkList",
                    strokes
                        .iter()
                        .map(|line| {
                            Object::Array(
                                line.iter()
                                    .flat_map(|p| p.iter())
                                    .map(|v| Object::Real(*v))
                                    .collect(),
                            )
                        })
                        .collect::<Vec<_>>(),
                );
                let n = d.get_pages().len() as i32;
                self.write_structured(d, n)
            }
            2 => {
                if profile.image.is_empty() || profile.image.len() > 4 * 1024 * 1024 {
                    return Err("Immagine di firma oltre il limite di 4 MB.".into());
                }
                let mut reader =
                    ImageReader::new(Cursor::new(&profile.image)).with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(4096);
                limits.max_image_height = Some(4096);
                limits.max_alloc = Some(64 * 1024 * 1024);
                reader.limits(limits);
                let decoded = reader.decode()?;
                let ratio = decoded.width() as f32 / decoded.height() as f32;
                let width = (r - l).min((t - b) * ratio);
                let height = width / ratio;
                let x = l + (r - l - width) * 0.5;
                let y = b + (t - b - height) * 0.5;
                self.add_image(bytes, page, [x, y, x + width, y + height], &decoded)
            }
            _ => Err("Tipo di firma grafica non valido.".into()),
        }
    }
}
