//! Transfer a selection between pages of the same snapshot. Keep the
//! original operators, fonts, clipping paths and image streams. Do not send
//! either page through PDFium's whole-page content regeneration.
use super::*;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};

const INVALID: &str =
    "Impossibile trasferire la selezione. Entrambe le pagine sono rimaste invariate.";

// Remap resource operands only. In particular /Im1 in a string, a marked
// content tag or an inline dictionary must not change. The two pages may
// inherit the same /Resources or use the same name for different objects.
fn bind_resources(
    pdf: &Document,
    src: &Dictionary,
    dest: &mut Dictionary,
    data: &[u8],
) -> Result<Vec<u8>> {
    let mut aliases = BTreeMap::<(&str, Vec<u8>), String>::new();
    let mut tables = BTreeMap::<&str, Dictionary>::new();
    let mut output = Vec::new();
    let (mut i, mut last) = (0, 0);
    let mut args = Vec::new();
    loop {
        graphic_stream::skip(data, &mut i);
        if i == data.len() {
            break;
        }
        let start = i;
        graphic_stream::token(data, &mut i, 0)?;
        let tok = &data[start..i];
        if matches!(
            tok[0],
            b'/' | b'(' | b'[' | b'<' | b'+' | b'-' | b'.' | b'0'..=b'9'
        ) || matches!(tok, b"true" | b"false" | b"null")
        {
            if args.len() >= 256 {
                return Err(INVALID.into());
            }
            args.push(start..i);
            continue;
        }
        let binding = match tok {
            b"Do" => Some(("XObject", args.first())),
            b"Tf" => Some(("Font", args.first())),
            b"gs" => Some(("ExtGState", args.first())),
            b"CS" | b"cs" => Some(("ColorSpace", args.first())),
            b"sh" => Some(("Shading", args.first())),
            b"SCN" | b"scn" => Some(("Pattern", args.last())),
            b"BDC" | b"DP" => Some(("Properties", args.get(1))),
            b"BI" | b"ID" => return Err(INVALID.into()),
            _ => None,
        };
        if let Some((kind, Some(at))) = binding {
            if let Some(raw) = data[at.clone()].strip_prefix(b"/") {
                if raw.len() > 4096 {
                    return Err(INVALID.into());
                }
                let name = pdf_depth::name(raw);
                if kind == "ColorSpace"
                    && matches!(
                        name.as_slice(),
                        b"DeviceRGB" | b"DeviceCMYK" | b"DeviceGray" | b"Pattern"
                    )
                {
                    args.clear();
                    continue;
                }
                let key = (kind, name);
                if !aliases.contains_key(&key) {
                    let value = src
                        .get_deref(kind.as_bytes(), pdf)?
                        .as_dict()?
                        .get(&key.1)?;
                    if let std::collections::btree_map::Entry::Vacant(slot) = tables.entry(kind) {
                        slot.insert(if dest.has(kind.as_bytes()) {
                            dest.get_deref(kind.as_bytes(), pdf)?.as_dict()?.clone()
                        } else {
                            Dictionary::new()
                        });
                    }
                    let table = tables.get_mut(kind).ok_or(INVALID)?;
                    let mut n = table.len();
                    let alias = loop {
                        let name = format!("StudioMove{n}");
                        if !table.has(name.as_bytes()) {
                            break name;
                        }
                        n += 1;
                    };
                    table.set(alias.as_bytes(), value.clone());
                    aliases.insert(key.clone(), alias);
                }
                output.extend_from_slice(&data[last..at.start]);
                output.push(b'/');
                output.extend_from_slice(aliases[&key].as_bytes());
                last = at.end;
            }
        }
        args.clear();
    }
    output.extend_from_slice(&data[last..]);
    for (kind, table) in tables {
        dest.set(kind, table);
    }
    Ok(output)
}

fn append(
    pdf: &mut Document,
    target: ObjectId,
    source: &Dictionary,
    stream: &[u8],
    matrix: [f64; 6],
) -> Result<()> {
    let mut resources = overlays::resources(pdf, target)?;
    let data = bind_resources(pdf, source, &mut resources, stream)?;
    let mut entries = overlays::streams(pdf, target)?;
    let mut header = String::new();
    if !entries.is_empty() {
        // Start the inserted content with clean graphics state even if the
        // previous page stream ends with a live clip or non-identity CTM.
        let save = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
        entries.insert(0, Object::Reference(save));
        header.push_str("\nQ\n");
    }
    let cm = matrix.map(|x| format!("{x:.10}")).join(" ");
    let mut out = format!("{header}q {cm} cm\n").into_bytes();
    out.extend(data);
    out.extend_from_slice(b"\nQ\n");
    let mut layer = Stream::new(Dictionary::new(), out);
    layer.compress()?;
    entries.push(Object::Reference(pdf.add_object(layer)));
    let page = pdf.get_dictionary_mut(target)?;
    page.set("Resources", resources);
    page.set("Contents", entries);
    Ok(())
}

// Serialize inserted content in a fresh one-page PDF. Do not let the
// PDFium writer regenerate unrelated operators on a large existing page.
// Renumber before importing and copy only objects reachable from Resources.
pub(super) fn insert_layer(
    engine: &Engine,
    bytes: &[u8],
    page: i32,
    pages: i32,
    scratch: &PdfDocument<'_>,
) -> Result<Option<Snapshot>> {
    let Some((mut delta, target)) = pdf_depth::append::destination(bytes, page) else {
        return Ok(None);
    };
    let generated = scratch.save_to_bytes()?;
    if generated.len() > pdf_depth::append::MAX_PATCH {
        return Ok(None);
    }
    let mut objects = pdf_index::exact(&generated)?;
    if objects.objects.len() > 480 || objects.page_iter().count() != 1 {
        return Ok(None);
    }
    objects.renumber_objects_with(delta.max_id + 1);
    let id = structure::page_id(&objects, 0)?;
    let instructions = text_stream::content(&objects, id)?;
    let resources = overlays::resources(&objects, id)?;
    objects.trailer = lopdf::dictionary! {"Resources"=>resources.clone()};
    objects.prune_objects();
    if objects
        .objects
        .iter()
        .any(|(key, value)| key.0 <= delta.max_id || !pdf_depth::append::new_resource(value))
    {
        return Ok(None);
    }
    delta.max_id = objects.max_id;
    delta.objects.append(&mut objects.objects);
    append(
        &mut delta,
        target,
        &resources,
        &instructions,
        [1., 0., 0., 1., 0., 0.],
    )?;
    Ok(Some(engine.append_checked(bytes, delta, pages)?))
}

// Shared Forms may contain two independent logos. Build the outgoing
// invocation on a temporary page dictionary, with private streams. Then
// remove only the chosen paths from the originating invocation.
fn split_forms(
    pdf: &mut Document,
    old: ObjectId,
    src: &PdfPage<'_>,
    parts: &BTreeMap<usize, Graphic>,
    indices: &[usize],
    kinds: &[u8],
    bounds: [f32; 4],
) -> Result<(Dictionary, Vec<u8>)> {
    let tmp = pdf.add_object(pdf.get_dictionary(old)?.clone());
    let last = pdf.max_id;
    for g in parts.values() {
        graphics::patch_form(pdf, tmp, src, g, &[], |data, inner, _, _| {
            graphic_stream::extract(data, inner, &g.children)
        })?;
    }
    let resources = overlays::resources(pdf, tmp)?;
    let data = text_stream::content(pdf, tmp)?;
    let isolated = graphic_stream::isolate_page_clip(&data, kinds, indices, bounds);
    let transfer = graphic_stream::extract(&isolated, kinds, indices)?;
    for id in pdf.get_page_contents(tmp) {
        if id.0 > last {
            pdf.objects.remove(&id);
        }
    }
    pdf.objects.remove(&tmp);
    for g in parts.values() {
        graphics::patch_form(pdf, old, src, g, &[], |data, inner, _, _| {
            graphic_stream::patch(data, inner, &g.children, None, &[])
        })?;
    }
    Ok((resources, transfer))
}

fn valid_matrix(matrix: [f64; 6]) -> bool {
    let [a, b, c, d, _, _] = matrix;
    matrix.iter().all(|v| v.is_finite() && v.abs() < 1e10) && a * d - b * c > 0.
}

impl Engine {
    /// Matrix maps original PDF points to destination PDF points and includes
    /// the two visible origins, physical unit ratio and any quarter turn.
    pub fn transfer_elements(
        &self,
        bytes: &Snapshot,
        from: i32,
        to: i32,
        elements: &[Element],
        matrix: [f64; 6],
    ) -> Result<(Snapshot, Vec<Element>)> {
        if !valid_matrix(matrix) {
            return Err(INVALID.into());
        }
        self.transfer_to_page(bytes, from, to, elements, |_, _, _| matrix)
    }

    pub(super) fn paste_local(
        &self,
        bytes: &[u8],
        page: i32,
        sel: &Selection,
        offset: Offset,
    ) -> Result<Option<Snapshot>> {
        let Some((mut delta, target)) = pdf_depth::append::destination(bytes, page) else {
            return Ok(None);
        };
        let Some((pdf, id)) = pdf_depth::append::isolated(bytes, sel.page) else {
            return Ok(None);
        };
        let Some((resources, src)) = pdf_depth::append::destination(bytes, sel.page) else {
            return Ok(None);
        };
        let original = self.open_for_edit(bytes)?;
        let source = original.pages().get(sel.page)?;
        let kinds = text_stream::kinds(&source);
        let Ok(draw) =
            graphic_stream::extract(&text_stream::content(&pdf, id)?, &kinds, &sel.indices)
        else {
            return Ok(None);
        };
        let matrix = [1., 0., 0., 1., f64::from(offset.x), f64::from(offset.y)];
        if append(
            &mut delta,
            target,
            &overlays::resources(&resources, src)?,
            &draw,
            matrix,
        )
        .is_err()
        {
            return Ok(None);
        }
        let mut dest = original.pages().get(page)?;
        let start = dest.objects().len();
        let next = self.append_checked(bytes, delta, original.pages().len())?;
        let result = self.open(&next)?;
        let mut placed = result.pages().get(page)?;
        if placed.objects().len() != start + sel.count() {
            return Err(INVALID.into());
        }
        for (pos, &i) in sel.indices.iter().enumerate() {
            rotation::verify_object(
                &source.objects().get(i)?,
                &placed.objects().get(start + pos)?,
                matrix,
            )?;
        }
        let added = Selection {
            snapshot: next.clone(),
            page,
            indices: (start..start + sel.count()).collect(),
            grouped: false,
            original_pixels: None,
        };
        Self::verify_loaded_backdrop(&mut placed, &mut dest, &added, true, None)?;
        drop(placed);
        drop(result);
        let next = self.copy_line_marks(sel, next, page, start)?;
        Ok(Some(
            self.groups_after_paste(bytes, next, page, start, sel)?,
        ))
    }

    /// The drop needs only the target crop origin, rotated dimensions in points
    /// and clockwise quarter turns. Read them from the document opened for the
    /// transfer itself, even when the passive page has left the preview cache.
    pub fn transfer_to_page(
        &self,
        bytes: &Snapshot,
        from: i32,
        to: i32,
        elements: &[Element],
        placement: impl FnOnce([f32; 2], [f32; 2], u8) -> [f64; 6],
    ) -> Result<(Snapshot, Vec<Element>)> {
        self.transfer_prepared(bytes, from, to, elements, None, placement)
    }

    pub fn transfer_prepared(
        &self,
        bytes: &Snapshot,
        from: i32,
        to: i32,
        elements: &[Element],
        warm: Option<worker::PhotoSource<'_>>,
        placement: impl FnOnce([f32; 2], [f32; 2], u8) -> [f64; 6],
    ) -> Result<(Snapshot, Vec<Element>)> {
        if from < 0 || to < 0 || from == to || elements.is_empty() {
            return Err(INVALID.into());
        }
        let source = self.open(bytes)?;
        if !Self::unprotected(&source, bytes)
            || !source.permissions().can_extract_text_and_graphics()?
        {
            return Err(INVALID.into());
        }
        // Moving a single photo copies its drawing operators. No PDFium text
        // regeneration is involved, so keep the original embedded fonts.
        let photo_only = if let [Element::Item(i)] = elements {
            let page = source.pages().get(from)?;
            let obj = page.objects().get(*i)?;
            obj.as_image_object().is_some() || photo_form(&obj)
        } else {
            false
        };
        let original = if photo_only || pdf_depth::append::indexed(bytes) {
            source
        } else {
            drop(source);
            self.editable(bytes)?
        };
        let mut src = original.pages().get(from)?;
        let mut dest = original.pages().get(to)?;
        let start = dest.objects().len();
        let bounds = visible_box(&src).ok_or(INVALID)?;
        let [x, y, _, _] = visible_box(&dest).ok_or(INVALID)?;
        let (points, rotation) = Self::page_dimensions(&dest)?;
        let matrix = placement([x, y], points, rotation);
        if !valid_matrix(matrix) {
            return Err(INVALID.into());
        }
        let groups = self.element_groups(bytes, from)?;
        if elements.len() > 1 {
            layers::validate_complete_groups(&groups, elements)?;
        } else if groups.iter().any(|g| g.contains(&elements[0])) {
            return Err(INVALID.into());
        }
        let mut ids = BTreeSet::new();
        let mut parts = BTreeMap::<usize, Graphic>::new();
        let view = elements
            .iter()
            .any(|e| matches!(e, Element::Graphic { .. }))
            .then(|| Self::preview_page(&original, bytes, from))
            .transpose()?;
        for element in elements {
            match element {
                Element::Item(i) => {
                    let obj = src.objects().get(*i)?;
                    if !ids.insert(*i)
                        || !obj.is_active()?
                        || obj.as_text_object().is_some_and(|t| !t.is_visible())
                        || !matches!(
                            obj.object_type(),
                            PdfPageObjectType::Image
                                | PdfPageObjectType::Text
                                | PdfPageObjectType::Path
                        ) && !photo_form(&obj)
                            && form_text::block(&src, &obj).is_none()
                    {
                        return Err(INVALID.into());
                    }
                }
                Element::Graphic { indices, children } => {
                    let g = view
                        .as_ref()
                        .and_then(|v| {
                            v.graphics
                                .iter()
                                .find(|g| g.indices == *indices && g.children == *children)
                        })
                        .ok_or(INVALID)?;
                    if !children.is_empty() {
                        let [parent] = indices.as_slice() else {
                            return Err(INVALID.into());
                        };
                        let part = parts.entry(*parent).or_insert_with(|| Graphic {
                            children: vec![],
                            ..g.clone()
                        });
                        part.children.extend_from_slice(children);
                        continue;
                    }
                    if indices.is_empty() || !indices.iter().all(|&i| ids.insert(i)) {
                        return Err(INVALID.into());
                    }
                    if g.kind == GraphicKind::Background {
                        if let Some(shadow) = graphic_detect::shadow(&src, indices[0], g.bounds) {
                            ids.insert(shadow);
                        }
                    }
                }
            }
        }
        for (&parent, part) in &mut parts {
            if !ids.insert(parent) {
                return Err(INVALID.into());
            }
            part.children.sort_unstable();
            let obj = src.objects().get(parent)?;
            let n = obj.as_x_object_form_object().ok_or(INVALID)?.len();
            if part.children.windows(2).any(|p| p[0] == p[1])
                || part.children.iter().any(|&v| v >= n)
            {
                return Err(INVALID.into());
            }
        }
        let mut partial = BTreeMap::new();
        for (i, g) in parts {
            let obj = src.objects().get(i)?;
            if obj.as_x_object_form_object().ok_or(INVALID)?.len() != g.children.len() {
                partial.insert(i, g);
            }
        }
        let sel = Selection {
            snapshot: bytes.clone(),
            page: from,
            indices: ids.iter().copied().collect(),
            grouped: false,
            original_pixels: None,
        };
        let kinds = text_stream::kinds(&src);
        let prepared = (photo_only || partial.is_empty())
            .then(|| pdf_depth::append::spread(bytes, from, to))
            .flatten();
        let incremental = prepared.is_some();
        let (mut pdf, old, new) = if let Some(spread) = prepared {
            spread
        } else {
            let mut pdf = pdf_index::load(bytes)?;
            if photo_only {
                font_resources::check_original(&mut pdf)?;
            }
            let old = structure::page_id(&pdf, from)?;
            let new = structure::page_id(&pdf, to)?;
            let pages = pdf.get_pages();
            if old == new || pages.values().filter(|&&id| id == old || id == new).count() != 2 {
                return Err(INVALID.into());
            }
            (pdf, old, new)
        };
        let last = pdf.max_id;
        let removed = Selection {
            snapshot: bytes.clone(),
            page: from,
            grouped: false,
            original_pixels: None,
            indices: sel
                .indices
                .iter()
                .filter(|i| !partial.contains_key(i))
                .copied()
                .collect(),
        };
        let lines = structure::line_marks::Lines::capture(&src, &removed.indices)?;
        let (resources, mut transfer) = if partial.is_empty() {
            (overlays::resources(&pdf, old)?, vec![])
        } else {
            split_forms(&mut pdf, old, &src, &partial, &sel.indices, &kinds, bounds)?
        };
        if !removed.indices.is_empty() {
            graphics::edit_streams(&mut pdf, old, |data| {
                if partial.is_empty() {
                    let isolated =
                        graphic_stream::isolate_page_clip(data, &kinds, &sel.indices, bounds);
                    transfer = graphic_stream::extract(&isolated, &kinds, &sel.indices)?;
                }
                graphic_stream::patch(data, &kinds, &removed.indices, None, &[])
            })?;
        }
        append(&mut pdf, new, &resources, &transfer, matrix)?;
        let next = if incremental {
            pdf.objects
                .retain(|&id, _| id == old || id == new || id.0 > last);
            self.append_checked(bytes, pdf, original.pages().len())?
        } else {
            self.write_structured(pdf, original.pages().len())?
        };
        // Both page backgrounds must be identical after hiding the transferred
        // objects. No save, history mutation or clipboard operation on failure.
        for g in partial.values() {
            graphic_render::hidden(&mut src, g)?;
        }
        {
            let checked = self.open(&next)?;
            if checked.pages().len() != original.pages().len() {
                return Err(INVALID.into());
            }
            let mut emptied = checked.pages().get(from)?;
            let background = warm
                .filter(|_| photo_only && partial.is_empty())
                .and_then(|prepared| prepared.backdrop(&removed));
            Self::verify_loaded_backdrop(&mut src, &mut emptied, &removed, true, background)?;
            drop(emptied);
            let mut placed = checked.pages().get(to)?;
            let added = Selection {
                snapshot: next.clone(),
                page: to,
                indices: (start..start + sel.count()).collect(),
                grouped: false,
                original_pixels: None,
            };
            for (pos, &i) in sel.indices.iter().enumerate() {
                let original = src.objects().get(i)?;
                let saved = placed.objects().get(start + pos)?;
                rotation::verify_object(&original, &saved, matrix)?;
                if let Some(g) = partial.get(&i) {
                    let before = original.as_x_object_form_object().ok_or(INVALID)?;
                    let after = saved.as_x_object_form_object().ok_or(INVALID)?;
                    if after.len() != g.children.len() {
                        return Err(INVALID.into());
                    }
                    for (n, &child) in g.children.iter().enumerate() {
                        rotation::verify_object(
                            &before.get(child)?,
                            &after.get(n)?,
                            [1., 0., 0., 1., 0., 0.],
                        )?;
                    }
                }
            }
            Self::verify_loaded_backdrop(&mut placed, &mut dest, &added, true, None)?;
        }
        let next = lines.removed(self, next, from)?;
        let next = if photo_only && lines.is_empty() {
            next
        } else {
            self.copy_line_marks(&sel, next, to, start)?
        };
        self.transfer_groups(&sel, next, to, start, elements, &partial)
    }
}
