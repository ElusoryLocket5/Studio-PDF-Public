//! Modifiche puntuali ai tracciati. Non riserializzare la pagina intera:
//! anche piccoli arrotondamenti delle coordinate renderebbero instabili i bordi.
use super::Result;
use std::ops::Range;

const UNSAFE: &str = "Impossibile isolare questa grafica. Documento invariato.";

fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn skip(data: &[u8], i: &mut usize) {
    while let Some(&b) = data.get(*i) {
        if space(b) {
            *i += 1;
        } else if b == b'%' {
            while *i < data.len() && !matches!(data[*i], b'\r' | b'\n') {
                *i += 1;
            }
        } else {
            break;
        }
    }
}

// Stringhe, nomi, dizionari e array (compresi gli array TJ) sono opachi.
// Non cercare mai operatori dentro un operando o nei dati delle immagini inline.
fn token(data: &[u8], i: &mut usize, depth: u8) -> Result<()> {
    if depth > 64 {
        return Err(UNSAFE.into());
    }
    let b = *data.get(*i).ok_or(UNSAFE)?;
    *i += 1;
    match b {
        b'(' => {
            let mut level = 1;
            while level != 0 {
                match data.get(*i).ok_or(UNSAFE)? {
                    b'\\' => *i += 1,
                    b'(' => level += 1,
                    b')' => level -= 1,
                    _ => {}
                }
                *i += 1;
            }
        }
        b'<' if data.get(*i) != Some(&b'<') => {
            *i += data[*i..].iter().position(|&b| b == b'>').ok_or(UNSAFE)? + 1;
        }
        b'[' | b'<' => {
            let end: &[u8] = if b == b'[' {
                b"]"
            } else {
                *i += 1;
                b">>"
            };
            loop {
                skip(data, i);
                if data[*i..].starts_with(end) {
                    *i += end.len();
                    break;
                }
                token(data, i, depth + 1)?;
            }
        }
        b')' | b']' | b'>' | b'{' | b'}' => return Err(UNSAFE.into()),
        _ => {
            while *i < data.len() && !space(data[*i]) && !b"()<>[]{}/%".contains(&data[*i]) {
                *i += 1;
            }
        }
    }
    Ok(())
}

type Matrix = [f64; 6];
const ID: Matrix = [1., 0., 0., 1., 0., 0.];

fn product([a, b, c, d, e, f]: Matrix, [u, v, w, h, x, y]: Matrix) -> Matrix {
    [
        a * u + c * v,
        b * u + d * v,
        a * w + c * h,
        b * w + d * h,
        a * x + c * y + e,
        b * x + d * y + f,
    ]
}

fn local(m: Matrix, change: Matrix) -> Result<Matrix> {
    let [a, b, c, d, e, f] = m;
    let det = a * d - b * c;
    if det.abs() < 1e-12 {
        return Err(UNSAFE.into());
    }
    let inverse = [d, -b, -c, a, c * f - d * e, b * e - a * f].map(|n| n / det);
    Ok(product(inverse, product(change, m)))
}

fn values(m: Matrix) -> Result<String> {
    if m.iter().any(|x| !x.is_finite() || x.abs() > 1e10) {
        return Err(UNSAFE.into());
    }
    Ok(m.map(|v| format!("{v:.12}")).join(" "))
}

enum Edit<'a> {
    Remove(&'a [u8]),
    Insert(&'a [u8]),
    Fill([u8; 3]),
    Stroke([u8; 3]),
    Move(Matrix),
}

pub(super) fn patch(
    data: &[u8],
    kinds: &[u8],
    selected: &[usize],
    color: Option<[u8; 3]>,
    insert: &[u8],
) -> Result<Vec<u8>> {
    if color.is_some() && !insert.is_empty() {
        return Err(UNSAFE.into());
    }
    edit(
        data,
        kinds,
        selected,
        color.map_or(Edit::Remove(insert), Edit::Fill),
    )
}

pub(super) fn stroke(
    data: &[u8],
    kinds: &[u8],
    selected: &[usize],
    rgb: [u8; 3],
) -> Result<Vec<u8>> {
    edit(data, kinds, selected, Edit::Stroke(rgb))
}

pub(super) fn insert_at(data: &[u8], kinds: &[u8], index: usize, insert: &[u8]) -> Result<Vec<u8>> {
    edit(data, kinds, &[index], Edit::Insert(insert))
}

pub(super) fn transform(
    data: &[u8],
    kinds: &[u8],
    selected: &[usize],
    from: [f32; 4],
    to: [f32; 4],
) -> Result<Vec<u8>> {
    let [l, b, r, t] = from.map(f64::from);
    let [x, y, right, top] = to.map(f64::from);
    if !(l < r && b < t && x < right && y < top) {
        return Err(UNSAFE.into());
    }
    let (sx, sy) = ((right - x) / (r - l), (top - y) / (t - b));
    edit(
        data,
        kinds,
        selected,
        Edit::Move([sx, 0., 0., sy, x - l * sx, y - b * sy]),
    )
}

#[derive(Default)]
struct Text {
    start: usize,
    matrix: Option<(Range<usize>, Matrix)>,
    shows: usize,
    changed: bool,
}

fn edit(data: &[u8], kinds: &[u8], selected: &[usize], mode: Edit<'_>) -> Result<Vec<u8>> {
    let first = *selected.first().ok_or(UNSAFE)?;
    if selected.windows(2).any(|p| p[0] >= p[1])
        || selected.last().is_none_or(|&n| n >= kinds.len())
    {
        return Err(UNSAFE.into());
    }
    let insert = match mode {
        Edit::Insert(s) | Edit::Remove(s) => s,
        _ => &[][..],
    };
    let mut dst = Vec::with_capacity(data.len());
    let mut cursor = 0;
    let mut replace = |range: Range<usize>, bytes: &[u8]| -> Result<()> {
        dst.extend_from_slice(data.get(cursor..range.start).ok_or(UNSAFE)?);
        dst.extend_from_slice(bytes);
        cursor = range.end;
        Ok(())
    };
    let mut deferred = false;
    let mut stack = vec![];
    let mut state = (ID, false, false); // matrice, ritaglio, testo con clipping
    let mut text: Option<Text> = None;
    let mut path = None;
    let mut clip = false;
    let mut count = 0;
    let mut i = 0;
    loop {
        skip(data, &mut i);
        if i == data.len() {
            break;
        }
        let start = i;
        let mut args = [&[][..]; 6];
        let mut n = 0;
        let (at, op) = loop {
            skip(data, &mut i);
            let at = i;
            token(data, &mut i, 0)?;
            let tok = &data[at..i];
            if !matches!(
                tok[0],
                b'/' | b'(' | b'[' | b'<' | b'+' | b'-' | b'.' | b'0'..=b'9'
            ) && !matches!(tok, b"true" | b"false" | b"null")
            {
                break (at, tok);
            }
            if n < 6 {
                args[n] = tok;
            }
            n += 1;
        };
        let matrix = || -> Result<Matrix> {
            if n != 6 {
                return Err(UNSAFE.into());
            }
            let mut m = ID;
            for (dst, src) in m.iter_mut().zip(args) {
                *dst = std::str::from_utf8(src)?.parse()?;
            }
            Ok(m)
        };
        let kind = match op {
            b"m" | b"re" => {
                path.get_or_insert(start);
                continue;
            }
            b"l" | b"c" | b"v" | b"y" | b"h" if path.is_some() => continue,
            b"W" | b"W*" if path.is_some() => {
                clip = true;
                continue;
            }
            b"n" => {
                path = None;
                state.1 |= clip;
                clip = false;
                continue;
            }
            b"S" | b"s" | b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" if path.is_some() => {
                b'p'
            }
            _ if path.is_some() => return Err(UNSAFE.into()),
            b"q" if text.is_none() && stack.len() < 1024 => {
                stack.push((state, start, count));
                continue;
            }
            b"Q" if text.is_none() => {
                state = stack.pop().ok_or(UNSAFE)?.0;
                if deferred && stack.is_empty() {
                    replace(i..i, &[b"\n", insert, b"\n"].concat())?;
                    deferred = false;
                }
                continue;
            }
            b"cm" => {
                state.0 = product(state.0, matrix()?);
                continue;
            }
            b"BT" if text.is_none() => {
                text = Some(Text {
                    start,
                    ..Text::default()
                });
                continue;
            }
            b"ET" => {
                let t = text.take().ok_or(UNSAFE)?;
                if t.changed && t.shows != 1 {
                    return Err(UNSAFE.into());
                }
                continue;
            }
            b"Tr" => {
                state.2 = !matches!(args[0], b"0" | b"1" | b"2");
                continue;
            }
            b"Tm" => {
                text.as_mut().ok_or(UNSAFE)?.matrix = Some((start..i, matrix()?));
                continue;
            }
            b"Td" | b"TD" | b"T*" => {
                text.as_mut().ok_or(UNSAFE)?.matrix = None;
                continue;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                text.as_mut().ok_or(UNSAFE)?.shows += 1;
                b't'
            }
            b"Do" if n == 1 && args[0].starts_with(b"/") => b'd',
            b"sh" => b's',
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"gs" | b"CS" | b"cs" | b"SC"
            | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"Tc"
            | b"Tw" | b"Tz" | b"TL" | b"Tf" | b"Ts" | b"MP" | b"DP" | b"BMC" | b"BDC" | b"EMC"
            | b"BX" | b"EX" => continue,
            _ => return Err(UNSAFE.into()),
        };
        let index = count;
        count += 1;
        if kinds.get(index) != Some(&kind) {
            return Err(UNSAFE.into());
        }
        let begin = path.take().unwrap_or(start);
        let clipped = std::mem::take(&mut clip);
        state.1 |= clipped;
        if selected.binary_search(&index).is_err() {
            if deferred {
                return Err(UNSAFE.into());
            }
            continue;
        }
        if index == first && !insert.is_empty() {
            // Fuori dai q che applicano maschere e matrici locali. Se un'ombra
            // precede il fondo nello stesso q, inserire dopo quel Q.
            let (base, pos, paints) = stack.first().copied().unwrap_or((
                state,
                text.as_ref().map_or(begin, |t| t.start),
                count - 1,
            ));
            if base.0 != ID || base.1 {
                return Err(UNSAFE.into());
            }
            if paints == index {
                replace(pos..pos, &[b"\n", insert, b"\n"].concat())?;
            } else if let Some((_, local, _)) = stack
                .iter()
                .find(|(parent, _, n)| *n == index && parent.0 == ID && !parent.2 && kind == b'p')
            {
                // Il q esterno contiene altri oggetti sia prima che dopo.
                // Inserisci davanti al q locale senza uscire dal ritaglio comune.
                replace(*local..*local, &[b"\n", insert, b"\n"].concat())?;
            } else {
                deferred = true;
            }
        }
        match mode {
            Edit::Insert(_) => {}
            Edit::Fill(rgb) if kind == b'p' && !matches!(op, b"S" | b"s") && !clipped => {
                let fill = rgb.map(|c| format!("{:.8}", f64::from(c) / 255.)).join(" ");
                replace(begin..begin, format!("\nq {fill} rg\n").as_bytes())?;
                replace(i..i, b"\nQ\n")?;
            }
            Edit::Stroke(rgb)
                if kind == b'p'
                    && matches!(op, b"S" | b"s" | b"B" | b"B*" | b"b" | b"b*")
                    && !clipped =>
            {
                let color = rgb.map(|c| format!("{:.8}", f64::from(c) / 255.)).join(" ");
                replace(begin..begin, format!("\nq {color} RG\n").as_bytes())?;
                replace(i..i, b"\nQ\n")?;
            }
            Edit::Fill(_) => {}
            Edit::Remove(_) if kind == b'p' => replace(at..i, b" n ")?,
            Edit::Remove(_) if kind == b'd' => replace(start..i, b" ")?,
            Edit::Move(m) if matches!(kind, b'p' | b'd') && !clipped => {
                let matrix = values(local(state.0, m)?)?;
                replace(begin..begin, format!("\nq {matrix} cm\n").as_bytes())?;
                replace(i..i, b"\nQ\n")?;
            }
            Edit::Remove(_) | Edit::Move(_)
                if kind == b't' && !state.2 && matches!(op, b"Tj" | b"TJ") =>
            {
                let t = text.as_mut().ok_or(UNSAFE)?;
                t.changed = true;
                if let Edit::Move(m) = mode {
                    let (range, tm) = t.matrix.take().ok_or(UNSAFE)?;
                    let matrix = values(product(local(state.0, m)?, tm))?;
                    replace(range, format!(" {matrix} Tm ").as_bytes())?;
                } else {
                    replace(start..i, b" ")?;
                }
            }
            _ => return Err(UNSAFE.into()),
        }
    }
    if count != kinds.len()
        || !stack.is_empty()
        || path.is_some()
        || text.is_some()
        || (dst.is_empty() && cursor == 0)
    {
        return Err(UNSAFE.into());
    }
    dst.extend_from_slice(&data[cursor..]);
    Ok(dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_insertion_and_shadow_keep_stacking_order() -> Result<()> {
        let header = b"q /Head Do Q";
        let image = b"q /Edited Do Q";
        assert_eq!(
            insert_at(header, b"d", 0, image)?,
            b"\nq /Edited Do Q\nq /Head Do Q"
        );
        let page = b"q 0 0 400 600 re W n q /Shade Do Q 12 23 120 60 re f Q /Other Do";
        let out = patch(page, b"dpd", &[1], None, image)?;
        assert_eq!(
            out,
            b"q 0 0 400 600 re W n q /Shade Do Q 12 23 120 60 re  n  Q\nq /Edited Do Q\n /Other Do"
        );
        Ok(())
    }

    #[test]
    fn insert_under_grouped_photos_and_replace_matching_outline() -> Result<()> {
        let data = b"q 0 0 120 90 re W n /Before Do q 1 0 0 1 5 5 cm 0 0 100 80 re f Q /After Do Q";
        let result = patch(data, b"dpd", &[1], None, b"q /New Do Q")?;
        assert_eq!(result,b"q 0 0 120 90 re W n /Before Do \nq /New Do Q\nq 1 0 0 1 5 5 cm 0 0 100 80 re  n  Q /After Do Q");
        let line = stroke(b"0 1 m 1 1 l S 2 2 8 8 re f", b"pp", &[0], [0, 0, 255])?;
        assert_eq!(
            line,
            b"\nq 0.00000000 0.00000000 1.00000000 RG\n0 1 m 1 1 l S\nQ\n 2 2 8 8 re f"
        );
        Ok(())
    }

    #[test]
    fn recolor_preserves_caption_strokes_and_opaque_tokens() -> Result<()> {
        let untouched = b"\n/Marker << /f [(q) <51>] /More << /Do /f >> >> BDC\n% f* Q /X Do\nBT [(word \\(f\\)) 12 (nested (S))] TJ ET\n0 0 m 3 4 l S EMC";
        let mut data = b"0 1 1 0 k 0 0 7 9 re f*".to_vec();
        data.extend_from_slice(untouched);
        let out = patch(&data, b"ptp", &[0, 1, 2], Some([0, 255, 0]), b"")?;
        assert!(out
            .starts_with(b"0 1 1 0 k \nq 0.00000000 1.00000000 0.00000000 rg\n0 0 7 9 re f*\nQ\n"));
        assert!(out.ends_with(untouched));
        Ok(())
    }

    #[test]
    fn motion_compensates_local_rotation_and_translates_label() -> Result<()> {
        let original =
            b"q 0 1 -1 0 120 45 cm 0 0 4 5 re f Q BT 1 0 0 1 40 90 Tm (IT) Tj ET /Keep Do";
        let out = transform(
            original,
            b"ptd",
            &[0, 1],
            [0., 0., 5., 4.],
            [10., 15., 15., 19.],
        )?;
        let text = std::str::from_utf8(&out)?;
        assert!(text.contains("15.000000000000 -10.000000000000 cm"));
        assert!(text.ends_with("50.000000000000 105.000000000000 Tm  (IT) Tj ET /Keep Do"));
        assert_eq!(
            patch(&out, b"ptd", &[0, 1], None, b"")?
                .iter()
                .filter(|&&b| b == b'(')
                .count(),
            0
        );
        Ok(())
    }

    #[test]
    fn ambiguous_streams_refuse_an_edit() {
        for (stream, kinds) in [
            (&b"q /Head Do"[..], &b"d"[..]),
            (b"/Im Do", b"dd"),
            (b"BT (A) Tj (B) Tj ET", b"tt"),
            (b"BT (missing Tj ET", b"t"),
            (b"BT [ (oops) > TJ ET", b"t"),
            (b"BT 7 Tr (X) Tj ET", b"t"),
            (b"BI ID /Head Do EI", b"d"),
            (b"0 0 1 1 re W n /Head Do", b"d"),
            (b"0 0 1 1 re f", b"d"),
        ] {
            assert!(patch(stream, kinds, &[0], None, b"q /New Do Q").is_err());
        }
    }
}
