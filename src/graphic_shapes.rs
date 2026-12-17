//! Forme indipendenti. Il contorno campionato serve solo per il puntatore:
//! le modifiche continuano a usare i tracciati vettoriali originali.
use super::*;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Hit {
    points: Vec<[f32; 2]>,
    interior: bool,
    radius: f32,
    masks: Vec<Hit>,
}

impl Hit {
    fn contains(&self, [x, y]: [f32; 2], tolerance: f32) -> bool {
        let mut inside = false;
        for segment in self.points.windows(2) {
            let [u, v] = segment[0];
            let [r, t] = segment[1];
            let (dx, dy) = (r - u, t - v);
            if self.radius >= 0. {
                let d = dx * dx + dy * dy;
                let k = if d == 0. {
                    0.
                } else {
                    (((x - u) * dx + (y - v) * dy) / d).clamp(0., 1.)
                };
                if (x - u - k * dx).hypot(y - v - k * dy) <= self.radius + tolerance {
                    return true;
                }
            }
            if self.interior && (v > y) != (t > y) && x < u + (y - v) * dx / dy {
                inside = !inside;
            }
        }
        inside
    }
}

pub(crate) const MAX_VERTICES: usize = 2_097_152;

impl Graphic {
    pub fn path_storage(&self) -> usize {
        fn extra(h: &Hit) -> usize {
            h.points.capacity() * size_of::<[f32; 2]>()
                + h.masks.capacity() * size_of::<Hit>()
                + h.masks.iter().map(extra).sum::<usize>()
        }
        (self.children.capacity() + self.indices.capacity()) * size_of::<usize>()
            + self.hit.as_ref().map_or(0, extra)
    }

    pub(crate) fn contour_mut(&mut self) -> Option<&mut Vec<[f32; 2]>> {
        self.hit.as_mut().map(|hit| &mut hit.points)
    }

    pub fn hit_test(&self, p: [f32; 2], tolerance: f32) -> bool {
        let [l, b, r, t] = self.bounds;
        let s = if self.hit.is_some() { tolerance } else { 0. };
        p[0] >= l - s
            && p[0] <= r + s
            && p[1] >= b - s
            && p[1] <= t + s
            && self.hit.as_ref().is_none_or(|hit| {
                hit.contains(p, s) && hit.masks.iter().all(|mask| mask.contains(p, 0.))
            })
    }
}

// PDFium include nell'ingombro anche le maniglie delle curve. Per una
// cubica indipendente bastano estremi e zeri della derivata sui due assi.
fn extent([a, b, c, d]: [f32; 4]) -> [f32; 2] {
    let [a, b, c, d] = [a, b, c, d].map(f64::from);
    let mut lo = a.min(d);
    let mut hi = a.max(d);
    let mut include = |t: f64| {
        if t > 0. && t < 1. {
            let u = 1. - t;
            let v = u * u * u * a + 3. * u * t * (u * b + t * c) + t * t * t * d;
            lo = lo.min(v);
            hi = hi.max(v);
        }
    };
    let (x, y, z) = (d - a + 3. * (b - c), 2. * (a - 2. * b + c), b - a);
    if x == 0. {
        if y != 0. {
            include(-z / y);
        }
    } else {
        let discr = y * y - 4. * x * z;
        if discr >= 0. {
            let q = -0.5 * (y + discr.sqrt().copysign(y));
            include(q / x);
            if q != 0. {
                include(z / q);
            }
        }
    }
    [lo as f32, hi as f32]
}

pub(crate) fn curve_bounds(object: &PdfPageObject<'_>) -> Option<Bounds> {
    use PdfPathSegmentType::{BezierTo, MoveTo};
    let path = object.as_path_object()?;
    if path.segments().len() != 4 || !path.is_stroked().ok()? {
        return None;
    }
    let m = object.matrix().ok()?;
    let mut points = [[0.; 2]; 4];
    let path_segments = path.segments();
    let mut segments = path_segments.iter();
    for (i, p) in points.iter_mut().enumerate() {
        let seg = segments.next()?;
        if seg.segment_type() != if i == 0 { MoveTo } else { BezierTo } || seg.is_close() {
            return None;
        }
        let (x, y) = seg.point();
        let (x, y) = m.apply_to_points(x, y);
        *p = [x.value, y.value];
    }
    let [l, r] = extent(points.map(|p| p[0]));
    let [b, t] = extent(points.map(|p| p[1]));
    // La semidiagonale include anche le estremità quadrate del tratto.
    let width = object.stroke_width().ok()?.value * std::f32::consts::FRAC_1_SQRT_2;
    let dx = width * m.a().hypot(m.c());
    let dy = width * m.b().hypot(m.d());
    let bounds = [l - dx, b - dy, r + dx, t + dy];
    operations::inside(bounds).then_some(bounds)
}

// Un solo contorno, senza fori o sottotracciati disgiunti.
fn flatten(points: &[Point]) -> Option<Vec<[f32; 2]>> {
    use PdfPathSegmentType::{BezierTo, LineTo, MoveTo};
    let [(MoveTo, x, y), rest @ ..] = points else {
        return None;
    };
    let mut rest = rest;
    let mut out = vec![[*x, *y]];
    let steps = if points.len() == 4 { 64 } else { 16 };
    while !rest.is_empty() {
        match rest {
            [(LineTo, x, y), tail @ ..] => {
                out.push([*x, *y]);
                rest = tail;
            }
            [(BezierTo, x1, y1), (BezierTo, x2, y2), (BezierTo, x3, y3), tail @ ..] => {
                let [x, y] = *out.last()?;
                for i in 1..=steps {
                    let t = i as f32 / steps as f32;
                    let u = 1. - t;
                    let coord = |a: f32, b: f32, c: f32, d: f32| {
                        u * u * u * a + 3. * u * t * (u * b + t * c) + t * t * t * d
                    };
                    out.push([coord(x, *x1, *x2, *x3), coord(y, *y1, *y2, *y3)]);
                }
                rest = tail;
            }
            _ => return None,
        }
    }
    Some(out)
}

// Un contorno dipinto seguito da forme sotto la stessa maschera.
// Il motore verifica anche che q e Q isolino tutta la sequenza.
fn same_mask(obj: &PdfPageObject<'_>, points: &[Point]) -> bool {
    let Some(clip) = obj.get_clip_path().filter(|c| c.len() == 1) else {
        return false;
    };
    let Ok(curve) = clip.get(0) else {
        return false;
    };
    curve.len() as usize == points.len()
        && curve
            .iter()
            .map(point)
            .zip(points)
            .all(|((k, x, y), p)| k == p.0 && (x - p.1).abs() < 0.002 && (y - p.2).abs() < 0.002)
}

// I ritagli sono cumulativi. Se non possiamo ricostruire anche una
// sola maschera, non rendiamo cliccabile il suo rettangolo d'ingombro.
fn masks(clip: &PdfClipPath<'_>, budget: &mut usize) -> Option<Vec<Hit>> {
    if clip.len() > 64 {
        return None;
    }
    let mut out = vec![];
    for i in clip.as_range() {
        let segments = clip.get(i).ok()?;
        let n = segments.len() as usize;
        if !(3..=64).contains(&n) {
            return None;
        }
        *budget = budget.checked_sub(n)?;
        let points: Vec<_> = segments.iter().map(point).collect();
        if points.len() != n
            || points
                .iter()
                .any(|(_, x, y)| !x.is_finite() || !y.is_finite())
        {
            return None;
        }
        let mut points = flatten(&points)?;
        if points.first() != points.last() {
            points.push(points[0]);
        }
        out.push(Hit {
            points,
            interior: true,
            radius: 0.,
            masks: vec![],
        });
    }
    Some(out)
}

enum Target<'a> {
    Independent(&'a [bool]),
    GroupMember(&'a mut usize),
}

fn shape(page: &PdfPage<'_>, items: &[Item], i: usize, target: Target<'_>) -> Option<Graphic> {
    let o = page.objects().get(i).ok()?;
    let path = o.as_path_object()?;
    if !o.is_active().ok()? || !(2..=64).contains(&path.segments().len()) {
        return None;
    }
    let clip = o.get_clip_path().filter(|c| !c.is_empty());
    let (occupied, masks) = match (target, clip) {
        (Target::Independent(occupied), None) => (Some(occupied), vec![]),
        (Target::GroupMember(budget), Some(clip)) => (None, masks(&clip, budget)?),
        (Target::GroupMember(_), None) => (None, vec![]),
        _ => return None,
    };
    let fill = filled(&o);
    let stroke = path.is_stroked().ok()? && o.stroke_color().ok()?.alpha() != 0;
    if !fill && !stroke {
        return None;
    }
    let matrix = o.matrix().ok()?;
    let points: Vec<_> = path
        .segments()
        .iter()
        .map(|s| {
            let (x, y) = s.point();
            let (x, y) = matrix.apply_to_points(x, y);
            (s.segment_type(), x.value, y.value)
        })
        .collect();
    if points.len() != path.segments().len() as usize
        || points
            .iter()
            .any(|(_, x, y)| !x.is_finite() || !y.is_finite())
    {
        return None;
    }
    let mut contour = flatten(&points)?;
    let mut end = i + 1;
    if let Some(occupied) = occupied.filter(|_| contour.first() == contour.last()) {
        while let Some(item) = items.get(end) {
            if !matches!(item.kind, Kind::Path) {
                break;
            }
            let next = page.objects().get(end).ok()?;
            if !same_mask(&next, &points) {
                break;
            }
            if occupied[end]
                || !filled(&next)
                || next.as_path_object()?.is_stroked().ok()?
                || end - i > 256
            {
                return None;
            }
            end += 1;
        }
    }
    let interior = fill || end > i + 1;
    if (interior || path.segments().iter().last()?.is_close()) && contour.first() != contour.last()
    {
        contour.push(contour[0]);
    }
    let radius = if stroke {
        0.5 * o.stroke_width().ok()?.value
            * matrix
                .a()
                .hypot(matrix.b())
                .max(matrix.c().hypot(matrix.d()))
    } else {
        -1.
    };
    if !radius.is_finite() {
        return None;
    }
    Some(Graphic {
        kind: GraphicKind::Shape,
        bounds: curve_bounds(&o).unwrap_or(items[i].bounds),
        indices: (i..end).collect(),
        children: vec![],
        hit: Some(Hit {
            points: contour,
            interior,
            radius,
            masks,
        }),
    })
}

impl Engine {
    /// Solo per individuare un gruppo esistente. Questi tracciati non
    /// vengono aggiunti alle forme modificabili singolarmente.
    pub fn grouped_path_targets(
        &self,
        bytes: &[u8],
        page: i32,
        items: &[Item],
        groups: &[Vec<Element>],
    ) -> Result<Vec<Graphic>> {
        let mut ids = groups
            .iter()
            .flatten()
            .filter_map(|e| match e {
                Element::Item(i) if items.get(*i).is_some_and(|o| matches!(o.kind, Kind::Path)) => {
                    Some(*i)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(vec![]);
        }
        ids.sort_unstable();
        ids.dedup();
        let doc = self.open(bytes)?;
        let p = doc.pages().get(page)?;
        let mut budget = 32_768;
        Ok(ids
            .into_iter()
            .rev()
            .take(32_768)
            .filter_map(|i| shape(&p, items, i, Target::GroupMember(&mut budget)))
            .collect())
    }
}

pub(super) fn append(page: &PdfPage<'_>, items: &[Item], out: &mut Vec<Graphic>) {
    if !(0..=1024).contains(&page.annotations().len()) {
        return;
    }
    let mut fields = Vec::new();
    for a in page.annotations().iter() {
        if matches!(
            a.annotation_type(),
            PdfPageAnnotationType::Widget
                | PdfPageAnnotationType::XfaWidget
                | PdfPageAnnotationType::Unknown
        ) {
            let Ok(b) = a.bounds() else {
                return;
            };
            fields.push([
                b.left().value,
                b.bottom().value,
                b.right().value,
                b.top().value,
            ]);
        }
    }
    let mut occupied = vec![false; items.len()];
    for g in out.iter() {
        for &i in &g.indices {
            occupied[i] = true;
        }
    }
    // A dense CAD sheet can contain tens of thousands of short lines.
    // Charge for actual contour complexity as well as native object lookups.
    let mut left = 65_536;
    let mut vertices = MAX_VERTICES;
    for (i, item) in items.iter().enumerate() {
        if left == 0 {
            break;
        }
        if occupied[i]
            || !matches!(item.kind, Kind::Path)
            || !operations::inside(item.bounds)
            || fields.iter().any(|f| overlap(*f, item.bounds) > 0.65)
        {
            continue;
        }
        left -= 1;
        if let Some(g) = shape(page, items, i, Target::Independent(&occupied)) {
            let points = g.hit.as_ref().map_or(0, |h| h.points.len());
            let Some(remaining) = vertices.checked_sub(points) else {
                break;
            };
            vertices = remaining;
            for &j in &g.indices {
                occupied[j] = true;
            }
            out.push(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PdfPathSegmentType::{BezierTo, LineTo, MoveTo};

    #[test]
    fn a_rotated_frame_does_not_capture_its_empty_interior() {
        let hit = Hit {
            points: vec![[10., 0.], [20., 10.], [10., 20.], [0., 10.], [10., 0.]],
            interior: false,
            radius: 0.5,
            masks: vec![],
        };
        assert!(hit.contains([5., 5.], 1.));
        assert!(!hit.contains([10., 10.], 1.));
        assert!(!hit.contains([2., 2.], 1.));
        let filled = Hit {
            interior: true,
            ..hit
        };
        assert!(filled.contains([10., 10.], 1.));
        assert!(!filled.contains([2., 2.], 1.));
    }

    #[test]
    fn curve_bounds_use_actual_extrema() {
        assert_eq!(extent([0., 40., 40., 0.]), [0., 30.]);
        assert_eq!(extent([0., 0., 0., 0.]), [0., 0.]);
        assert_eq!(extent([0., 0., 4., 4.]), [0., 4.]);
        let [lo, hi] = extent([10., 70., -50., 10.]);
        assert!((lo + 7.320508).abs() < 0.00001);
        assert!((hi - 27.320508).abs() < 0.00001);
    }

    #[test]
    fn bezier_control_points_are_not_click_targets() {
        let points = flatten(&[
            (MoveTo, 0., 0.),
            (BezierTo, 0., 40.),
            (BezierTo, 40., 40.),
            (BezierTo, 40., 0.),
        ])
        .unwrap();
        let hit = Hit {
            points,
            interior: false,
            radius: 0.5,
            masks: vec![],
        };
        assert!(hit.contains([20., 30.], 1.));
        assert!(!hit.contains([0., 40.], 1.));
        assert!(!hit.contains([20., 10.], 1.));
        assert!(flatten(&[(MoveTo, 0., 0.), (BezierTo, 1., 1.)]).is_none());
        assert!(flatten(&[(MoveTo, 0., 0.), (LineTo, 1., 1.), (MoveTo, 3., 0.)]).is_none());
    }
}
