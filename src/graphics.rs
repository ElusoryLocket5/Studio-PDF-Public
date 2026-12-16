//! Modifiche locali a marchi, icone e fondi. La pagina e i Form condivisi
//! rimangono vettoriali. Solo un ritocco fotografico sostituisce i tracciati
//! scelti con un'immagine, nella stessa posizione nell'ordine di disegno.
use super::*;
use crate::image_move::{commit_stream, content, draw_index, PageDraw};
use image::RgbaImage;
use lopdf::{dictionary, Dictionary, Document, ObjectId};

const BLOCKED: &str = "Impossibile isolare questa grafica. Il documento è rimasto invariato.";

#[derive(Clone, Copy)]
pub enum GraphicEdit<'a> {
    Color { original: [u8; 3], new: [u8; 3] },
    Transform([f32; 4]),
    Remove,
    Photo(&'a photo::Editor),
}

fn kind(obj: &PdfPageObject<'_>) -> u8 {
    match obj.object_type() {
        PdfPageObjectType::Image | PdfPageObjectType::XObjectForm => b'd',
        PdfPageObjectType::Text => b't',
        PdfPageObjectType::Path => b'p',
        PdfPageObjectType::Shading => b's',
        _ => b'?',
    }
}

struct Ink {
    index: usize,
    rgb: [u8; 3],
    stroke: bool,
}
fn inks(page: &PdfPage<'_>, g: &Graphic) -> Result<Vec<Ink>> {
    let mut list = vec![];
    let mut add = |i: usize, o: &PdfPageObject<'_>| -> Result<()> {
        if let Some(p) = o.as_path_object() {
            if p.fill_mode()? != PdfPathFillMode::None {
                let c = o.fill_color()?;
                if c.alpha() > 0 {
                    list.push(Ink {
                        index: i,
                        rgb: [c.red(), c.green(), c.blue()],
                        stroke: false,
                    });
                }
            }
            if p.is_stroked()? {
                let c = o.stroke_color()?;
                if c.alpha() > 0 {
                    list.push(Ink {
                        index: i,
                        rgb: [c.red(), c.green(), c.blue()],
                        stroke: true,
                    });
                }
            }
        }
        Ok(())
    };
    if g.children.is_empty() {
        for &i in &g.indices {
            add(i, &page.objects().get(i)?)?;
        }
    } else {
        let obj = page.objects().get(*g.indices.first().ok_or(BLOCKED)?)?;
        let f = obj.as_x_object_form_object().ok_or(BLOCKED)?;
        for &i in &g.children {
            add(i, &f.get(i)?)?;
        }
    }
    Ok(list)
}

fn patch(
    data: &[u8],
    kinds: &[u8],
    selected: &[usize],
    from: [f32; 4],
    edit: GraphicEdit<'_>,
    insert: &[u8],
    palette: &[Ink],
) -> Result<Vec<u8>> {
    match edit {
        GraphicEdit::Transform(to) => graphic_stream::transform(data, kinds, selected, from, to),
        GraphicEdit::Color { original, new } => {
            let mut out = data.to_vec();
            for stroke in [false, true] {
                let targets: Vec<_> = palette
                    .iter()
                    .filter(|ink| ink.rgb == original && ink.stroke == stroke)
                    .map(|ink| ink.index)
                    .collect();
                if !targets.is_empty() {
                    out = if stroke {
                        graphic_stream::stroke(&out, kinds, &targets, new)?
                    } else {
                        graphic_stream::patch(&out, kinds, &targets, Some(new), &[])?
                    };
                }
            }
            Ok(out)
        }
        _ => graphic_stream::patch(data, kinds, selected, None, insert),
    }
}

// Il raster contiene esclusivamente gli elementi scelti. La nuova chiamata
// isola opacità, maschere e fusione dalle impostazioni di disegno precedenti.
fn insert_photo(
    pdf: &mut Document,
    resources: &mut Dictionary,
    bounds: [f32; 4],
    editor: &photo::Editor,
) -> Result<Vec<u8>> {
    let image = editor.image();
    photo::validate_image(image)?;
    let [x, y, r, t] = bounds;
    let m = editor.placement([r - x, 0., 0., t - y, x, y])?;
    let mut rgb = photo_object::pixels(image, false);
    if image.pixels().any(|p| p[3] != 255) {
        let mut mask = photo_object::pixels(image, true);
        mask.compress()?;
        rgb.dict.set("SMask", pdf.add_object(mask));
    }
    rgb.compress()?;
    let id = pdf.add_object(rgb);
    let name = overlays::resource(pdf, resources, "XObject", id)?;
    let state = pdf.add_object(dictionary! {
        "Type"=>"ExtGState","BM"=>"Normal","ca"=>1,"CA"=>1,"SMask"=>"None",
        "OP"=>false,"op"=>false,"AIS"=>false
    });
    let gs = overlays::resource(pdf, resources, "ExtGState", state)?;
    let matrix = m.map(|v| format!("{v:.9}")).join(" ");
    Ok(format!("\nq /{gs} gs {matrix} cm /{name} Do Q\n").into_bytes())
}

fn local_bounds(m: PdfMatrix, rect: [f32; 4]) -> Result<[f32; 4]> {
    if m.b() != 0. || m.c() != 0. || m.a() <= 0. || m.d() <= 0. {
        return Err(BLOCKED.into());
    }
    Ok([
        (rect[0] - m.e()) / m.a(),
        (rect[1] - m.f()) / m.d(),
        (rect[2] - m.e()) / m.a(),
        (rect[3] - m.f()) / m.d(),
    ])
}

fn modify_form(
    pdf: &mut Document,
    page: ObjectId,
    p: &PdfPage<'_>,
    g: &Graphic,
    selected: &[usize],
    edit: GraphicEdit<'_>,
    insert: &[u8],
) -> Result<()> {
    let index = g.indices[0];
    let (ordinal, count) = draw_index(p, index);
    let mut call = PageDraw::locate(pdf, page, ordinal, count)?;
    let mut resources = overlays::resources(pdf, page)?;
    let (_, old) = photo_object::xobject(pdf, &resources, &call.data[call.draw.call.clone()])?;
    let mut form = pdf.get_object(old)?.as_stream()?.clone();
    if form.dict.get(b"Subtype")?.as_name()? != b"Form" {
        return Err(BLOCKED.into());
    }
    let obj = p.objects().get(index)?;
    let inner = obj.as_x_object_form_object().ok_or(BLOCKED)?;
    let kinds = inner.iter().map(|o| kind(&o)).collect::<Vec<_>>();
    let (from, edit) = if let GraphicEdit::Transform(to) = edit {
        let m = obj.matrix()?;
        (
            local_bounds(m, g.bounds)?,
            GraphicEdit::Transform(local_bounds(m, to)?),
        )
    } else {
        (g.bounds, edit)
    };
    let updated = patch(
        &content(&form)?,
        &kinds,
        selected,
        from,
        edit,
        &[],
        &inks(p, g)?,
    )?;
    form.set_plain_content(updated);
    form.compress()?;
    let new = pdf.add_object(form);
    let name = overlays::resource(pdf, &mut resources, "XObject", new)?;
    pdf.get_dictionary_mut(page)?.set("Resources", resources);
    call.data
        .splice(call.draw.call.clone(), format!(" /{name} Do ").bytes());
    if !insert.is_empty() {
        let kinds = p.objects().iter().map(|o| kind(&o)).collect::<Vec<_>>();
        call.data = graphic_stream::insert_at(&call.data, &kinds, index, insert)?;
    }
    call.commit(pdf, page)
}

impl Engine {
    pub fn graphic_colors(&self, bytes: &[u8], page: i32, g: &Graphic) -> Result<Vec<[u8; 3]>> {
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        let mut colors = vec![];
        for ink in inks(&p, g)? {
            if !colors.contains(&ink.rgb) {
                colors.push(ink.rgb);
            }
        }
        Ok(colors)
    }

    pub fn graphic_image(&self, bytes: &[u8], page: i32, graphic: &Graphic) -> Result<RgbaImage> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let mut p = doc.pages().get(page)?;
        graphic_render::raster(&mut p, graphic)
    }

    pub fn edit_graphic(
        &self,
        bytes: &Snapshot,
        page: i32,
        g: &Graphic,
        edit: GraphicEdit<'_>,
    ) -> Result<Snapshot> {
        if !self.allows_replacement(bytes)? {
            return Err("Documento firmato o protetto.".into());
        }
        let original = self.open(bytes)?;
        let mut p = original.pages().get(page)?;
        let view = Self::preview_page(&original, page)?;
        if view.read_only || !view.graphics.contains(g) {
            return Err("Seleziona di nuovo la grafica.".into());
        }
        let mut target = g.clone();
        let mut pdf = Document::load_mem(bytes)?;
        let id = structure::page_id(&pdf, page)?;
        let ids = pdf.get_page_contents(id);
        if ids.is_empty()
            || pdf.get_dictionary(id)?.has(b"StudioObjectGroups")
                && matches!(edit, GraphicEdit::Photo(_) | GraphicEdit::Remove)
        {
            return Err(BLOCKED.into());
        }
        if let GraphicEdit::Transform(to) = edit {
            if !operations::inside(to)
                || to[0] < -0.01
                || to[1] < -0.01
                || to[2] > view.points[0] + 0.01
                || to[3] > view.points[1] + 0.01
            {
                return Err("Mantieni la grafica all’interno del foglio.".into());
            }
        }
        if g.kind == GraphicKind::Background
            && matches!(edit, GraphicEdit::Remove | GraphicEdit::Transform(_))
        {
            if let Some(shadow) = graphic_detect::shadow(&p, g.indices[0], g.bounds) {
                target.indices.insert(0, shadow);
            }
        }
        let selected = if target.children.is_empty() {
            target.indices.clone()
        } else {
            target.children.clone()
        };
        let mut insert = Vec::new();
        if let GraphicEdit::Color { original, new } = edit {
            if original == new {
                return Ok(bytes.clone());
            }
            if !inks(&p, g)?.iter().any(|ink| ink.rgb == original) {
                return Err(BLOCKED.into());
            }
        }
        if let GraphicEdit::Photo(editor) = edit {
            if !editor.changed() {
                return Ok(bytes.clone());
            }
            if ids.len() != 1 {
                return Err(BLOCKED.into());
            }
            let mut resources = overlays::resources(&pdf, id)?;
            insert = insert_photo(&mut pdf, &mut resources, g.bounds, editor)?;
            pdf.get_dictionary_mut(id)?.set("Resources", resources);
        }
        if !target.children.is_empty() {
            modify_form(&mut pdf, id, &p, &target, &selected, edit, &insert)?;
        } else {
            if ids.len() != 1 {
                return Err(BLOCKED.into());
            }
            let data = content(pdf.get_object(ids[0])?.as_stream()?)?;
            let kinds = p.objects().iter().map(|o| kind(&o)).collect::<Vec<_>>();
            let data = patch(
                &data,
                &kinds,
                &selected,
                g.bounds,
                edit,
                &insert,
                &inks(&p, g)?,
            )?;
            commit_stream(&mut pdf, id, ids, 0, data)?;
        }
        let mut next = self.write_structured(pdf, original.pages().len())?;
        if matches!(edit, GraphicEdit::Transform(_) | GraphicEdit::Color { .. }) {
            next = self.carry_groups(bytes, next, page, None)?;
        }
        let check = self.open(&next)?;
        let mut saved = check.pages().get(page)?;
        let count = p.objects().len();
        let removed = if target.children.is_empty() {
            target.indices.len()
        } else {
            0
        };
        match edit {
            GraphicEdit::Photo(editor) => {
                if saved.objects().len() != count - removed + 1 {
                    return Err(BLOCKED.into());
                }
                let at = target.indices[0];
                let photo = saved.objects().get(at)?;
                if photo.as_image_object().is_none() || photo_size(&photo)? != editor.pixels() {
                    return Err(BLOCKED.into());
                }
                let [l, b, r, t] = g.bounds;
                let wanted = editor.placement([r - l, 0., 0., t - b, l, b])?;
                let m = photo.matrix()?;
                if [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()]
                    .into_iter()
                    .zip(wanted)
                    .any(|(x, y)| (x - y).abs() > 0.01)
                {
                    return Err(BLOCKED.into());
                }
                drop(photo);
                let mut replacement = target.clone();
                replacement.indices = vec![at];
                replacement.children.clear();
                graphic_render::hidden(&mut saved, &replacement)?;
            }
            GraphicEdit::Remove => {
                if saved.objects().len() != count - removed {
                    return Err(BLOCKED.into());
                }
            }
            _ => {
                if saved.objects().len() != count {
                    return Err(BLOCKED.into());
                }
                graphic_render::hidden(&mut saved, &target)?;
            }
        }
        // Verifica anche ciò che si trova sotto la grafica, senza escludere
        // alcun rettangolo dal confronto e includendo i campi compilati.
        graphic_render::hidden(&mut p, &target)?;
        if Self::display_bitmap(&p)? != Self::display_bitmap(&saved)? {
            return Err(
                "La modifica coinvolgerebbe altri elementi. Il documento è rimasto invariato."
                    .into(),
            );
        }
        drop(saved);
        drop(check);
        Ok(next)
    }
}
