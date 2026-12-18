//! Ricomposizione esplicita, limitata al riquadro di una pagina. Usiamo le
//! metriche dello stesso font PDF impiegato nella scrittura, anche per il Mac.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Alignment {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum ListKind {
    #[default]
    None,
    Bullet,
    Number,
}

#[derive(Clone, Copy, PartialEq)]
pub struct InlineStyle {
    pub style: Style,
    pub marks: [bool; 3],
    pub highlight_rgb: [u8; 3],
}

fn default_highlight() -> [u8; 3] {
    HIGHLIGHT_RGB
}

// egui indicizza per valori scalari Unicode. Si salva il nome PostScript, mai un ID temporaneo.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextSpan {
    start: usize,
    end: usize,
    font: String,
    installed: bool,
    size: f32,
    rgb: [u8; 3],
    marks: [bool; 3],
    #[serde(default = "default_highlight")]
    highlight_rgb: [u8; 3],
}

impl TextSpan {
    fn new(start: usize, end: usize, paint: InlineStyle) -> Self {
        let face = paint.style.face;
        let installed = match face {
            Typeface::System(id) | Typeface::Document(id) => fonts::installed().get(id as usize),
            _ => None,
        };
        Self {
            start,
            end,
            font: installed.map_or_else(|| face.label().to_owned(), |f| f.postscript.clone()),
            installed: installed.is_some(),
            size: paint.style.size,
            rgb: paint.style.rgb,
            marks: paint.marks,
            highlight_rgb: paint.highlight_rgb,
        }
    }

    fn paint(&self) -> InlineStyle {
        let face = if self.installed {
            fonts::installed()
                .iter()
                .find(|f| f.postscript == self.font)
                .map_or_else(
                    || Typeface::from_name(&self.font),
                    |f| Typeface::System(f.id),
                )
        } else {
            Typeface::from_name(&self.font)
        };
        InlineStyle {
            style: Style {
                face,
                size: self.size,
                rgb: self.rgb,
            },
            marks: self.marks,
            highlight_rgb: self.highlight_rgb,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paragraph {
    pub width: f32,
    pub spacing: f32,
    /// Spazi aggiuntivi in punti, solo per paragrafi separati da Invio.
    #[serde(default)]
    pub space_before: f32,
    #[serde(default)]
    pub space_after: f32,
    pub alignment: Alignment,
    #[serde(default)]
    pub indent: f32,
    #[serde(default)]
    pub first_indent: f32,
    #[serde(default)]
    pub right_indent: f32,
    #[serde(default)]
    pub list: ListKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<TextSpan>,
    // Solo righe che l’utente ha esplicitamente incluso, con controllo del testo.
    pub following: Vec<(usize, String)>,
}

pub struct ParagraphEdit<'a> {
    pub options: &'a Paragraph,
    pub original: Option<(usize, &'a str)>,
    pub anchor: [f32; 2],
    pub text: &'a str,
    pub style: Style,
    pub marks: [bool; 3],
    pub highlight_rgb: [u8; 3],
}

impl Paragraph {
    pub fn new(width: f32) -> Self {
        Self {
            width,
            spacing: 1.25,
            space_before: 0.,
            space_after: 0.,
            alignment: Alignment::Left,
            indent: 0.,
            first_indent: 0.,
            right_indent: 0.,
            list: ListKind::None,
            spans: vec![],
            following: vec![],
        }
    }
    pub fn valid_spacing(&self) -> bool {
        (1.0..=3.).contains(&self.spacing)
            && (0.0..=144.).contains(&self.space_before)
            && (0.0..=144.).contains(&self.space_after)
    }
    // Conserva gli stili nei tratti invariati, sostituisce solo il testo modificato.
    pub fn rebase(&mut self, old: &str, new: &str, base: InlineStyle) {
        let prefix = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let old_len = old.chars().count();
        let new_len = new.chars().count();
        let suffix = old
            .chars()
            .rev()
            .zip(new.chars().rev())
            .take(old_len.min(new_len) - prefix)
            .take_while(|(a, b)| a == b)
            .count();
        let mut styles = self.styles(old_len, base);
        let inserted = if old_len - suffix > prefix
            || (prefix > 0 && prefix < old_len && styles[prefix - 1] == styles[prefix])
        {
            styles[prefix]
        } else {
            base
        };
        styles.splice(
            prefix..old_len - suffix,
            std::iter::repeat_n(inserted, new_len - prefix - suffix),
        );
        self.set_styles(&styles, base);
    }
    pub fn valid_runs(&self, len: usize) -> bool {
        let mut last = 0;
        [self.indent, self.first_indent, self.right_indent]
            .iter()
            .all(|n| (0.0..=100_000.).contains(n))
            && self.spans.iter().all(|span| {
                let ok = span.start >= last
                    && span.start < span.end
                    && span.end <= len
                    && !span.font.is_empty()
                    && span.font.len() <= 1024
                    && (4.0..=180.).contains(&span.size);
                last = span.end;
                ok
            })
    }

    pub fn style_at(&self, index: usize, base: InlineStyle) -> InlineStyle {
        self.spans
            .iter()
            .find(|span| span.start <= index && index < span.end)
            .map_or(base, TextSpan::paint)
    }

    pub fn styles(&self, len: usize, base: InlineStyle) -> Vec<InlineStyle> {
        let mut out = vec![base; len];
        for span in &self.spans {
            if let Some(slice) = out.get_mut(span.start..span.end) {
                slice.fill(span.paint());
            }
        }
        out
    }

    pub fn set_styles(&mut self, styles: &[InlineStyle], base: InlineStyle) {
        self.spans.clear();
        let mut i = 0;
        while i < styles.len() {
            let start = i;
            let paint = styles[i];
            i += 1;
            while i < styles.len() && styles[i] == paint {
                i += 1;
            }
            if paint != base {
                self.spans.push(TextSpan::new(start, i, paint));
            }
        }
    }
}

struct Piece {
    gap_after: bool,
    text: String,
    x: f32,
    y: f32,
    paint: usize,
}

struct Plan {
    paints: Vec<InlineStyle>,
    indices: Vec<usize>,
    fonts: Vec<PdfFontToken>,
}

impl Plan {
    fn build(doc: &mut PdfDocument<'_>, edit: &ParagraphEdit<'_>, chars: &[char]) -> Result<Self> {
        let opts = edit.options;
        if !opts.valid_runs(chars.len()) {
            return Err("Intervalli o rientri del paragrafo non validi.".into());
        }
        let base = InlineStyle {
            style: edit.style,
            marks: edit.marks,
            highlight_rgb: edit.highlight_rgb,
        };
        let styles = opts.styles(chars.len(), base);
        let mut paints = Vec::new();
        let mut indices = Vec::new();
        let mut families: Vec<(Typeface, String)> = vec![];
        let mut family_ids = Vec::new();
        for (c, paint) in chars.iter().zip(styles) {
            let face = paint.style.face;
            if !matches!(face, Typeface::System(_) | Typeface::Document(_)) && *c as u32 > 255 {
                return Err(
                    crate::localized!("Per il carattere «{c}» scegli un font installato sul Mac." => "Choose a font installed on this Mac for “{c}”.").into(),
                );
            }
            let idx = if let Some(i) = paints.iter().position(|v| *v == paint) {
                i
            } else {
                if paints.len() >= 256 {
                    return Err("Troppi stili nel paragrafo. Dividilo in due blocchi.".into());
                }
                let f = families
                    .iter()
                    .position(|(existing, _)| *existing == face)
                    .unwrap_or_else(|| {
                        families.push((face, String::new()));
                        families.len() - 1
                    });
                family_ids.push(f);
                paints.push(paint);
                paints.len() - 1
            };
            families[family_ids[idx]].1.push(*c);
            indices.push(idx);
        }
        let tokens = families
            .into_iter()
            .map(|(face, text)| Style { face, ..edit.style }.font(doc, &text))
            .collect::<Result<Vec<_>>>()?;
        let fonts = family_ids.into_iter().map(|id| tokens[id]).collect();
        Ok(Self {
            paints,
            indices,
            fonts,
        })
    }
}

// Il glifo di riferimento misura anche gli spazi e i margini fra due stili.
struct Meter<'a> {
    ruler: PdfPageTextObject<'a>,
    reference: f32,
}
impl Meter<'_> {
    fn width(&mut self, chars: &[char], advance: bool) -> Result<f32> {
        let mut text = chars.iter().collect::<String>();
        if advance {
            text.push('M');
        }
        self.ruler.set_text(text)?;
        let r = self.ruler.bounds()?.to_rect();
        let width = if advance {
            r.right().value - self.reference
        } else {
            r.right().value - r.left().value.min(0.)
        };
        if !width.is_finite() {
            return Err("Misura del carattere non disponibile.".into());
        }
        Ok(width.max(0.))
    }
}

fn ranges(
    indices: &[usize],
    chars: &[char],
    start: usize,
    end: usize,
    justify: bool,
) -> impl Iterator<Item = (usize, usize)> {
    let mut at = start;
    let mut ranges = vec![];
    while at < end {
        let first = at;
        at += 1;
        while at < end
            && indices[at] == indices[first]
            && !(justify && chars[at - 1] == ' ' && chars[at] != ' ')
        {
            at += 1;
        }
        ranges.push((first, at));
    }
    ranges.into_iter()
}

fn wrap(
    edit: &ParagraphEdit<'_>,
    plan: &Plan,
    chars: &[char],
    meters: &mut [Meter<'_>],
) -> Result<Vec<Piece>> {
    let opts = edit.options;
    let [x, mut y] = edit.anchor;
    let ids = &plan.indices;
    let mut pieces = vec![];
    let mut line = 0;
    let mut start = 0;
    let mut number = 0;
    let mut previous_size = 0.0_f32;
    while start < chars.len() {
        // La spaziatura non va ripetuta durante il ritorno automatico a capo.
        y -= opts.space_before;
        if start > 0 {
            y -= opts.space_after;
        }
        let end = chars[start..]
            .iter()
            .position(|&c| c == '\n')
            .map_or(chars.len(), |i| start + i);
        let mut stop = end;
        while stop > start && chars[stop - 1] == ' ' {
            stop -= 1;
        }
        if stop == start {
            previous_size = previous_size.max(edit.style.size);
            y -= previous_size * opts.spacing;
            line += 1;
            start = end + 1;
            continue;
        }
        number += 1;
        let marker = match opts.list {
            ListKind::None => String::new(),
            ListKind::Bullet => String::from("•"),
            ListKind::Number => format!("{number}."),
        };
        let marker_id = ids[start];
        let marker_width = if marker.is_empty() {
            0.
        } else {
            let size = plan.paints[marker_id].style.size;
            meters[marker_id].width(&marker.chars().collect::<Vec<_>>(), false)? + size * 0.52
        };
        let mut at = start;
        while at < stop {
            if line >= 128 {
                return Err("Il paragrafo supera 128 righe.".into());
            }
            let first = at == start;
            let left = opts.indent + if first { opts.first_indent } else { 0. };
            let available = opts.width - left - opts.right_indent - marker_width;
            let measure = |a: usize, b: usize, meters: &mut [Meter<'_>]| -> Result<f32> {
                let mut width = 0.;
                for (i, j) in ranges(ids, chars, a, b, false) {
                    width += meters[ids[i]].width(&chars[i..j], j != b)?;
                }
                Ok(width)
            };
            let mut ok = at;
            let mut hi = stop + 1;
            let mut mid = stop.min(at + 32);
            while hi > ok + 1 {
                let mut tail = mid;
                while tail > at && chars[tail - 1] == ' ' {
                    tail -= 1;
                }
                if tail == at || measure(at, tail, meters)? <= available {
                    ok = mid;
                } else {
                    hi = mid;
                }
                mid = if hi == stop + 1 {
                    stop.min(at + 2 * (ok - at))
                } else {
                    ok + (hi - ok) / 2
                };
            }
            if ok == at {
                return Err(
                    "Colonna troppo stretta. Riduci il rientro o il corpo del carattere.".into(),
                );
            }
            let mut split = ok;
            if split < stop && chars[split] != ' ' && chars[split - 1] != ' ' {
                if let Some(i) = (at..split).rev().find(|&i| chars[i] == ' ') {
                    if chars[at..i].iter().any(|&c| c != ' ') {
                        split = i;
                    }
                }
            }
            let mut tail = split;
            while tail > at && chars[tail - 1] == ' ' {
                tail -= 1;
            }
            if tail == at {
                return Err("Rientro eccessivo. Riduci gli spazi iniziali.".into());
            }
            let justify = opts.alignment == Alignment::Justify && split < stop;
            let mut segments = vec![];
            let mut pos = 0.;
            let mut gaps = 0;
            let mut size = 0.0_f32;
            for (i, j) in ranges(ids, chars, at, tail, justify) {
                let paint = ids[i];
                let content = chars[i..j].iter().collect::<String>();
                let trimmed = content.trim_matches(' ');
                if !trimmed.is_empty() {
                    let prefix = chars[i..j].iter().take_while(|&&c| c == ' ').count();
                    let pad = if prefix > 0 {
                        meters[paint].width(&chars[i..i + prefix], true)?
                    } else {
                        0.
                    };
                    if i + prefix > at && chars[i + prefix - 1] == ' ' && !segments.is_empty() {
                        gaps += 1;
                    }
                    segments.push((
                        paint,
                        trimmed.to_owned(),
                        pos + pad,
                        gaps,
                        j < tail && (chars[j] == ' ' || chars[j - 1] == ' '),
                    ));
                    size = size.max(plan.paints[paint].style.size);
                }
                pos += meters[paint].width(&chars[i..j], j != tail)?;
            }
            let extra = (available - pos).max(0.);
            let offset = match opts.alignment {
                Alignment::Left | Alignment::Justify => 0.,
                Alignment::Center => extra * 0.5,
                Alignment::Right => extra,
            };
            if line > 0 {
                y -= opts.spacing * previous_size.max(size);
            }
            previous_size = size;
            if y <= 0. {
                return Err(
                    "Il paragrafo supera la pagina. Riduci il corpo o amplia la colonna.".into(),
                );
            }
            if first && !marker.is_empty() {
                pieces.push(Piece {
                    text: marker.clone(),
                    gap_after: true,
                    x: x + left + offset,
                    y,
                    paint: marker_id,
                });
            }
            let space = if justify && gaps > 0 {
                extra / gaps as f32
            } else {
                0.
            };
            for (paint, text, advance, before, gap_after) in segments {
                pieces.push(Piece {
                    text,
                    gap_after,
                    x: x + left + marker_width + offset + advance + space * before as f32,
                    y,
                    paint,
                });
            }
            if pieces.len() > 1024 {
                return Err("Troppi frammenti di testo. Dividi il paragrafo.".into());
            }
            at = split;
            while at < stop && chars[at] == ' ' {
                at += 1;
            }
            line += 1;
        }
        start = end + 1;
    }
    Ok(pieces)
}

impl Engine {
    pub fn edit_paragraph(
        &self,
        bytes: &[u8],
        page: i32,
        edit: ParagraphEdit<'_>,
    ) -> Result<(Snapshot, LineGeometry)> {
        self.write_rows(bytes, page, edit, false)
    }

    /// Sostituisce un insieme verificato di glifi con una sola riga PDF.
    /// Anche gli spazi iniziali e finali appartengono alla riga.
    pub fn edit_fragment_line(
        &self,
        bytes: &[u8],
        page: i32,
        edit: ParagraphEdit<'_>,
    ) -> Result<(Snapshot, LineGeometry)> {
        if edit.original.is_none()
            || edit.options.following.is_empty()
            || !edit.options.spans.is_empty()
            || edit.text.contains('\n')
        {
            return Err("Riga di testo non valida.".into());
        }
        let (saved, _) = self.write_rows(bytes, page, edit, true)?;
        let index = self
            .object_count(&saved, page)?
            .checked_sub(1)
            .ok_or("Riga assente.")?;
        let geometry = self.line_geometry(&saved, page, index)?;
        Ok((saved, geometry))
    }

    fn write_rows(
        &self,
        bytes: &[u8],
        page: i32,
        edit: ParagraphEdit<'_>,
        single: bool,
    ) -> Result<(Snapshot, LineGeometry)> {
        let options = edit.options;
        let style = edit.style;
        let [x, y] = edit.anchor;
        if page < 0
            || !x.is_finite()
            || !y.is_finite()
            || x < 0.
            || y <= 0.
            || !(4.0..=180.).contains(&style.size)
            || !options.valid_spacing()
            || !(4.0..=100_000.).contains(&options.width)
            || options.following.len() > 127
            || (edit.original.is_none() && !options.following.is_empty())
        {
            return Err("Dimensioni o posizione del paragrafo non valide.".into());
        }
        if edit.text.trim().is_empty()
            || edit.text.chars().count() > 8192
            || edit.text.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err("Inserisci da 1 a 8192 caratteri senza tabulazioni.".into());
        }
        let mut doc = self.editable(bytes)?;
        let chars = edit.text.chars().collect::<Vec<_>>();
        let plan = Plan::build(&mut doc, &edit, &chars)?;
        let mut p = doc.pages().get(page)?;
        let [left, bottom, width, height] =
            crate::visible_box(&p).ok_or("Limiti della pagina non riconosciuti.")?;
        if x < left || y < bottom || x + options.width > width + 0.01 || y > height {
            return Err("Posiziona la colonna entro la pagina.".into());
        }
        let mut indices = vec![];
        // Una sola pagina di testo per tutte le letture, anche quando il PDF
        // contiene migliaia di oggetti da un solo glifo.
        let source = p.text()?;
        let spacing = text_stream::Spacing::default();
        for (i, s) in edit
            .original
            .into_iter()
            .chain(options.following.iter().map(|(i, s)| (*i, s.as_str())))
        {
            let item = p.objects().get(i)?;
            let t = item
                .as_text_object()
                .ok_or("La selezione del paragrafo è cambiata.")?;
            let m = t.matrix()?;
            let observed = source.for_object(t);
            if (observed != s && spacing.restore(bytes, page, &p, i, observed) != s)
                || indices.contains(&i)
                || !t.is_visible()
                || m.a() <= 0.
                || m.d() <= 0.
                || m.b().abs() > 0.001
                || m.c().abs() > 0.001
            {
                return Err("Seleziona righe orizzontali visibili e non trasformate.".into());
            }
            indices.push(i);
        }
        indices.sort_unstable();
        let other: Vec<_> = p
            .objects()
            .iter()
            .enumerate()
            .filter(|(i, _)| indices.binary_search(i).is_err())
            .map(|(_, object)| {
                (
                    object.object_type(),
                    object
                        .as_text_object()
                        .filter(|_| !single)
                        .map(|t| source.for_object(t)),
                )
            })
            .collect();
        drop(source);
        let old_marks = Lines::capture(&p, &indices)?;
        let rows = if single {
            vec![Piece {
                gap_after: false,
                text: edit.text.to_owned(),
                x,
                y,
                paint: 0,
            }]
        } else {
            let mut meters = Vec::new();
            for (paint, font) in plan.paints.iter().zip(&plan.fonts) {
                let ruler = PdfPageTextObject::new(&doc, "M", *font, pp(paint.style.size))?;
                let reference = ruler.bounds()?.to_rect().right().value;
                meters.push(Meter { ruler, reference });
            }
            wrap(&edit, &plan, &chars, &mut meters)?
        };
        if rows.is_empty() {
            return Err("Nessuna riga stampabile.".into());
        }
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let kinds = text_stream::kinds(&p);
        for row in &rows {
            let style = plan.paints[row.paint].style;
            let [r, g, b] = style.rgb;
            let mut obj = p.objects_mut().create_text_object(
                pp(row.x),
                pp(row.y),
                &row.text,
                plan.fonts[row.paint],
                pp(style.size),
            )?;
            obj.set_fill_color(PdfColor::new(r, g, b, 255))?;
        }
        p.regenerate_content()?;
        drop(p);
        let saved = self.checked(doc.save_to_bytes()?, doc.pages().len())?;
        drop(doc);
        let start = other.len();
        let saved = if indices.is_empty() {
            saved
        } else {
            self.patch_text(bytes, page, &kinds, &indices, Some(&saved))?
        };
        self.verify_text_edit(bytes, &saved, page, &indices, start..start + rows.len())?;
        let saved = self.groups_after_removal(
            bytes,
            saved,
            &Selection {
                snapshot: bytes.into(),
                page,
                indices,
                grouped: false,
                original_pixels: None,
            },
        )?;
        let mut result = old_marks.removed(self, saved, page)?;
        let marks = rows
            .iter()
            .enumerate()
            .map(|(i, row)| (start + i, plan.paints[row.paint]))
            .filter(|(_, paint)| paint.marks.contains(&true))
            .collect::<Vec<_>>();
        if !marks.is_empty() {
            result = self.mark_paragraph(result, page, &marks)?;
        }
        let check = self.open(&result)?;
        let p = check.pages().get(page)?;
        if p.objects().len() != start + rows.len() {
            return Err("Il numero di oggetti PDF è cambiato. Bozza mantenuta.".into());
        }
        let source = p.text()?;
        for (obj, expected) in p.objects().iter().zip(other) {
            let actual = obj
                .as_text_object()
                .filter(|_| !single)
                .map(|t| source.for_object(t));
            // Se la riga inizia con un simbolo separato, PDFium può
            // aggiungere uno spazio sintetico al simbolo solo finché il
            // testo gli è adiacente. I byte originali e i pixel del simbolo
            // sono già stati verificati prima di applicare le decorazioni.
            let synthetic_space = matches!((&expected.1,&actual),(Some(x),Some(y))
                if fonts::has_private_symbols(x) && (x.strip_suffix(' ')==Some(y.as_str()) || y.strip_suffix(' ')==Some(x.as_str())));
            if obj.object_type() != expected.0 || (actual != expected.1 && !synthetic_space) {
                return Err("Un oggetto esterno al paragrafo è cambiato. Bozza mantenuta.".into());
            }
        }
        drop(source);
        let mut frame = LineGeometry::blank(edit.anchor, style.size);
        frame.marks = edit.marks;
        frame.highlight_rgb = edit.highlight_rgb;
        frame.bounds[2] = x + options.width;
        let spacing = text_stream::Spacing::default();
        for (i, row) in rows.iter().enumerate() {
            let obj = p.objects().get(start + i)?;
            let text = obj
                .as_text_object()
                .ok_or("Riga assente dopo il salvataggio.")?;
            let m = text.matrix()?;
            let rect = obj.bounds()?.to_rect();
            let bbox = [
                rect.left().value,
                rect.bottom().value,
                rect.right().value,
                rect.top().value,
            ];
            let style = plan.paints[row.paint].style;
            let color = obj.fill_color()?;
            // PDFium può includere uno spazio sintetico fra oggetti separati sulla stessa riga.
            // Solo una spaziatura intenzionale ammette questa differenza.
            let mut actual = text.text();
            if actual != row.text && (row.text.contains("  ") || actual.ends_with(' ')) {
                actual = spacing.restore(&result, page, &p, start + i, actual);
            }
            let matches = actual == row.text
                || (row.gap_after && actual.strip_suffix(' ') == Some(row.text.as_str()));
            if [color.red(), color.green(), color.blue()] != style.rgb
                || !matches
                || (m.e() - row.x).abs() > 0.1
                || (m.f() - row.y).abs() > 0.1
                || (text.scaled_font_size().value - style.size).abs() > 0.1
            {
                return Err("Il PDF non riproduce il testo richiesto. Scegli un altro carattere. La bozza è conservata.".into());
            }
            if !inside(bbox)
                || bbox[0] < left - 0.01
                || bbox[1] < bottom - 0.01
                || bbox[2] > width + 0.01
                || bbox[3] > height + 0.01
            {
                return Err(
                    "Il testo uscirebbe dalla pagina. Riduci il corpo, l’interlinea o il testo."
                        .into(),
                );
            }
            frame.bounds[0] = frame.bounds[0].min(bbox[0]);
            frame.bounds[1] = frame.bounds[1].min(bbox[1]);
            frame.bounds[3] = frame.bounds[3].max(bbox[3]);
        }
        drop(p);
        drop(check);
        Ok((result, frame))
    }
}
