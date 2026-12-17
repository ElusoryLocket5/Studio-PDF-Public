//! Ricostruzione delle righe per i PDF che disegnano ogni parola o lettera
//! separatamente. La pagina e gli indici degli oggetti rimangono immutati.
use crate::{fonts, Item, Kind};

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FragmentLine {
    /// Ordine di lettura, che può differire dall'ordine di disegno.
    pub indices: Vec<usize>,
    pub text: String,
    pub bounds: [f32; 4],
}

struct Piece<'a> {
    index: usize,
    text: &'a str,
    face: &'a str,
    em: f32,
    base: f32,
    bounds: [f32; 4],
}

fn piece(index: usize, item: &Item) -> Option<Piece<'_>> {
    let Kind::Text(text) = &item.kind else {
        return None;
    };
    let (face, size) = item.font.as_ref()?;
    let em = *size;
    let [l, b, r, t] = item.bounds;
    if !(4.0..=180.0).contains(size)
        || !item.bounds.iter().all(|n| n.is_finite())
        || (text.is_empty() && (r != l || t != b))
        || text.len() > 32768
        || text.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{fffd}' | '\u{0590}'..='\u{08ff}' | '\u{202a}'..='\u{202e}')
        })
        || r < l
        || t < b
        || t - b > 1.35 * em
        || (!text.trim().is_empty() && (r == l || t == b))
    {
        return None;
    }
    // I rettangoli sono quelli dell'inchiostro, non della linea di base.
    // Una virgola o una "g" scendono, gli apostrofi sono in alto.
    let content = text.trim();
    let base = if !content.is_empty() && content.chars().all(|c| "'’‘“”\"".contains(c)) {
        t - em * 0.70
    } else if content.chars().any(|c| "gjpqy,;()[]{}".contains(c)) {
        b + em * 0.17
    } else {
        b
    };
    Some(Piece {
        index,
        // Un Tj che contiene soltanto uno spazio può avere un rettangolo
        // puntiforme e una lettura vuota. Conserva comunque il suo indice.
        text: if text.is_empty() { " " } else { text },
        face,
        em,
        base,
        bounds: item.bounds,
    })
}

impl Piece<'_> {
    fn blocked(&self) -> bool {
        let s = self.text.trim();
        fonts::has_private_symbols(s)
            || s.contains(['□', '☐', '☑', '☒', '✓', '✔', '•', '_'])
            || s.starts_with("...")
            // Due caselle che contengono già frasi sono elementi autonomi.
            || s.split_whitespace().nth(1).is_some()
    }

    fn next_to(&self, next: &Self, dividers: &[[f32; 4]]) -> bool {
        let gap = next.bounds[0] - self.bounds[2];
        let explicit =
            self.text.ends_with(char::is_whitespace) || next.text.starts_with(char::is_whitespace);
        let separate_letters =
            self.text.trim().chars().count() == 1 && next.text.trim().chars().count() == 1;
        let max_gap = if explicit {
            0.91
        } else if separate_letters {
            0.80
        } else {
            0.62
        };
        if self.face != next.face
            || (next.em - self.em).abs() > 0.06
            || self.blocked()
            || next.blocked()
            || gap < -0.13 * self.em
            || gap > max_gap * self.em
            || self.text.trim_end().ends_with(':')
            || next.bounds[0] <= self.bounds[0]
        {
            return false;
        }
        // Un tratto verticale tra i due glifi è un limite di colonna anche
        // quando la spaziatura da sola farebbe pensare a una parola.
        let start = dividers.partition_point(|r| r[0] < self.bounds[2] - 0.03 * self.em);
        !dividers[start..]
            .iter()
            .take_while(|r| r[0] <= next.bounds[0] + 0.03 * self.em)
            .any(|r| {
                r[1] < self.base + 0.5 * self.em
                    && r[3] > self.base + 0.1 * self.em
                    && r[3] - r[1] >= 0.55 * self.em
            })
    }
}

fn combine(mut run: &[Piece<'_>]) -> Option<FragmentLine> {
    while run.first()?.text.trim().is_empty() {
        run = &run[1..];
    }
    while run.last()?.text.trim().is_empty() {
        run = &run[..run.len() - 1];
    }
    if !(2..=128).contains(&run.len()) {
        return None;
    }
    let mut bounds = run[0].bounds;
    let mut text = String::new();
    for (i, p) in run.iter().enumerate() {
        let [l, b, r, t] = p.bounds;
        if i > 0 {
            let prev = &run[i - 1];
            // Le letture di Tj contigui possono contenere uno spazio
            // sintetico alla fine della lettera prima dello spazio vero.
            if p.text == " " && prev.text.ends_with(' ') && !prev.text.trim().is_empty() {
                text.pop();
            }
            // PDFium può già aver assegnato uno spazio al frammento a sinistra.
            let narrow = text.ends_with(['\'', '’', '‘', '“', '('])
                || p.text
                    .starts_with(['\'', '’', '”', ',', '.', ':', ';', ')']);
            let threshold = if narrow { 0.47 } else { 0.24 };
            if l - prev.bounds[2] > threshold * p.em
                && !text.ends_with(char::is_whitespace)
                && !p.text.starts_with(char::is_whitespace)
            {
                text.push(' ');
            }
        }
        text.push_str(p.text);
        if text.len() > 32768 {
            return None;
        }
        bounds = [
            bounds[0].min(l),
            bounds[1].min(b),
            bounds[2].max(r),
            bounds[3].max(t),
        ];
    }
    if !text.chars().any(char::is_alphanumeric) || text.chars().count() > 8192 {
        return None;
    }
    Some(FragmentLine {
        indices: run.iter().map(|p| p.index).collect(),
        text,
        bounds,
    })
}

/// Solo righe orizzontali omogenee. Il chiamante verifica i gruppi, i widget
/// e le proprietà disponibili esclusivamente sul documento PDF originale.
pub fn lines(items: &[Item]) -> Vec<FragmentLine> {
    let mut parts: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(i, o)| piece(i, o))
        .collect();
    if parts.len() < 2 {
        return vec![];
    }
    let mut dividers: Vec<_> = items
        .iter()
        .filter(|o| matches!(o.kind, Kind::Path))
        .filter(|o| o.bounds.iter().all(|n| n.is_finite()) && o.bounds[3] - o.bounds[1] > 2.)
        .flat_map(|o| {
            let [l, b, r, t] = o.bounds;
            [[l, b, l, t], [r, b, r, t]]
        })
        .collect();
    dividers.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    parts.sort_unstable_by(|a, b| b.base.total_cmp(&a.base));
    let mut out = vec![];
    let mut row = parts.as_mut_slice();
    while let Some(first) = row.first() {
        let end = row
            .iter()
            .position(|p| first.base - p.base > 0.24 * first.em.min(p.em))
            .unwrap_or(row.len());
        let (band, rest) = row.split_at_mut(end);
        band.sort_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]));
        let mut start = 0;
        for i in 1..=band.len() {
            if i == band.len() || !band[i - 1].next_to(&band[i], &dividers) {
                if let Some(line) = combine(&band[start..i]) {
                    out.push(line);
                }
                start = i;
            }
        }
        row = rest;
    }
    out
}

pub fn line(items: &[Item], index: usize) -> Option<FragmentLine> {
    piece(index, items.get(index)?)?;
    lines(items)
        .into_iter()
        .find(|r| r.indices.contains(&index))
}

#[cfg(test)]
mod tests {
    use super::*;
    const LONG: &str = concat!(
        "È più facile correggere la città, l'orario e tutte le altre parole, ",
        "anche se ci sono accenti o spazi."
    );
    fn part(x: f32, y: f32, s: &str) -> Item {
        Item {
            kind: Kind::Text(s.into()),
            font: Some(("Helvetica".into(), 10.)),
            photo_form: false,
            photo_clipped: false,
            bounds: [x, y, x + s.chars().count() as f32 * 5., y + 7.],
        }
    }
    #[test]
    fn lettere_parole_e_spazi_in_ordine_visivo() {
        let mut items = vec![
            part(23., 20., "tu"),
            part(4., 20., "S"),
            part(9., 20., "i"),
            part(14., 20., "a"),
            part(4., 5., "Altra"),
            part(34., 5., "riga"),
        ];
        let first = line(&items, 2).unwrap();
        assert_eq!(first.indices, [1, 2, 3, 0]);
        assert_eq!(first.text, "Sia tu");
        assert_eq!(first.bounds, [4., 20., 33., 27.]);
        assert_eq!(line(&items, 4).unwrap().text, "Altra riga");
        items[3].kind = Kind::Text("a ".into());
        assert_eq!(line(&items, 0).unwrap().text, "Sia tu");
    }
    #[test]
    fn rispetta_separazioni_colonne_e_simboli() {
        let mut items = vec![
            part(0., 20., "A"),
            part(8., 20., "B"),
            part(22., 20., "C"),
            part(28., 20., "D"),
        ];
        assert_eq!(lines(&items).len(), 2);
        items.push(Item {
            kind: Kind::Path,
            bounds: [6., 15., 7., 35.],
            ..part(0., 0., "")
        });
        assert!(line(&items, 1).is_none());
        items[2].kind = Kind::Text("☐".into());
        assert!(lines(&items).is_empty());
        items[2].kind = Kind::Text("C".into());
        items[2].font = Some(("Altra".into(), 10.));
        assert!(lines(&items).is_empty());
    }
    #[test]
    fn limiti_e_caselle_adiacenti() {
        let mut items: Vec<_> = (0..129).map(|i| part(6. * i as f32, 20., "i")).collect();
        assert!(lines(&items).is_empty());
        items.truncate(4);
        items.push(Item {
            kind: Kind::Path,
            bounds: [-1., 18., 11.5, 31.],
            ..part(0., 0., "")
        });
        assert_eq!(line(&items, 0).unwrap().indices, [0, 1]);
        assert_eq!(line(&items, 3).unwrap().indices, [2, 3]);
        items[2].bounds[1] = f32::NAN;
        assert!(line(&items, 2).is_none());
    }
    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn lettere_pdfium_indipendenti() -> crate::Result<()> {
        let engine = crate::Engine::load(std::path::Path::new(
            &std::env::var_os("PDFIUM_LIB").unwrap(),
        ))?;
        let mut data = engine.blank()?;
        let mut x = 50.;
        let style = crate::Style {
            face: crate::Typeface::Courier,
            size: 10.,
            ..Default::default()
        };
        for c in "C'è vento".chars() {
            if c != ' ' {
                data = engine.insert_text(&data, 0, [x, 500.], &c.to_string(), style)?;
            }
            x += 6.;
        }
        let preview = engine.preview(&data, 0)?;
        let all = lines(&preview.items);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].text.trim(), "C'è vento");
        let text = "Scrive che oggi c'è un veliero";
        let style = crate::Style::default();
        let original = engine.insert_text(&engine.blank()?, 0, [50., 500.], text, style)?;
        let stops = engine.line_geometry(&original, 0, 0)?.stops;
        let mut data = engine.blank()?;
        for (c, x) in text.chars().zip(stops) {
            if c != ' ' {
                data = engine.insert_text(&data, 0, [x, 500.], &c.to_string(), style)?;
            }
        }
        let preview = engine.preview(&data, 0)?;
        let all = lines(&preview.items);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].text.trim(), text);
        Ok(())
    }

    fn test_pdf(face: &str, ops: String) -> crate::Result<crate::Snapshot> {
        use lopdf::{dictionary, Document, Stream};
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let font = doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>face,"Encoding"=>"WinAnsiEncoding"});
        let contents = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let page = doc.add_object(dictionary! {
            "Type"=>"Page","Parent"=>pages,"Contents"=>contents,
            "MediaBox"=>vec![0.into(),0.into(),1200.into(),650.into()],
            "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font}}
        });
        doc.objects.insert(
            pages,
            dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}.into(),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        let mut data = vec![];
        doc.save_to(&mut data)?;
        Ok(data.into())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn singole_istruzioni_tj_con_spazi() -> crate::Result<()> {
        let engine = crate::Engine::load(std::path::Path::new(
            &std::env::var_os("PDFIUM_LIB").unwrap(),
        ))?;

        for text in ["C'è vento", "Perché  oggi  c'è  il sole?", LONG] {
            let mut ops = String::new();
            for (i, c) in text.chars().enumerate() {
                ops.push_str(&format!(
                    "BT /F1 10 Tf {} 500 Td <{:02X}> Tj ET\n",
                    i * 6 + 40,
                    c as u32
                ));
            }
            ops.push_str("BT /F1 10 Tf 40 400 Td (Altra riga) Tj ET");
            let pdf = test_pdf("Courier", ops)?;
            let preview = engine.preview(&pdf, 0)?;
            let groups = lines(&preview.items);
            assert_eq!(groups.len(), 1);
            let line = &groups[0];
            assert_eq!(line.text, text);
            assert_eq!(line.indices.len(), text.chars().count());
            let mut options = crate::Paragraph::new(900.);
            let mut raw = line.indices.iter().map(|&i| {
                let Kind::Text(s) = &preview.items[i].kind else {
                    panic!()
                };
                (i, s.as_str())
            });
            let first = raw.next().unwrap();
            options.following = raw.map(|(i, s)| (i, s.to_owned())).collect();
            let edited = format!("{}!", line.text);
            let (changed, _) = engine.edit_paragraph(
                &pdf,
                0,
                crate::ParagraphEdit {
                    options: &options,
                    original: Some(first),
                    anchor: [40., 500.],
                    text: &edited,
                    style: engine.style_at(&pdf, 0, 0)?,
                    marks: [false; 3],
                    highlight_rgb: crate::HIGHLIGHT_RGB,
                },
            )?;
            let saved = engine.preview(&changed, 0)?;
            assert_eq!(saved.items.len(), 2);
            assert!(matches!(&saved.items[0].kind,Kind::Text(s) if s=="Altra riga"));
            assert!(matches!(&saved.items[1].kind,Kind::Text(s) if s==&edited));
        }
        Ok(())
    }

    #[test]
    fn spazi_espliciti_e_caselle_complete() {
        let mut items = vec![
            part(4., 20., "S"),
            part(10., 20., "i"),
            part(16., 20., " "),
            part(21., 20., " "),
            part(26., 20., "va"),
        ];
        assert_eq!(line(&items, 1).unwrap().text, "Si  va");
        items[1].kind = Kind::Text("i ".into());
        assert_eq!(line(&items, 1).unwrap().text, "Si  va");
        let labels = [
            part(4., 20., "Data iniziale"),
            part(71., 20., "Data finale"),
        ];
        assert!(lines(&labels).is_empty());
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn testo_proporzionale_e_accenti() -> crate::Result<()> {
        let engine = crate::Engine::load(std::path::Path::new(
            &std::env::var_os("PDFIUM_LIB").unwrap(),
        ))?;
        for (face, font) in [
            (crate::Typeface::Regular, "Helvetica"),
            (crate::Typeface::Times, "Times-Roman"),
        ] {
            let style = crate::Style {
                face,
                size: 10.,
                ..Default::default()
            };
            for text in ["Scrive che oggi c'è un veliero", LONG] {
                let one = engine.insert_text(&engine.blank()?, 0, [40., 500.], text, style)?;
                let xs = engine.line_geometry(&one, 0, 0)?.stops;
                let mut ops = String::new();
                for (x, c) in xs.into_iter().zip(text.chars()) {
                    ops.push_str(&format!(
                        "BT /F1 10 Tf {x:.3} 500 Td <{:02X}> Tj ET\n",
                        c as u32
                    ));
                }
                let preview = engine.preview(&test_pdf(font, ops)?, 0)?;
                let all = lines(&preview.items);
                assert_eq!(all.len(), 1, "{font} {all:?}");
                assert_eq!(all[0].text, text, "{font}");
                assert_eq!(all[0].indices.len(), text.chars().count());
            }
        }
        Ok(())
    }
}
