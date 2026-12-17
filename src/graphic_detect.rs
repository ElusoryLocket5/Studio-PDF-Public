//! Unità grafiche selezionabili senza catturare le altre parti della pagina.
use super::*;
#[path = "graphic_shapes.rs"]
mod shapes;
pub(super) use shapes::{curve_bounds, Hit, MAX_VERTICES};

type Bounds = [f32; 4];

fn size([x, y, r, t]: Bounds) -> (f32, f32) {
    (r - x, t - y)
}

fn filled(object: &PdfPageObject<'_>) -> bool {
    object
        .as_path_object()
        .is_some_and(|p| p.fill_mode().is_ok_and(|m| m != PdfPathFillMode::None))
        && object.is_active().unwrap_or(false)
        && object.fill_color().is_ok_and(|c| c.alpha() != 0)
}

fn overlap([x, y, r, t]: Bounds, [l, b, u, h]: Bounds) -> f32 {
    let intersection = (r.min(u) - x.max(l)).max(0.) * (t.min(h) - y.max(b)).max(0.);
    intersection / ((r - x) * (t - y)).max((u - l) * (h - b))
}

// Un'ombra separata ha un solo riempimento traslucido, poco più grande
// del fondo. Accettiamo solo il Form immediatamente sotto il rettangolo.
pub(super) fn shadow(page: &PdfPage<'_>, index: usize, bounds: Bounds) -> Option<usize> {
    let previous = index.checked_sub(1)?;
    let object = page.objects().get(previous).ok()?;
    (overlap(bounds, shadow_bounds(&object)?) > 0.92).then_some(previous)
}

fn shadow_bounds(object: &PdfPageObject<'_>) -> Option<Bounds> {
    let form = object.as_x_object_form_object()?;
    if form.len() != 1 || !object.is_active().ok()? {
        return None;
    }
    let path = form.get(0).ok()?;
    if !filled(&path)
        || path.fill_color().ok()?.alpha() == 255
        || path.as_path_object()?.is_stroked().ok()?
    {
        return None;
    }
    page_bounds(&path, object.matrix().ok()?).ok()
}

type Point = (PdfPathSegmentType, f32, f32);

fn point(segment: PdfPathSegment<'_>) -> Point {
    let (x, y) = segment.point();
    (segment.segment_type(), x.value, y.value)
}

// PDFium può duplicare il punto finale di una curva nel ritaglio.
// Conserviamo i quattro lati e tutti i punti delle quattro curve.
fn outline(points: impl Iterator<Item = Point>) -> Option<Vec<Point>> {
    use PdfPathSegmentType::{BezierTo, LineTo, MoveTo};
    let mut result = Vec::with_capacity(17);
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for (kind, x, y) in points {
        if kind == LineTo && result.last() == Some(&(BezierTo, x, y)) {
            continue;
        }
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        bounds = union(bounds, [x, y, x, y]);
        result.push((kind, x, y));
    }
    let (w, h) = size(bounds);
    if w <= 0.
        || h <= 0.
        || result.len() != 17
        || result[0].0 != MoveTo
        || result.iter().filter(|p| p.0 == LineTo).count() != 4
        || result.iter().filter(|p| p.0 == BezierTo).count() != 12
    {
        return None;
    }
    for (_, x, y) in &mut result {
        *x = (*x - bounds[0]) / w;
        *y = (*y - bounds[1]) / h;
    }
    Some(result)
}

fn same_outline(a: &[Point], b: &[Point]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((ka, x, y), (kb, u, v))| {
            ka == kb && (x - u).abs() <= 0.0002 && (y - v).abs() <= 0.0002
        })
}

// Dopo una modifica, posizione, dimensioni e colore possono essere diversi.
// Il fondo deve però ancora corrispondere al ritaglio della foto successiva.
fn matches_clip(page: &PdfPage<'_>, index: usize) -> Option<bool> {
    let object = page.objects().get(index).ok()?;
    let path = object.as_path_object()?;
    let segments = path.segments();
    if segments.len() != 17 || path.is_stroked().ok()? {
        return None;
    }
    let photo = page.objects().get(index + 1).ok()?;
    let clip = photo.get_clip_path().filter(|c| c.len() == 1)?;
    let mask = clip.get(0).ok()?;
    if !(17..=21).contains(&mask.len()) {
        return None;
    }
    let a = outline(segments.iter().map(point))?;
    let b = outline(mask.iter().map(point))?;
    Some(same_outline(&a, &b))
}

fn background(page: &PdfPage<'_>, items: &[Item], index: usize, page_area: f32) -> bool {
    let bounds = items[index].bounds;
    let (w, h) = size(bounds);
    if w * h > 0.75 * page_area {
        return false;
    }
    if items.get(index + 1).is_some_and(|p| {
        matches!(p.kind, Kind::Image)
            && (overlap(bounds, p.bounds) > 0.72 || matches_clip(page, index) == Some(true))
    }) {
        return true;
    }
    index > 0
        && matches!(items[index - 1].kind, Kind::Other)
        && overlap(bounds, items[index - 1].bounds) > 0.92
        && shadow(page, index, bounds).is_some()
}

// Icona composta da un disco e, sopra, una corona con pittogramma
// ritagliato. La tinta può cambiare. Il tratto di richiamo è separato.
fn ring_icon(page: &PdfPage<'_>, items: &[Item], i: usize, side: f32) -> Option<Graphic> {
    use PdfPathSegmentType::{BezierTo, MoveTo};
    let next = items.get(i + 1)?;
    if !matches!(next.kind, Kind::Path) {
        return None;
    }
    let inner = items[i].bounds;
    let outer = next.bounds;
    let (w, h) = size(outer);
    if w.min(h) < 2.
        || w.max(h) > side * 0.5
        || w.max(h) > w.min(h) * 1.03
        || overlap(inner, outer) < 0.72
        || (inner[0] + inner[2] - outer[0] - outer[2]).abs() > 0.03 * w
        || (inner[1] + inner[3] - outer[1] - outer[3]).abs() > 0.03 * h
        || inner[0] < outer[0]
        || inner[1] < outer[1]
        || inner[2] > outer[2]
        || inner[3] > outer[3]
    {
        return None;
    }
    let base = page.objects().get(i).ok()?;
    let face = page.objects().get(i + 1).ok()?;
    let disc = base.as_path_object()?;
    let ring = face.as_path_object()?;
    if !filled(&base)
        || !filled(&face)
        || disc.is_stroked().ok()?
        || ring.is_stroked().ok()?
        || disc.segments().len() != 13
        || !(29..=512).contains(&ring.segments().len())
    {
        return None;
    }
    let circle = |s: &[Point]| {
        s[0].0 == MoveTo
            && s[1..13].iter().all(|p| p.0 == BezierTo)
            && (s[0].1 - s[12].1).abs() < 0.01
            && (s[0].2 - s[12].2).abs() < 0.01
    };
    let a: Vec<_> = disc.segments().iter().map(point).collect();
    let b: Vec<_> = ring.segments().iter().map(point).collect();
    if a.len() != 13
        || b.len() < 29
        || a.iter()
            .chain(&b)
            .any(|&(_, x, y)| !x.is_finite() || !y.is_finite())
        || !circle(&a)
        || !circle(&b)
        || !circle(&b[13..])
        || b[26].0 != MoveTo
    {
        return None;
    }
    // Il pittogramma deve trovarsi all'interno del foro della corona.
    let hole = b[13..26].iter().fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |r, &(_, x, y)| union(r, [x, y, x, y]),
    );
    if !operations::inside(hole)
        || b[26..]
            .iter()
            .any(|&(_, x, y)| x < hole[0] || y < hole[1] || x > hole[2] || y > hole[3])
    {
        return None;
    }
    Some(Graphic {
        hit: None,
        kind: GraphicKind::Badge,
        bounds: outer,
        indices: vec![i, i + 1],
        children: vec![],
    })
}

// Il simbolo e l'eventuale sigla devono seguire il fondo nell'ordine
// di disegno ed essere interamente interni. Mai estendere a un vicino.
fn badge_len(items: &[Item], page_side: f32) -> Option<usize> {
    let [x, y, r, t] = items[0].bounds;
    let (w, h) = (r - x, t - y);
    if w.min(h) < 6. || w.max(h) > page_side * 0.25 || w.max(h) > w.min(h) * 1.25 {
        return None;
    }
    let mut labelled = false;
    let mut paths = 0;
    for item in &items[1..] {
        let [l, b, u, v] = item.bounds;
        if !(l > x && u < r && b > y && v < t) {
            break;
        }
        match &item.kind {
            Kind::Path => paths += 1,
            Kind::Text(s) if !labelled && s.trim().chars().nth(16).is_none() => labelled = true,
            _ => return None,
        }
        if paths > 64 {
            return None;
        }
    }
    let n = paths + usize::from(labelled);
    (n >= 2).then_some(1 + n)
}

// Un bollino può avere un'ombra, due tracciati coincidenti (fondo e bordo),
// una piccola illustrazione sporgente e più righe di testo inclinate.
fn callout_extent(items: &[Item], side: f32) -> Option<(usize, Bounds)> {
    let [shadow, fill, rim, ..] = items else {
        return None;
    };
    if !matches!(
        (&shadow.kind, &fill.kind, &rim.kind),
        (Kind::Other, Kind::Path, Kind::Path)
    ) {
        return None;
    }
    let circle = fill.bounds;
    let (w, h) = size(circle);
    if !operations::inside(circle)
        || !operations::inside(rim.bounds)
        || w.min(h) < 6.
        || w.max(h) > side * 0.25
        || w.max(h) > 1.15 * w.min(h)
        || overlap(circle, rim.bounds) < 0.995
        || overlap(circle, shadow.bounds) < 0.80
        || union(shadow.bounds, circle) != shadow.bounds
    {
        return None;
    }
    let mut bounds = union(shadow.bounds, rim.bounds);
    let mut n = 3;
    if let Some(Item {
        kind: Kind::Image,
        bounds: image,
        ..
    }) = items.get(n)
    {
        if !operations::inside(*image) || overlap(circle, *image) < 0.5 {
            return None;
        }
        bounds = union(bounds, *image);
        n += 1;
    }
    // Anche gli spazi a larghezza nulla e la seconda passata del testo
    // contornato appartengono alla sequenza di disegno del bollino.
    // Se viene spostato sopra un'altra didascalia, non inglobarla.
    let style = &items.get(n)?.font;
    let mut labels = 0;
    while let Some(Item {
        kind: Kind::Text(text),
        bounds: r,
        font,
        ..
    }) = items.get(n)
    {
        if style != font
            || r[0] < circle[0]
            || r[1] < circle[1]
            || r[2] > circle[2]
            || r[3] > circle[3]
        {
            break;
        }
        if n >= 32 || !r.iter().all(|v| v.is_finite()) || text.trim().chars().nth(48).is_some() {
            return None;
        }
        if !text.trim().is_empty() && operations::inside(*r) {
            labels += 1;
        }
        n += 1;
    }
    (labels >= 2).then_some((n, bounds))
}

fn callout(
    page: &PdfPage<'_>,
    index: usize,
    shadow: &PdfPageObject<'_>,
    items: &[Item],
    side: f32,
) -> Option<Graphic> {
    let (n, bounds) = callout_extent(&items[index..], side)?;
    if overlap(items[index].bounds, shadow_bounds(shadow)?) < 0.99 {
        return None;
    }
    for i in [index + 1, index + 2] {
        let object = page.objects().get(i).ok()?;
        let path = object.as_path_object()?;
        let rim = i == index + 2;
        let segments = path.segments();
        if !object.is_active().ok()?
            || path.is_stroked().ok()? != rim
            || (rim && path.fill_mode().ok()? != PdfPathFillMode::None)
            || (!rim && !filled(&object))
            || segments.len() != 13
            || !segments
                .iter()
                .skip(1)
                .all(|s| s.segment_type() == PdfPathSegmentType::BezierTo)
        {
            return None;
        }
    }
    Some(Graphic {
        hit: None,
        kind: GraphicKind::Badge,
        bounds,
        indices: (index..index + n).collect(),
        children: Vec::new(),
    })
}

fn union(a: Bounds, b: Bounds) -> Bounds {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

// Le coordinate dei tracciati sono locali al Form. Anche con riflessi o
// rotazioni il riquadro di selezione deve seguire tutti e quattro i vertici.
fn page_bounds(child: &PdfPageObject<'_>, matrix: PdfMatrix) -> Result<Bounds> {
    let r = child.bounds()?.to_rect();
    let mut bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for x in [r.left(), r.right()] {
        for y in [r.bottom(), r.top()] {
            let (x, y) = matrix.apply_to_points(x, y);
            bounds = union(bounds, [x.value, y.value, x.value, y.value]);
        }
    }
    Ok(bounds)
}

fn close(a: Bounds, b: Bounds) -> bool {
    let gap = (a[0].max(b[0]) - a[2].min(b[2])).max(a[1].max(b[1]) - a[3].min(b[3]));
    gap <= 0.4 * size(a).1.max(size(b).1)
}

// Un Form può contenere insieme marchi, righe e decorazioni di intestazione
// e piè di pagina. Isoliamo componenti compatte di tracciati pieni contigui.
fn logos(
    object: &PdfPageObject<'_>,
    index: usize,
    side: f32,
    budget: &mut usize,
) -> Result<Vec<Graphic>> {
    let Some(form) = object.as_x_object_form_object() else {
        return Ok(vec![]);
    };
    if form.len() < 2 || form.len() > 128 || form.len() > *budget || !object.is_active()? {
        return Ok(vec![]);
    }
    *budget -= form.len();
    let matrix = object.matrix()?;
    let mut parts = vec![];
    for i in 0..form.len() {
        let child = form.get(i)?;
        if child.as_path_object().is_none() {
            return Ok(vec![]);
        }
        if !filled(&child) {
            continue;
        }
        let bounds = page_bounds(&child, matrix)?;
        if operations::inside(bounds) {
            parts.push((i, bounds));
        }
    }
    Ok(logo_groups(index, side, parts))
}

fn logo_groups(index: usize, side: f32, mut parts: Vec<(usize, Bounds)>) -> Vec<Graphic> {
    let mut out = vec![];
    // Il produttore può scrivere prima le lettere esterne e poi quella centrale.
    while let Some(seed) = parts.pop() {
        let mut group = vec![seed];
        let mut j = 0;
        while j < group.len() {
            let b = group[j].1;
            parts.retain(|&part| {
                if close(b, part.1) {
                    group.push(part);
                    false
                } else {
                    true
                }
            });
            j += 1;
        }
        if group.len() < 2 {
            continue;
        }
        let bounds = group.iter().fold(seed.1, |b, p| union(b, p.1));
        let (w, h) = size(bounds);
        if w.min(h) < 3. || w.max(h) > 0.6 * side {
            continue;
        }
        let mut children: Vec<_> = group.into_iter().map(|p| p.0).collect();
        children.sort_unstable();
        if children.windows(2).all(|p| p[0] + 1 == p[1]) {
            out.push(Graphic {
                hit: None,
                kind: GraphicKind::Logo,
                bounds,
                indices: vec![index],
                children,
            });
        }
    }
    out.sort_by_key(|g| g.children[0]);
    out
}

pub(super) fn detect(page: &PdfPage<'_>, items: &[Item]) -> Result<Vec<Graphic>> {
    let (width, height) = (page.width().value, page.height().value);
    let side = width.min(height);
    let mut out = vec![];
    let mut callouts = vec![];
    let mut budget = 4096;
    let mut skip = 0;
    for (i, item) in items.iter().enumerate() {
        if i < skip || !operations::inside(item.bounds) {
            continue;
        }
        match &item.kind {
            Kind::Other if budget > 0 => {
                let object = page.objects().get(i)?;
                if let Some(group) = callout(page, i, &object, items, side) {
                    skip = i + group.indices.len();
                    callouts.push(group);
                } else if let Ok(components) = logos(&object, i, side, &mut budget) {
                    out.extend(components);
                }
            }
            Kind::Path => {
                if let Some(icon) = ring_icon(page, items, i, side) {
                    skip = i + 2;
                    callouts.push(icon);
                    continue;
                }
                let (kind, n) = if background(page, items, i, width * height) {
                    (GraphicKind::Background, 1)
                } else if let Some(len) = badge_len(&items[i..], side) {
                    (GraphicKind::Badge, len)
                } else {
                    continue;
                };
                if !filled(&page.objects().get(i)?) {
                    continue;
                }
                out.push(Graphic {
                    hit: None,
                    kind,
                    bounds: item.bounds,
                    indices: (i..i + n).collect(),
                    children: vec![],
                });
                skip = i + n;
            }
            _ => (),
        }
    }
    // Una fascia arrotondata può stare sotto una fila di miniature.
    // Non aggregare alla fascia le foto, le didascalie o i loro fondini.
    for (i, item) in items.iter().enumerate() {
        let (w, h) = size(item.bounds);
        if !matches!(item.kind, Kind::Path)
            || h < 12.
            || w < 2.1 * h
            || w * h > 0.35 * width * height
            || !operations::inside(item.bounds)
            || out.iter().any(|g| g.indices.contains(&i))
        {
            continue;
        }
        let obj = page.objects().get(i)?;
        let Some(path) = obj.as_path_object() else {
            continue;
        };
        if path.segments().len() != 17
            || path.is_stroked()?
            || !filled(&obj)
            || outline(path.segments().iter().map(point)).is_none()
        {
            continue;
        }
        out.push(Graphic {
            hit: None,
            kind: GraphicKind::Background,
            bounds: item.bounds,
            indices: vec![i],
            children: vec![],
        });
    }
    out.extend(callouts);
    shapes::append(page, items, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_keeps_draw_order_and_separates_footer() {
        let groups = logo_groups(
            4,
            200.,
            vec![
                (1, [30., 70., 40., 80.]),
                (2, [52., 70., 62., 80.]),
                (3, [41., 70., 51., 80.]),
                (5, [38., 15., 48., 25.]),
                (6, [49., 15., 59., 25.]),
            ],
        );
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].indices, [4]);
        assert_eq!(groups[0].children, [1, 2, 3]);
        assert_eq!(groups[0].bounds, [30., 70., 62., 80.]);
        assert_eq!(groups[1].children, [5, 6]);
    }

    #[test]
    fn logo_never_crosses_an_unrelated_drawing_operation() {
        let groups = logo_groups(
            1,
            200.,
            vec![(1, [30., 70., 40., 80.]), (3, [41., 70., 51., 80.])],
        );
        assert!(groups.is_empty());
    }

    fn item(kind: Kind, bounds: Bounds) -> Item {
        Item {
            kind,
            bounds,
            photo_form: false,
            photo_clipped: false,
            font: None,
        }
    }

    #[test]
    fn badge_stops_after_its_own_symbol_and_label() {
        let mut items = [
            item(Kind::Path, [0., 0., 30., 30.]),
            item(Kind::Path, [5., 10., 25., 27.]),
            item(Kind::Text("IP65".into()), [5., 2., 25., 8.]),
            item(Kind::Path, [31., 0., 61., 30.]),
        ];
        assert_eq!(badge_len(&items, 200.), Some(3));
        items[2].kind = Kind::Text("Un paragrafo non è una sigla".into());
        assert_eq!(badge_len(&items, 200.), None);
        items[2].kind = Kind::Image;
        assert_eq!(badge_len(&items, 200.), None);
    }

    #[test]
    fn callout_includes_spaces_and_outline_passes_but_not_adjacent_caption() {
        let circle = [10., 10., 60., 60.];
        let shade = [8., 8., 62., 62.];
        let mut items = [
            item(Kind::Other, shade),
            item(Kind::Path, circle),
            item(Kind::Path, circle),
            item(Kind::Text("Prima".into()), [24., 38., 46., 47.]),
            item(Kind::Text(String::new()), [46., 47., 46., 47.]),
            item(Kind::Text("Seconda".into()), [18., 25., 52., 34.]),
            item(Kind::Text(String::new()), [18., 25., 52., 34.]),
            item(Kind::Text("Fuori".into()), [22., 2., 42., 9.]),
        ];
        assert_eq!(callout_extent(&items, 300.), Some((7, shade)));
        items[7].bounds = [22., 15., 42., 21.];
        items[7].font = Some(("Altro".into(), 6.));
        assert_eq!(callout_extent(&items, 300.), Some((7, shade)));
        assert_eq!(callout_extent(&items[..5], 300.), None);
        items[2].bounds[0] += 3.;
        assert_eq!(callout_extent(&items, 300.), None);
    }

    #[test]
    fn callout_includes_only_its_overlapping_illustration() {
        let circle = [10., 10., 60., 60.];
        let mut items = [
            item(Kind::Other, [8., 8., 62., 62.]),
            item(Kind::Path, circle),
            item(Kind::Path, circle),
            item(Kind::Image, [1., 11., 58., 72.]),
            item(Kind::Text("Prima".into()), [24., 38., 46., 47.]),
            item(Kind::Text("Seconda".into()), [18., 25., 52., 34.]),
        ];
        assert_eq!(callout_extent(&items, 300.), Some((6, [1., 8., 62., 72.])));
        items[3].bounds = [0., 0., 200., 200.];
        assert_eq!(callout_extent(&items, 300.), None);
        items[3].bounds = [70., 10., 120., 60.];
        assert_eq!(callout_extent(&items, 300.), None);
    }

    #[test]
    fn overlap_requires_comparable_sizes_in_both_directions() {
        let photo = [10., 20., 90., 80.];
        let shadow = [11., 19., 91., 79.];
        let entire_page = [0., 0., 220., 340.];
        assert!(overlap(photo, shadow) > 0.92);
        assert!(overlap(photo, entire_page) < 0.72);
        assert!(overlap(entire_page, photo) < 0.72);
    }

    #[test]
    fn detached_background_requires_same_curves_even_after_resizing() {
        use PdfPathSegmentType::{BezierTo, LineTo, MoveTo};
        let mut path = vec![(MoveTo, 2., 10.)];
        let mut corner = [(1., 10.), (0., 9.), (0., 8.), (0., 2.)];
        for _ in 0..4 {
            for (i, (x, y)) in corner.iter().copied().enumerate() {
                path.push((if i == 3 { LineTo } else { BezierTo }, x, y));
            }
            corner = corner.map(|(x, y)| (10. - y, x));
        }
        let painted = outline(path.iter().copied()).unwrap();
        let mut mask = vec![];
        for (i, (kind, x, y)) in path.iter().copied().enumerate() {
            let (u, v) = (70. + 3. * x, 130. + 5. * y);
            mask.push((kind, u, v));
            if i % 4 == 3 {
                mask.push((LineTo, u, v));
            }
        }
        let clip = outline(mask.iter().copied()).unwrap();
        assert!(same_outline(&painted, &clip));
        mask[1].1 += 0.25;
        let other = outline(mask.into_iter()).unwrap();
        assert!(!same_outline(&painted, &other));
        assert!(outline(path.iter().copied().skip(1)).is_none());
        assert!(outline(path.into_iter().map(|(k, x, _)| (k, x, 0.))).is_none());
    }
}
