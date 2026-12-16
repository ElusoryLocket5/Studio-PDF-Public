//! Azioni della barra contestuale su oggetti di una singola pagina.
use super::*;
use crate::operations::inside;
use image::{DynamicImage, RgbaImage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Arrangement {
    Bottom,
    Middle,
    Top,
    Left,
    Center,
    Right,
    SpaceX,
    SpaceY,
    FlipX,
    FlipY,
}
impl Engine {
    /// Spaziatura lungo un asse fra i due oggetti estremi. Allineamento sul bordo del gruppo.
    pub fn arrange(
        &self,
        bytes: &[u8],
        selection: &Selection,
        how: Arrangement,
    ) -> Result<Snapshot> {
        use Arrangement::*;
        if bytes != selection.snapshot.as_ref() {
            return Err("Selezione scaduta.".into());
        }
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        let doc = self.editable(bytes)?;
        let mut p = doc.pages().get(selection.page)?;
        let lines = Lines::capture(&p, &selection.indices)?;
        let mut objects = vec![];
        for &idx in &selection.indices {
            let bounds = p.objects().get(idx)?.bounds()?.to_rect();
            let rect = [
                bounds.left().value,
                bounds.bottom().value,
                bounds.right().value,
                bounds.top().value,
            ];
            for i in 0..2 {
                min[i] = min[i].min(rect[i]);
                max[i] = max[i].max(rect[i + 2]);
            }
            objects.push((idx, rect));
        }
        let axis = usize::from(matches!(how, Bottom | Middle | Top | SpaceY | FlipY));
        let distance = matches!(how, SpaceX | SpaceY);
        if distance && objects.len() < 3 {
            return Err("Per distribuire servono almeno tre oggetti.".into());
        }
        if objects.len() < 2 && !matches!(how, FlipX | FlipY) {
            return Err("Seleziona almeno due oggetti.".into());
        }
        if distance {
            objects.sort_by(|a, b| a.1[axis].total_cmp(&b.1[axis]));
        }
        let span: f32 = objects.iter().map(|(_, r)| r[axis + 2] - r[axis]).sum();
        let gap = (max[axis] - min[axis] - span) / ((objects.len() - 1).max(1) as f32);
        let mut next = min[axis];
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        for (index, r) in objects {
            let mut obj = p.objects().get(index)?;
            let sum = min[axis] + max[axis];
            let diff = match how {
                Bottom | Left => min[axis] - r[axis],
                Middle | Center => (sum - r[axis] - r[axis + 2]) * 0.5,
                Right | Top => max[axis] - r[axis + 2],
                SpaceX | SpaceY => {
                    let delta = next - r[axis];
                    next += r[axis + 2] - r[axis] + gap;
                    delta
                }
                FlipX => {
                    obj.transform(-1., 0., 0., 1., sum, 0.)?;
                    continue;
                }
                FlipY => {
                    obj.transform(1., 0., 0., -1., 0., sum)?;
                    continue;
                }
            };
            let mut delta = [0., 0.];
            delta[axis] = diff;
            obj.transform(1., 0., 0., 1., delta[0], delta[1])?;
        }
        p.regenerate_content()?;
        drop(p);
        let next = lines.follow(
            self,
            self.checked(doc.save_to_bytes()?, doc.pages().len())?,
            selection.page,
        )?;
        self.carry_groups(bytes, next, selection.page, None)
    }
    pub fn selected_image(&self, sel: &Selection) -> Result<DynamicImage> {
        let d = self.open(&sel.snapshot)?;
        if sel.count() != 1 || !d.permissions().can_extract_text_and_graphics()? {
            return Err("Seleziona una sola immagine copiabile.".into());
        }
        let p = d.pages().get(sel.page)?;
        let obj = p.objects().get(sel.indices[0])?;
        Ok(obj
            .as_image_object()
            .ok_or("Seleziona un’immagine.")?
            .get_raw_image()?)
    }

    /// Pixel visibili dell'immagine, comprese maschera/trasparenza, in coordinate
    /// raster originali. Matrice e opacità dell'oggetto non vengono incorporate
    /// nei pixel: restano sullo stesso oggetto PDF al momento dell'applicazione.
    pub fn photo_image(&self, sel: &Selection) -> Result<RgbaImage> {
        if sel.count() != 1 {
            return Err("Seleziona una sola immagine.".into());
        }
        let doc = self.open(&sel.snapshot)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente di estrarre l’immagine.".into());
        }
        let page = doc.pages().get(sel.page)?;
        let mut object = page.objects().get(sel.indices[0])?;
        if object.get_clip_path().is_some_and(|path| !path.is_empty()) {
            return Err("Questa immagine usa un ritaglio PDF complesso. L’editor fotografico non può ancora modificarla senza alterarlo.".into());
        }
        let pixels = {
            let image = object.as_image_object().ok_or("Seleziona un’immagine.")?;
            if image.color_space()? == PdfColorSpace::Unknown {
                return Err("Questa immagine usa una maschera stencil o uno spazio colore non supportato dall’editor fotografico.".into());
            }
            [
                u32::try_from(image.width()?)?,
                u32::try_from(image.height()?)?,
            ]
        };
        photo::validate_pixels(pixels)?;
        // This document is a disposable copy. Normalizing its CTM removes page
        // rotation, reflection, skew and scale from the raster extraction.
        // The original immutable Selection snapshot is never saved or changed.
        object.reset_matrix(PdfMatrix::new(
            pixels[0] as f32,
            0.,
            0.,
            pixels[1] as f32,
            0.,
            0.,
        ))?;
        object.set_fill_color(PdfColor::new(0, 0, 0, 255))?;
        object.set_blend_mode(PdfPageObjectBlendMode::Normal)?;
        let raster = object
            .as_image_object()
            .ok_or("Seleziona un’immagine.")?
            .get_processed_image_with_size(&doc, pixels[0].try_into()?, pixels[1].try_into()?)?
            .to_rgba8();
        if raster.dimensions() != (pixels[0], pixels[1]) {
            return Err("PDFium non ha restituito tutti i pixel originali dell’immagine.".into());
        }
        Ok(raster)
    }

    /// Sostituzione sullo stesso oggetto: matrice e ordine restano invariati.
    /// Per ritagli e rotazioni usare replace_photo, che conserva la densità.
    pub fn replace_image(
        &self,
        bytes: &[u8],
        sel: &Selection,
        image: &RgbaImage,
    ) -> Result<Snapshot> {
        let original = self.selected_image_pixels(sel)?;
        if original != [image.width(), image.height()] {
            return Err("Una sostituzione semplice deve mantenere le dimensioni in pixel. Usa l’editor fotografico per ritagliare o ruotare.".into());
        }
        self.replace_photo_image(bytes, sel, image, None)
    }

    /// Una sola transazione PDF per l'intera sessione dell'editor fotografico.
    pub fn replace_photo(
        &self,
        bytes: &[u8],
        sel: &Selection,
        editor: &photo::Editor,
    ) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() || sel.count() != 1 {
            return Err("L’immagine è cambiata mentre l’editor era aperto. Riaprilo dalla selezione corrente.".into());
        }
        if self.selected_image_pixels(sel)? != editor.original_pixels() {
            return Err("La bozza fotografica non corrisponde all’immagine selezionata.".into());
        }
        if !editor.changed() {
            return Ok(sel.snapshot.clone());
        }
        self.replace_photo_image(bytes, sel, editor.image(), Some(editor))
    }

    fn replace_photo_image(
        &self,
        bytes: &[u8],
        sel: &Selection,
        image: &RgbaImage,
        editor: Option<&photo::Editor>,
    ) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() || sel.count() != 1 {
            return Err("Selezione immagine scaduta.".into());
        }
        photo::validate_image(image)?;
        let doc = self.editable(bytes)?;
        let mut page = doc.pages().get(sel.page)?;
        let object_count = page.objects().len();
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let mut object = page.objects().get(sel.indices[0])?;
        let old = object.matrix()?;
        let old = [old.a(), old.b(), old.c(), old.d(), old.e(), old.f()];
        let matrix = editor.map_or(Ok(old), |editor| editor.placement(old))?;
        object
            .as_image_object_mut()
            .ok_or("Seleziona un’immagine.")?
            .set_image(&DynamicImage::ImageRgba8(image.clone()))?;
        object.reset_matrix(PdfMatrix::new(
            matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5],
        ))?;
        drop(object);
        page.regenerate_content()?;
        drop(page);
        let next = self.checked(doc.save_to_bytes()?, doc.pages().len())?;
        let check = self.open(&next)?;
        let saved_page = check.pages().get(sel.page)?;
        if saved_page.objects().len() != object_count {
            return Err("La sostituzione dell’immagine ha cambiato l’ordine degli oggetti: modifica scartata.".into());
        }
        let saved = saved_page.objects().get(sel.indices[0])?;
        let saved_matrix = saved.matrix()?;
        let actual = [
            saved_matrix.a(),
            saved_matrix.b(),
            saved_matrix.c(),
            saved_matrix.d(),
            saved_matrix.e(),
            saved_matrix.f(),
        ];
        let saved_image = saved
            .as_image_object()
            .ok_or("L’immagine modificata non si rilegge: modifica scartata.")?;
        if saved_image.width()? != i32::try_from(image.width())?
            || saved_image.height()? != i32::try_from(image.height())?
            || actual
                .iter()
                .zip(matrix)
                .any(|(a, b)| (a - b).abs() > 0.001)
        {
            return Err("Le dimensioni o la posizione dell’immagine salvata sono cambiate: modifica scartata.".into());
        }
        drop(saved);
        drop(saved_page);
        drop(check);
        // Verify the actual saved SMask and visible colours, not just the
        // in-memory bitmap. RGB under alpha zero is intentionally irrelevant.
        let restored = self.photo_image(&Selection {
            snapshot: next.clone(),
            page: sel.page,
            indices: sel.indices.clone(),
            grouped: false,
        })?;
        if restored
            .pixels()
            .zip(image.pixels())
            .any(|(actual, expected)| {
                i16::from(actual[3]).abs_diff(i16::from(expected[3])) > 1
                    || (0..3).any(|channel| {
                        let a = i32::from(actual[channel]) * i32::from(actual[3]);
                        let b = i32::from(expected[channel]) * i32::from(expected[3]);
                        a.abs_diff(b) > 2 * 255
                    })
            })
        {
            return Err(
                "I pixel o la trasparenza dell’immagine salvata sono diversi: modifica scartata."
                    .into(),
            );
        }
        Ok(next)
    }
    /// Dimensioni raster originali, senza decodificare o ricampionare l'immagine.
    pub fn selected_image_pixels(&self, sel: &Selection) -> Result<[u32; 2]> {
        if sel.count() != 1 {
            return Err("Seleziona una sola immagine.".into());
        }
        let d = self.open(&sel.snapshot)?;
        let p = d.pages().get(sel.page)?;
        let obj = p.objects().get(sel.indices[0])?;
        let image = obj.as_image_object().ok_or("Seleziona un’immagine.")?;
        Ok([image.width()?.try_into()?, image.height()?.try_into()?])
    }
    pub fn crop_image(&self, bytes: &[u8], sel: &Selection, area: [f32; 4]) -> Result<Snapshot> {
        if bytes != sel.snapshot.as_ref() || sel.count() != 1 || !inside(area) {
            return Err("Selezione immagine non valida.".into());
        }
        let d = self.editable(bytes)?;
        let mut p = d.pages().get(sel.page)?;
        let mut obj = p.objects().get(sel.indices[0])?;
        let m = obj.matrix()?;
        if m.a() <= 0. || m.d() <= 0. || m.b() != 0. || m.c() != 0. {
            return Err("Il ritaglio richiede un’immagine senza rotazioni o riflessi.".into());
        }
        let img = obj.as_image_object_mut().ok_or("Seleziona un’immagine.")?;
        let bitmap = img.get_raw_image()?;
        let (w, h) = (bitmap.width() as f32, bitmap.height() as f32);
        let u = |x: f32| ((x - m.e()) / m.a() * w).round().clamp(0., w) as u32;
        let v = |y: f32| ((1. - (y - m.f()) / m.d()) * h).round().clamp(0., h) as u32;
        let (x, y, right, bottom) = (u(area[0]), v(area[3]), u(area[2]), v(area[1]));
        if x >= right || y >= bottom {
            return Err("Traccia un riquadro dentro l’immagine.".into());
        }
        let cropped = bitmap.crop_imm(x, y, right - x, bottom - y);
        img.set_image(&cropped)?;
        let (sx, sy) = ((right - x) as f32 / w, (bottom - y) as f32 / h);
        let l = m.e() + x as f32 * m.a() / w;
        let b = m.f() + (1. - bottom as f32 / h) * m.d();
        obj.transform(sx, 0., 0., sy, l - m.e() * sx, b - m.f() * sy)?;
        drop(obj);
        p.regenerate_content()?;
        drop(p);
        self.checked(d.save_to_bytes()?, d.pages().len())
    }
}
