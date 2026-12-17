//! Inserimento atomico di un profilo grafico: non produce una firma crittografica.
use super::*;
#[path = "signature_ink.rs"]
mod ink;
use crate::esign::Profile;
use image::ImageReader;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};
use std::fmt::Write as _;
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
                let mut pdf = crypto::unsigned_document(bytes)?;
                add_ink(&mut pdf, page, rect, profile)?;
                self.write_structured(pdf, before.pages)
                    .map_err(|e| Incident::SignatureInsert.classify(e))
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
                let image = reader.decode()?.into_rgba8();
                let ratio = image.width() as f32 / image.height() as f32;
                let fit = fitted(rect, ratio);
                let mut pdf = crypto::unsigned_document(bytes)?;
                add_raster(&mut pdf, page, fit, &image)?;
                let saved = self.write_structured(pdf, before.pages)?;
                self.verify_signature_image(&before, &saved, page, fit)
                    .map_err(|e| Incident::SignatureInsert.classify(e))?;
                Ok(saved)
            }
            _ => Err("Tipo di firma grafica non valido.".into()),
        }
    }

    // La firma importata deve restare una sola foto selezionabile. Nascondendola
    // nella copia riaperta, anche i pixel sottostanti devono risultare identici.
    fn verify_signature_image(
        &self,
        before: &Preview,
        saved: &[u8],
        page: i32,
        rect: [f32; 4],
    ) -> Result<()> {
        const ERROR: &str = "Impossibile isolare la firma. Documento invariato.";
        let doc = self.open(saved)?;
        let mut p = doc.pages().get(page)?;
        if p.objects().len() != before.items.len() + 1 {
            return Err(ERROR.into());
        }
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        {
            let mut last = p.objects().get(before.items.len())?;
            if last.as_image_object().is_none()
                || !last.is_active()?
                || !photo_bounds(&last)?
                    .iter()
                    .zip(rect)
                    .all(|(a, b)| (a - b).abs() <= 0.01)
            {
                return Err(ERROR.into());
            }
            last.set_inactive()?;
        }
        let (size, rgba) = Self::display_bitmap(&p)?;
        if size != before.size || rgba != before.rgba {
            return Err(ERROR.into());
        }
        Ok(())
    }
}

fn fitted([l, b, r, t]: [f32; 4], ratio: f32) -> [f32; 4] {
    let width = (r - l).min((t - b) * ratio);
    let height = width / ratio;
    let x = l + (r - l - width) * 0.5;
    let y = b + (t - b - height) * 0.5;
    [x, y, x + width, y + height]
}

fn add_ink(pdf: &mut Document, page: i32, rect: [f32; 4], profile: &Profile) -> Result<()> {
    let page_id = structure::page_id(pdf, page)?;
    let pen = if profile.pen_width == 0. {
        2.
    } else {
        profile.pen_width
    };
    let [l, b, r, t] = rect;
    let [x, y, right, top] = if profile.aspect > 0. {
        // Riserva mezzo pennino su ogni bordo per le estremità arrotondate.
        let pad = pen / 2.;
        let inner = [l + pad, b + pad, r - pad, t - pad];
        if !operations::inside(inner) {
            return Err("Allarga il riquadro o riduci lo spessore della firma.".into());
        }
        fitted(inner, profile.aspect)
    } else {
        rect
    };
    let [red, green, blue] = profile.color.map(|v| v as f32 / 255.);
    // InkList assoluta per gli editor, aspetto vettoriale locale per i lettori
    // e la stampa. Entrambi provengono dagli stessi tratti già levigati.
    let mut list = Vec::new();
    let mut body = format!("q {pen} w 1 J 1 j {red} {green} {blue} RG\n");
    for line in profile
        .strokes
        .iter()
        .filter(|v| v.windows(2).any(|p| p[0] != p[1]))
    {
        let mut points = Vec::with_capacity(line.len() * 2);
        for (i, [u, v]) in line.iter().enumerate() {
            let px = x + u * (right - x);
            let py = y + v * (top - y);
            points.extend([Object::Real(px), Object::Real(py)]);
            let op = if i == 0 { "m" } else { "l" };
            writeln!(body, "{} {} {op}", px - l, py - b)?;
        }
        body.push_str("S\n");
        list.push(Object::Array(points));
    }
    body.push_str("Q\n");
    let mut ap = Stream::new(
        dictionary! {
            "Type"=>"XObject", "Subtype"=>"Form",
            "BBox"=>[0.,0.,r-l,t-b].map(Object::Real).to_vec(),
            "Resources"=>Dictionary::new()
        },
        body.into_bytes(),
    );
    ap.compress()?;
    let appearance = pdf.add_object(ap);
    let symbol = profile.aspect == 1. && matches!(profile.name.as_str(), "Spunta" | "Croce");
    let ink = pdf.add_object(dictionary! {
        "Type"=>"Annot", "Subtype"=>"Ink", "P"=>page_id, "F"=>4,
        "Rect"=>rect.map(Object::Real).to_vec(), "InkList"=>list,
        "C"=>[red,green,blue].map(Object::Real).to_vec(),
        "BS"=>dictionary!{"S"=>"S","W"=>pen}, "AP"=>dictionary!{"N"=>appearance},
        "StudioPDFSignature"=>!symbol,
        "Contents"=>structure::string(if symbol {&profile.name} else {"Firma grafica"})
    });
    // L'array indiretto può essere condiviso da più pagine.
    let p = pdf.get_dictionary(page_id)?;
    let mut annots = match p.get(b"Annots") {
        Ok(v) => pdf.dereference(v)?.1.as_array()?.clone(),
        Err(_) => Vec::new(),
    };
    annots.push(Object::Reference(ink));
    pdf.get_dictionary_mut(page_id)?.set("Annots", annots);
    Ok(())
}

// Il canale alfa disegnato su iPhone o iPad è una maschera PDF esplicita.
// Il contenuto preesistente può impostare una matrice o un ritaglio che non
// deve propagarsi alla firma. I flussi originali rimangono intatti.
fn add_raster(
    pdf: &mut Document,
    page: i32,
    [x, y, r, t]: [f32; 4],
    image: &image::RgbaImage,
) -> Result<()> {
    let id = structure::page_id(pdf, page)?;
    let mut rgb = photo_object::pixels(image, false);
    if image.pixels().any(|p| p[3] != 255) {
        if image.pixels().all(|p| p[3] == 0) {
            return Err("L’immagine della firma è completamente trasparente.".into());
        }
        let mut alpha = photo_object::pixels(image, true);
        alpha.compress()?;
        rgb.dict.set("SMask", pdf.add_object(alpha));
        if matches!(pdf.version.as_str(), "1.0" | "1.1" | "1.2" | "1.3") {
            pdf.version = "1.4".into();
        }
    }
    rgb.compress()?;
    let object = pdf.add_object(rgb);
    let mut resources = overlays::resources(pdf, id)?;
    let name = overlays::resource(pdf, &mut resources, "XObject", object)?;
    let mut streams = overlays::streams(pdf, id)?;
    let start = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    streams.insert(0, Object::Reference(start));
    let end = format!("\nQ\nq {} 0 0 {} {x} {y} cm /{name} Do Q\n", r - x, t - y);
    let close = pdf.add_object(Stream::new(Dictionary::new(), end.into_bytes()));
    streams.push(Object::Reference(close));
    let p = pdf.get_dictionary_mut(id)?;
    p.set("Contents", streams);
    p.set("Resources", resources);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    const RECT: [f32; 4] = [20., 12., 180., 118.];

    fn engine() -> Result<Engine> {
        Engine::load(Path::new(
            &std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
        ))
    }

    #[test]
    fn transfer_ink_and_unsigned_widget_preserves_identity() -> Result<()> {
        let e = engine()?;
        let src = base()?;
        let data = e.place_signature_profile(&src, 0, RECT, &ink())?;
        let field = &e.ink_signatures(&data, 0)?[0];
        let to = [30., 20., 190., 126.];
        let next = e.transfer_signature(&data, 0, 1, field, to)?;
        assert!(e.ink_signatures(&next, 0)?.is_empty());
        let target = &e.ink_signatures(&next, 1)?[0];
        assert_eq!((target.id, target.rect), (field.id, to));
        assert!(e.transfer_signature(&next, 0, 1, field, to).is_err());
        let back = e.transfer_signature(&next, 1, 0, target, RECT)?;
        for page in [0, 1] {
            assert!(e.render_page(&data, page, 400)? == e.render_page(&back, page, 400)?);
        }
        let doc = e.annotate(&src, 0, Mark::SignatureField, RECT, "Accettazione", &[])?;
        let widget = &e.fields(&doc, 0)?[0];
        let moved = e.transfer_signature(&doc, 0, 1, widget, to)?;
        assert!(e.fields(&moved, 0)?.is_empty());
        let check = &e.fields(&moved, 1)?[0];
        assert_eq!((check.id, check.rect), (widget.id, to));
        assert!(check.movable_signature());
        Ok(())
    }

    fn ink() -> Profile {
        Profile {
            name: "Prova".into(),
            mode: 1,
            aspect: 3.,
            pen_width: 4.,
            color: [11, 84, 190],
            strokes: vec![
                vec![[0., 0.], [1., 1.]],
                vec![[0., 1.], [0.2, 1.], [0.5, 1.]],
            ],
            ..Default::default()
        }
    }

    #[test]
    fn legacy_profiles_remain_valid_and_pen_settings_are_bounded() -> Result<()> {
        let old: Profile = serde_json::from_str(
            r#"{"name":"Firma","initials":"","email":"","mode":1,"color":[0,0,0],"strokes":[[[0,0],[1,1]]],"image":[]}"#,
        )?;
        old.validate()?;
        assert_eq!((old.aspect, old.pen_width), (0., 0.));
        let mut current: Profile = serde_json::from_slice(&serde_json::to_vec(&ink())?)?;
        assert_eq!((current.aspect, current.pen_width), (3., 4.));
        for (ratio, w) in [(f32::NAN, 2.), (-1., 1.), (1., f32::INFINITY), (1., 6.1)] {
            current.aspect = ratio;
            current.pen_width = w;
            assert!(current.validate().is_err());
        }
        Ok(())
    }

    // Le due pagine condividono flusso, risorse e annotazioni indirette.
    // Una matrice e un ritaglio intenzionalmente persistenti a fine pagina
    // renderebbero invisibile un’immagine aggiunta senza isolamento.
    fn base() -> Result<Snapshot> {
        let mut d = Document::with_version("1.3");
        let parent = d.new_object_id();
        let annots = d.add_object(Object::Array(vec![]));
        let resources = d.add_object(Dictionary::new());
        let marks = d.add_object(Stream::new(
            Dictionary::new(),
            b"0.8 g 0 0 200 140 re f 0 0 0 0 k 0 0 200 8 re f 1 0 0 1 40 30 cm 0 0 5 5 re W n"
                .to_vec(),
        ));
        let page = dictionary! {
            "Type"=>"Page","Parent"=>parent,"MediaBox"=>[0,0,200,140].map(Object::from).to_vec(),
            "Annots"=>annots,"Resources"=>resources,"Contents"=>marks
        };
        let pages = vec![d.add_object(page.clone()).into(), d.add_object(page).into()];
        d.objects.insert(
            parent,
            Object::Dictionary(dictionary! {
                "Type"=>"Pages","Count"=>2,"Kids"=>pages
            }),
        );
        let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
        d.trailer.set("Root", root);
        let mut bytes = Vec::new();
        d.save_to(&mut bytes)?;
        Ok(bytes.into())
    }

    fn at(p: &Preview, x: f32, y: f32) -> [u8; 3] {
        let [w, h] = p.size;
        let i = (x * w as f32 / p.points[0]) as usize;
        let j = ((p.points[1] - y) * h as f32 / p.points[1]) as usize;
        let off = (j * w + i) * 4;
        p.rgba[off..off + 3].try_into().unwrap()
    }

    fn check_placement(engine: &Engine, profile: &Profile) -> Result<(Preview, Snapshot)> {
        let old = base()?;
        let saved = engine.place_signature_profile(&old, 0, RECT, profile)?;
        let shared = engine.draft_bitmap(&old, 1)?;
        assert_eq!(shared, engine.draft_bitmap(&saved, 1)?);
        let v = engine.preview(&saved, 0)?;
        assert_eq!(shared.0, v.size);
        let [w, h] = v.size;
        let [l, b, r, t] = RECT;
        let mut changes = 0;
        for (i, (a, bg)) in v
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(shared.1.as_chunks::<4>().0)
            .enumerate()
        {
            if a == bg {
                continue;
            }
            let x = (i % w) as f32 * v.points[0] / w as f32;
            let y = v.points[1] - (i / w) as f32 * v.points[1] / h as f32;
            assert!(x >= l - 0.25 && x <= r + 0.25 && y >= b - 0.25 && y <= t + 0.25);
            changes += 1;
        }
        assert!(changes > 2000);
        Ok((v, saved))
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn ink_preserves_aspect_color_and_shared_annotation_array() -> Result<()> {
        let profile = ink();
        let (v, saved) = check_placement(&engine()?, &profile)?;
        let doc = Document::load_mem(&saved)?;
        let annotations = doc.get_page_annotations(doc.get_pages()[&1])?;
        assert_eq!(annotations.len(), 1);
        assert!(doc.get_page_annotations(doc.get_pages()[&2])?.is_empty());
        let a = annotations[0];
        let bs = a.get(b"BS")?.as_dict()?;
        assert_eq!(bs.get(b"W")?.as_float()?, profile.pen_width);
        let lines = a.get(b"InkList")?.as_array()?;
        assert_eq!(lines.len(), 2);
        let first = lines[0]
            .as_array()?
            .iter()
            .map(Object::as_float)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert_eq!(first, vec![22., 39., 178., 91.]);
        let appearance = a
            .get(b"AP")?
            .as_dict()?
            .get_deref(b"N", &doc)?
            .as_stream()?;
        let data = image_move::content(appearance)?;
        let content = lopdf::content::Content::decode(&data)?;
        assert_eq!(
            content
                .operations
                .iter()
                .filter(|o| o.operator == "S")
                .count(),
            2
        );
        for (x, y) in [(100., 65.), (54., 91.)] {
            let pixel = at(&v, x, y);
            assert!(
                pixel
                    .into_iter()
                    .zip(profile.color)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "{pixel:?}"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn ink_moves_scales_and_removes_only_the_selected_strokes() -> Result<()> {
        use SignatureFieldEdit::*;
        let e = engine()?;
        let source = e.annotate(
            &base()?,
            0,
            Mark::Ink,
            [1., 1., 90., 80.],
            "Firma grafica",
            &[[10., 10.], [80., 70.]],
        )?;
        let source = e.place_signature_profile(&source, 0, [102., 80., 165., 125.], &ink())?;
        let signed = e.place_signature_profile(&source, 0, RECT, &ink())?;
        let list = e.ink_signatures(&signed, 0)?;
        assert_eq!(list.len(), 2);
        let f = &list[1];
        assert!(f.ink_signature && !f.empty_signature && !f.editable && f.movable_signature());
        assert_eq!(f.name, "Firma grafica");
        assert_eq!(f.value, f.name);
        let id = f.id;
        let old = Document::load_mem(&signed)?;
        let ap = old
            .get_dictionary(id)?
            .get(b"AP")?
            .as_dict()?
            .get(b"N")?
            .as_reference()?;
        let moved = e.edit_ink_signature(&signed, 0, id, Place([30., 20., 190., 126.]))?;
        assert_eq!(e.ink_signatures(&moved, 0)?[1].rect, [30., 20., 190., 126.]);
        let resized = e.edit_ink_signature(&moved, 0, id, Place([10., 60., 90., 121.]))?;
        let fs = e.ink_signatures(&resized, 0)?;
        assert_eq!(fs[0].rect, list[0].rect);
        assert_eq!(fs[1].id, id);
        assert_eq!(fs[1].rect, [10., 64., 90., 117.]);
        let d = Document::load_mem(&resized)?;
        let a = d.get_dictionary(id)?;
        assert_eq!(a.get(b"BS")?.as_dict()?.get(b"W")?.as_float()?, 2.);
        let first = a.get(b"InkList")?.as_array()?[0].as_array()?;
        assert_eq!([first[0].as_float()?, first[1].as_float()?], [11., 77.5]);
        assert_eq!(a.get(b"AP")?.as_dict()?.get(b"N")?.as_reference()?, ap);
        assert_eq!(d.get_object(ap)?, old.get_object(ap)?);
        assert_eq!(d.get_object(list[0].id)?, old.get_object(list[0].id)?);
        assert_eq!(at(&e.preview(&resized, 0)?, 50., 90.5), ink().color);
        assert!(e.draft_bitmap(&source, 1)? == e.draft_bitmap(&resized, 1)?);
        let removed = e.edit_ink_signature(&resized, 0, id, Remove)?;
        assert_eq!(e.ink_signatures(&removed, 0)?.len(), 1);
        assert!(e.draft_bitmap(&source, 0)? == e.draft_bitmap(&removed, 0)?);
        assert!(e.draft_bitmap(&source, 1)? == e.draft_bitmap(&removed, 1)?);
        for edit in [
            Rename("no"),
            Place([0., 0., 201., 120.]),
            Place([0., 0., f32::NAN, 12.]),
        ] {
            assert!(e.edit_ink_signature(&signed, 0, id, edit).is_err());
        }
        assert!(e.edit_ink_signature(&signed, 1, id, Remove).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn ink_legacy_with_and_without_appearance_excludes_quick_symbols() -> Result<()> {
        let e = engine()?;
        for with_ap in [false, true] {
            for (name, strokes) in [
                ("Firma", ink().strokes),
                (
                    "Spunta",
                    vec![vec![[0.08, 0.46], [0.39, 0.15], [0.93, 0.89]]],
                ),
                (
                    "Croce",
                    vec![vec![[0.1, 0.1], [0.9, 0.9]], vec![[0.1, 0.9], [0.9, 0.1]]],
                ),
            ] {
                let profile = Profile {
                    mode: 1,
                    name: name.into(),
                    aspect: if with_ap { 1. } else { 0. },
                    strokes,
                    ..Default::default()
                };
                let signed =
                    e.place_signature_profile(&base()?, 0, [10., 10., 110., 110.], &profile)?;
                if with_ap {
                    assert_eq!(
                        e.ink_signatures(&signed, 0)?.len(),
                        usize::from(name == "Firma")
                    );
                }
                let mut d = Document::load_mem(&signed)?;
                let id = d
                    .get_dictionary(d.get_pages()[&1])?
                    .get(b"Annots")?
                    .as_array()?[0]
                    .as_reference()?;
                let a = d.get_dictionary_mut(id)?;
                a.remove(b"StudioPDFSignature");
                a.set("Contents", structure::string("Firma grafica"));
                if !with_ap {
                    a.remove(b"AP");
                    a.set("BS", dictionary! {"S"=>"S","W"=>2});
                }
                let legacy = e.write_structured(d, 2)?;
                assert_eq!(
                    e.ink_signatures(&legacy, 0)?.len(),
                    usize::from(name == "Firma")
                );
                if name == "Firma" {
                    let placed = e.edit_ink_signature(
                        &legacy,
                        0,
                        id,
                        SignatureFieldEdit::Place([20., 20., 130., 130.]),
                    )?;
                    assert_eq!(
                        e.ink_signatures(&placed, 0)?[0].rect,
                        [20., 20., 130., 130.]
                    );
                    assert!(Document::load_mem(&placed)?.get_dictionary(id)?.has(b"AP"));
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn ink_rejects_shared_locked_threaded_and_signed_objects() -> Result<()> {
        let e = engine()?;
        let signed = e.place_signature_profile(&base()?, 0, RECT, &ink())?;
        let id = e.ink_signatures(&signed, 0)?[0].id;
        for variant in 0..5 {
            let mut d = Document::load_mem(&signed)?;
            let p = d.get_pages()[&1];
            let other = d.get_pages()[&2];
            let list = vec![Object::Reference(id)];
            match variant {
                0 => d.get_dictionary_mut(other)?.set("Annots", list),
                1 => {
                    let shared = d.add_object(Object::Array(list));
                    for page in [p, other] {
                        d.get_dictionary_mut(page)?.set("Annots", shared);
                    }
                }
                2 => d.get_dictionary_mut(id)?.set("F", 132),
                3 => {
                    let reply =
                        d.add_object(dictionary! {"Type"=>"Annot","Subtype"=>"Text","IRT"=>id});
                    d.get_dictionary_mut(other)?
                        .set("Annots", vec![Object::Reference(reply)]);
                }
                _ => {
                    d.add_object(dictionary! {"Type"=>"Sig","ByteRange"=>vec![Object::Integer(0)]});
                }
            }
            let mut bytes = Vec::new();
            d.save_to(&mut bytes)?;
            assert!(e.ink_signatures(&bytes, 0).unwrap_or_default().is_empty());
            assert!(e
                .edit_ink_signature(&bytes, 0, id, SignatureFieldEdit::Remove)
                .is_err());
            assert!(e
                .edit_ink_signature(&bytes, 0, id, SignatureFieldEdit::Place(RECT))
                .is_err());
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn image_retains_transparency_and_is_selectable_after_reopening() -> Result<()> {
        let pixels = RgbaImage::from_fn(90, 30, |x, _| {
            Rgba([0, 0, 0, [0, 128, 255][x as usize / 30]])
        });
        let mut image = Cursor::new(Vec::new());
        pixels.write_to(&mut image, image::ImageFormat::Png)?;
        let profile = Profile {
            mode: 2,
            image: image.into_inner(),
            name: "Inchiostro".into(),
            ..Default::default()
        };
        let e = engine()?;
        let (v, saved) = check_placement(&e, &profile)?;
        let i = v.items.len() - 1;
        assert!(matches!(v.items[i].kind, Kind::Image));
        let sel = e.select_item(&saved, 0, i)?;
        assert_eq!(sel.indices(), [i]);
        assert_eq!(at(&v, 40., 65.), at(&v, 10., 65.));
        assert_eq!(at(&v, 150., 65.), [0; 3]);
        assert!(at(&v, 100., 65.)[0].abs_diff(102) <= 2);
        assert_eq!(at(&v, 150., 28.), at(&v, 10., 65.));
        let moved = e.transform(&saved, &sel, v.items[i].bounds, [10., 80., 100., 110.])?;
        let resized = e.preview(&moved, 0)?;
        assert_eq!(at(&resized, 150., 65.), at(&v, 10., 65.));
        assert_eq!(at(&resized, 85., 95.), [0; 3]);
        assert_eq!(at(&resized, 55., 95.), at(&v, 100., 65.));
        assert!(e.draft_bitmap(&moved, 1)? == e.draft_bitmap(&saved, 1)?);
        Ok(())
    }
}
