//! Guide temporanee per lo spostamento. Tutte le distanze sono sullo
//! schermo, così lo zoom cambia la precisione sul foglio, non la soglia.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const TOLERANCE: f32 = 4.;
const MIN_GAP: f32 = 7.;

pub(super) struct Guides(Vec<Rect>);

#[derive(Clone, Copy)]
enum Mark {
    Line { at: f32, reference: Rect },
    Gaps { spans: [[f32; 2]; 2], lane: f32 },
}

#[derive(Clone, Copy)]
struct Match {
    shift: f32,
    priority: u8,
    mark: Mark,
    gaps: Option<Mark>,
}

impl Guides {
    /// Si prepara una sola volta per gesto. Un gruppo o una grafica
    /// composita forniscono un riferimento unico, mai i pezzi interni.
    pub(super) fn capture(view: &View, canvas: &Canvas, moving: Vec<Element>) -> Self {
        let moving: BTreeSet<_> = moving.into_iter().collect();
        let mut objects = BTreeMap::new();
        let mut pieces = vec![false; view.items.len()];
        for g in &view.graphics {
            for &i in &g.indices {
                if let Some(piece) = pieces.get_mut(i) {
                    *piece = true;
                }
            }
            if !g
                .indices
                .iter()
                .any(|&i| moving.contains(&Element::Item(i)))
            {
                objects.insert(g.element(), canvas.screen(g.bounds));
            }
        }
        for (i, item) in view.items.iter().enumerate() {
            if !pieces[i]
                && !matches!(item.kind, Kind::Other)
                && !matches!(&item.kind, Kind::Text(s) if s.trim().is_empty())
            {
                objects.insert(Element::Item(i), canvas.screen(item.bounds));
            }
        }
        let mut references = Vec::new();
        for group in &view.groups {
            let bounds = group
                .iter()
                .filter_map(|e| objects.remove(e))
                .reduce(Rect::union);
            if let Some(r) = bounds.filter(|_| group.iter().all(|e| !moving.contains(e))) {
                references.push(r);
            }
        }
        for element in moving {
            objects.remove(&element);
        }
        references.extend(objects.into_values());
        references.retain(|r| {
            r.is_finite()
                && r.is_positive()
                && canvas.rect.intersects(*r)
                && !r.contains_rect(canvas.rect.shrink(1.))
        });
        Self(references)
    }

    /// References for pictures that have moved on screen but have not yet
    /// been committed to the current PDF revision.
    pub(super) fn include_placements(
        &mut self,
        canvas: &Canvas,
        rects: impl Iterator<Item = Rect>,
    ) {
        self.0.extend(rects.filter(|r| {
            r.is_finite()
                && r.is_positive()
                && canvas.rect.intersects(*r)
                && !r.contains_rect(canvas.rect.shrink(1.))
        }));
    }

    pub(super) fn snap(
        &self,
        painter: &Painter,
        page: Rect,
        bounds: Rect,
        shift: Vec2,
        draw: bool,
    ) -> Vec2 {
        let to = bounds.translate(shift);
        let matches = [0, 1].map(|axis| self.best(page, to, axis, shift[axis]));
        let mut delta = shift;
        for (axis, m) in matches.iter().enumerate() {
            if let Some(m) = m {
                delta[axis] += m.shift;
            }
        }
        if draw {
            let painter = painter.with_clip_rect(page.expand(1.));
            for (axis, m) in matches.into_iter().enumerate() {
                if let Some(m) = m {
                    m.mark.paint(&painter, axis, bounds.translate(delta));
                    if let Some(gaps) = m.gaps {
                        gaps.paint(&painter, axis, bounds.translate(delta));
                    }
                }
            }
        }
        delta
    }

    fn best(&self, page: Rect, to: Rect, axis: usize, movement: f32) -> Option<Match> {
        let cross = 1 - axis;
        let lo = to.min[axis];
        let hi = to.max[axis];
        let mid = to.center()[axis];
        let mut best: Option<Match> = None;
        let mut offer = |shift: f32, priority, mark| {
            if shift.abs() > TOLERANCE
                || (movement == 0. && shift != 0.)
                || lo + shift < page.min[axis] - 0.01
                || hi + shift > page.max[axis] + 0.01
            {
                return;
            }
            // Una distribuzione simmetrica può coincidere con il centro
            // della pagina. In quel caso si vedono sia l'asse sia gli spazi.
            if let Some(m) = &mut best {
                if matches!(mark, Mark::Gaps { .. })
                    && matches!(m.mark, Mark::Line { .. })
                    && (m.shift - shift).abs() < 0.001
                {
                    m.gaps = Some(mark);
                    return;
                }
            }
            if best.is_none_or(|m| (shift.abs(), priority) < (m.shift.abs(), m.priority)) {
                best = Some(Match {
                    shift,
                    priority,
                    mark,
                    gaps: None,
                });
            }
        };
        let mut align = |reference: Rect, priority| {
            for (from, at) in [
                (lo, reference.min[axis]),
                (mid, reference.center()[axis]),
                (hi, reference.max[axis]),
            ] {
                offer(at - from, priority, Mark::Line { at, reference });
            }
        };
        align(page, 0);
        // I due vicini per lato bastano per centrare un oggetto tra
        // altri due o prolungare una sequenza. Nessuna scansione a coppie.
        let mut previous = [None; 2];
        let mut following = [None; 2];
        for &r in &self.0 {
            align(r, 2);
            if r.max[cross] <= to.min[cross] || r.min[cross] >= to.max[cross] {
                continue;
            }
            if r.max[axis] <= lo {
                neighbor(&mut previous, r, |r| lo - r.max[axis]);
            } else if r.min[axis] >= hi {
                neighbor(&mut following, r, |r| r.min[axis] - hi);
            }
        }
        let mut gaps = |a: Rect, b: Rect, shift: f32, spans: [[f32; 2]; 2]| {
            let top = to.min[cross].max(a.min[cross]).max(b.min[cross]);
            let bottom = to.max[cross].min(a.max[cross]).min(b.max[cross]);
            if top < bottom && spans.iter().all(|[l, r]| r - l >= MIN_GAP) {
                offer(
                    shift,
                    1,
                    Mark::Gaps {
                        spans,
                        lane: (top + bottom) * 0.5,
                    },
                );
            }
        };
        if let (Some(a), Some(b)) = (previous[0], following[0]) {
            let d = (a.max[axis] + b.min[axis]) * 0.5 - mid;
            gaps(a, b, d, [[a.max[axis], lo + d], [hi + d, b.min[axis]]]);
        }
        if let [Some(a), Some(b)] = previous {
            let d = a.min[axis] - b.max[axis] - (lo - a.max[axis]);
            gaps(a, b, d, [[b.max[axis], a.min[axis]], [a.max[axis], lo + d]]);
        }
        if let [Some(a), Some(b)] = following {
            let d = a.min[axis] - hi - (b.min[axis] - a.max[axis]);
            gaps(a, b, d, [[hi + d, a.min[axis]], [a.max[axis], b.min[axis]]]);
        }
        // Due elementi ai lati opposti del foglio con margini speculari.
        if let ([Some(a), None], [None, None]) = (previous, following) {
            let d = page.max[axis] - hi - (a.min[axis] - page.min[axis]);
            gaps(
                a,
                page,
                d,
                [[page.min[axis], a.min[axis]], [hi + d, page.max[axis]]],
            );
        }
        if let ([None, None], [Some(b), None]) = (previous, following) {
            let d = page.max[axis] - b.max[axis] - (lo - page.min[axis]);
            gaps(
                b,
                page,
                d,
                [[page.min[axis], lo + d], [b.max[axis], page.max[axis]]],
            );
        }
        best
    }
}

fn neighbor(pair: &mut [Option<Rect>; 2], r: Rect, distance: impl Fn(Rect) -> f32) {
    if pair[0].is_none_or(|a| distance(r) < distance(a)) {
        pair[1] = pair[0].replace(r);
    } else if pair[1].is_none_or(|b| distance(r) < distance(b)) {
        pair[1] = Some(r);
    }
}

impl Mark {
    fn paint(self, p: &Painter, axis: usize, dest: Rect) {
        let point = |x, y| if axis == 0 { pos2(x, y) } else { pos2(y, x) };
        let clip = p.clip_rect();
        let cross = 1 - axis;
        if !clip.is_positive() {
            return;
        }
        for stroke in [
            Stroke::new(2.5_f32, Color32::from_white_alpha(205)),
            Stroke::new(1.25_f32, Color32::from_rgb(196, 23, 111)),
        ] {
            match self {
                Mark::Line { at, reference } => {
                    let r = dest.union(reference).expand(5.).intersect(clip);
                    if r.is_positive() && (clip.min[axis]..=clip.max[axis]).contains(&at) {
                        let ends = [point(at, r.min[cross]), point(at, r.max[cross])];
                        p.extend(Shape::dashed_line(&ends, stroke, 5., 3.));
                    }
                }
                Mark::Gaps { spans, lane } => {
                    for [lo, hi] in spans {
                        p.line_segment([point(lo, lane), point(hi, lane)], stroke);
                        for x in [lo, hi] {
                            p.line_segment([point(x, lane - 4.), point(x, lane + 4.)], stroke);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    }

    #[test]
    fn gli_assi_del_foglio_agganciano_solo_entro_quattro_punti_schermo() {
        let guides = Guides(vec![]);
        for zoom in [0.4, 1., 3., 12.] {
            let page = rect(14., -50., 600. * zoom, 800. * zoom);
            let to = Rect::from_center_size(page.center() + vec2(4., -4.5), vec2(80., 30.) * zoom);
            assert_eq!(guides.best(page, to, 0, 40.).unwrap().shift, -4.);
            assert!(guides.best(page, to, 1, 13.).is_none());
            assert!(guides.best(page, to, 0, 0.).is_none());
            let near_left = rect(11., 20., 80., 24.);
            assert_eq!(guides.best(page, near_left, 0, -23.).unwrap().shift, 3.);
        }
    }

    #[test]
    fn sceglie_bordo_e_centro_piu_vicini_anche_con_dimensioni_diverse() {
        let page = rect(0., 0., 300., 400.);
        let guides = Guides(vec![rect(78., 32., 40., 24.), rect(80., 250., 48., 34.)]);
        let to = rect(81., 39., 12., 12.);
        assert_eq!(guides.best(page, to, 0, 7.).unwrap().shift, -1.);
        assert_eq!(guides.best(page, to, 1, 20.).unwrap().shift, -1.);
        let outside = rect(130., 150., 12., 12.);
        assert!(guides.best(page, outside, 0, 17.).is_none());
    }

    #[test]
    fn distribuisce_orientamenti_e_larghezze_diverse_senza_saltare_di_riga() {
        let page = rect(0., 0., 300., 400.);
        let guides = Guides(vec![rect(20., 50., 30., 20.), rect(120., 47., 50., 25.)]);
        for (x, shift, expected) in [
            (72., 3., [[50., 75.], [95., 120.]]),
            (242., -2., [[50., 120.], [170., 240.]]),
        ] {
            let m = guides.best(page, rect(x, 55., 20., 10.), 0, 21.).unwrap();
            assert_eq!(m.shift, shift);
            let Mark::Gaps { spans, .. } = m.mark else {
                panic!("Intervalli mancanti")
            };
            assert_eq!(spans, expected);
        }
        assert!(guides
            .best(page, rect(72., 100., 20., 10.), 0, 21.)
            .is_none());
        let column = Guides(vec![rect(20., 105., 30., 20.), rect(20., 150., 30., 20.)]);
        let above = column
            .best(page, rect(22., 63., 20., 20.), 1, -32.)
            .unwrap();
        assert_eq!(above.shift, -3.);
    }

    #[test]
    fn margini_speculari_e_spazi_uguali_sull_asse_centrale() {
        let page = rect(0., 0., 300., 400.);
        let mut guides = Guides(vec![rect(22., 40., 68., 30.)]);
        let side = guides
            .best(page, rect(230., 39., 45., 23.), 0, 10.)
            .unwrap();
        assert_eq!(side.shift, 3.);
        assert!(matches!(side.mark, Mark::Gaps { .. }));
        guides.0.push(rect(210., 40., 40., 30.));
        let middle = guides
            .best(page, rect(142., 44., 20., 22.), 0, -8.)
            .unwrap();
        assert_eq!(middle.shift, -2.);
        assert!(matches!(middle.mark, Mark::Line { at: 150., .. }));
        assert!(matches!(middle.gaps, Some(Mark::Gaps { .. })));
    }
}
