//! Selezione di caratteri sul solo foglio visualizzato. Nessun oggetto PDF viene
//! selezionato per lo spostamento e nessun dato è inviato agli appunti qui.
use super::*;
use std::ops::Range;

struct Glyph {
    code: u32,
    bounds: Option<[f32; 4]>,
}

pub struct TextSelection {
    source: Snapshot,
    page: i32,
    glyphs: Vec<Glyph>,
    range: Range<usize>,
    spans: Vec<[f32; 4]>,
}

impl Engine {
    /// Legge la mappa una sola volta entrando nello strumento, anche sui livelli OCR.
    pub fn selectable_text(&self, source: &Snapshot, page: i32) -> Result<TextSelection> {
        let doc = self.open(source)?;
        if page < 0 || !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Il documento non consente l’estrazione del testo.".into());
        }
        let sheet = doc.pages().get(page)?;
        let area = crate::visible_box(&sheet);
        let text = sheet.text()?;
        if text.len() > 500_000 {
            return Err("La pagina contiene troppi caratteri per la selezione.".into());
        }
        let mut glyphs = Vec::new();
        for ch in text.chars().iter() {
            let code = ch.unicode_value();
            if code == 0 {
                continue;
            }
            let bounds = if matches!(code, 9 | 10 | 13) {
                None
            } else {
                ch.loose_bounds()
                    .or_else(|_| ch.tight_bounds())
                    .ok()
                    .map(|r| {
                        [
                            r.left().value,
                            r.bottom().value,
                            r.right().value,
                            r.top().value,
                        ]
                    })
                    .filter(|r| r.iter().all(|v| v.is_finite()) && r[0] < r[2] && r[1] < r[3])
            };
            if let (Some([l, b, r, t]), Some([x, y, right, top])) = (bounds, area) {
                if r <= x || t <= y || l >= right || b >= top {
                    continue;
                }
            }
            glyphs.push(Glyph { code, bounds });
        }
        if !glyphs.iter().any(|g| g.bounds.is_some()) {
            return Err(
                "Nessun testo selezionabile sulla pagina. Per una scansione usa OCR.".into(),
            );
        }
        Ok(TextSelection {
            source: source.clone(),
            page,
            glyphs,
            range: 0..0,
            spans: vec![],
        })
    }
}

impl TextSelection {
    pub fn matches(&self, source: &Snapshot, page: i32) -> bool {
        self.page == page && Arc::ptr_eq(&self.source, source)
    }
    pub fn spans(&self) -> &[[f32; 4]] {
        &self.spans
    }
    pub fn has_selection(&self) -> bool {
        !self.spans.is_empty()
    }
    pub fn clear(&mut self) {
        self.set(0..0)
    }
    pub fn all(&mut self) {
        self.set(0..self.glyphs.len())
    }

    /// Qui si materializza il testo solo quando l’utente chiede Copia.
    pub fn selected_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        let mut units = Vec::with_capacity(self.range.len());
        for glyph in &self.glyphs[self.range.clone()] {
            if let Ok(unit) = u16::try_from(glyph.code) {
                units.push(unit);
            } else if let Some(ch) = char::from_u32(glyph.code) {
                units.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
            }
        }
        Some(
            String::from_utf16_lossy(&units)
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
        )
    }

    fn nearest(&self, [x, y]: [f32; 2]) -> Option<(usize, f32)> {
        self.glyphs
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let [l, b, r, t] = g.bounds?;
                let dx = x - x.clamp(l, r);
                let dy = y - y.clamp(b, t);
                // Privilegia la riga sotto il puntatore durante il trascinamento.
                Some((i, dx * dx + dy * dy * 9.))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub fn word(&mut self, p: [f32; 2]) {
        let Some((i, _)) = self.nearest(p).filter(|(_, d)| *d <= 9.) else {
            return self.clear();
        };
        let is_word = |j: usize| {
            char::from_u32(self.glyphs[j].code)
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '’' | '\''))
        };
        let mut r = i..i + 1;
        if is_word(i) {
            while r.start > 0 && is_word(r.start - 1) {
                r.start -= 1;
            }
            while r.end < self.glyphs.len() && is_word(r.end) {
                r.end += 1;
            }
        }
        self.set(r);
    }

    pub fn drag(&mut self, start: [f32; 2], end: [f32; 2]) {
        let (Some((a, da)), Some((b, db))) = (self.nearest(start), self.nearest(end)) else {
            return self.clear();
        };
        if da > 64. && db > 64. {
            // Evita la selezione del testo più vicino a un gesto sullo spazio vuoto.
            let (x, y) = (start[0].min(end[0]), start[1].min(end[1]));
            let (u, v) = (start[0].max(end[0]), start[1].max(end[1]));
            if !self.glyphs.iter().any(|g| {
                g.bounds
                    .is_some_and(|[l, b, r, t]| l <= u && r >= x && b <= v && t >= y)
            }) {
                return self.clear();
            }
        }
        self.set(a.min(b)..a.max(b) + 1);
    }

    fn set(&mut self, range: Range<usize>) {
        if range == self.range {
            return;
        }
        self.range = range;
        self.spans.clear();
        let mut newline = true;
        for g in &self.glyphs[self.range.clone()] {
            if matches!(g.code, 10 | 13) {
                newline = true;
            }
            let Some([l, b, r, t]) = g.bounds else {
                continue;
            };
            if let Some(prev) = self.spans.last_mut().filter(|_| !newline) {
                let overlap = prev[3].min(t) - prev[1].max(b);
                let height = (prev[3] - prev[1]).min(t - b);
                if overlap >= height * 0.55
                    && l <= prev[2] + height * 0.6
                    && r >= prev[0] - height * 0.6
                {
                    *prev = [
                        prev[0].min(l),
                        prev[1].min(b),
                        prev[2].max(r),
                        prev[3].max(t),
                    ];
                    continue;
                }
            }
            self.spans.push([l, b, r, t]);
            newline = false;
        }
    }
}
