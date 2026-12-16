//! Confronto di pagine e testo visibile. Non confronta allegati, metadati,
//! livelli nascosti o l'identità binaria dei file.
use super::tsv_cell;
use crate::{Engine, Result};
use image::RgbaImage;
use pdfium_render::prelude::*;
use sha2::{Digest, Sha256};

const RESOLUTION: i32 = 640;
const MAX_MATRIX: usize = 1_000_000;
const MAX_LINES: usize = 4_000;
const LINES_PER_PAGE: usize = 100;
const MAX_TEXT: usize = 1_000_000;

#[derive(Debug)]
pub struct LineChange {
    pub left: Option<(usize, String)>,
    pub right: Option<(usize, String)>,
}
#[derive(Debug)]
pub struct PageChange {
    pub left: Option<i32>,
    pub right: Option<i32>,
    pub visual: bool,
    pub resized: bool,
    pub text_changed: bool,
    pub lines: Vec<LineChange>,
    pub abbreviated: bool,
}
impl PageChange {
    pub fn label(&self) -> String {
        match (self.left, self.right) {
            (Some(l), Some(r)) => format!(
                "Pagina {} → {} · {}",
                l + 1,
                r + 1,
                if self.resized {
                    "dimensioni diverse"
                } else if self.text_changed {
                    "testo modificato"
                } else {
                    "differenza visiva"
                }
            ),
            (Some(l), None) => format!("Pagina {} rimossa", l + 1),
            (None, Some(r)) => format!("Pagina {} aggiunta", r + 1),
            _ => String::new(),
        }
    }
}

#[derive(Debug)]
pub struct Comparison {
    pub original: i32,
    pub revised: i32,
    pub unchanged: usize,
    pub approximate: bool,
    /// Indice nella seconda scheda per ciascuna pagina della prima.
    /// Una pagina rimossa non ha corrispondenza.
    pub aligned_pages: Vec<Option<i32>>,
    pub changes: Vec<PageChange>,
}

impl Comparison {
    pub fn summary(&self) -> String {
        let added = self.changes.iter().filter(|c| c.left.is_none()).count();
        let removed = self.changes.iter().filter(|c| c.right.is_none()).count();
        let changed = self.changes.len() - added - removed;
        format!("Pagine invariate {}   ·   Modificate {changed}   ·   Aggiunte {added}   ·   Rimosse {removed}",self.unchanged)
    }
    pub fn to_tsv(&self) -> String {
        let mut text="Pagina originale\tPagina confronto\tDifferenza\tRiga originale\tPrima\tRiga confronto\tDopo\n".to_owned();
        for change in &self.changes {
            let page = |p: Option<i32>| p.map(|n| (n + 1).to_string()).unwrap_or_default();
            let header = format!(
                "{}\t{}\t{}",
                page(change.left),
                page(change.right),
                change.label()
            );
            if change.lines.is_empty() {
                text.push_str(&format!("{header}\t\t\t\t\n"));
            }
            let fields = |val: &Option<(usize, String)>| {
                val.as_ref()
                    .map(|(i, s)| format!("{i}\t{}", tsv_cell(s)))
                    .unwrap_or_else(|| "\t".into())
            };
            for line in &change.lines {
                text.push_str(&format!(
                    "{header}\t{}\t{}\n",
                    fields(&line.left),
                    fields(&line.right)
                ));
            }
            if change.abbreviated {
                text.push_str(&format!("{header} · Estratto parziale\t\t\t\t\n"));
            }
        }
        text
    }
}

type Pair = (Option<usize>, Option<usize>);

/// Le pagine (o righe) invariate sono ancore. Un'inserzione iniziale non
/// trasforma tutto il resto in sostituzioni. Matrice limitata a 2 MiB.
fn align<T: PartialEq>(a: &[T], b: &[T], budget: &mut usize) -> (Vec<Pair>, bool) {
    let mut pairs = Vec::with_capacity(a.len().max(b.len()));
    let mut first = 0;
    while first < a.len().min(b.len()) && a[first] == b[first] {
        pairs.push((Some(first), Some(first)));
        first += 1;
    }
    let (mut last_a, mut last_b) = (a.len(), b.len());
    while last_a > first && last_b > first && a[last_a - 1] == b[last_b - 1] {
        last_a -= 1;
        last_b -= 1;
    }
    let n = last_a - first;
    let m = last_b - first;
    let cells = (n + 1).saturating_mul(m + 1);
    let mut anchors = Vec::new();
    let approximate = n > 0 && m > 0 && cells > MAX_MATRIX.min(*budget);
    if n > 0 && m > 0 && !approximate {
        *budget -= cells;
        let mut lens = vec![0u16; cells];
        let at = |i: usize, j: usize| i * (m + 1) + j;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lens[at(i, j)] = if a[first + i] == b[first + j] {
                    1 + lens[at(i + 1, j + 1)]
                } else {
                    lens[at(i + 1, j)].max(lens[at(i, j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a[first + i] == b[first + j] {
                anchors.push((first + i, first + j));
                i += 1;
                j += 1;
            } else if lens[at(i + 1, j)] >= lens[at(i, j + 1)] {
                i += 1;
            } else {
                j += 1;
            }
        }
    } else if approximate {
        // Ricerca locale a costo lineare per le sequenze molto lunghe.
        let (mut i, mut j) = (first, first);
        while i < last_a && j < last_b {
            if a[i] == b[j] {
                anchors.push((i, j));
                i += 1;
                j += 1;
                continue;
            }
            if let Some(distance) = (1..=12).find(|&k| {
                (i + k < last_a && a[i + k] == b[j]) || (j + k < last_b && a[i] == b[j + k])
            }) {
                if i + distance < last_a && a[i + distance] == b[j] {
                    i += distance;
                } else {
                    j += distance;
                }
            } else {
                i += 1;
                j += 1;
            }
        }
    }
    let (mut i, mut j) = (first, first);
    for (x, y) in anchors.into_iter().chain(std::iter::once((last_a, last_b))) {
        while i < x || j < y {
            pairs.push(((i < x).then_some(i), (j < y).then_some(j)));
            i += usize::from(i < x);
            j += usize::from(j < y);
        }
        if i < last_a && j < last_b {
            pairs.push((Some(i), Some(j)));
            i += 1;
            j += 1;
        }
    }
    for k in 0..a.len() - last_a {
        pairs.push((Some(last_a + k), Some(last_b + k)));
    }
    (pairs, approximate)
}

#[derive(PartialEq)]
struct Fingerprint {
    visual: [u8; 32],
    text: [u8; 32],
    size: [i32; 2],
}

fn thumbnail(page: &PdfPage<'_>) -> Result<RgbaImage> {
    let bitmap = page.render_with_config(
        &PdfRenderConfig::new()
            .set_target_width(RESOLUTION)
            .set_maximum_height(RESOLUTION * 3 / 2)
            .render_form_data(true)
            .render_annotations(true),
    )?;
    RgbaImage::from_raw(
        bitmap.width() as u32,
        bitmap.height() as u32,
        bitmap.as_rgba_bytes(),
    )
    .ok_or_else(|| "Impossibile leggere l’anteprima.".into())
}

fn fingerprint(page: &PdfPage<'_>) -> Result<Fingerprint> {
    let bitmap = thumbnail(page)?;
    let mut hash = Sha256::new();
    hash.update(bitmap.width().to_le_bytes());
    hash.update(bitmap.height().to_le_bytes());
    hash.update(bitmap.as_raw());
    Ok(Fingerprint {
        visual: hash.finalize().into(),
        text: Sha256::digest(page.text()?.all().as_bytes()).into(),
        size: [
            (page.width().value * 100.).round() as i32,
            (page.height().value * 100.).round() as i32,
        ],
    })
}

fn excerpts(
    change: &mut PageChange,
    left: &str,
    right: &str,
    remaining: &mut usize,
    budget: &mut usize,
) {
    if *remaining == 0 || left.len().max(right.len()) > MAX_TEXT {
        change.abbreviated = true;
        return;
    }
    let a: Vec<_> = left.lines().take(20_001).collect();
    let b: Vec<_> = right.lines().take(20_001).collect();
    let (pairs, approximate) = align(&a, &b, budget);
    change.abbreviated = approximate || a.len() > 20_000 || b.len() > 20_000;
    for (i, j) in pairs {
        if i.is_some() && i.map(|n| a[n]) == j.map(|n| b[n]) {
            continue;
        }
        if *remaining == 0 || change.lines.len() >= LINES_PER_PAGE {
            change.abbreviated = true;
            break;
        }
        let mut snippet = |index: usize, line: &str| {
            let mut shown: String = line.chars().take(240).collect();
            if shown.len() < line.len() {
                shown.push('…');
                change.abbreviated = true;
            }
            (index + 1, shown)
        };
        change.lines.push(LineChange {
            left: i.map(|n| snippet(n, a[n])),
            right: j.map(|n| snippet(n, b[n])),
        });
        *remaining -= 1;
    }
}

impl Engine {
    /// L'avanzamento viene letto prima e dopo ciascuna pagina. Un annullamento
    /// scarta l'intero rapporto invece di mostrare risultati parziali.
    pub fn compare_documents(
        &self,
        first: &[u8],
        second: &[u8],
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Comparison> {
        let left = self.open(first)?;
        let right = self.open(second)?;
        let original = left.pages().len();
        let revised = right.pages().len();
        let total = original as usize + revised as usize;
        let mut done = 0usize;
        let mut check = |at| {
            if progress(at, total * 2) {
                Ok(())
            } else {
                Err("Confronto annullato.")
            }
        };
        check(done)?;
        for doc in [&left, &right] {
            if !doc.permissions().can_extract_text_and_graphics()? {
                return Err("Il documento non consente l’estrazione per il confronto.".into());
            }
        }
        let mut scan = |doc: &PdfDocument<'_>| -> Result<Vec<Fingerprint>> {
            let mut pages = Vec::with_capacity(doc.pages().len() as usize);
            for n in 0..doc.pages().len() {
                pages.push(fingerprint(&doc.pages().get(n)?)?);
                done += 1;
                check(done)?;
            }
            Ok(pages)
        };
        let a = scan(&left)?;
        let b = scan(&right)?;
        let mut budget = 8 * MAX_MATRIX;
        let (pairs, approximate) = align(&a, &b, &mut budget);
        let mut remaining = MAX_LINES;
        let mut result = Comparison {
            original,
            revised,
            approximate,
            unchanged: 0,
            aligned_pages: Vec::with_capacity(original as usize),
            changes: Vec::new(),
        };
        for (i, j) in pairs {
            done += usize::from(i.is_some()) + usize::from(j.is_some());
            check(done)?;
            if i.is_some() {
                result.aligned_pages.push(j.map(|n| n as i32));
            }
            let l = i.map(|n| &a[n]);
            let r = j.map(|n| &b[n]);
            if l == r {
                result.unchanged += 1;
                continue;
            }
            let mut change = PageChange {
                left: i.map(|v| v as i32),
                right: j.map(|v| v as i32),
                visual: l.map(|s| &s.visual) != r.map(|s| &s.visual),
                resized: matches!((l,r),(Some(x),Some(y)) if x.size!=y.size),
                text_changed: l.map(|s| &s.text) != r.map(|s| &s.text),
                lines: Vec::new(),
                abbreviated: false,
            };
            if change.text_changed && remaining > 0 {
                let extract = |doc: &PdfDocument<'_>, page: Option<i32>| -> Result<String> {
                    match page {
                        Some(n) => Ok(doc.pages().get(n)?.text()?.all()),
                        None => Ok(String::new()),
                    }
                };
                excerpts(
                    &mut change,
                    &extract(&left, i.map(|v| v as i32))?,
                    &extract(&right, j.map(|v| v as i32))?,
                    &mut remaining,
                    &mut budget,
                );
            } else if change.text_changed {
                change.abbreviated = true;
            }
            result.changes.push(change);
        }
        Ok(result)
    }

    pub fn comparison_image(&self, bytes: &[u8], page: i32) -> Result<RgbaImage> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let result = thumbnail(&doc.pages().get(page)?)?;
        Ok(result)
    }
}

/// Evidenzia le celle con pixel differenti sulle sole miniature locali.
/// Restituisce la percentuale di pixel diversi prima dell'evidenziazione.
pub fn highlight_changes(a: &mut RgbaImage, b: &mut RgbaImage) -> Option<f32> {
    let (w, h) = a.dimensions();
    if (w, h) != b.dimensions() || w == 0 || h == 0 {
        return None;
    }
    const TILE: u32 = 14;
    let mut changed = 0usize;
    for y in (0..h).step_by(TILE as usize) {
        for x in (0..w).step_by(TILE as usize) {
            let mut mark = false;
            for yy in y..(y + TILE).min(h) {
                for xx in x..(x + TILE).min(w) {
                    if a.get_pixel(xx, yy) != b.get_pixel(xx, yy) {
                        changed += 1;
                        mark = true;
                    }
                }
            }
            if !mark {
                continue;
            }
            for image in [&mut *a, &mut *b] {
                for yy in y..(y + TILE).min(h) {
                    for xx in x..(x + TILE).min(w) {
                        let color = image.get_pixel_mut(xx, yy);
                        let weight = if xx == x || yy == y { 116 } else { 48 };
                        for (i, target) in [238u32, 49, 60].into_iter().enumerate() {
                            color[i] = ((u32::from(color[i]) * (255 - weight) + target * weight)
                                / 255) as u8;
                        }
                    }
                }
            }
        }
    }
    Some(100. * changed as f32 / (w as f32 * h as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligns_insertions_deletions_replacements_and_long_lists() {
        let mut budget = MAX_MATRIX;
        assert_eq!(
            align(b"ABCDEF", b"AXBDEQF", &mut budget).0,
            vec![
                (Some(0), Some(0)),
                (None, Some(1)),
                (Some(1), Some(2)),
                (Some(2), None),
                (Some(3), Some(3)),
                (Some(4), Some(4)),
                (None, Some(5)),
                (Some(5), Some(6)),
            ]
        );
        assert_eq!(
            align(b"ABC", b"AZC", &mut budget).0,
            vec![(Some(0), Some(0)), (Some(1), Some(1)), (Some(2), Some(2))]
        );
        let a: Vec<_> = (0..2000).collect();
        let mut b = a.clone();
        b.insert(1, 4001);
        b.push(5025);
        let (pairs, approximate) = align(&a, &b, &mut budget);
        assert!(approximate);
        assert_eq!(
            pairs
                .iter()
                .filter(|(l, r)| l.is_none() || r.is_none())
                .count(),
            2
        );
        // Verify monotonic coverage even with duplicate pages.
        for n in 0..15 {
            for m in 0..15 {
                let a: Vec<_> = (0..n).map(|k| k % 3).collect();
                let b: Vec<_> = (0..m).map(|k| k % 5).collect();
                let (pairs, _) = align(&a, &b, &mut budget);
                assert!(pairs.iter().filter_map(|p| p.0).eq(0..a.len()));
                assert!(pairs.iter().filter_map(|p| p.1).eq(0..b.len()));
            }
        }
    }

    #[test]
    fn limits_excerpts_and_keeps_spreadsheet_content_as_text() {
        let mut change = PageChange {
            left: Some(0),
            right: Some(0),
            visual: true,
            resized: false,
            text_changed: true,
            lines: Vec::new(),
            abbreviated: false,
        };
        let mut budget = MAX_MATRIX;
        let mut remaining = 1;
        excerpts(
            &mut change,
            "  =SUM(1,2)\nold",
            "@danger\nnew",
            &mut remaining,
            &mut budget,
        );
        assert_eq!(remaining, 0);
        assert!(change.abbreviated);
        let report = Comparison {
            original: 1,
            revised: 1,
            unchanged: 0,
            aligned_pages: vec![Some(0)],
            approximate: false,
            changes: vec![change],
        };
        let table = report.to_tsv();
        assert!(table.contains("'  =SUM") && table.contains("'@danger"));
        assert!(table.contains("parziale"));
    }

    #[test]
    fn pixel_overlay_marks_only_the_different_tile() {
        let mut a = RgbaImage::from_pixel(100, 50, image::Rgba([255; 4]));
        let mut b = a.clone();
        b.get_pixel_mut(20, 23)[1] = 100;
        let pct = highlight_changes(&mut a, &mut b).unwrap();
        assert!((pct - 0.02).abs() < 0.0001);
        assert_eq!(a.get_pixel(1, 1).0, [255; 4]);
        assert_ne!(a.get_pixel(20, 23).0, [255; 4]);
        assert!(highlight_changes(&mut a, &mut RgbaImage::new(1, 2)).is_none());
    }
}
