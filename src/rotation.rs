//! Rotate painted operators in their own coordinate systems. Keep fonts, vectors,
//! image masks and unrelated commands intact. Positive angles turn clockwise.
use super::*;
use graphic_stream::{local, product};
use std::collections::BTreeSet;

const UNSAFE: &str = "Impossibile isolare la rotazione della selezione. Documento invariato.";
const OUTSIDE: &str = "Trasformazione non valida.";
type Matrix = [f64; 6];

fn matrix(m: PdfMatrix) -> Matrix {
    [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()].map(f64::from)
}

// Preserve the orientation of a placed photo, including a one-image Form.
// A sheared image or a non-rectangular crop can have different visible bounds.
// Fall back to the visible rectangle rather than hit-testing invisible pixels.
pub(super) fn photo_frame(o: &PdfPageObject<'_>, visible: [f32; 4]) -> Option<TextQuad> {
    let mut m = matrix(o.matrix().ok()?);
    if o.as_image_object().is_none() {
        m = product(m, matrix(photo_child(o).ok()?.matrix().ok()?));
    }
    let [a, b, c, d, e, f] = m;
    let (w, h) = (a.hypot(b), c.hypot(d));
    if w < 1e-5
        || h < 1e-5
        || (a * c + b * d).abs() > 0.0001 * w * h
        || (a > 0. && b == 0. && c == 0. && d > 0.)
    {
        return None;
    }
    let q = [
        [e + c, f + d],
        [e + c + a, f + d + b],
        [e + a, f + b],
        [e, f],
    ]
    .map(|xy| xy.map(|v| v as f32));
    let rect = rotated(m, [0., 0., 1., 1.]);
    rect.into_iter()
        .zip(visible)
        .all(|(x, y)| (x - y).abs() < 0.03)
        .then_some(TextQuad(q))
}

fn transform(bounds: [f32; 4], clockwise: f32) -> Matrix {
    let [l, b, r, t] = bounds.map(f64::from);
    let (x, y) = ((l + r) * 0.5, (b + t) * 0.5);
    // Use exact coefficients at the quarter turns, especially for /Rotate pages.
    let (sin, cos) = match clockwise.rem_euclid(360.) {
        90. => (-1., 0.),
        180. => (0., -1.),
        270. => (1., 0.),
        _ => (-f64::from(clockwise)).to_radians().sin_cos(),
    };
    [
        cos,
        sin,
        -sin,
        cos,
        x - x * cos + y * sin,
        y - x * sin - y * cos,
    ]
}

fn rotated(m: Matrix, bounds: [f32; 4]) -> [f32; 4] {
    let [l, b, r, t] = bounds.map(f64::from);
    let [a, u, c, d, e, f] = m;
    let x = a * (l + r) * 0.5 + c * (b + t) * 0.5 + e;
    let y = u * (l + r) * 0.5 + d * (b + t) * 0.5 + f;
    let w = (a.abs() * (r - l) + c.abs() * (t - b)) * 0.5;
    let h = (u.abs() * (r - l) + d.abs() * (t - b)) * 0.5;
    [x - w, y - h, x + w, y + h].map(|v| v as f32)
}

fn enclosed(bounds: [f32; 4], page: [f32; 4]) -> bool {
    operations::inside(bounds)
        && bounds[0] >= page[0] - 0.02
        && bounds[1] >= page[1] - 0.02
        && bounds[2] <= page[2] + 0.02
        && bounds[3] <= page[3] + 0.02
}

pub(super) fn verify_object(
    original: &PdfPageObject<'_>,
    saved: &PdfPageObject<'_>,
    m: Matrix,
) -> Result<()> {
    // Checking all six coefficients catches rotation of a square whose bounds
    // would be indistinguishable from an untouched or mirrored original.
    let expected = product(m, matrix(original.matrix()?));
    let actual = matrix(saved.matrix()?);
    if graphics::kind(original) != graphics::kind(saved)
        || !saved.is_active()?
        || !expected
            .into_iter()
            .zip(actual)
            .all(|(a, b)| (a - b).abs() <= 0.01)
    {
        return Err(UNSAFE.into());
    }
    let [a, b, c, d, e, f] = m.map(|x| x as f32);
    let before = clip_paths(original, PdfMatrix::IDENTITY)?;
    let after = clip_paths(saved, PdfMatrix::IDENTITY)?;
    if !clip_matches(&before, &after, PdfMatrix::new(a, b, c, d, e, f)) {
        return Err(UNSAFE.into());
    }
    Ok(())
}

fn members(e: &Element) -> &[usize] {
    match e {
        Element::Item(i) => std::slice::from_ref(i),
        Element::Graphic { indices, .. } => indices,
    }
}

fn patch(stream: &[u8], p: &PdfPage<'_>, ids: &[usize], m: Matrix) -> Result<Vec<u8>> {
    let kinds = p
        .objects()
        .iter()
        .map(|o| graphics::kind(&o))
        .collect::<Vec<_>>();
    let prepared =
        visible_box(p).map(|area| graphic_stream::isolate_page_clip(stream, &kinds, ids, area));
    let stream = prepared.as_deref().unwrap_or(stream);
    match graphic_stream::rotate(stream, &kinds, ids, m) {
        Ok(data) => Ok(data),
        Err(error) => {
            // Adjacent Tj runs may share the same cursor. Re-anchor just
            // the affected runs and restore the following baseline.
            let (text, other): (Vec<_>, Vec<_>) =
                ids.iter().copied().partition(|&i| kinds[i] == b't');
            if text.is_empty()
                || text.len() > 128
                || text.len().saturating_mul(stream.len()) > 64 * 1024 * 1024
            {
                return Err(error);
            }
            let mut data = if other.is_empty() {
                stream.to_vec()
            } else {
                graphic_stream::rotate(stream, &kinds, &other, m)?
            };
            for i in text {
                let tm = product(m, matrix(p.objects().get(i)?.matrix()?));
                data = graphic_stream::restyle(
                    &data,
                    &kinds,
                    i,
                    tm.map(|x| x as f32),
                    None,
                    None,
                    text_stream::following(p, i)?,
                )?;
            }
            Ok(data)
        }
    }
}

impl Engine {
    /// Rotate a selection as a single unit around its visible centre. PDF page
    /// rotation is orthogonal and commutes with the requested turn.
    pub fn rotate_elements(
        &self,
        bytes: &Snapshot,
        page: i32,
        elements: &[Element],
        degrees: f32,
    ) -> Result<Snapshot> {
        if elements.is_empty()
            || elements.len() > 4096
            || !degrees.is_finite()
            || degrees.abs() > 360.
            || !self.allows_replacement(bytes)?
        {
            return Err(UNSAFE.into());
        }
        // Only the selected operators are transformed. A verified source has
        // no temporary aliases and no PDFium font regeneration is required.
        let doc = self.structural_source(bytes)?;
        let mut p = doc.pages().get(page)?;
        let view = Self::preview_page(&doc, bytes, page)?;
        if view.read_only || !doc.permissions().can_extract_text_and_graphics()? {
            return Err(UNSAFE.into());
        }
        let groups = self.element_groups(bytes, page)?;
        if elements.len() > 1 {
            layers::validate_complete_groups(&groups, elements)?;
        } else if groups
            .iter()
            .flatten()
            .flat_map(members)
            .any(|i| members(&elements[0]).contains(i))
        {
            return Err("Per ruotare l’intero gruppo seleziona tutti i suoi elementi.".into());
        }
        let mut ids = BTreeSet::new();
        let mut nested = vec![];
        let mut area = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let mut boxes = vec![];
        for element in elements {
            let from = graphics::element_bounds(&view, element)
                .filter(|r| operations::inside(*r))
                .ok_or(UNSAFE)?;
            boxes.push(from);
            for j in 0..2 {
                area[j] = area[j].min(from[j]);
                area[j + 2] = area[j + 2].max(from[j + 2]);
            }
            if let Element::Graphic { indices, children } = element {
                let g = view
                    .graphics
                    .iter()
                    .find(|g| g.indices == *indices && g.children == *children)
                    .ok_or(UNSAFE)?;
                if !children.is_empty() {
                    // A parent-level mask cannot be rotated for just one
                    // child without affecting its siblings.
                    let parent = p.objects().get(indices[0])?;
                    if nested.len() >= 64
                        || parent.get_clip_path().is_some_and(|clip| !clip.is_empty())
                    {
                        return Err(UNSAFE.into());
                    }
                    nested.push(g);
                    continue;
                }
                if g.kind == GraphicKind::Background {
                    if let Some(i) = graphic_detect::shadow(&p, indices[0], from) {
                        ids.insert(i);
                    }
                }
            }
            ids.extend(members(element).iter().copied());
        }
        if degrees % 360. == 0. {
            return Ok(bytes.clone());
        }
        let m = transform(area, degrees);
        if boxes.iter().any(|&r| !operations::inside(rotated(m, r))) {
            return Err(OUTSIDE.into());
        }
        let ids = ids.into_iter().collect::<Vec<_>>();
        let lines = Lines::capture(&p, &ids)?;
        let next = self.change_page(
            bytes,
            page,
            doc.pages().len(),
            nested.is_empty() && !layers::nested_forms(&groups),
            |pdf, id| {
                for g in &nested {
                    graphics::patch_form(pdf, id, &p, g, &[], |data, kinds, parent, frame| {
                        let original = frame.filter(|r| operations::inside(*r)).ok_or(UNSAFE)?;
                        let change = local(matrix(parent), m)?;
                        let obj = p.objects().get(g.indices[0])?;
                        let form = obj.as_x_object_form_object().ok_or(UNSAFE)?;
                        for &child in &g.children {
                            let rect = form.get(child)?.bounds()?.to_rect();
                            let before = [
                                rect.left().value,
                                rect.bottom().value,
                                rect.right().value,
                                rect.top().value,
                            ];
                            graphics::fit_page_form(&p, parent, frame, rotated(change, before))?;
                            if !enclosed(before, original) {
                                return Err(UNSAFE.into());
                            }
                        }
                        graphic_stream::rotate(data, kinds, &g.children, change)
                    })?;
                }
                if !ids.is_empty() {
                    graphics::edit_streams(pdf, id, |data| patch(data, &p, &ids, m))?;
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
            return Err(UNSAFE.into());
        }
        let check = self.open(&next)?;
        let mut saved = check.pages().get(page)?;
        let after = Self::preview_page(&check, &next, page)?;
        if after.items.len() != view.items.len()
            || view.rotation != after.rotation
            || view.origin != after.origin
            || view.points != after.points
        {
            return Err(UNSAFE.into());
        }
        for (element, from) in elements.iter().zip(boxes) {
            let bounds = graphics::element_bounds(&after, element).ok_or(UNSAFE)?;
            if !operations::inside(bounds) {
                return Err(OUTSIDE.into());
            }
            if degrees % 90. == 0.
                && !bounds
                    .into_iter()
                    .zip(rotated(m, from))
                    .all(|(a, b)| (a - b).abs() <= 0.05)
            {
                return Err(UNSAFE.into());
            }
        }
        for &i in &ids {
            verify_object(&p.objects().get(i)?, &saved.objects().get(i)?, m)?;
        }
        for g in &nested {
            let parent = p.objects().get(g.indices[0])?;
            let other = saved.objects().get(g.indices[0])?;
            let inner = parent.as_x_object_form_object().ok_or(UNSAFE)?;
            let result = other.as_x_object_form_object().ok_or(UNSAFE)?;
            let change = local(matrix(parent.matrix()?), m)?;
            for &i in &g.children {
                verify_object(&inner.get(i)?, &result.get(i)?, change)?;
            }
        }
        // Compare both pages with the exact selected operators hidden. The
        // comparison includes originally obscured material under the selection.
        let hide = |test: &mut PdfPage<'_>| -> Result<()> {
            test.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            for g in &nested {
                graphic_render::hidden(test, g)?;
            }
            for &i in &ids {
                test.objects().get(i)?.set_inactive()?;
            }
            Ok(())
        };
        hide(&mut p)?;
        hide(&mut saved)?;
        if Self::display_bitmap(&p)? != Self::display_bitmap(&saved)? {
            return Err(UNSAFE.into());
        }
        drop(saved);
        drop(check);
        lines.follow(self, next, page)
    }
}
