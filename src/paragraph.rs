//! Ricomposizione esplicita, limitata al riquadro di una pagina. Usiamo le
//! metriche dello stesso font PDF impiegato nella scrittura, anche per il Mac.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Paragraph {
    pub width: f32,
    pub spacing: f32,
    pub alignment: Alignment,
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
}

impl Paragraph {
    pub fn new(width: f32) -> Self {
        Self {
            width,
            spacing: 1.25,
            alignment: Alignment::Left,
            following: vec![],
        }
    }
}

struct Row<'a> {
    text: &'a str,
    x: f32,
    y: f32,
}

fn wrap<'a>(
    paragraph: &'a ParagraphEdit<'_>,
    mut measure: impl FnMut(&str) -> Result<f32>,
) -> Result<Vec<Row<'a>>> {
    let opts = paragraph.options;
    let [x, y] = paragraph.anchor;
    let step = opts.spacing * paragraph.style.size;
    let mut rows = vec![];
    let mut line = 0;
    for hard in paragraph.text.split('\n') {
        let mut rest = hard.trim_end_matches(' ');
        if rest.is_empty() {
            line += 1;
            continue;
        }
        let positions: Vec<_> = rest
            .char_indices()
            .map(|(i, _)| i)
            .chain([rest.len()])
            .collect();
        let initial_len = rest.len();
        while !rest.is_empty() {
            if line >= 128 || y - step * line as f32 <= 0. {
                return Err(
                    "Il paragrafo supera la pagina. Riduci il corpo o amplia la colonna.".into(),
                );
            }
            // Ricerca del prefisso più lungo che entra nella colonna. Gli
            // indici sono confini UTF-8, le parole troppo lunghe proseguono
            // alla riga successiva senza eliminare o inventare caratteri.
            let offset = initial_len - rest.len();
            let start = positions.partition_point(|&i| i < offset);
            let ends = &positions[start..];
            let mut ok = 0;
            let mut hi = ends.len();
            // Prima raddoppia il numero di caratteri misurati. Su testi
            // lunghi evitiamo di misurare tutte le righe residue a ogni capo.
            let mut mid = 32.min(ends.len() - 1);
            while hi > ok + 1 {
                let candidate = rest[..ends[mid] - offset].trim_end_matches(' ');
                if candidate.is_empty() || measure(candidate)? <= opts.width {
                    ok = mid;
                } else {
                    hi = mid;
                }
                mid = if hi == ends.len() {
                    (ok * 2).min(hi - 1)
                } else {
                    ok + (hi - ok) / 2
                };
            }
            if ok == 0 {
                return Err("Colonna troppo stretta per il carattere scelto.".into());
            }
            let mut split = ends[ok] - offset;
            if split < rest.len() {
                if let Some(b) = rest[..split]
                    .rfind(' ')
                    .filter(|&b| !rest[..b].trim().is_empty())
                {
                    split = b;
                }
            }
            let text = rest[..split].trim_end_matches(' ');
            if text.is_empty() {
                return Err("Il rientro supera la colonna. Riduci gli spazi iniziali.".into());
            }
            let extra = (opts.width - measure(text)?).max(0.);
            let offset = match opts.alignment {
                Alignment::Left => 0.,
                Alignment::Center => extra * 0.5,
                Alignment::Right => extra,
            };
            rows.push(Row {
                text,
                x: x + offset,
                y: y - step * line as f32,
            });
            line += 1;
            rest = rest[split..].trim_start_matches(' ');
        }
    }
    Ok(rows)
}

impl Engine {
    pub fn edit_paragraph(
        &self,
        bytes: &[u8],
        page: i32,
        edit: ParagraphEdit<'_>,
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
            || !(1.0..=3.).contains(&options.spacing)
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
        if !matches!(style.face, Typeface::System(_) | Typeface::Document(_))
            && edit.text.chars().any(|c| c as u32 > 255)
        {
            return Err("Per questi simboli scegli un carattere installato sul Mac.".into());
        }
        let mut doc = self.editable(bytes)?;
        let font = style.font(&mut doc, edit.text)?;
        let mut p = doc.pages().get(page)?;
        if p.rotation()? != PdfPageRenderRotation::None
            || x + options.width > p.width().value + 0.01
            || y > p.height().value
        {
            return Err("Posiziona la colonna entro una pagina non ruotata.".into());
        }
        let mut indices = vec![];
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
            if t.text() != s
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
                    object.as_text_object().map(|t| t.text()),
                )
            })
            .collect();
        let old_marks = Lines::capture(&p, &indices)?;
        let mut ruler = PdfPageTextObject::new(&doc, "M", font, pp(style.size))?;
        let rows = wrap(&edit, |s| {
            ruler.set_text(s)?;
            let r = ruler.bounds()?.to_rect();
            Ok(r.right().value - r.left().value.min(0.))
        })?;
        drop(ruler);
        if rows.is_empty() {
            return Err("Nessuna riga stampabile.".into());
        }
        p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        for &idx in indices.iter().rev() {
            p.objects_mut().remove_object_at_index(idx)?;
        }
        let [r, g, b] = style.rgb;
        for row in &rows {
            let mut obj = p.objects_mut().create_text_object(
                pp(row.x),
                pp(row.y),
                row.text,
                font,
                pp(style.size),
            )?;
            obj.set_fill_color(PdfColor::new(r, g, b, 255))?;
        }
        p.regenerate_content()?;
        drop(p);
        let saved = self.checked(doc.save_to_bytes()?, doc.pages().len())?;
        drop(doc);
        let mut result = old_marks.removed(self, saved, page)?;
        let start = other.len();
        if edit.marks.contains(&true) {
            result = self.mark_paragraph(result, page, start..start + rows.len(), edit.marks)?;
        }
        let check = self.open(&result)?;
        let p = check.pages().get(page)?;
        if p.objects().len() != start + rows.len() {
            return Err("Il numero di oggetti PDF è cambiato. Bozza mantenuta.".into());
        }
        for (obj, expected) in p.objects().iter().zip(other) {
            if (obj.object_type(), obj.as_text_object().map(|t| t.text())) != expected {
                return Err("Un oggetto esterno al paragrafo è cambiato. Bozza mantenuta.".into());
            }
        }
        let mut frame = LineGeometry::blank(edit.anchor, style.size);
        frame.marks = edit.marks;
        frame.bounds[2] = x + options.width;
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
            if text.text() != row.text
                || (m.e() - row.x).abs() > 0.1
                || (m.f() - row.y).abs() > 0.1
                || (text.scaled_font_size().value - style.size).abs() > 0.1
            {
                return Err("Il PDF non riproduce il testo richiesto. Scegli un altro carattere. La bozza è conservata.".into());
            }
            if !inside(bbox)
                || bbox[0] < -0.01
                || bbox[1] < -0.01
                || bbox[2] > p.width().value + 0.01
                || bbox[3] > p.height().value + 0.01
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
