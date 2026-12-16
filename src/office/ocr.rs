//! Materializza le celle OCR usando lo stesso formato dell'esportazione da PDF.
use super::*;

// Vision usa coordinate normalizzate su entrambi gli assi. Ordinare prima in
// verticale conserva le righe quando il motore legge le colonne separatamente.
fn rows(lines: &[OcrLine], aspect: f32) -> Vec<Row> {
    let mut parts: Vec<_> = lines
        .iter()
        .filter_map(|line| {
            let [l, b, r, t] = line.bounds;
            if line.text.trim().is_empty()
                || !line.bounds.iter().all(|v| v.is_finite())
                || l >= r
                || b >= t
            {
                return None;
            }
            let h = 600. / aspect;
            Some((
                (1. - (b + t) * 0.5) * h,
                (t - b) * h,
                l * 600.,
                r * 600.,
                line.text.trim(),
            ))
        })
        .collect();
    parts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rows = vec![];
    let mut start = 0;
    while start < parts.len() {
        let (y, height, ..) = parts[start];
        let mut end = start + 1;
        while end < parts.len() && parts[end].0 - y <= 0.55 * height.max(parts[end].1) {
            end += 1;
        }
        let group = &mut parts[start..end];
        group.sort_by(|a, b| a.2.total_cmp(&b.2));
        let mut cells: Vec<Cell> = vec![];
        for &(_, h, x, right, value) in group.iter() {
            if let Some(cell) = cells.last_mut() {
                if x - cell.end < 0.95 * height.min(h) {
                    cell.value.push(' ');
                    cell.value.push_str(value);
                    cell.end = cell.end.max(right);
                    continue;
                }
            }
            cells.push(Cell {
                x,
                end: right,
                value: value.to_owned(),
            });
        }
        rows.push(Row { y, height, cells });
        start = end;
    }
    rows
}

/// Il campione è limitato alle prime sei righe della prima tabella.
pub struct OcrWorkbook {
    pub file: Snapshot,
    pub count: usize,
    pub sample: Vec<Vec<String>>,
}

impl Engine {
    /// Numero di pagina a base zero, rapporto larghezza/altezza e righe di Vision.
    /// Il foglio Testo contiene anche le righe senza una struttura riconoscibile.
    pub fn ocr_workbook<'a>(
        pages: impl IntoIterator<Item = (i32, f32, &'a [OcrLine])>,
    ) -> Result<OcrWorkbook> {
        let mut tables = Tables::default();
        let mut sample = Vec::new();
        let mut body = String::new();
        let mut row = 0;
        for (page, aspect, lines) in pages {
            if page < 0 || page == i32::MAX || !aspect.is_finite() || aspect <= 0. {
                return Err("Pagina OCR non valida.".into());
            }
            let lines = rows(lines, aspect);
            for line in &lines {
                let text = line
                    .cells
                    .iter()
                    .map(|c| c.value.as_str())
                    .collect::<Vec<_>>()
                    .join("\t");
                row += 1;
                text_row(&mut body, row, page + 1, &text)?;
            }
            tables.append(&lines, page + 1)?;
            if body
                .len()
                .saturating_add(tables.body.len().saturating_mul(2))
                > 360 * 1024 * 1024
            {
                return Err("Esportazione Excel troppo grande. Dividi il documento.".into());
            }
            if sample.is_empty() && tables.count > 0 {
                if let Some(first) = detect_tables(&lines).first() {
                    for row in first.rows.iter().take(6) {
                        sample.push(
                            first
                                .values(row)
                                .into_iter()
                                .take(12)
                                .map(|s| s.unwrap_or_default().chars().take(128).collect())
                                .collect(),
                        );
                    }
                }
            }
        }
        if row == 0 {
            return Err("Nessun testo riconosciuto.".into());
        }
        Ok(OcrWorkbook {
            file: Self::workbook(&body, row, &tables)?.into(),
            count: tables.count,
            sample,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn righe_sparse_con_accenti_codici_e_formule_letterali() -> Result<()> {
        let cell = |text: &str, x: f32, y: f32| OcrLine {
            text: text.into(),
            bounds: [x, y, x + 0.07, y + 0.021],
        };
        let lines = [
            cell("=1+1", 0.6, 0.75),
            cell("Città", 0.1, 0.8),
            cell("001", 0.6, 0.8),
            cell("A & B", 0.1, 0.75),
            cell("di", 0.18, 0.802),
            cell("Forlì", 0.26, 0.8),
            cell("fuori tabella", 0.1, 0.5),
        ];
        let OcrWorkbook {
            file,
            count,
            sample,
        } = Engine::ocr_workbook([(2, 1., lines.as_slice())])?;
        assert_eq!(count, 1);
        assert_eq!(
            sample,
            vec![vec!["Città di Forlì", "001"], vec!["A & B", "=1+1"]]
        );
        let mut zip = zip::ZipArchive::new(Cursor::new(&file[..]))?;
        let mut all = String::new();
        zip.by_name("xl/worksheets/sheet1.xml")?
            .read_to_string(&mut all)?;
        assert!(all.contains(">fuori tabella<"));
        let mut sheet = String::new();
        zip.by_name("xl/worksheets/sheet2.xml")?
            .read_to_string(&mut sheet)?;
        for s in [
            "<v>3</v>",
            ">Città di Forlì<",
            ">001<",
            ">=1+1<",
            ">A &amp; B<",
        ] {
            assert!(sheet.contains(s), "{sheet}")
        }
        assert!(!sheet.contains("<f>") && !sheet.contains("fuori tabella"));
        let result = Engine::ocr_workbook([(0, 1., &lines[6..])])?;
        assert_eq!(result.count, 0);
        assert!(result.sample.is_empty());
        assert!(Engine::ocr_workbook([(0, 1., &lines[..0])]).is_err());
        Ok(())
    }
}
