//! Pittogrammi vettoriali disegnati sulla griglia 20 × 20.
use eframe::egui::*;
pub fn icon(p: &Painter, name: &str, c: Pos2, s: f32, col: Color32) {
    let col = super::appearance::ui_color(p.ctx(), col);
    let u = s / 20.;
    let pt = |x: i16, y: i16| c + vec2((x - 10) as f32, (y - 10) as f32) * u;
    let stroke = Stroke::new((1.35 * u).max(1.), col);
    let path = |pts: &[(i16, i16)]| {
        p.add(Shape::line(
            pts.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    let line = |x, y, a, b| {
        p.line_segment([pt(x, y), pt(a, b)], stroke);
    };
    let rect = |x, y, a, b, k| {
        p.rect_stroke(
            Rect::from_min_max(pt(x, y), pt(a, b)),
            k,
            stroke,
            StrokeKind::Middle,
        );
    };
    let circle = |x, y, r: f32| {
        p.circle_stroke(pt(x, y), r * u, stroke);
    };
    let dot = |x, y| {
        p.circle_filled(pt(x, y), 1.2 * u, col);
    };
    let letter = |t: &str, h: f32| {
        p.text(
            c,
            Align2::CENTER_CENTER,
            t,
            FontId::proportional(h * u),
            col,
        );
    };
    let page = || rect(3, 1, 17, 19, 3);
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
            rect(3, 3, 17, 19, 3);
            rect(7, 1, 13, 5, 1);
        }
        "list" => {
            rect(1, 1, 19, 19, 2);
            for y in [5, 10, 15] {
                dot(5, y);
                line(8, y, 16, y);
            }
        }
        "initial" => {
            line(1, 15, 10, 2);
            line(2, 4, 9, 13);
            line(9, 17, 18, 4);
            line(11, 7, 19, 16);
        }
        "date" => {
            rect(2, 3, 18, 18, 3);
            line(2, 7, 18, 7);
            line(6, 1, 6, 4);
            line(14, 1, 14, 4);
            circle(10, 11, 2.);
            path(&[(5, 17), (8, 14), (12, 14), (15, 17)]);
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
            path(&[(mirror(1), 5), (mirror(2), 11), (mirror(8), 10)]);
            path(&[
                (mirror(2), 11),
                (mirror(6), 7),
                (mirror(10), 6),
                (mirror(14), 7),
                (mirror(17), 10),
                (mirror(19), 14),
            ]);
        }
        "open" => {
            path(&[(1, 16), (1, 4), (7, 4), (9, 6), (17, 6), (17, 9)]);
            path(&[(1, 17), (5, 9), (20, 9), (16, 17), (1, 17)]);
        }
        "save" => {
            path(&[(2, 18), (2, 2), (14, 2), (18, 6), (18, 18), (2, 18)]);
            rect(6, 2, 13, 7, 0);
            rect(6, 12, 14, 18, 1);
        }
        "print" => {
            rect(1, 7, 19, 15, 2);
            rect(5, 1, 15, 7, 0);
            rect(5, 12, 15, 19, 0);
            dot(16, 10);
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
            path(&[(3, 8), (3, 19), (17, 19), (17, 8)]);
        }
        "search" => {
            circle(8, 8, 7.);
            line(13, 13, 20, 20);
        }
        "bookmark" => path(&[(3, 19), (3, 1), (17, 1), (17, 19), (10, 14), (3, 19)]),
        "panel" | "combo" | "button" | "field" => {
            let (t, b) = if name == "panel" { (1, 19) } else { (6, 14) };
            rect(1, t, 19, b, 2);
            match name {
                "button" => line(5, 10, 15, 10),
                "field" => line(4, 8, 4, 12),
                "combo" => {
                    line(13, 6, 13, 14);
                    dot(16, 10)
                }
                _ => line(7, 1, 7, 19),
            }
        }
        "sliders" => {
            line(6, 2, 6, 11);
            circle(6, 13, 2.);
            line(6, 15, 6, 19);
            line(14, 1, 14, 5);
            circle(14, 7, 2.);
            line(14, 9, 14, 18);
        }
        "help" | "radio" | "user" | "settings" => {
            circle(10, 10, 9.);
            match name {
                "radio" => {
                    p.circle_filled(c, 4. * u, col);
                }
                "user" => {
                    circle(10, 7, 3.);
                    path(&[(4, 16), (7, 13), (13, 13), (16, 16)]);
                }
                "settings" => {
                    circle(10, 10, 3.5);
                    for k in 0..8 {
                        let dir = Vec2::angled(k as f32 * std::f32::consts::FRAC_PI_4);
                        p.line_segment([c + dir * 7. * u, c + dir * 11. * u], stroke);
                    }
                }
                _ => letter("?", 14.),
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
            let end = if name == "text" { 16 } else { 12 };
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
        "number" | "bates" | "word" | "power" | "excel" | "real" | "ocr" => {
            rect(2, 1, 18, 19, 3);
            let (t, h) = match name {
                "number" => ("#", 13.),
                "bates" => ("010", 8.),
                "word" => ("W", 14.),
                "excel" => ("X", 14.),
                "power" => ("P", 14.),
                "ocr" => ("OCR", 8.),
                _ => ("1:1", 10.),
            };
            letter(t, h);
        }
        "note" | "comment" => {
            path(&[(2, 1), (12, 1), (18, 7), (18, 19), (2, 19), (2, 1)]);
            path(&[(12, 1), (12, 7), (18, 7)]);
            if name == "comment" {
                line(5, 10, 14, 10);
                line(5, 14, 12, 14);
            }
        }
        "crop" | "uncrop" => {
            path(&[(5, 0), (5, 15), (20, 15)]);
            path(&[(0, 5), (15, 5), (15, 20)]);
            if name == "uncrop" {
                line(0, 20, 20, 0);
            } else {
                plus(10, 10);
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
        "pen" | "marker" => {
            path(&[(1, 19), (3, 13), (15, 1), (19, 5), (7, 17), (1, 19)]);
            line(3, 13, 7, 17);
            if name == "marker" {
                line(10, 6, 14, 10);
            }
        }
        "check" => {
            rect(2, 2, 18, 18, 2);
            path(&[(5, 10), (9, 13), (15, 6)]);
        }
        "compress" | "insert" => {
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
            path(&[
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
            ]);
        }
        "lock" => {
            rect(2, 8, 18, 19, 3);
            path(&[(5, 8), (5, 4), (8, 1), (12, 1), (15, 4), (15, 8)]);
            dot(10, 13);
        }
        "underline" | "strike" => {
            letter(if name == "underline" { "U" } else { "S" }, 17.);
            let y = if name == "underline" { 19 } else { 10 };
            line(2, y, 18, y);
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
            p.text(
                pt(10, 4),
                Align2::CENTER_CENTER,
                "ABC",
                FontId::proportional(9. * u),
                col,
            );
            path(&[(5, 14), (9, 18), (16, 10)]);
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
                    line(5, 4, 15, 4);
                    line(5, 16, 15, 16);
                }
                "clear" | "fields" => {
                    line(1, 19, 19, 1);
                }
                "water" => {
                    for x in [7, 10, 13] {
                        for y in [7, 10, 13] {
                            dot(x, y);
                        }
                    }
                }
                "margin" => rect(5, 3, 15, 17, 1),
                "file" => letter("PDF", 8.),
                "combine" | "multi" => {
                    plus(11, 12);
                    line(6, 5, 14, 5);
                }
                "extract" => {
                    line(6, 5, 14, 5);
                    line(5, 10, 13, 10);
                    path(&[(10, 7), (14, 10), (10, 13)]);
                }
                _ => lines(),
            }
        }
    }
}
