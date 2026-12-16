//! Icone su griglia logica 20 × 20. Simboli e lettere sono tracciati:
//! non dipendono da font installati, metrica del testo o scala Retina.
use eframe::egui::*;

// Arrotonda ogni vertice passando per una breve curva quadratica tangente ai due
// tratti. Limitare il raccordo a metà del tratto evita gli incroci sulle pieghe.
fn draw_path(p: &Painter, vertices: &[Pos2], radius: f32, stroke: Stroke) {
    let closed = vertices.first() == vertices.last();
    let n = vertices.len() - usize::from(closed);
    let mut points = Vec::with_capacity(n * 4);
    for (i, &v) in vertices[..n].iter().enumerate() {
        if !closed && (i == 0 || i + 1 == n) {
            points.push(v);
            continue;
        }
        let prev = vertices[(i + n - 1) % n] - v;
        let next = vertices[(i + 1) % n] - v;
        let r = radius.min(0.49 * prev.length().min(next.length()));
        let start = prev.normalized() * r;
        let end = next.normalized() * r;
        for t in [0_f32, 1. / 3., 2. / 3., 1.] {
            points.push(v + start * (1. - t).powi(2) + end * t.powi(2));
        }
    }
    if closed {
        p.add(Shape::closed_line(points, stroke));
    } else {
        for &v in [vertices.first().unwrap(), vertices.last().unwrap()] {
            p.circle_filled(v, stroke.width * 0.49, stroke.color);
        }
        p.add(Shape::line(points, stroke));
    }
}

// Il colore è riservato alle scorciatoie Home. La barra mantiene i colori
// degli stati di accessibilità, selezione e disponibilità del comando.
fn home_tint(name: &str, dark: bool) -> Color32 {
    let (day, night) = match name {
        "open" => ([21, 106, 181], [108, 195, 255]),
        "file" => ([195, 52, 61], [255, 132, 126]),
        "combine" => ([106, 71, 180], [185, 160, 255]),
        "new" => ([0, 119, 124], [85, 217, 206]),
        "word" => ([26, 91, 188], [130, 182, 255]),
        "excel" => ([11, 124, 80], [98, 217, 158]),
        "comment" => ([181, 94, 5], [255, 190, 88]),
        "lock" => ([173, 66, 34], [255, 153, 98]),
        "batch" => ([73, 87, 178], [160, 171, 255]),
        _ => ([77, 87, 104], [206, 216, 231]),
    };
    let [r, g, b] = if dark { night } else { day };
    Color32::from_rgb(r, g, b)
}

pub fn icon(p: &Painter, name: &str, c: Pos2, s: f32, col: Color32) {
    let tile = name.starts_with("tile-");
    let name = name.strip_prefix("tile-").unwrap_or(name);
    let col = if tile && col != super::BLUE {
        home_tint(name, super::appearance::dark(p.ctx()))
    } else {
        super::appearance::ui_color(p.ctx(), col)
    };
    // Il margine include il semitratto, i cappucci e un bordo antialias.
    let width = (s * 0.066 + 0.12).clamp(1.05, 2.1);
    let u = (s - width - 1.3).max(0.) / 20.;
    let pt = |x: i16, y: i16| c + vec2(f32::from(x - 10), f32::from(y - 10)) * u;
    let stroke = Stroke::new(width, col);
    let soft = col.gamma_multiply(if tile { 0.14 } else { 0.065 });
    let trace = |pts: &[(i16, i16)], curve: f32, pen: Stroke| {
        let coords: Vec<_> = pts.iter().map(|&(x, y)| pt(x, y)).collect();
        draw_path(p, &coords, curve * u, pen);
    };
    let path = |pts: &[(i16, i16)]| trace(pts, 1.15, stroke);
    let line = |x, y, a, b| {
        let ends = [pt(x, y), pt(a, b)];
        p.line_segment(ends, stroke);
        for v in ends {
            p.circle_filled(v, width * 0.46, col);
        }
    };
    let rect = |x, y, a, b, k: i16| {
        p.rect_stroke(
            Rect::from_min_max(pt(x, y), pt(a, b)),
            (u * f32::from(k)).round().max(1.) as u8,
            stroke,
            StrokeKind::Middle,
        );
    };
    let tint = |x, y, a, b, k: i16| {
        p.rect_filled(
            Rect::from_min_max(pt(x, y), pt(a, b)),
            (u * f32::from(k)).round() as u8,
            soft,
        );
    };
    let circle = |x, y, r: f32| {
        p.circle_stroke(pt(x, y), r * u, stroke);
    };
    let dot = |x, y| {
        p.circle_filled(pt(x, y), 1.24 * u, col);
    };
    let page = || {
        if tile {
            tint(3, 1, 17, 19, 3);
        }
        rect(3, 1, 17, 19, 3);
    };
    let plus = |x, y| {
        line(x - 4, y, x + 4, y);
        line(x, y - 4, x, y + 4);
    };
    let lines = || {
        line(6, 6, 14, 6);
        line(6, 10, 12, 10);
        line(6, 14, 10, 14);
    };
    match name {
        "file" => {
            trace(&[(3, 9), (3, 1), (12, 1), (17, 6), (17, 9)], 2., stroke);
            path(&[(12, 1), (12, 6), (17, 6)]);
            p.rect_filled(
                Rect::from_min_max(pt(1, 9), pt(19, 19)),
                (2. * u).round() as u8,
                col,
            );
            let ink = Stroke::new(
                (1.02 * u).max(0.85),
                if (3 * u16::from(col.r()) + 6 * u16::from(col.g()) + u16::from(col.b())) > 1350 {
                    Color32::from_gray(27)
                } else {
                    Color32::WHITE
                },
            );
            trace(&[(4, 16), (4, 12), (7, 12), (7, 14), (4, 14)], 0.55, ink);
            trace(
                &[
                    (9, 12),
                    (11, 12),
                    (12, 13),
                    (12, 15),
                    (11, 16),
                    (9, 16),
                    (9, 12),
                ],
                0.55,
                ink,
            );
            trace(&[(14, 16), (14, 12), (17, 12)], 0.25, ink);
            trace(&[(14, 14), (16, 14)], 0., ink);
        }
        "combine" => {
            trace(&[(4, 16), (1, 16), (1, 1), (13, 1), (13, 4)], 2., stroke);
            tint(5, 5, 19, 19, 3);
            rect(5, 5, 19, 19, 3);
            line(9, 10, 15, 10);
            line(9, 14, 13, 14);
        }
        "new" => {
            page();
            plus(10, 10);
        }
        "batch" => {
            tint(1, 1, 19, 12, 2);
            rect(1, 1, 19, 12, 2);
            line(4, 5, 15, 5);
            line(4, 8, 11, 8);
            line(3, 15, 17, 15);
            line(5, 18, 15, 18);
        }
        "settings" => {
            p.circle_filled(c, 7.5 * u, soft);
            let mut gear = (0..8)
                .flat_map(|i| {
                    [-0.27, -0.17, 0.17, 0.27]
                        .into_iter()
                        .zip([7.5, 9.5, 9.5, 7.5])
                        .map(move |(offset, r)| {
                            c + Vec2::angled((i as f32 + offset) * std::f32::consts::FRAC_PI_4)
                                * r
                                * u
                        })
                })
                .collect::<Vec<_>>();
            gear.push(gear[0]);
            draw_path(p, &gear, 0.6 * u, stroke);
            circle(10, 10, 3.3);
        }
        "left" | "right" | "center" | "top" | "bottom" | "middle" => {
            let horizontal = matches!(name, "left" | "right" | "center");
            let side = match name {
                "left" | "top" => 0,
                "right" | "bottom" => 2,
                _ => 1,
            };
            let axis = 2 + 8 * side;
            if horizontal {
                line(axis, 1, axis, 19)
            } else {
                line(1, axis, 19, axis)
            }
            for (offset, len) in [(3, 12), (12, 7)] {
                let origin = match side {
                    0 => 5,
                    2 => 15 - len,
                    _ => 10 - len / 2,
                };
                if horizontal {
                    rect(origin, offset, origin + len, offset + 4, 0)
                } else {
                    rect(offset, origin, offset + 4, origin + len, 0)
                }
            }
        }
        "spacex" => {
            line(1, 1, 1, 19);
            line(19, 1, 19, 19);
            rect(6, 2, 14, 18, 1);
        }
        "spacey" => {
            line(1, 1, 19, 1);
            line(1, 19, 19, 19);
            rect(2, 6, 18, 14, 1);
        }
        "flipx" => {
            line(10, 0, 10, 20);
            path(&[(2, 15), (7, 6), (7, 15), (2, 15)]);
            path(&[(18, 15), (13, 6), (13, 15), (18, 15)]);
        }
        "flipy" => {
            line(0, 10, 20, 10);
            path(&[(4, 2), (15, 7), (4, 7), (4, 2)]);
            path(&[(4, 18), (15, 13), (4, 13), (4, 18)]);
        }
        "clip" => {
            trace(
                &[(7, 3), (3, 3), (3, 19), (17, 19), (17, 3), (13, 3)],
                2.3,
                stroke,
            );
            rect(7, 1, 13, 5, 2);
            line(7, 10, 13, 10);
            line(7, 14, 11, 14);
        }
        "data" => {
            rect(1, 2, 19, 18, 3);
            tint(1, 2, 19, 7, 2);
            line(1, 7, 19, 7);
            line(1, 12, 19, 12);
            line(7, 7, 7, 18);
        }
        "list" => {
            rect(1, 1, 19, 19, 2);
            for y in [5, 10, 15] {
                dot(5, y);
                line(8, y, 16, y);
            }
        }
        "initial" => {
            path(&[(1, 15), (5, 3), (9, 15)]);
            line(3, 11, 7, 11);
            trace(
                &[
                    (12, 3),
                    (18, 3),
                    (18, 9),
                    (19, 9),
                    (19, 15),
                    (12, 15),
                    (12, 3),
                ],
                1.9,
                stroke,
            );
            line(12, 9, 18, 9);
            line(1, 19, 19, 19);
        }
        "date" => {
            rect(2, 3, 18, 18, 3);
            line(2, 7, 18, 7);
            line(6, 1, 6, 4);
            line(14, 1, 14, 4);
            path(&[(6, 12), (9, 15), (14, 10)]);
        }
        "users" => {
            circle(7, 5, 4.);
            path(&[(1, 17), (2, 13), (5, 11), (10, 11)]);
            path(&[(9, 18), (10, 15), (17, 8), (19, 10), (12, 17), (9, 18)]);
        }
        "fields" => {
            for y in [3, 7, 12, 16] {
                line(1, y, 18, y);
            }
            line(1, 20, 19, 0);
        }
        "clean" => {
            path(&[(1, 12), (4, 19), (16, 19), (19, 12), (1, 12)]);
            line(5, 15, 15, 15);
            circle(7, 7, 2.);
            circle(13, 3, 2.);
        }
        "send" => {
            path(&[(6, 18), (2, 18), (2, 2), (14, 2), (14, 8)]);
            line(5, 6, 11, 6);
            line(5, 9, 8, 9);
            path(&[(8, 14), (19, 9), (16, 19), (13, 15), (8, 14)]);
            line(13, 15, 19, 9);
        }
        "export" | "inbox" => {
            path(&[(6, 7), (2, 7), (2, 17), (18, 17), (18, 7), (14, 7)]);
            line(10, 1, 10, 12);
            if name == "export" {
                path(&[(6, 5), (10, 1), (14, 5)])
            } else {
                path(&[(6, 8), (10, 12), (14, 8)])
            }
        }
        "size" => {
            path(&[(11, 1), (2, 1), (2, 19), (11, 19)]);
            line(5, 5, 10, 5);
            line(5, 9, 9, 9);
            line(16, 1, 16, 19);
            path(&[(13, 4), (16, 1), (19, 4)]);
            path(&[(13, 16), (16, 19), (19, 16)]);
        }
        "erase" => {
            path(&[(5, 18), (1, 14), (13, 2), (19, 8), (9, 18), (5, 18)]);
            line(8, 7, 14, 13);
            line(5, 18, 19, 18);
        }
        "undo" | "redo" => {
            let mirror = |x| if name == "undo" { x } else { 20 - x };
            path(&[(mirror(7), 2), (mirror(1), 8), (mirror(7), 14)]);
            trace(
                &[
                    (mirror(2), 8),
                    (mirror(13), 8),
                    (mirror(16), 9),
                    (mirror(18), 12),
                    (mirror(18), 17),
                ],
                3.,
                stroke,
            );
        }
        "open" => {
            trace(
                &[(1, 16), (1, 3), (7, 3), (9, 5), (16, 5), (16, 8)],
                2.,
                stroke,
            );
            if tile {
                p.add(Shape::convex_polygon(
                    vec![pt(1, 17), pt(5, 8), pt(19, 8), pt(15, 17)],
                    soft,
                    Stroke::NONE,
                ));
            }
            trace(&[(1, 17), (5, 8), (19, 8), (15, 17), (1, 17)], 1.8, stroke);
        }
        "save" => {
            trace(
                &[(2, 18), (2, 2), (14, 2), (18, 6), (18, 18), (2, 18)],
                2.,
                stroke,
            );
            path(&[(6, 2), (6, 7), (12, 7), (12, 2)]);
            path(&[(6, 18), (6, 12), (14, 12), (14, 18)]);
        }
        "print" => {
            trace(
                &[(5, 15), (1, 15), (1, 6), (19, 6), (19, 15), (15, 15)],
                2.3,
                stroke,
            );
            path(&[(5, 6), (5, 1), (15, 1), (15, 6)]);
            rect(5, 12, 15, 19, 1);
            dot(16, 9);
        }
        "mail" => {
            rect(1, 3, 19, 17, 3);
            path(&[(1, 5), (10, 11), (19, 5)]);
        }
        "add" => plus(10, 10),
        "minus" => line(2, 10, 18, 10),
        "down" => path(&[(4, 7), (10, 13), (16, 7)]),
        "prev" => path(&[(13, 4), (7, 10), (13, 16)]),
        "next" => path(&[(7, 4), (13, 10), (7, 16)]),
        "close" => {
            line(4, 4, 16, 16);
            line(16, 4, 4, 16);
        }
        "max" => rect(3, 3, 17, 17, 0),
        "menu" => {
            for y in [5, 10, 15] {
                line(1, y, 19, y);
            }
        }
        "home" => {
            path(&[(0, 10), (10, 1), (20, 10)]);
            path(&[
                (3, 8),
                (3, 19),
                (8, 19),
                (8, 12),
                (12, 12),
                (12, 19),
                (17, 19),
                (17, 8),
            ]);
        }
        "search" => {
            circle(8, 8, 7.);
            line(13, 13, 19, 19);
        }
        "bookmark" => path(&[(3, 19), (3, 1), (17, 1), (17, 19), (10, 14), (3, 19)]),
        "panel" | "combo" | "button" | "field" => {
            let (t, b) = if name == "panel" { (1, 19) } else { (6, 14) };
            rect(1, t, 19, b, 3);
            match name {
                "button" => line(5, 10, 15, 10),
                "field" => line(4, 8, 4, 12),
                "combo" => {
                    line(13, 6, 13, 14);
                    dot(16, 10)
                }
                _ => {
                    line(7, 1, 7, 19);
                    tint(1, 1, 7, 19, 3);
                }
            }
        }
        "sliders" => {
            for (x, y) in [(7, 4), (13, 10), (7, 16)] {
                line(1, y, x - 2, y);
                circle(x, y, 2.);
                line(x + 2, y, 19, y);
            }
        }
        "help" | "radio" | "user" | "info" => {
            circle(10, 10, 9.);
            match name {
                "radio" => {
                    p.circle_filled(c, 4. * u, col);
                }
                "user" => {
                    circle(10, 7, 3.);
                    trace(
                        &[(4, 16), (5, 14), (7, 13), (13, 13), (15, 14), (16, 16)],
                        1.8,
                        stroke,
                    );
                }
                "info" => {
                    dot(10, 5);
                    path(&[(8, 9), (10, 9), (10, 15)]);
                    line(8, 15, 12, 15);
                }
                _ => {
                    trace(
                        &[
                            (7, 7),
                            (7, 6),
                            (9, 5),
                            (11, 5),
                            (13, 6),
                            (13, 9),
                            (10, 11),
                            (10, 12),
                        ],
                        1.8,
                        stroke,
                    );
                    dot(10, 15);
                }
            }
        }
        "rotate" => {
            let pts = (0..23)
                .map(|k| c + Vec2::angled(k as f32 * 0.25) * 8. * u)
                .collect();
            p.add(Shape::line(pts, stroke));
            path(&[(11, 5), (17, 6), (18, 0)]);
        }
        "spread" => {
            path(&[(6, 2), (2, 2), (2, 18), (6, 18)]);
            path(&[(14, 2), (18, 2), (18, 18), (14, 18)]);
            line(10, 0, 10, 20);
        }
        "expand" | "fit" => {
            let a = if name == "fit" { 5 } else { 2 };
            if name == "fit" {
                rect(2, 2, 18, 18, 3);
            }
            for x in [-1, 1] {
                for y in [-1, 1] {
                    let (i, j) = (10 + x * (10 - a), 10 + y * (10 - a));
                    let l = if a == 5 { 3 } else { 5 };
                    path(&[(i - x * l, j), (i, j), (i, j - y * l)]);
                    line(i, j, i - x * l, j - y * l);
                }
            }
        }
        "width" => {
            rect(2, 2, 18, 18, 3);
            line(5, 10, 15, 10);
            path(&[(8, 7), (5, 10), (8, 13)]);
            path(&[(12, 7), (15, 10), (12, 13)]);
        }
        "camera" => {
            rect(2, 5, 18, 18, 3);
            circle(10, 11, 4.);
            path(&[(6, 5), (8, 2), (12, 2), (14, 5)]);
        }
        "speaker" => {
            path(&[(1, 6), (6, 6), (16, 2), (16, 16), (6, 12), (1, 12), (1, 6)]);
            line(5, 12, 7, 18);
            line(19, 6, 19, 11);
        }
        "scan" | "recognize" => {
            for x in [1, 19] {
                for y in [1, 19] {
                    path(&[(x, (y * 2 + 10) / 3), (x, y), ((x * 2 + 10) / 3, y)]);
                }
            }
            if name == "scan" {
                line(0, 10, 20, 10)
            } else {
                circle(9, 9, 5.);
                line(13, 13, 18, 18);
            }
        }
        "photo" => {
            rect(1, 1, 19, 19, 3);
            circle(6, 6, 2.);
            path(&[(2, 16), (8, 10), (17, 19)]);
            path(&[(11, 13), (15, 9), (19, 14)]);
        }
        "text" | "select" => {
            let end = if name == "text" { 18 } else { 12 };
            path(&[(2, 6), (2, 3), (end, 3), (end, 6)]);
            line((end + 2) / 2, 3, (end + 2) / 2, 17);
            line(end / 2 - 2, 17, end / 2 + 4, 17);
            if name == "select" {
                path(&[(11, 9), (20, 13), (16, 14), (15, 19), (11, 9)]);
            }
        }
        "link" | "metadata" => {
            path(&[(8, 7), (12, 3), (16, 3), (18, 5), (18, 8), (14, 12)]);
            path(&[(12, 13), (8, 17), (4, 17), (2, 15), (2, 12), (6, 8)]);
            line(6, 14, 14, 6);
            if name == "metadata" {
                line(15, 1, 4, 19);
            }
        }
        "paint" => {
            rect(2, 1, 16, 6, 2);
            path(&[(16, 4), (19, 4), (19, 9), (10, 9), (10, 13)]);
            rect(8, 12, 12, 19, 1);
        }
        "ruler" => {
            rect(0, 6, 20, 13, 1);
            for x in [4, 8, 12, 16] {
                line(x, 6, x, 9);
            }
        }
        "grid" => {
            rect(2, 2, 18, 18, 2);
            for x in [7, 13] {
                line(x, 2, x, 18);
                line(2, x, 18, x);
            }
        }
        "move" => {
            line(1, 10, 19, 10);
            line(10, 1, 10, 19);
            path(&[(4, 7), (1, 10), (4, 13)]);
            path(&[(16, 7), (19, 10), (16, 13)]);
            path(&[(7, 4), (10, 1), (13, 4)]);
            path(&[(7, 16), (10, 19), (13, 16)]);
        }
        "word" | "power" | "excel" | "real" | "bates" | "number" => {
            if tile {
                tint(1, 1, 19, 19, 4);
            }
            rect(1, 1, 19, 19, 4);
            match name {
                "word" => trace(&[(4, 5), (7, 15), (10, 7), (13, 15), (16, 5)], 0.55, stroke),
                "excel" => {
                    line(6, 5, 14, 15);
                    line(6, 15, 14, 5);
                }
                "power" => trace(&[(7, 15), (7, 5), (14, 5), (14, 11), (7, 11)], 2.3, stroke),
                "number" => {
                    line(8, 5, 6, 15);
                    line(14, 5, 12, 15);
                    line(5, 8, 15, 8);
                    line(5, 12, 15, 12);
                }
                "bates" => {
                    rect(4, 7, 7, 13, 2);
                    line(10, 7, 10, 13);
                    rect(13, 7, 16, 13, 2);
                }
                _ => {
                    for x in [6, 14] {
                        path(&[(x - 2, 9), (x, 7), (x, 13)]);
                    }
                    dot(10, 8);
                    dot(10, 12);
                }
            }
        }
        "ocr" => {
            for x in [1, 19] {
                for y in [1, 19] {
                    path(&[(x, (y + 9) / 2), (x, y), ((x + 9) / 2, y)]);
                }
            }
            line(5, 6, 15, 6);
            line(10, 6, 10, 15);
            line(8, 15, 12, 15);
        }
        "note" => {
            path(&[(2, 1), (12, 1), (18, 7), (18, 19), (2, 19), (2, 1)]);
            path(&[(12, 1), (12, 7), (18, 7)]);
        }
        "comment" => {
            if tile {
                tint(1, 2, 19, 15, 4);
            }
            trace(
                &[
                    (1, 12),
                    (1, 2),
                    (19, 2),
                    (19, 15),
                    (10, 15),
                    (5, 19),
                    (5, 15),
                    (1, 15),
                    (1, 12),
                ],
                3.3,
                stroke,
            );
            for x in [6, 10, 14] {
                dot(x, 9);
            }
        }
        "crop" | "uncrop" => {
            path(&[(5, 0), (5, 15), (20, 15)]);
            path(&[(0, 5), (15, 5), (15, 20)]);
            if name == "uncrop" {
                line(1, 19, 19, 1);
            }
        }
        "circle" | "ellipse" => {
            p.add(Shape::ellipse_stroke(c, vec2(9., 7.) * u, stroke));
        }
        "line" | "measure" => {
            line(2, 18, 18, 2);
            if name == "measure" {
                path(&[(10, 2), (18, 2), (18, 10)]);
                path(&[(2, 10), (2, 18), (10, 18)]);
            }
        }
        "pen" => {
            path(&[(1, 19), (3, 13), (15, 1), (19, 5), (7, 17), (1, 19)]);
            line(3, 13, 7, 17);
        }
        "marker" => {
            path(&[(4, 12), (13, 3), (19, 9), (10, 18), (4, 12)]);
            path(&[(6, 14), (1, 19), (6, 19), (9, 17)]);
            line(9, 7, 15, 13);
            line(13, 19, 19, 19);
        }
        "check" => {
            rect(2, 2, 18, 18, 2);
            path(&[(5, 10), (9, 13), (15, 6)]);
        }
        "insert" => {
            trace(&[(8, 19), (2, 19), (2, 1), (16, 1), (16, 8)], 2., stroke);
            line(6, 6, 12, 6);
            line(6, 10, 9, 10);
            plus(15, 15);
        }
        "compress" => {
            line(1, 10, 19, 10);
            path(&[(7, 4), (10, 7), (13, 4)]);
            path(&[(7, 16), (10, 13), (13, 16)]);
            line(10, 1, 10, 7);
            line(10, 14, 10, 19);
        }
        "sign" | "signature" | "certificate" => {
            if name == "signature" {
                rect(1, 1, 19, 19, 3);
            }
            let signature = [
                (1, 16),
                (8, 11),
                (11, 4),
                (9, 2),
                (5, 7),
                (5, 15),
                (10, 15),
                (14, 10),
                (14, 15),
                (17, 13),
                (19, 15),
            ];
            let inset = if name == "signature" { 0.72 } else { 1. };
            let points = signature.map(|(x, y)| c + (pt(x, y) - c) * inset);
            draw_path(p, &points, 1.9 * u, stroke);
            if name == "certificate" {
                line(2, 19, 18, 19);
            }
        }
        "lock" => {
            if tile {
                tint(2, 8, 18, 19, 3);
            }
            rect(2, 8, 18, 19, 3);
            trace(
                &[(5, 8), (5, 4), (8, 1), (12, 1), (15, 4), (15, 8)],
                2.5,
                stroke,
            );
            dot(10, 12);
            line(10, 12, 10, 15);
        }
        "underline" => {
            trace(
                &[(5, 2), (5, 10), (8, 14), (12, 14), (15, 10), (15, 2)],
                2.8,
                stroke,
            );
            line(3, 18, 17, 18);
        }
        "strike" => {
            trace(
                &[
                    (15, 5),
                    (12, 2),
                    (7, 2),
                    (5, 5),
                    (6, 8),
                    (14, 12),
                    (15, 15),
                    (13, 18),
                    (8, 18),
                    (5, 15),
                ],
                2.4,
                stroke,
            );
            line(2, 10, 18, 10);
        }
        "stamp" => {
            path(&[
                (5, 14),
                (9, 10),
                (8, 3),
                (10, 1),
                (12, 3),
                (11, 10),
                (15, 14),
            ]);
            rect(2, 14, 18, 17, 2);
            line(4, 19, 16, 19);
        }
        "attach" => path(&[
            (6, 4),
            (6, 14),
            (9, 18),
            (13, 18),
            (16, 14),
            (16, 3),
            (13, 1),
            (10, 3),
            (10, 13),
            (12, 14),
            (13, 12),
            (13, 5),
        ]),
        "spell" => {
            path(&[(1, 15), (6, 2), (11, 15)]);
            line(3, 10, 9, 10);
            path(&[(10, 15), (13, 18), (19, 10)]);
        }
        "bucket" => {
            path(&[(8, 1), (15, 8), (8, 15), (1, 8), (8, 1)]);
            line(1, 8, 15, 8);
            line(2, 19, 15, 19);
            circle(17, 14, 2.);
        }
        "compare" => {
            line(2, 7, 17, 7);
            line(3, 13, 18, 13);
            path(&[(7, 2), (2, 7), (7, 12)]);
            path(&[(13, 8), (18, 13), (13, 18)]);
        }
        _ => {
            page();
            match name {
                "footer" => {
                    line(3, 6, 17, 6);
                    line(3, 14, 17, 14);
                }
                "clear" => {
                    line(1, 19, 19, 1);
                }
                "water" => {
                    trace(
                        &[
                            (10, 5),
                            (14, 11),
                            (13, 14),
                            (10, 15),
                            (7, 14),
                            (6, 11),
                            (10, 5),
                        ],
                        1.9,
                        stroke,
                    );
                }
                "margin" => rect(6, 5, 14, 15, 1),
                "multi" => {
                    for x in [6, 10, 14] {
                        dot(x, 10);
                    }
                }
                "extract" => {
                    line(6, 10, 14, 10);
                    path(&[(10, 6), (14, 10), (10, 14)]);
                }
                _ => lines(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::BARS;

    const TILES: [&str; 10] = [
        "tile-open",
        "tile-file",
        "tile-combine",
        "tile-new",
        "tile-word",
        "tile-excel",
        "tile-comment",
        "tile-lock",
        "tile-batch",
        "tile-settings",
    ];
    const CONTROLS: &[&str] = &[
        "open", "save", "print", "mail", "undo", "redo", "menu", "home", "info", "help", "user",
        "search", "sliders", "panel", "bookmark", "close", "add", "minus", "prev", "next", "down",
        "max", "left", "right", "top", "bottom", "center", "middle", "spacex", "spacey", "flipx",
        "flipy", "move", "lock", "bucket", "crop", "uncrop", "check", "data", "file", "rotate",
        "settings", "circle", "new", "batch", "comment", "attach",
    ];

    #[test]
    fn home_shortcuts_have_distinct_geometry() {
        let ctx = Context::default();
        let mut shapes = Vec::new();
        for tile in TILES {
            // Si confrontano i tracciati senza il colore delle tessere.
            let name = tile.strip_prefix("tile-").unwrap();
            let output = ctx.run(RawInput::default(), |ctx| {
                icon(
                    &ctx.layer_painter(LayerId::background()),
                    name,
                    pos2(64., 64.),
                    32.,
                    Color32::BLACK,
                );
            });
            assert!(!shapes.contains(&output.shapes), "{tile}");
            shapes.push(output.shapes);
        }
    }

    #[test]
    fn symbols_fit_their_cells_at_both_pixel_densities() {
        let ctx = Context::default();
        // I dischi dell'atlante usano un quadrato con margini trasparenti.
        // Tesselliamoli come cerchi per misurare soltanto la geometria visibile.
        ctx.tessellation_options_mut(|o| o.prerasterized_discs = false);
        let c = pos2(48.25, 50.5);
        let names = TILES
            .into_iter()
            .chain(CONTROLS.iter().copied())
            .chain(BARS.iter().flat_map(|bar| bar.iter().map(|item| item.icon)))
            .collect::<std::collections::BTreeSet<_>>();
        for scale in [1., 2.] {
            ctx.set_pixels_per_point(scale);
            for &name in &names {
                for side in [12., 16., 19.2, 22., 32., 38.] {
                    let output = ctx.run(RawInput::default(), |ctx| {
                        icon(
                            &ctx.layer_painter(LayerId::background()),
                            name,
                            c,
                            side,
                            Color32::BLACK,
                        );
                    });
                    let cell = Rect::from_center_size(c, Vec2::splat(side));
                    assert!(!output.shapes.is_empty(), "{name}");
                    for s in &output.shapes {
                        assert!(!matches!(s.shape, Shape::Text(_)), "{name}");
                        let bounds = s.shape.visual_bounding_rect();
                        assert!(
                            cell.shrink(0.5).contains_rect(bounds),
                            "{name} {side} {bounds:?} {cell:?}"
                        );
                    }
                    // Le giunzioni e gli angoli acuti possono superare il riquadro
                    // del tracciato: controlliamo anche i vertici disegnati.
                    for primitive in ctx.tessellate(output.shapes, output.pixels_per_point) {
                        if let epaint::Primitive::Mesh(mesh) = primitive.primitive {
                            for v in mesh.vertices.iter().filter(|v| v.color.a() != 0) {
                                assert!(
                                    cell.contains(v.pos),
                                    "{name} {side} {scale} {:?} {cell:?}",
                                    v.pos
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
