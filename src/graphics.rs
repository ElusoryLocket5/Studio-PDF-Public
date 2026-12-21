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

pub(super) fn kind(obj: &PdfPageObject<'_>) -> u8 {
    match obj.object_type() {
        PdfPageObjectType::Image | PdfPageObjectType::XObjectForm => b'd',
        PdfPageObjectType::Text => b't',
        PdfPageObjectType::Path => b'p',
        PdfPageObjectType::Shading => b's',
        _ => b'?',
    }
}

#[derive(PartialEq, Eq)]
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

// Un array /Contents è una sequenza continua di operatori. Il separatore
// temporaneo serve solo all'analizzatore. Non scriverlo nel PDF. Se un tag
// viene consumato da una sostituzione a cavallo dei flussi, rifiuta l'edit.
pub(super) fn edit_streams(
    pdf: &mut Document,
    page: ObjectId,
    update: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
) -> Result<()> {
    const SEP: &[u8] = b"\n%StudioPDF:stream-boundary%\n";
    const LIMIT: usize = 64 * 1024 * 1024;
    let refs = overlays::streams(pdf, page)?;
    if refs.is_empty() || refs.len() > 4096 {
        return Err(BLOCKED.into());
    }
    let ids = refs
        .iter()
        .map(|r| r.as_reference())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut buffer = Vec::new();
    let mut ranges = Vec::with_capacity(ids.len());
    for &id in &ids {
        let data = content(pdf.get_object(id)?.as_stream()?)?;
        if buffer
            .len()
            .saturating_add(data.len())
            .saturating_add(SEP.len())
            > LIMIT
            || data.windows(SEP.len()).any(|s| s == SEP)
        {
            return Err(BLOCKED.into());
        }
        if !ranges.is_empty() {
            buffer.extend_from_slice(SEP);
        }
        let start = buffer.len();
        buffer.extend_from_slice(&data);
        ranges.push(start..buffer.len());
    }
    let output = update(&buffer)?;
    let mut rest = output.as_slice();
    let mut changes = vec![];
    for (i, range) in ranges.into_iter().enumerate() {
        let part = if i + 1 == ids.len() {
            if rest.windows(SEP.len()).any(|s| s == SEP) {
                return Err(BLOCKED.into());
            }
            rest
        } else {
            let at = rest
                .windows(SEP.len())
                .position(|s| s == SEP)
                .ok_or(BLOCKED)?;
            let chunk = &rest[..at];
            rest = &rest[at + SEP.len()..];
            chunk
        };
        if part != &buffer[range] {
            let source = pdf.get_object(ids[i])?.as_stream()?;
            if source.dict.has(b"StudioMark") || source.dict.has(b"StudioOriginal") {
                return Err(BLOCKED.into());
            }
            changes.push((i, part));
        }
    }
    // Le voci originali possono essere condivise con altre pagine.
    // Sostituisci solo le occorrenze modificate e mantieni rimovibili i contrassegni.
    for (slot, data) in changes {
        let current = pdf.get_page_contents(page);
        if current.len() != ids.len() || current[slot] != ids[slot] {
            return Err(BLOCKED.into());
        }
        commit_stream(pdf, page, current, slot, data.to_vec())?;
    }
    Ok(())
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
    patch_form(pdf, page, p, g, insert, |data, kinds, m, frame| {
        let (from, edit) = if let GraphicEdit::Transform(to) = edit {
            let dest = local_bounds(m, to)?;
            if frame.is_some() {
                fit_page_form(p, m, frame, dest)?;
            }
            (local_bounds(m, g.bounds)?, GraphicEdit::Transform(dest))
        } else {
            (g.bounds, edit)
        };
        patch(data, kinds, selected, from, edit, &[], &inks(p, g)?)
    })
}

// Grow only the private copy of a page-sized wrapper. A smaller
// bounding box may be a deliberate mask and must keep clipping.
pub(super) fn fit_page_form(
    p: &PdfPage<'_>,
    m: PdfMatrix,
    frame: &mut Option<[f32; 4]>,
    to: [f32; 4],
) -> Result<()> {
    let bbox = frame
        .as_mut()
        .filter(|b| operations::inside(**b))
        .ok_or(BLOCKED)?;
    if !operations::inside(to) {
        return Err(BLOCKED.into());
    }
    let contains =
        |r: [f32; 4]| (0..2).all(|i| bbox[i] <= r[i] + 0.02 && bbox[i + 2] >= r[i + 2] - 0.02);
    if !contains(to) {
        let page = local_bounds(m, visible_box(p).ok_or(BLOCKED)?)?;
        if !contains(page) {
            return Err(BLOCKED.into());
        }
        for i in 0..2 {
            bbox[i] = bbox[i].min(to[i]);
            bbox[i + 2] = bbox[i + 2].max(to[i + 2]);
        }
    }
    Ok(())
}

// Fork only this invocation of a shared Form. Every other Do still uses the original.
pub(super) fn patch_form(
    pdf: &mut Document,
    page: ObjectId,
    p: &PdfPage<'_>,
    g: &Graphic,
    insert: &[u8],
    update: impl FnOnce(&[u8], &[u8], PdfMatrix, &mut Option<[f32; 4]>) -> Result<Vec<u8>>,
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
    let bounds = form
        .dict
        .get_deref(b"BBox", pdf)
        .ok()
        .and_then(|b| b.as_array().ok())
        .and_then(|values| {
            let [l, b, r, t] = values.as_slice() else {
                return None;
            };
            // PDF rectangles can be specified by either pair of opposite
            // corners. A top-down BBox is common in page-sized Forms.
            let (x, y, u, v) = (
                l.as_float().ok()?,
                b.as_float().ok()?,
                r.as_float().ok()?,
                t.as_float().ok()?,
            );
            [x, y, u, v].iter().all(|n| n.is_finite()).then_some([
                x.min(u),
                y.min(v),
                x.max(u),
                y.max(v),
            ])
        });
    let mut expanded = bounds;
    let updated = update(&content(&form)?, &kinds, obj.matrix()?, &mut expanded)?;
    if let Some(bbox) = expanded.filter(|_| expanded != bounds) {
        form.dict.set(
            "BBox",
            lopdf::Object::Array(bbox.map(lopdf::Object::Real).into()),
        );
    }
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
        Self::page_colors(&p, g)
    }

    pub(crate) fn page_colors(p: &PdfPage<'_>, g: &Graphic) -> Result<Vec<[u8; 3]>> {
        let mut colors = vec![];
        for ink in inks(p, g)? {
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
        let view = Self::preview_page(&original, bytes, page)?;
        if view.read_only || !view.graphics.contains(g) {
            return Err("Seleziona di nuovo la grafica.".into());
        }
        let mut target = g.clone();
        if let GraphicEdit::Transform(to) = edit {
            if !operations::inside(to) {
                return Err("Trasformazione non valida.".into());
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
        if let GraphicEdit::Color { original, new } = edit {
            if original == new {
                return Ok(bytes.clone());
            }
            if !inks(&p, g)?.iter().any(|ink| ink.rgb == original) {
                return Err(BLOCKED.into());
            }
        }
        if matches!(edit,GraphicEdit::Photo(editor) if !editor.changed()) {
            return Ok(bytes.clone());
        }
        let isolated = target.children.is_empty()
            && matches!(edit, GraphicEdit::Color { .. } | GraphicEdit::Transform(_));
        let mut next =
            self.change_page(bytes, page, original.pages().len(), isolated, |pdf, id| {
                let mut insert = Vec::new();
                let ids = pdf.get_page_contents(id);
                if ids.is_empty()
                    || pdf.get_dictionary(id)?.has(b"StudioObjectGroups")
                        && matches!(edit, GraphicEdit::Photo(_) | GraphicEdit::Remove)
                {
                    return Err(BLOCKED.into());
                }
                if let GraphicEdit::Photo(editor) = edit {
                    if !target.children.is_empty() && ids.len() != 1 {
                        return Err(BLOCKED.into());
                    }
                    let mut resources = overlays::resources(pdf, id)?;
                    insert = insert_photo(pdf, &mut resources, g.bounds, editor)?;
                    pdf.get_dictionary_mut(id)?.set("Resources", resources);
                }
                if !target.children.is_empty() {
                    modify_form(pdf, id, &p, &target, &selected, edit, &insert)?;
                } else {
                    let kinds = p.objects().iter().map(|o| kind(&o)).collect::<Vec<_>>();
                    edit_streams(pdf, id, |data| {
                        let prepared = matches!(edit, GraphicEdit::Transform(_)).then(|| {
                            graphic_stream::isolate_page_clip(
                                data,
                                &kinds,
                                &selected,
                                view.visible_bounds(),
                            )
                        });
                        patch(
                            prepared.as_deref().unwrap_or(data),
                            &kinds,
                            &selected,
                            g.bounds,
                            edit,
                            &insert,
                            &inks(&p, g)?,
                        )
                    })?;
                }
                Ok(())
            })?;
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
                if saved.objects().len() != count
                    || (matches!(edit, GraphicEdit::Transform(_))
                        && inks(&p, g)? != inks(&saved, g)?)
                {
                    return Err(BLOCKED.into());
                }
                graphic_render::hidden(&mut saved, &target)?;
            }
        }
        // Verifica anche ciò che si trova sotto la grafica, senza escludere
        // alcun rettangolo dal confronto e includendo i campi compilati.
        graphic_render::hidden(&mut p, &target)?;
        if Self::display_bitmap(&p)? != Self::display_bitmap(&saved)? {
            return Err(Incident::GraphicBackdrop.classify(
                "La modifica coinvolgerebbe altri elementi. Il documento è rimasto invariato.",
            ));
        }
        drop(saved);
        drop(check);
        Ok(next)
    }
}

// Tutti gli elementi si spostano nello stesso sistema di coordinate e
// producono una sola revisione. Nessun salvataggio intermedio nel documento.
fn shifted([l, b, r, t]: [f32; 4], [x, y]: [f32; 2]) -> [f32; 4] {
    [l + x, b + y, r + x, t + y]
}

pub(super) fn element_bounds(view: &Preview, element: &Element) -> Option<[f32; 4]> {
    match element {
        Element::Item(i) => view
            .items
            .get(*i)
            .filter(|item| matches!(item.kind, Kind::Image | Kind::Path | Kind::Text(_)))
            .map(|item| item.bounds),
        Element::Graphic { indices, children } => view
            .graphics
            .iter()
            .find(|g| g.indices == *indices && g.children == *children)
            .map(|g| g.bounds),
    }
}

impl Engine {
    pub fn translate_elements(
        &self,
        bytes: &Snapshot,
        page: i32,
        elements: &[Element],
        delta: [f32; 2],
    ) -> Result<Snapshot> {
        use std::collections::BTreeSet;
        const ERROR:&str="Non è possibile spostare questi elementi separatamente dal resto della pagina. Il PDF è rimasto invariato.";
        if elements.len() < 2
            || !delta.iter().all(|n| n.is_finite())
            || !self.allows_replacement(bytes)?
        {
            return Err("Seleziona almeno due elementi in un documento modificabile.".into());
        }
        let original = self.open(bytes)?;
        let mut p = original.pages().get(page)?;
        let view = Self::preview_page(&original, bytes, page)?;
        let unique = elements.iter().collect::<BTreeSet<_>>();
        if view.read_only
            || unique.len() != elements.len()
            || !original.permissions().can_extract_text_and_graphics()?
        {
            return Err(ERROR.into());
        }
        let groups = self.element_groups(bytes, page)?;
        layers::validate_complete_groups(&groups, elements)?;
        if delta == [0., 0.] {
            return Ok(bytes.clone());
        }
        let mut top = BTreeSet::new();
        let mut nested = Vec::new();
        let mut wanted = Vec::new();
        for element in elements {
            let from = element_bounds(&view, element).ok_or(ERROR)?;
            let to = shifted(from, delta);
            if !operations::inside(to) {
                return Err("Trasformazione non valida.".into());
            }
            wanted.push(to);
            match element {
                Element::Item(i) => {
                    if !top.insert(*i)
                        || p.objects()
                            .get(*i)?
                            .as_text_object()
                            .is_some_and(|t| !t.is_visible())
                    {
                        return Err(ERROR.into());
                    }
                }
                Element::Graphic { indices, children } => {
                    let graphic = view
                        .graphics
                        .iter()
                        .find(|g| g.indices == *indices && g.children == *children)
                        .ok_or(ERROR)?;
                    if children.is_empty() {
                        if !indices.iter().all(|&i| top.insert(i)) {
                            return Err(ERROR.into());
                        }
                        if graphic.kind == GraphicKind::Background {
                            if let Some(idx) = graphic_detect::shadow(&p, indices[0], from) {
                                top.insert(idx);
                            }
                        }
                    } else {
                        nested.push((graphic, to));
                    }
                }
            }
        }
        let ids = top.into_iter().collect::<Vec<_>>();
        let lines = Lines::capture(&p, &ids)?;
        let next = self.change_page(
            bytes,
            page,
            original.pages().len(),
            nested.is_empty() && !layers::nested_forms(&groups),
            |pdf, id| {
                for (graphic, to) in &nested {
                    modify_form(
                        pdf,
                        id,
                        &p,
                        graphic,
                        &graphic.children,
                        GraphicEdit::Transform(*to),
                        &[],
                    )?;
                }
                if !ids.is_empty() {
                    edit_streams(pdf, id, |stream| {
                        let kinds = p.objects().iter().map(|o| kind(&o)).collect::<Vec<_>>();
                        let prepared = graphic_stream::isolate_page_clip(
                            stream,
                            &kinds,
                            &ids,
                            view.visible_bounds(),
                        );
                        let stream = prepared.as_ref();
                        let updated = match graphic_stream::translate(stream, &kinds, &ids, delta) {
                            Ok(data) => data,
                            Err(err) => {
                                // Una riga può iniziare dopo una spunta senza un secondo Tm.
                                // Per le singole righe si conosce la matrice assoluta dal
                                // motore PDF. I tratti interni di un disegno restano uniti.
                                let standalone: Vec<_> = elements
                                    .iter()
                                    .filter_map(|element| match element {
                                        Element::Item(i) if kinds[*i] == b't' => Some(*i),
                                        _ => None,
                                    })
                                    .collect();
                                if standalone.is_empty() || standalone.len() > 128 {
                                    return Err(err);
                                }
                                let other: Vec<_> = ids
                                    .iter()
                                    .copied()
                                    .filter(|i| !standalone.contains(i))
                                    .collect();
                                let mut data = if other.is_empty() {
                                    stream.to_vec()
                                } else {
                                    graphic_stream::translate(stream, &kinds, &other, delta)?
                                };
                                for i in standalone {
                                    let obj = p.objects().get(i)?;
                                    let m = obj.as_text_object().ok_or(ERROR)?.matrix()?;
                                    let tm = [
                                        m.a(),
                                        m.b(),
                                        m.c(),
                                        m.d(),
                                        m.e() + delta[0],
                                        m.f() + delta[1],
                                    ];
                                    data = graphic_stream::restyle(
                                        &data,
                                        &kinds,
                                        i,
                                        tm,
                                        None,
                                        None,
                                        text_stream::following(&p, i)?,
                                    )?;
                                }
                                data
                            }
                        };
                        Ok(updated)
                    })?;
                }
                if !groups.is_empty() {
                    layers::write_groups(pdf, id, &groups)?;
                }
                Ok(())
            },
        )?;
        if self.element_groups(&next, page)? != groups
            || (!groups.is_empty()
                && self.object_count(bytes, page)? != self.object_count(&next, page)?)
        {
            return Err(ERROR.into());
        }
        let check = self.open(&next)?;
        let mut saved = check.pages().get(page)?;
        let after = Self::preview_page(&check, &next, page)?;
        if view.items.len() != after.items.len() {
            return Err(ERROR.into());
        }
        for (element, expected) in elements.iter().zip(wanted) {
            let actual = element_bounds(&after, element).ok_or(ERROR)?;
            if actual
                .into_iter()
                .zip(expected)
                .any(|(a, b)| !a.is_finite() || (a - b).abs() > 0.05)
            {
                return Err(ERROR.into());
            }
        }
        // Nascondendo solo i tratti scelti si verifica anche ciò che prima
        // era coperto da una foto, dal bollino o da una porzione del Form.
        let hide = |test: &mut PdfPage<'_>| -> Result<()> {
            for (g, _) in &nested {
                graphic_render::hidden(test, g)?;
            }
            test.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            for &i in &ids {
                test.objects().get(i)?.set_inactive()?;
            }
            Ok(())
        };
        hide(&mut p)?;
        hide(&mut saved)?;
        if Self::display_bitmap(&p)? != Self::display_bitmap(&saved)? {
            return Err(ERROR.into());
        }
        drop(saved);
        drop(check);
        lines.follow(self, next, page)
    }
}
