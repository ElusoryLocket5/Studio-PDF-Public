//! Modifiche puntuali ai tracciati. Non riserializzare la pagina intera:
//! anche piccoli arrotondamenti delle coordinate renderebbero instabili i bordi.
use super::Result;
use std::ops::Range;

const UNSAFE: &str = "Impossibile isolare questa grafica. Documento invariato.";

fn space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

pub(super) fn skip(data: &[u8], i: &mut usize) {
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
pub(super) fn token(data: &[u8], i: &mut usize, depth: u8) -> Result<()> {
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

pub(super) fn product([a, b, c, d, e, f]: Matrix, [u, v, w, h, x, y]: Matrix) -> Matrix {
    [
        a * u + c * v,
        b * u + d * v,
        a * w + c * h,
        b * w + d * h,
        a * x + c * y + e,
        b * x + d * y + f,
    ]
}

fn inverse(m: Matrix) -> Result<Matrix> {
    let [a, b, c, d, e, f] = m;
    let det = a * d - b * c;
    if det.abs() < 1e-12 {
        return Err(UNSAFE.into());
    }
    let inverse = [d, -b, -c, a, c * f - d * e, b * e - a * f].map(|n| n / det);
    Ok(inverse)
}

pub(super) fn local(m: Matrix, change: Matrix) -> Result<Matrix> {
    Ok(product(inverse(m)?, product(change, m)))
}

fn values(m: Matrix) -> Result<String> {
    if m.iter().any(|x| !x.is_finite() || x.abs() > 1e10) {
        return Err(UNSAFE.into());
    }
    Ok(m.map(|v| format!("{v:.12}")).join(" "))
}

enum Edit<'a> {
    IsolatePageClip([f32; 4]),
    Remove(&'a [u8]),
    Suppress,
    Insert(&'a [u8]),
    Fill([u8; 3]),
    Stroke([u8; 3]),
    Move(Matrix),
    Text {
        matrix: Matrix,
        color: Option<[u8; 3]>,
        encoded: Option<&'a [u8]>,
        next: Option<(Matrix, f64)>,
    },
}

// Matrice finale in punti pagina. Le stringhe di Tj/TJ restano identiche:
// conserva la codifica del sottoinsieme incorporato e le spaziature interne.
pub(super) fn restyle(
    data: &[u8],
    kinds: &[u8],
    index: usize,
    matrix: [f32; 6],
    color: Option<[u8; 3]>,
    encoded: Option<&[u8]>,
    next: Option<([f32; 6], f32)>,
) -> Result<Vec<u8>> {
    edit(
        data,
        kinds,
        &[index],
        Edit::Text {
            matrix: matrix.map(f64::from),
            color,
            encoded,
            next: next.map(|(m, size)| (m.map(f64::from), f64::from(size))),
        },
    )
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

/// Build a new layer. Suppress every unselected paint without touching
/// the graphics stack or clipping paths. The caller verifies the exact
/// count, matrices and clips of all surviving objects before committing.
pub(super) fn extract(data: &[u8], kinds: &[u8], selected: &[usize]) -> Result<Vec<u8>> {
    let others: Vec<_> = (0..kinds.len())
        .filter(|i| selected.binary_search(i).is_err())
        .collect();
    if others.is_empty() {
        return Ok(data.to_vec());
    }
    edit(data, kinds, &others, Edit::Suppress)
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

pub(super) fn rotate(
    data: &[u8],
    kinds: &[u8],
    selected: &[usize],
    transform: Matrix,
) -> Result<Vec<u8>> {
    edit(data, kinds, selected, Edit::Move(transform))
}

pub(super) fn translate(
    data: &[u8],
    kinds: &[u8],
    selected: &[usize],
    [dx, dy]: [f32; 2],
) -> Result<Vec<u8>> {
    edit(
        data,
        kinds,
        selected,
        Edit::Move([1., 0., 0., 1., dx.into(), dy.into()]),
    )
}

#[derive(Clone, Copy)]
struct State {
    ctm: Matrix,
    clipped: bool,
    render_mode: u8,
    leading: f64,
    rise: f64,
}

#[derive(Default)]
struct Text {
    start: usize,
    line: Matrix,
    anchor: Option<Range<usize>>,
    shown: bool,
    changed: bool,
    clips: bool,
    // Riprodurre Tm e i successivi spostamenti, senza sommarli in una
    // matrice assoluta: l'arrotondamento cambierebbe i pixel delle altre righe.
    position: Vec<u8>,
    reset_line: bool,
}

impl Text {
    // Td, TD e T* partono dalla matrice di inizio riga. L'avanzamento
    // dipendente dal font dei singoli glifi non va mai stimato.
    fn advance(&mut self, x: f64, y: f64) {
        self.line = product(self.line, [1., 0., 0., 1., x, y]);
        self.anchor = None;
        self.shown = false;
    }

    fn remember_position(&mut self, args: &[&[u8]], operator: &[u8]) {
        if operator == b"Tm" {
            self.position.clear();
        }
        for arg in args {
            self.position.extend_from_slice(arg);
            self.position.push(b' ');
        }
        self.position.extend_from_slice(operator);
        self.position.push(b' ');
    }

    fn restore_position(&self) -> Vec<u8> {
        let mut bytes = b" 1 0 0 1 0 0 Tm ".to_vec();
        bytes.extend_from_slice(&self.position);
        bytes
    }
}

// A page-sized clip is sometimes shared by several independent q ... Q
// siblings. PDFium can omit a redundant clip until a drawing crosses the
// page boundary. Split the state *around* a selected sibling, preserving
// every other drawing, its order, and any smaller clip inside the sibling.
// Unknown structures go through the ordinary transformation and validation.
pub(super) fn isolate_page_clip<'a>(
    data: &'a [u8],
    kinds: &[u8],
    selected: &[usize],
    page: [f32; 4],
) -> std::borrow::Cow<'a, [u8]> {
    match edit(data, kinds, selected, Edit::IsolatePageClip(page)) {
        Ok(v) => v.into(),
        Err(_) => data.into(),
    }
}

fn page_clip_header(bytes: &[u8], page: [f32; 4]) -> bool {
    if bytes.len() > 256 || bytes.contains(&b'%') {
        return false;
    }
    let mut parts = bytes.split(|&v| space(v)).filter(|t| !t.is_empty());
    if parts.next() != Some(&b"q"[..]) {
        return false;
    }
    let mut coords = [0.; 4];
    for n in &mut coords {
        let Some(v) = parts
            .next()
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| s.parse::<f32>().ok())
        else {
            return false;
        };
        *n = v;
    }
    let [x, y, w, h] = coords;
    w > 0.
        && h > 0.
        && [x, y, x + w, y + h]
            .into_iter()
            .zip(page)
            .all(|(a, b)| (a - b).abs() <= 0.001)
        && parts.next() == Some(&b"re"[..])
        && matches!(parts.next(), Some(b"W" | b"W*"))
        && parts.next() == Some(&b"n"[..])
        && parts.next().is_none()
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
    let mut stack: Vec<(State, usize, usize)> = vec![];
    let mut state = State {
        ctm: ID,
        clipped: false,
        render_mode: 0,
        leading: 0.,
        rise: 0.,
    };
    let mut page_clip: Option<&[u8]> = None;
    let mut moving_scope = None;
    let mut mask_stroke = None;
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
        let number = |src: &[u8]| -> Result<f64> {
            let value: f64 = std::str::from_utf8(src)?.parse()?;
            if !value.is_finite() {
                return Err(UNSAFE.into());
            }
            Ok(value)
        };
        let matrix = || -> Result<Matrix> {
            if n != 6 {
                return Err(UNSAFE.into());
            }
            let mut m = ID;
            for (dst, src) in m.iter_mut().zip(args) {
                *dst = number(src)?;
            }
            Ok(m)
        };
        let restyling = matches!(mode, Edit::Text { .. });
        if restyling && matches!(op, b"Td" | b"TD" | b"T*" | b"'" | b"\"") {
            let t = text.as_mut().ok_or(UNSAFE)?;
            if std::mem::take(&mut t.reset_line) {
                replace(start..start, &t.restore_position())?;
            }
            if count <= first {
                // TD imposta anche l'interlinea: non cambiarla durante il ripristino.
                if matches!(op, b"Td" | b"TD") {
                    t.remember_position(&args[..2], b"Td");
                } else {
                    let y = format!("{:.12}", -state.leading);
                    t.remember_position(&[b"0", y.as_bytes()], b"Td");
                }
            }
        }
        if let Edit::IsolatePageClip(page) = mode {
            match stack.as_slice() {
                [(parent, pos, _)] if op == b"n" && clip && !parent.clipped && parent.ctm == ID => {
                    let header = &data[*pos..i];
                    page_clip = page_clip_header(header, page).then_some(header);
                }
                // Restoring q must reproduce the exact same state. At the
                // outer level only the header and balanced siblings qualify.
                [_] if op != b"q" => page_clip = None,
                [_, (_, pos, first_paint)] if op == b"Q" && text.is_none() && path.is_none() => {
                    if let Some(header) = page_clip {
                        if *first_paint < count
                            && (*first_paint..count).all(|idx| selected.binary_search(&idx).is_ok())
                        {
                            replace(*pos..*pos, b"\nQ\n")?;
                            replace(i..i, &[b"\n".as_slice(), header, b"\n"].concat())?;
                        }
                    }
                }
                _ => {}
            }
        }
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
                state.clipped |= clip;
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
                if moving_scope == Some(stack.len()) {
                    moving_scope = None;
                }
                if mask_stroke == Some(stack.len()) {
                    mask_stroke = None;
                }
                state = stack.pop().ok_or(UNSAFE)?.0;
                if deferred && stack.is_empty() {
                    replace(i..i, &[b"\n", insert, b"\n"].concat())?;
                    deferred = false;
                }
                continue;
            }
            b"cm" if text.is_none() => {
                state.ctm = product(state.ctm, matrix()?);
                continue;
            }
            b"BT" if text.is_none() => {
                text = Some(Text {
                    start,
                    line: ID,
                    ..Text::default()
                });
                continue;
            }
            b"ET" => {
                let t = text.take().ok_or(UNSAFE)?;
                state.clipped |= t.clips;
                continue;
            }
            b"Tr" if n == 1 => {
                state.render_mode = std::str::from_utf8(args[0])?.parse()?;
                continue;
            }
            b"TL" if n == 1 => {
                state.leading = number(args[0])?;
                continue;
            }
            b"Ts" if n == 1 => {
                state.rise = number(args[0])?;
                continue;
            }
            b"Tm" => {
                let t = text.as_mut().ok_or(UNSAFE)?;
                t.line = matrix()?;
                if restyling && count <= first {
                    t.remember_position(&args, b"Tm");
                }
                t.reset_line = false;
                t.anchor = Some(start..i);
                t.changed = false;
                t.shown = false;
                continue;
            }
            b"Td" | b"TD" if n == 2 => {
                let y = number(args[1])?;
                if op == b"TD" {
                    state.leading = -y;
                }
                text.as_mut().ok_or(UNSAFE)?.advance(number(args[0])?, y);
                continue;
            }
            b"T*" if n == 0 => {
                text.as_mut().ok_or(UNSAFE)?.advance(0., -state.leading);
                continue;
            }
            b"Tj" | b"TJ" if n == 1 => b't',
            b"'" | b"\"" if (op == b"'" && n == 1) || (op == b"\"" && n == 3) => {
                text.as_mut().ok_or(UNSAFE)?.advance(0., -state.leading);
                b't'
            }
            b"Do" if n == 1 && args[0].starts_with(b"/") => b'd',
            b"sh" => b's',
            b"w" | b"J" | b"j" | b"M" | b"d" | b"ri" | b"i" | b"gs" | b"CS" | b"cs" | b"SC"
            | b"SCN" | b"sc" | b"scn" | b"G" | b"g" | b"RG" | b"rg" | b"K" | b"k" | b"Tc"
            | b"Tw" | b"Tz" | b"Tf" | b"Ts" | b"MP" | b"DP" | b"BMC" | b"BDC" | b"EMC" | b"BX"
            | b"EX" => continue,
            _ => return Err(UNSAFE.into()),
        };
        // Le correzioni prima della prima stringa di TJ fanno già parte
        // dell'origine restituita da PDFium. Un array puramente numerico
        // muove solo il cursore e non corrisponde a un oggetto dipinto.
        let mut leading_adjustment = 0.;
        let mut first_string = start;
        if restyling && op == b"TJ" {
            if !args[0].starts_with(b"[") {
                return Err(UNSAFE.into());
            }
            first_string += 1;
            loop {
                skip(data, &mut first_string);
                if matches!(data.get(first_string), Some(b'(' | b'<' | b']')) {
                    break;
                }
                let prev = first_string;
                token(data, &mut first_string, 0)?;
                leading_adjustment += number(&data[prev..first_string])?;
            }
            if data[first_string] == b']' {
                continue;
            }
        } else if restyling && kind == b't' {
            let string = args[n - 1];
            if !matches!(string.first(), Some(b'(' | b'<')) || string.starts_with(b"<<") {
                return Err(UNSAFE.into());
            }
        }
        let index = count;
        count += 1;
        if kinds.get(index) != Some(&kind) {
            return Err(UNSAFE.into());
        }
        // Il bordo W S modifica anche il ritaglio. Lasciare la tinta nel q
        // corrente è sicuro solo se fino a Q seguono unicamente riempimenti.
        if mask_stroke.is_some() && !matches!(op, b"f" | b"F" | b"f*") {
            return Err(UNSAFE.into());
        }
        let begin = path.take().unwrap_or(start);
        let clipped = std::mem::take(&mut clip);
        state.clipped |= clipped;
        let chosen = selected.binary_search(&index).is_ok();
        if kind == b't' {
            let t = text.as_mut().ok_or(UNSAFE)?;
            t.clips |= state.render_mode >= 4;
            if let Edit::Text { next, .. } = mode {
                if chosen && (state.render_mode >= 3 || t.clips) {
                    return Err(UNSAFE.into());
                }
                if t.changed && t.shown {
                    // Senza Td/Tm tra due frammenti, ancora il successivo
                    // alla sua posizione originale, non alla nuova larghezza.
                    // Un eventuale Td seguente ripartirà dalla vera origine.
                    let (peer, size) = next.ok_or(UNSAFE)?;
                    let local = product(inverse(product(state.ctm, t.line))?, peer);
                    let x = local[4] + leading_adjustment * size * local[0] / 1000.;
                    let y = local[5] - state.rise;
                    if ![x, y].iter().all(|v| v.is_finite() && v.abs() < 1e10) {
                        return Err(UNSAFE.into());
                    }
                    replace(start..start, format!(" {x:.12} {y:.12} Td ").as_bytes())?;
                    t.reset_line = true;
                }
                t.changed = chosen;
                t.shown = true;
            } else if matches!(mode, Edit::Move(_) | Edit::Remove(_)) && moving_scope.is_none() {
                if (chosen || t.changed) && (state.render_mode >= 3 || !matches!(op, b"Tj" | b"TJ"))
                {
                    return Err(UNSAFE.into());
                }
                if chosen != t.changed {
                    // Senza un nuovo posizionamento le due parti della stessa
                    // riga dipendono l'una dall'altra. Si muovono solo insieme.
                    // È possibile togliere o riposizionare la coda dopo un
                    // simbolo. La transizione inversa prima di un nuovo
                    // Td/Tm è vietata: il testo successivo dipenderebbe da noi.
                    if t.shown && (!chosen || matches!(mode, Edit::Move(_))) {
                        return Err(UNSAFE.into());
                    }
                    if let Edit::Move(m) = mode {
                        let tm = if chosen {
                            product(local(state.ctm, m)?, t.line)
                        } else {
                            t.line
                        };
                        let range = t.anchor.take().unwrap_or(start..start);
                        replace(range, format!(" {} Tm ", values(tm)?).as_bytes())?;
                    }
                    t.changed = chosen;
                }
                t.shown = true;
            }
        }
        if !chosen {
            if deferred || moving_scope.is_some() {
                return Err(UNSAFE.into());
            }
            continue;
        }
        if moving_scope.is_some() {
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
            if base.ctm != ID || base.clipped {
                return Err(UNSAFE.into());
            }
            if paints == index {
                replace(pos..pos, &[b"\n", insert, b"\n"].concat())?;
            } else if let Some((_, local, _)) = stack.iter().find(|(parent, _, n)| {
                *n == index && parent.ctm == ID && parent.render_mode < 3 && kind == b'p'
            }) {
                // Il q esterno contiene altri oggetti sia prima che dopo.
                // Inserisci davanti al q locale senza uscire dal ritaglio comune.
                replace(*local..*local, &[b"\n", insert, b"\n"].concat())?;
            } else {
                deferred = true;
            }
        }
        match mode {
            Edit::Insert(_) | Edit::IsolatePageClip(_) => {}
            Edit::Fill(rgb) if kind == b'p' && !matches!(op, b"S" | b"s") && !clipped => {
                let fill = rgb.map(|c| format!("{:.8}", f64::from(c) / 255.)).join(" ");
                replace(begin..begin, format!("\nq {fill} rg\n").as_bytes())?;
                replace(i..i, b"\nQ\n")?;
            }
            Edit::Stroke(rgb) if clipped && matches!(op, b"S" | b"s") && !stack.is_empty() => {
                let color = rgb.map(|c| format!("{:.8}", f64::from(c) / 255.)).join(" ");
                replace(begin..begin, format!("\n{color} RG\n").as_bytes())?;
                mask_stroke = Some(stack.len());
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
            Edit::Remove(_) | Edit::Suppress if kind == b'p' => replace(at..i, b" n ")?,
            Edit::Suppress
                if kind == b't' && (state.render_mode >= 4 || !matches!(op, b"Tj" | b"TJ")) =>
            {
                return Err(UNSAFE.into())
            }
            Edit::Suppress if kind == b's' => replace(start..i, b" ")?,
            Edit::Remove(_) | Edit::Suppress if matches!(kind, b'd' | b't') => {
                replace(start..i, b" ")?
            }
            Edit::Text {
                matrix,
                color,
                encoded,
                ..
            } if kind == b't' => {
                let t = text.as_ref().ok_or(UNSAFE)?;
                let tm = values(product(inverse(state.ctm)?, matrix))?;
                // La matrice dei glifi include già scala orizzontale e apice.
                // Azzerali solo per questa operazione, ripristinandoli con Q.
                let mut changed = String::new();
                if op == b"\"" {
                    // L'operatore " modifica anche le spaziature delle
                    // righe successive: conservarle al di fuori del q/Q.
                    changed = format!(" {:.12} Tw {:.12} Tc ", number(args[0])?, number(args[1])?);
                }
                changed.push_str(&format!(" ET q BT 100 Tz 0 Ts {tm} Tm "));
                if let Some(rgb) = color {
                    changed.push_str(&rgb.map(|c| format!("{:.8}", f64::from(c) / 255.)).join(" "));
                    changed.push_str(" rg ");
                }
                let mut bytes = changed.into_bytes();
                if let Some(new_text) = encoded {
                    bytes.extend_from_slice(new_text);
                } else if op == b"TJ" && first_string > start {
                    bytes.push(b'[');
                    bytes.extend_from_slice(&data[first_string..i]);
                } else if op == b"Tj" {
                    bytes.extend_from_slice(&data[start..i]);
                } else if matches!(op, b"'" | b"\"") {
                    // Il T* implicito è già nella posizione da ripristinare.
                    bytes.extend_from_slice(args[n - 1]);
                    bytes.extend_from_slice(b" Tj");
                } else {
                    return Err(UNSAFE.into());
                }
                bytes.extend_from_slice(b" ET Q BT ");
                bytes.extend_from_slice(&t.restore_position());
                replace(start..i, &bytes)?;
            }
            Edit::Move(_) if kind == b't' => {}
            Edit::Move(m)
                if (kind == b'd' && state.clipped)
                    || (kind == b'p'
                        && (clipped
                            || (state.clipped && (m[1] != 0. || m[2] != 0. || m[0] < 0.)))) =>
            {
                // Spostare solo il Do lascerebbe sul posto la sua maschera.
                // Includere il q più interno che precede tutti i ritagli,
                // verificando fino al Q che ogni oggetto sia selezionato.
                let level = stack
                    .iter()
                    .rposition(|(s, _, _)| !s.clipped)
                    .ok_or(UNSAFE)?;
                let (parent, pos, paints) = stack[level];
                if paints != index {
                    return Err(UNSAFE.into());
                }
                let matrix = values(local(parent.ctm, m)?)?;
                replace(pos + 1..pos + 1, format!("\n{matrix} cm\n").as_bytes())?;
                moving_scope = Some(level + 1);
            }
            Edit::Move(m) if matches!(kind, b'p' | b'd') && !clipped => {
                let matrix = values(local(state.ctm, m)?)?;
                replace(begin..begin, format!("\nq {matrix} cm\n").as_bytes())?;
                replace(i..i, b"\nQ\n")?;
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

// In alcuni moduli ogni carattere è una sequenza autonoma «Tf (x) Tj ET».
// Cambia solo i byte dei glifi richiesti. Non ricodificare gli altri numeri,
// gli spazi di allineamento e le matrici che fissano le colonne del modulo.
pub(super) fn replace_glyphs(data: &[u8], glyphs: &[Option<u8>], font: &str) -> Result<Vec<u8>> {
    let (mut i, mut last, mut count) = (0, 0, 0);
    let mut dst = Vec::new();
    let mut tokens = Vec::<Range<usize>>::new();
    while i < data.len() {
        skip(data, &mut i);
        if i == data.len() {
            break;
        }
        let start = i;
        token(data, &mut i, 0)?;
        if matches!(
            &data[start..i],
            b"BI" | b"ID" | b"EI" | b"TJ" | b"'" | b"\""
        ) {
            return Err(UNSAFE.into());
        }
        if &data[start..i] == b"Tj" {
            if tokens.len() < 4 {
                return Err(UNSAFE.into());
            }
            let [name, size, tf, operand] = &tokens[tokens.len() - 4..] else {
                return Err(UNSAFE.into());
            };
            let mut end = i;
            skip(data, &mut end);
            let stop = end;
            token(data, &mut end, 0)?;
            if &data[stop..end] != b"ET"
                || &data[tf.clone()] != b"Tf"
                || !matches!(data[operand.start], b'(' | b'<')
                || data[name.start] != b'/'
                || !std::str::from_utf8(&data[size.clone()])?
                    .parse::<f32>()?
                    .is_finite()
            {
                return Err(UNSAFE.into());
            }
            if let Some(byte) = glyphs.get(count).ok_or(UNSAFE)? {
                dst.extend_from_slice(data.get(last..name.start).ok_or(UNSAFE)?);
                dst.extend_from_slice(format!("/{font} ").as_bytes());
                dst.extend_from_slice(&data[size.clone()]);
                dst.extend_from_slice(format!(" Tf <{byte:02X}> Tj").as_bytes());
                last = i;
            }
            count += 1;
        }
        if tokens.len() == 4 {
            tokens.remove(0);
        }
        tokens.push(start..i);
    }
    if count != glyphs.len() {
        return Err(UNSAFE.into());
    }
    dst.extend_from_slice(&data[last..]);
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
    fn split_only_an_exact_page_clip_around_selected_siblings() -> Result<()> {
        let stream = b"q 0 0 200 300 re W n q /A Do Q q /B Do Q q /C Do Q Q";
        let page = [0., 0., 200., 300.];
        let split = isolate_page_clip(stream, b"ddd", &[1], page);
        assert_eq!(
            &*split,
            b"q 0 0 200 300 re W n q /A Do Q \nQ\nq /B Do Q\nq 0 0 200 300 re W n\n q /C Do Q Q"
        );
        assert!(rotate(&split, b"ddd", &[1], [0., -1., 1., 0., 5., 12.]).is_ok());
        for guarded in [
            b"q 0 0 200 299 re W n q /A Do Q q /B Do Q Q".as_slice(),
            b"q 0 0 200 300 re W n q /A Do /B Do Q Q",
            b"q 0 0 200 300 re W n 0.3 g q /A Do Q q /B Do Q Q",
            b"q 1 0 0 1 3 0 cm 0 0 200 300 re W n q /A Do Q q /B Do Q Q",
        ] {
            assert_eq!(
                isolate_page_clip(guarded, b"dd", &[1], page).as_ref(),
                guarded
            );
        }
        Ok(())
    }

    #[test]
    fn move_a_clipped_illustration_with_a_rotated_multiline_label() -> Result<()> {
        let scope = b"q 0 0 200 200 re W n q /Shade Do Q 15 20 24 24 re f 15 20 24 24 re S Q";
        let photo = b"q 15 20 m 39 20 l 27 44 l h W* n q 24 0 0 24 15 20 cm /Photo Do Q Q";
        let label =
            b"BT /F 1 Tf 0 8 -8 0 27 23 Tm [(A) 5 (B)] TJ 0 -1 Td (C) Tj ( ) Tj 0 -1 Td (D) Tj ET";
        let data = [
            &b"/Keep Do "[..],
            scope,
            b" ",
            photo,
            b" ",
            label,
            b" /Keep Do",
        ]
        .concat();
        let kinds = b"ddppdttttd";
        let group = &[1, 2, 3, 4, 5, 6, 7, 8];
        let moved = translate(&data, kinds, group, [10., -3.])?;
        let text = std::str::from_utf8(&moved)?;
        assert_eq!(
            text.matches("10.000000000000 -3.000000000000 cm").count(),
            2
        );
        assert!(text.contains("37.000000000000 20.000000000000 Tm  [(A) 5 (B)] TJ 0 -1 Td (C) Tj ( ) Tj 0 -1 Td (D) Tj ET"));
        assert!(text.contains(std::str::from_utf8(&scope[1..])?));
        assert!(text.contains(std::str::from_utf8(&photo[1..])?));
        let edited = patch(&moved, kinds, group, None, b"q /New Do Q")?;
        let text = std::str::from_utf8(&edited)?;
        assert_eq!(text.matches(" Do").count(), 3);
        assert!(text.starts_with("/Keep Do \nq /New Do Q\n"));
        assert!(text.ends_with(" /Keep Do"));
        assert!(!text.contains("Tj") && !text.contains("TJ"));
        Ok(())
    }

    #[test]
    fn translate_a_single_line_and_restore_following_baseline() -> Result<()> {
        let data = b"BT 0 2 -2 0 30 40 Tm (A) Tj 0 -3 TD (B) Tj T* (C) Tj ET";
        let moved = translate(data, b"ttt", &[1], [1., 2.])?;
        let text = std::str::from_utf8(&moved)?;
        assert!(text.starts_with("BT 0 2 -2 0 30 40 Tm (A) Tj 0 -3 TD "));
        assert!(text.contains("37.000000000000 42.000000000000 Tm (B) Tj"));
        assert!(text.ends_with("42.000000000000 40.000000000000 Tm (C) Tj ET"));
        Ok(())
    }

    #[test]
    fn translate_independent_clips_but_never_move_an_unselected_peer() -> Result<()> {
        let data =
            b"q 0 2 -2 0 20 30 cm q 0 0 10 5 re W n /A Do Q /Keep Do q 30 10 4 5 re W n /B Do Q Q";
        let moved = translate(data, b"ddd", &[0, 2], [6., -2.])?;
        let text = std::str::from_utf8(&moved)?;
        assert_eq!(
            text.matches("-1.000000000000 -3.000000000000 cm").count(),
            2
        );
        assert!(text.contains("0 0 10 5 re W n /A Do Q /Keep Do q"));
        for data in [
            &b"q 0 0 30 40 re W n /A Do /B Do Q"[..],
            b"0 0 30 40 re W n q /A Do Q /B Do",
        ] {
            assert!(translate(data, b"dd", &[0], [1., 2.]).is_err());
            assert!(translate(data, b"dd", &[1], [1., 2.]).is_err());
        }
        let inline = b"BT 1 0 0 1 20 40 Tm (A) Tj (B) Tj ET";
        assert!(translate(inline, b"tt", &[1], [1., 2.]).is_err());
        Ok(())
    }

    #[test]
    fn move_and_recolor_a_mask_with_its_fills_but_not_its_neighbours() -> Result<()> {
        let data = b"q 0 0 15 15 re W* S 0 0 4 25 re f 8 0 4 25 re f* Q 35 0 10 5 re S";
        let kinds = b"pppp";
        let colored = stroke(data, kinds, &[0], [255, 0, 0])?;
        let moved = translate(&colored, kinds, &[0, 1, 2], [4., 7.])?;
        let result = std::str::from_utf8(&moved)?;
        assert_eq!(result.matches(" cm").count(), 1);
        assert!(result.contains(" RG\n0 0 15 15 re W* S"));
        assert!(result.ends_with("Q 35 0 10 5 re S"));
        assert!(translate(data, kinds, &[0, 1], [4., 7.]).is_err());
        assert!(stroke(
            b"q 0 0 10 10 re W S 0 0 3 3 re S Q",
            b"pp",
            &[0],
            [255, 0, 0]
        )
        .is_err());
        assert!(stroke(b"0 0 10 10 re W S", b"p", &[0], [255, 0, 0]).is_err());
        Ok(())
    }

    #[test]
    fn malformed_text_does_not_consume_a_neighbour() {
        for stream in [
            &b"BT [25 (A) TJ ET"[..],
            b"BT 12 TJ ET",
            b"BT /Invalid Tj ET",
            b"BT (A) \" ET",
            b"BT 1 2 << /Fake (A) >> \" ET",
            b"BT [100 -75] TJ ET",
        ] {
            assert!(restyle(stream, b"t", 0, ID.map(|v| v as f32), None, None, None).is_err());
        }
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
