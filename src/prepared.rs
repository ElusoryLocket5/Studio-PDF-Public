//! Optional, read-only selection data from the isolated reader. Identity is
//! attached by the host, never received from the document or the wire.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Weak;

const MAX_OBJECTS: usize = 2048;
const MAX_INKS: usize = 8192;
const MAX_GLYPH_WORK: usize = 2_000_000;
const MAX_STOPS: usize = 65_536;

#[derive(Default, Serialize, Deserialize)]
pub struct Prepared {
    #[serde(skip)]
    source: Option<(Weak<[u8]>, i32)>,
    rows: BTreeMap<usize, Row>,
    images: BTreeMap<usize, [u32; 2]>,
    colors: BTreeMap<usize, Vec<[u8; 3]>>,
}

#[derive(Serialize, Deserialize)]
struct Row {
    anchor: [f32; 2],
    rgb: [u8; 3],
    stops: Vec<f32>,
}

fn single_image_size(source: &pdf_index::Inspection<'_>, index: i32) -> Option<[u32; 2]> {
    source
        .with_document(None, |doc| {
            // Keep the live index even if the shortcut is not applicable.
            Ok((|| -> Result<[u32; 2]> {
                let id = structure::page_id(doc, index)?;
                let p =
                    image_move::cache::Page::capture(doc, Some(source.bytes()), id, &mut (2 << 20))
                        .ok_or("page")?;
                let ids = p.streams.iter().map(|(key, _)| *key).collect::<Vec<_>>();
                if overlays::streams(doc, id)?
                    != ids
                        .iter()
                        .copied()
                        .map(lopdf::Object::Reference)
                        .collect::<Vec<_>>()
                {
                    return Err("contents".into());
                }
                let draw = image_move::PageDraw::read(ids, 0, 1, |i, _| {
                    image_move::content(&p.streams[i].1)
                })?;
                let resources = overlays::resources(doc, id)?;
                let (_, key) = photo_object::xobject(doc, &resources, &draw.data[draw.draw.call])?;
                let dict = &doc.get_object(key)?.as_stream()?.dict;
                if dict.get(b"Subtype")?.as_name()? != b"Image"
                    || dict.has(b"ImageMask")
                    || dict.has(b"F")
                {
                    return Err("image".into());
                }
                let side = |key: &[u8]| -> Result<i32> {
                    Ok(dict.get_deref(key, doc)?.as_i64()?.try_into()?)
                };
                let (w, h) = (side(b"Width")?, side(b"Height")?);
                pdf_pixels::checked(w, h)?;
                Ok([w.try_into()?, h.try_into()?])
            })()
            .ok())
        })
        .ok()
        .flatten()
}

impl Prepared {
    #[cfg(test)]
    pub(crate) fn read(doc: &PdfDocument<'_>, index: i32, preview: &Preview) -> Self {
        Self::indexed(doc, index, preview, None)
    }

    pub(crate) fn indexed(
        doc: &PdfDocument<'_>,
        index: i32,
        preview: &Preview,
        source: Option<&pdf_index::Inspection<'_>>,
    ) -> Self {
        let mut result = Self::default();
        if preview.read_only
            || preview.encrypted
            || !doc
                .permissions()
                .can_extract_text_and_graphics()
                .unwrap_or(false)
        {
            return result;
        }
        let Ok(page) = doc.pages().get(index) else {
            return result;
        };
        let lines = !preview.may_have_fields && !structure::line_marks::has_marks(&page);
        let text = std::cell::OnceCell::new();
        // PDFium walks the whole character array to obtain the glyphs of
        // one row. Bound the total work, including pages made of single letters.
        let mut work = MAX_GLYPH_WORK;
        let mut available = MAX_STOPS;
        for (i, item) in preview
            .items
            .iter()
            .enumerate()
            .filter(|(_, o)| matches!(o.kind, Kind::Image | Kind::Text(_)))
            .take(MAX_OBJECTS)
        {
            let Ok(object) = page.objects().get(i) else {
                continue;
            };
            if !object.is_active().unwrap_or(false) {
                continue;
            }
            if matches!(item.kind, Kind::Image) {
                // Only use the direct resource when this page has exactly one
                // object and one unambiguous Do. Metadata from PDFium can
                // decode a large cover four times for just width and height.
                let hint = source
                    .filter(|s| {
                        preview.items.len() == 1
                            && object.as_image_object().is_some()
                            && s.has_deferred()
                    })
                    .and_then(|s| single_image_size(s, index));
                if let Some(pixels) = hint.or_else(|| photo_size(&object).ok()) {
                    if !pixels.contains(&0) {
                        result.images.insert(i, pixels);
                    }
                }
                continue;
            }
            if !lines || work == 0 {
                continue;
            }
            let (Kind::Text(value), Some(row), Some(_)) =
                (&item.kind, object.as_text_object(), &item.font)
            else {
                continue;
            };
            if value.len() >= available || !row.is_visible() {
                continue;
            }
            let Some(source) = text.get_or_init(|| page.text().ok()).as_ref() else {
                continue;
            };
            let cost = source.chars().len();
            if cost > work {
                work = 0;
                continue;
            }
            work -= cost;
            let (Ok(matrix), Ok(c), Ok(chars)) =
                (row.matrix(), object.fill_color(), row.chars(source))
            else {
                continue;
            };
            let anchor = [matrix.e(), matrix.f()];
            let stops = operations::cursor_stops(value, item.bounds, Some(&chars));
            if !anchor
                .iter()
                .chain(&stops)
                .all(|x| x.is_finite() && x.abs() <= 1.0e9)
            {
                continue;
            }
            available -= stops.len();
            result.rows.insert(
                i,
                Row {
                    anchor,
                    rgb: [c.red(), c.green(), c.blue()],
                    stops,
                },
            );
        }
        if preview.may_have_fields {
            // Fields can overlap text. The measured dimensions of an image
            // object remain unambiguous and are verified again on commit.
            return result;
        }
        let mut budget = MAX_INKS;
        for (i, g) in preview.graphics.iter().enumerate().take(MAX_INKS) {
            let cost = g.indices.len() + g.children.len();
            if cost > budget || cost > 64 {
                continue;
            }
            budget -= cost;
            if let Ok(colors) = Engine::page_colors(&page, g) {
                result.colors.insert(i, colors);
            }
        }
        result
    }

    pub(crate) fn valid(&self, p: &Preview) -> bool {
        if self.rows.is_empty() && self.images.is_empty() && self.colors.is_empty() {
            return true;
        }
        let row_valid = |(&i, row): (&usize, &Row)| {
            let Some(Item {
                kind: Kind::Text(value),
                font: Some(_),
                ..
            }) = p.items.get(i)
            else {
                return false;
            };
            value.chars().count() + 1 == row.stops.len()
                && row
                    .anchor
                    .iter()
                    .chain(&row.stops)
                    .all(|x| x.is_finite() && x.abs() <= 1.0e9)
                && row.stops.windows(2).all(|s| s[1] >= s[0])
        };
        !p.read_only
            && !p.encrypted
            && (!p.may_have_fields || (self.rows.is_empty() && self.colors.is_empty()))
            && p.inspection
                .as_ref()
                .is_some_and(|info| info.groups.is_empty())
            && self.rows.len() + self.images.len() <= MAX_OBJECTS
            && self.rows.values().map(|r| r.stops.len()).sum::<usize>() <= MAX_STOPS
            && self.rows.iter().all(row_valid)
            && self.images.iter().all(|(i, size)| {
                !size.contains(&0) && matches!(p.items.get(*i).map(|o| &o.kind), Some(Kind::Image))
            })
            && self.colors.len() <= MAX_INKS
            && self
                .colors
                .iter()
                .all(|(i, c)| *i < p.graphics.len() && c.len() <= 128)
    }

    pub(crate) fn bind(&mut self, data: &Snapshot, page: i32) {
        self.source = Some((Arc::downgrade(data), page));
    }

    pub fn selection(&self, data: &Snapshot, page: i32, indices: &[usize]) -> Option<Selection> {
        let (source, at) = self.source.as_ref()?;
        if *at != page
            || !source.ptr_eq(&Arc::downgrade(data))
            || indices.is_empty()
            || !indices.windows(2).all(|s| s[0] < s[1])
            || !indices
                .iter()
                .all(|i| self.rows.contains_key(i) || self.images.contains_key(i))
        {
            return None;
        }
        Some(Selection {
            snapshot: data.clone(),
            page,
            indices: indices.to_vec(),
            grouped: false,
            original_pixels: match indices {
                [i] => self.pixels(*i),
                _ => None,
            },
        })
    }

    pub fn line(&self, i: usize, item: &Item) -> Option<(Style, LineGeometry)> {
        let row = self.rows.get(&i)?;
        let (font, size) = item.font.as_ref()?;
        Some((
            Style {
                face: Typeface::from_name(font),
                size: *size,
                rgb: row.rgb,
            },
            LineGeometry {
                bounds: item.bounds,
                anchor: row.anchor,
                stops: row.stops.clone(),
                marks: [false; 3],
                highlight_rgb: HIGHLIGHT_RGB,
            },
        ))
    }
    pub fn pixels(&self, i: usize) -> Option<[u32; 2]> {
        self.images.get(&i).copied()
    }
    pub fn palette(&self, i: usize) -> Option<Vec<[u8; 3]>> {
        self.colors.get(&i).cloned()
    }

    pub fn storage(&self) -> usize {
        // Include headroom for B-tree nodes and allocator granularity.
        self.rows.len() * 160
            + self.images.len() * 64
            + self.colors.len() * 128
            + self
                .rows
                .values()
                .map(|r| 4 * r.stops.capacity())
                .sum::<usize>()
            + self
                .colors
                .values()
                .map(|c| 3 * c.capacity())
                .sum::<usize>()
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn prepared_text_matches_direct_reader_and_cannot_cross_revisions() -> Result<()> {
    let path = std::env::var_os("PDFIUM_LIB").unwrap();
    let engine = Engine::load(Path::new(&path))?;
    let data = engine.insert_text(&engine.blank()?, 0, [55., 200.], "A  B", Style::default())?;
    let doc = engine.open(&data)?;
    let mut preview = Engine::preview_page(&doc, &data, 0)?;
    preview.inspection = Some(engine.inspect_page(&data, 0, &preview));
    let hints = Prepared::read(&doc, 0, &preview);
    let mut hints: Prepared = serde_json::from_slice(&serde_json::to_vec(&hints)?)?;
    assert!(hints.valid(&preview));
    assert!(hints.selection(&data, 0, &[0]).is_none());
    hints.bind(&data, 0);
    assert!(hints.selection(&data, 0, &[0]).is_some());
    assert!(hints.selection(&data, 1, &[0]).is_none());
    let other: Snapshot = Arc::from(data.as_ref());
    assert!(hints.selection(&other, 0, &[0]).is_none());
    assert!(hints.selection(&data, 0, &[0, 0]).is_none());
    let (style, line) = hints.line(0, &preview.items[0]).unwrap();
    assert!(style == engine.style_at(&data, 0, 0)?);
    let actual = engine.line_geometry(&data, 0, 0)?;
    assert_eq!(line.anchor, actual.anchor);
    assert_eq!(line.bounds, actual.bounds);
    assert_eq!(line.stops, actual.stops);
    assert_eq!(line.marks, actual.marks);
    preview.read_only = true;
    assert!(!hints.valid(&preview));
    assert!(Prepared::read(&doc, 0, &preview).rows.is_empty());
    Ok(())
}
