//! Esportazioni OOXML locali con testo, immagini e tabelle.
use super::*;
mod excel;
mod ocr;
mod presentation;
pub use ocr::OcrWorkbook;
use std::io::Cursor;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const PRESENTATION: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const GROUP: &str =
    r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
fn escape(s: &str) -> String {
    s.chars()
        .filter(|c| (!c.is_control() || *c == '\t') && !matches!(*c, '\u{fffe}' | '\u{ffff}'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
fn rel(id: usize, kind: &str, target: &str) -> String {
    format!(r#"<Relationship Id="rId{id}" Type="{OFFICE}/{kind}" Target="{target}"/>"#)
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Office {
    Word,
    WordPages,
    WordTables,
    Excel,
    Slides,
    SlideImages,
}
struct Parts {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    types: String,
    total: u64,
}
impl Parts {
    fn new(main: &str) -> Result<Self> {
        let mut p = Self {
            zip: ZipWriter::new(Cursor::new(vec![])),
            types: String::new(),
            total: 0,
        };
        p.rels("_rels/.rels", &rel(1, "officeDocument", main))?;
        Ok(p)
    }
    fn put(&mut self, path: &str, data: &[u8]) -> Result<()> {
        self.total = self.total.saturating_add(data.len() as u64);
        if self.total > 384 * 1024 * 1024 {
            return Err("Esportazione troppo grande. Dividi il documento in più parti.".into());
        }
        self.zip.start_file(
            path,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        self.zip.write_all(data)?;
        Ok(())
    }
    fn xml(&mut self, path: &str, kind: &str, body: &str) -> Result<()> {
        if !kind.is_empty() {
            self.types.push_str(&format!(r#"<Override PartName="/{path}" ContentType="application/vnd.openxmlformats-officedocument.{kind}+xml"/>"#));
        }
        self.put(
            path,
            format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>{body}"#).as_bytes(),
        )
    }
    fn rels(&mut self, path: &str, body: &str) -> Result<()> {
        self.xml(
            path,
            "",
            &format!(r#"<Relationships xmlns="{PACKAGE}">{body}</Relationships>"#),
        )
    }
    fn finish(mut self) -> Result<Vec<u8>> {
        let types = format!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>{}</Types>"#,
            self.types
        );
        self.xml("[Content_Types].xml", "", &types)?;
        Ok(self.zip.finish()?.into_inner())
    }
}
// Word measures page sizes and offsets in twentieths of a point. Pictures
// use EMUs and are never stretched to fill a different aspect ratio.
#[derive(Default)]
struct Word {
    next_id: usize,
    relationships: String,
    body: String,
}
impl Word {
    fn picture(
        &mut self,
        parts: &mut Parts,
        image: &image::RgbaImage,
        width: f32,
    ) -> Result<(String, f32)> {
        let scale = (width / image.width() as f32).min(1550. / image.height() as f32);
        let height = image.height() as f32 * scale;
        let (w, h) = (
            (image.width() as f32 * scale * 12_700.).round() as u32,
            (height * 12_700.).round() as u32,
        );
        let mut data = Cursor::new(Vec::new());
        image.write_to(&mut data, image::ImageFormat::Png)?;
        self.next_id += 1;
        let id = self.next_id;
        let filename = format!("media/immagine{id}.png");
        parts.put(&format!("word/{filename}"), data.get_ref())?;
        self.relationships.push_str(&rel(id, "image", &filename));
        let pic = format!(
            r#"<w:r><w:rPr><w:sz w:val="2"/></w:rPr><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{w}" cy="{h}"/><wp:docPr id="{id}" name="Immagine {id}"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Immagine {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        );
        Ok((pic, height))
    }

    fn paragraph(&mut self, left: f32, before: f32, height: f32, run: &str) {
        let indent = (left * 20.).round() as u32;
        let space = (before * 20.).round() as u32;
        let line = (height * 20.).ceil().max(20.) as u32;
        self.body.push_str(&format!(r#"<w:p><w:pPr><w:spacing w:before="{space}" w:after="0" w:line="{line}" w:lineRule="exact"/><w:ind w:left="{indent}"/><w:rPr><w:sz w:val="2"/></w:rPr></w:pPr>{run}</w:p>"#));
    }

    fn section(&mut self, width: f32, height: f32, last: bool) {
        let orient = if width > height {
            "landscape"
        } else {
            "portrait"
        };
        let (w, h) = ((width * 20.).round() as u32, (height * 20.).round() as u32);
        let sect = format!(
            r#"<w:sectPr><w:type w:val="nextPage"/><w:pgSz w:w="{w}" w:h="{h}" w:orient="{orient}"/><w:pgMar w:top="0" w:right="0" w:bottom="0" w:left="0" w:header="0" w:footer="0" w:gutter="0"/></w:sectPr>"#
        );
        if last {
            self.body.push_str(&sect);
        } else {
            // Place the section break on the final paragraph, not a trailing
            // empty paragraph which can force a spurious blank page.
            let i = self
                .body
                .rfind("</w:pPr>")
                .expect("pagina Word con paragrafo");
            self.body.insert_str(i, &sect);
        }
    }

    fn finish(self, mut parts: Parts) -> Result<Vec<u8>> {
        if self.next_id > 0 {
            parts.rels("word/_rels/document.xml.rels", &self.relationships)?;
        }
        let xml = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="{OFFICE}" xmlns:a="{DRAWING}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>{}</w:body></w:document>"#,
            self.body
        );
        parts.xml("word/document.xml", "wordprocessingml.document.main", &xml)?;
        parts.finish()
    }
}

fn family_name(name: &str) -> String {
    let family = name
        .rsplit('+')
        .next()
        .unwrap_or("")
        .split('-')
        .next()
        .unwrap_or("");
    let family = match family {
        "" | "ArialMT" => "Arial",
        "Times" | "TimesNewRomanPSMT" | "TimesNewRomanPS" => "Times New Roman",
        "AptosDisplay" => "Aptos Display",
        other => other,
    };
    escape(family).replace('"', "&quot;")
}
fn word_style(first: &PdfPageTextChar<'_>, scale: f32) -> (String, f32) {
    let name = first.font_name();
    let lower = name.to_ascii_lowercase();
    let family = family_name(&name);
    let bold = if lower.contains("bold") || first.font_is_bold_reenforced() {
        "<w:b/>"
    } else {
        ""
    };
    let italic = if lower.contains("italic") || lower.contains("oblique") || first.font_is_italic()
    {
        "<w:i/>"
    } else {
        ""
    };
    let color = first.fill_color().map_or_else(
        |_| "000000".into(),
        |c| format!("{:02X}{:02X}{:02X}", c.red(), c.green(), c.blue()),
    );
    let mut size = first.scaled_font_size().value.abs() * scale;
    if !size.is_finite() || size < 2. {
        size = 11.
    }
    let half = (size * 2.).round().clamp(4., 320.) as u32;
    (
        format!(
            r#"<w:rPr><w:rFonts w:ascii="{family}" w:hAnsi="{family}"/>{bold}{italic}<w:color w:val="{color}"/><w:sz w:val="{half}"/></w:rPr>"#
        ),
        half as f32 * 0.5,
    )
}

impl Engine {
    fn word(&self, bytes: &[u8], doc: &PdfDocument<'_>, format: Office) -> Result<Vec<u8>> {
        let mut archive = Parts::new("word/document.xml")?;
        let mut word = Word::default();
        for index in 0..doc.pages().len() {
            crate::worker::page_checkpoint()?;
            let p = doc.pages().get(index)?;
            let (pw, ph) = (p.width().value, p.height().value);
            if !pw.is_finite() || !ph.is_finite() || pw < 1. || ph < 1. {
                return Err("Dimensioni non valide per Word.".into());
            }
            // Word accepts a maximum page size of 22 inches.
            let scale = (1584. / pw.max(ph)).min(1.);
            let width = (pw * scale).max(36.);
            let height = (ph * scale).max(36.);
            let start = word.body.len();
            if format == Office::WordPages {
                let bitmap = self.render_page(bytes, index, 1654)?;
                let target = (width - 3.)
                    .min((height - 4.) * bitmap.width() as f32 / bitmap.height() as f32);
                let (drawing, h) = word.picture(&mut archive, &bitmap, target)?;
                word.paragraph(0., 0., h + 2., &drawing);
            } else {
                let plane = super::searchable::Plane::new(&p)?;
                let text = super::searchable::visible_text(&p)?;
                let page_text = p.text()?;
                let chars = page_text.chars();
                let mut glyphs = chars.iter().filter(|c| {
                    c.unicode_char().is_some_and(|v| !v.is_whitespace())
                        && c.tight_bounds()
                            .ok()
                            .and_then(|r| plane.project(r))
                            .is_some()
                });
                let mut elements = vec![];
                let mut last_y = 12.;
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    let first = glyphs.next();
                    for _ in line.chars().filter(|v| !v.is_whitespace()).skip(1) {
                        glyphs.next();
                    }
                    let (props, size) = first
                        .as_ref()
                        .map(|c| word_style(c, scale))
                        .unwrap_or_else(|| (String::new(), 11.));
                    let [x, y, _, _] = first
                        .and_then(|c| c.tight_bounds().ok())
                        .and_then(|r| plane.project(r))
                        .unwrap_or([12., last_y, 0., 0.]);
                    let run = format!(
                        r#"<w:r>{props}<w:t xml:space="preserve">{}</w:t></w:r>"#,
                        escape(line)
                    );
                    elements.push(Block {
                        top: y * scale,
                        left: x * scale,
                        height: size * 1.25,
                        run,
                        source: Some(line),
                    });
                    last_y = y + size * 1.25;
                }
                if format == Office::WordTables {
                    let rows = page_rows(&p)?;
                    for table in detect_tables(&rows) {
                        table.merge_into(&mut elements, scale, width);
                    }
                }
                // Rasterise the visible crop only. A clipped PDF photograph can
                // contain unrelated pixels outside its visible area.
                let mut pictures = Vec::new();
                let mut rendered = None;
                let mut image_area = 0.;
                let mut ocr_layer = None;
                for object in p
                    .objects()
                    .iter()
                    .filter(|o| o.object_type() == PdfPageObjectType::Image)
                {
                    let Some([l, t, r, b]) = object
                        .bounds()
                        .ok()
                        .and_then(|v| plane.project(v.to_rect()))
                    else {
                        continue;
                    };
                    if (r - l) < 1. || (b - t) < 1. {
                        continue;
                    }
                    // A header or page number is not a transcript. Only omit
                    // a full-page scan when the visible crop actually has
                    // searchable, non-painting PDF text (3 Tr). Check once,
                    // and only for pages with a large background image.
                    if (r - l) * (b - t) > 0.85 * pw * ph
                        && !text.trim().is_empty()
                        && *ocr_layer.get_or_insert_with(|| {
                            p.objects().iter().any(|obj| {
                                obj.as_text_object().is_some_and(|run| {
                                    run.render_mode() == PdfPageTextRenderMode::Invisible
                                        && run
                                            .bounds()
                                            .ok()
                                            .and_then(|b| plane.project(b.to_rect()))
                                            .is_some()
                                        && !run.text().trim().is_empty()
                                })
                            })
                        })
                    {
                        continue;
                    }
                    image_area += (r - l) * (b - t);
                    if image_area > 4. * pw * ph {
                        return Err("Troppe immagini sovrapposte. Scegli «Conservare l’aspetto delle pagine».".into());
                    }
                    if rendered.is_none() {
                        rendered = Some(self.render_page(bytes, index, 1654)?)
                    }
                    let image = rendered.as_ref().unwrap();
                    let x = |v: f32| {
                        (v / pw * image.width() as f32)
                            .round()
                            .clamp(0., image.width() as f32) as u32
                    };
                    let y = |v: f32| {
                        (v / ph * image.height() as f32)
                            .round()
                            .clamp(0., image.height() as f32) as u32
                    };
                    let (x1, y1, x2, y2) = (x(l), y(t), x(r), y(b));
                    if x1 >= x2 || y1 >= y2 {
                        continue;
                    }
                    let cropped =
                        image::imageops::crop_imm(image, x1, y1, x2 - x1, y2 - y1).to_image();
                    let (run, h) =
                        word.picture(&mut archive, &cropped, ((r - l) * scale).min(width - 3.))?;
                    pictures.push(Block {
                        top: t * scale,
                        left: l * scale,
                        height: h + 1.,
                        run,
                        source: None,
                    });
                }
                // Preserve PDF reading order for text. Place inline pictures
                // before the next paragraph below their top edge.
                let mut cursor = 0.;
                pictures.sort_by(|a, b| a.top.total_cmp(&b.top));
                let mut pictures = pictures.iter().peekable();
                let mut emit = |block: &Block| {
                    let gap = (block.top - cursor).max(0.);
                    if block.run.starts_with("<w:tbl>") {
                        if gap > 1. {
                            word.paragraph(0., gap - 1., 1., "");
                        }
                        word.body.push_str(&block.run);
                        word.paragraph(0., 0., 1., "");
                    } else {
                        word.paragraph(block.left.min(width - 10.), gap, block.height, &block.run);
                    }
                    cursor += gap + block.height;
                };
                for item in &elements {
                    while pictures.peek().is_some_and(|img| img.top <= item.top) {
                        emit(pictures.next().unwrap());
                    }
                    emit(item);
                }
                for img in pictures {
                    emit(img);
                }
            }
            if word.body.len() == start {
                word.paragraph(0., 0., 1., "");
            }
            word.section(width, height, index + 1 == doc.pages().len());
        }
        word.finish(archive)
    }
}

/// A cell is a sequence of glyphs on the same baseline. Preserve codes such
/// as "0024" as literal strings (never interpret a leading '=' as a formula).
struct Cell {
    x: f32,
    end: f32,
    value: String,
}
struct Row {
    y: f32,
    height: f32,
    cells: Vec<Cell>,
}
fn page_rows(page: &PdfPage<'_>) -> Result<Vec<Row>> {
    let plane = super::searchable::Plane::new(page)?;
    let mut glyphs = Vec::new();
    let text = page.text()?;
    let mut space = false;
    for ch in text.chars().iter() {
        let Some(c) = ch.unicode_char() else { continue };
        if c.is_whitespace() || c.is_control() {
            space = true;
            continue;
        }
        let Some([l, t, r, b]) = ch.tight_bounds().ok().and_then(|rect| plane.project(rect)) else {
            continue;
        };
        let height = (b - t)
            .max(ch.scaled_font_size().value.abs() * 0.72)
            .clamp(2., 200.);
        glyphs.push(((t + b) / 2., height, l, r, c, space));
        space = false;
    }
    glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rows = Vec::new();
    let mut start = 0;
    while start < glyphs.len() {
        let (y, height, ..) = glyphs[start];
        let mut end = start + 1;
        while end < glyphs.len() && glyphs[end].0 - y <= 0.6 * height.max(glyphs[end].1) {
            end += 1;
        }
        let group = &mut glyphs[start..end];
        group.sort_by(|a, b| a.2.total_cmp(&b.2));
        let mut cells: Vec<Cell> = Vec::new();
        for &(_, h, x, right, c, space) in group.iter() {
            if let Some(last) = cells.last_mut() {
                let gap = x - last.end;
                if gap < 1.6 * height.max(h) {
                    if space || gap > 0.65 * height.max(h) {
                        last.value.push(' ');
                    }
                    last.value.push(c);
                    last.end = last.end.max(right);
                    continue;
                }
            }
            cells.push(Cell {
                x,
                end: right,
                value: c.to_string(),
            });
        }
        rows.push(Row { y, height, cells });
        start = end;
    }
    Ok(rows)
}

fn column(n: usize) -> String {
    let mut n = n;
    let mut title = String::new();
    while n > 0 {
        n -= 1;
        title.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    title
}
fn aligned(reference: &[Cell], row: &[Cell], tolerance: f32) -> Vec<(usize, usize)> {
    let mut cursor = 0;
    let mut pairs = Vec::new();
    for (i, c) in row.iter().enumerate() {
        if let Some(j) = (cursor..reference.len()).find(|&j| {
            let r = &reference[j];
            (c.x - r.x).abs().min((c.end - r.end).abs()) <= tolerance
        }) {
            pairs.push((i, j));
            cursor = j + 1;
        }
    }
    pairs
}

struct Block<'a> {
    top: f32,
    left: f32,
    height: f32,
    run: String,
    source: Option<&'a str>,
}
struct Table<'a> {
    rows: &'a [Row],
    reference: &'a [Cell],
}
fn detect_tables(lines: &[Row]) -> Vec<Table<'_>> {
    let mut groups = Vec::new();
    let mut i = 0;
    while i + 1 < lines.len() {
        let row = &lines[i];
        if !(2..=256).contains(&row.cells.len()) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        let mut widest = i;
        while end < lines.len()
            && lines[end].cells.len() <= 256
            && lines[end].y - lines[end - 1].y < 4. * lines[end - 1].height.max(lines[end].height)
        {
            let next = &lines[end];
            let reference = &lines[widest].cells;
            let pairs = aligned(reference, &next.cells, 8.);
            if pairs.len() < 2 || pairs.len() != reference.len().min(next.cells.len()) {
                break;
            }
            if next.cells.len() > reference.len() {
                widest = end
            }
            end += 1;
        }
        if end == i + 1 {
            i += 1;
            continue;
        }
        groups.push(Table {
            rows: &lines[i..end],
            reference: &lines[widest].cells,
        });
        i = end;
    }
    groups
}

impl Table<'_> {
    fn values<'b>(&self, row: &'b Row) -> Vec<Option<&'b str>> {
        let mapping = aligned(self.reference, &row.cells, 8.);
        let mut cells = vec![None; self.reference.len()];
        for (i, c) in row.cells.iter().enumerate() {
            let col = if mapping.len() == row.cells.len() {
                mapping[i].1
            } else {
                i
            };
            cells[col] = Some(c.value.as_str());
        }
        cells
    }

    /// Convert only if all characters in this visual group agree with the
    /// existing paragraph text in reading order. Leave ambiguous groups intact.
    fn merge_into(&self, blocks: &mut Vec<Block<'_>>, scale: f32, width: f32) {
        if self.reference.len() > 63 {
            return;
        }
        let first = &self.rows[0];
        let last = &self.rows[self.rows.len() - 1];
        let top = (first.y - first.height) * scale;
        let bottom = (last.y + last.height) * scale;
        let inside = |b: &Block| b.top >= top && b.top <= bottom && b.source.is_some();
        let Some(start) = blocks.iter().position(&inside) else {
            return;
        };
        let end = start + blocks[start..].iter().take_while(|b| inside(b)).count();
        let letters = |s: &str| s.chars().filter(|v| !v.is_whitespace()).collect::<String>();
        let original: String = blocks[start..end]
            .iter()
            .filter_map(|b| b.source)
            .map(letters)
            .collect();
        let detected: String = self
            .rows
            .iter()
            .flat_map(|r| &r.cells)
            .map(|c| letters(&c.value))
            .collect();
        if original != detected || original.is_empty() {
            return;
        }
        let left = self.reference[0].x * scale;
        let space = (width - left - 2.).max(1.);
        let mut body = format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="{}" w:type="dxa"/><w:tblInd w:w="{}" w:type="dxa"/><w:tblBorders>"#,
            (space * 20.) as u32,
            (left * 20.) as u32
        );
        for edge in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            body.push_str(&format!(
                r#"<w:{edge} w:val="single" w:sz="4" w:color="CBD3DE"/>"#
            ));
        }
        body.push_str("</w:tblBorders></w:tblPr><w:tblGrid>");
        let widths = self
            .reference
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let end = self
                    .reference
                    .get(i + 1)
                    .map_or(width - 2., |n| n.x * scale);
                ((end - c.x * scale) * 20.).max(20.) as u32
            })
            .collect::<Vec<_>>();
        for size in &widths {
            body.push_str(&format!(r#"<w:gridCol w:w="{size}"/>"#));
        }
        body.push_str("</w:tblGrid>");
        for row in self.rows {
            body.push_str("<w:tr>");
            let font = (row.height * scale * 2.5).clamp(12., 56.) as u32;
            for (size, value) in widths.iter().zip(self.values(row)) {
                let value = escape(value.unwrap_or(""));
                body.push_str(&format!(r#"<w:tc><w:tcPr><w:tcW w:w="{size}" w:type="dxa"/></w:tcPr><w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:rPr><w:sz w:val="{font}"/></w:rPr><w:t xml:space="preserve">{value}</w:t></w:r></w:p></w:tc>"#));
            }
            body.push_str("</w:tr>");
        }
        body.push_str("</w:tbl>");
        blocks.splice(
            start..end,
            [Block {
                top,
                left,
                height: bottom - top,
                run: body,
                source: None,
            }],
        );
    }
}

fn text_row(body: &mut String, row: usize, page: i32, line: &str) -> Result<()> {
    let n = row + 1;
    if n > 1_048_576 || line.encode_utf16().count() > 32_767 {
        return Err("Testo troppo lungo per Excel. Esporta in TXT.".into());
    }
    let s = excel::literal(line);
    body.push_str(&format!(r#"<row r="{n}"><c r="A{n}"><v>{}</v></c><c r="B{n}" t="inlineStr"><is><t xml:space="preserve">{s}</t></is></c></row>"#,page));
    Ok(())
}

#[derive(Default)]
struct Tables {
    data: excel::Data,
    body: String,
    row: usize,
    count: usize,
    columns: usize,
}

impl Tables {
    fn append(&mut self, lines: &[Row], page: i32) -> Result<()> {
        for table in detect_tables(lines) {
            self.data.append(&table, page)?;
            self.count += 1;
            self.columns = self.columns.max(table.reference.len());
            for row in table.rows {
                self.row += 1;
                let n = self.row + 1;
                self.body.push_str(&format!(
                    r#"<row r="{n}"><c r="A{n}"><v>{page}</v></c><c r="B{n}"><v>{}</v></c>"#,
                    self.count
                ));
                for (col, value) in table.values(row).into_iter().enumerate() {
                    let Some(value) = value else { continue };
                    let key = column(col + 3);
                    let value = excel::literal(value);
                    self.body.push_str(&format!(r#"<c r="{key}{n}" t="inlineStr"><is><t xml:space="preserve">{value}</t></is></c>"#));
                }
                self.body.push_str("</row>");
            }
        }
        Ok(())
    }
    fn xml(&self, ns: &str) -> String {
        let page_title = crate::localization::tr("Pagina");
        let table_title = crate::localization::tr("Tabella");
        let column_title = crate::localization::tr("Colonna");
        let mut headings = format!(
            r#"<c r="A1" t="inlineStr"><is><t>{page_title}</t></is></c><c r="B1" t="inlineStr"><is><t>{table_title}</t></is></c>"#,
        );
        for col in 1..=self.columns {
            let key = column(col + 2);
            headings.push_str(&format!(
                r#"<c r="{key}1" t="inlineStr"><is><t>{column_title} {col}</t></is></c>"#
            ));
        }
        format!(
            r#"<worksheet xmlns="{ns}"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><cols><col min="1" max="2" width="12" customWidth="1"/><col min="3" max="{}" width="26" customWidth="1"/></cols><sheetData><row r="1">{headings}</row>{}</sheetData><autoFilter ref="A1:{}{}"/></worksheet>"#,
            self.columns + 2,
            self.body,
            column(self.columns + 2),
            self.row + 1
        )
    }
}

impl Engine {
    /// Esportazione locale per lotti e Comandi Rapidi. Un solo documento aperto,
    /// limiti espliciti e una possibilità di annullare fra una pagina e la successiva.
    pub fn export_text(
        &self,
        bytes: &[u8],
        stop: &std::sync::atomic::AtomicBool,
    ) -> Result<String> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let mut text = String::new();
        for index in 0..doc.pages().len() {
            if stop.load(std::sync::atomic::Ordering::Acquire) {
                return Err("Interrotto.".into());
            }
            crate::worker::page_checkpoint()?;
            let page = doc.pages().get(index)?;
            let content = super::searchable::visible_text(&page)?;
            if text.len().saturating_add(content.len()) > 64 * 1024 * 1024 {
                return Err("Il testo supera il limite di 64 MB.".into());
            }
            if index != 0 {
                text.push_str("\n\x0C\n");
            }
            text.push_str(&content);
        }
        if text.trim().is_empty() {
            return Err("Nessun testo selezionabile. Prova prima l’OCR.".into());
        }
        Ok(text)
    }

    pub fn readable_text(&self, bytes: &[u8], page: i32) -> Result<String> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? || page < 0 {
            return Err("Estrazione non consentita.".into());
        }
        let p = doc.pages().get(page)?;
        super::searchable::visible_text(&p)
    }
    pub fn office(&self, bytes: &[u8], format: Office) -> Result<Vec<u8>> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? {
            return Err("Estrazione non consentita.".into());
        }
        let count = doc.pages().len();
        if count == 0 {
            return Err("Documento senza pagine.".into());
        }
        match format {
            Office::Slides | Office::SlideImages => {
                self.slides(bytes, &doc, format == Office::Slides)
            }
            Office::Word | Office::WordPages | Office::WordTables => self.word(bytes, &doc, format),
            Office::Excel => self.excel(&doc),
        }
    }

    fn excel(&self, doc: &PdfDocument<'_>) -> Result<Vec<u8>> {
        let mut body = String::new();
        let mut row = 0;
        let mut tables = Tables::default();
        for i in 0..doc.pages().len() {
            crate::worker::page_checkpoint()?;
            let page = doc.pages().get(i)?;
            let text = super::searchable::visible_text(&page)?;
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                row += 1;
                text_row(&mut body, row, i + 1, line)?;
            }
            tables.append(&page_rows(&page)?, i + 1)?;
            if body
                .len()
                .saturating_add(tables.body.len().saturating_mul(2))
                > 360 * 1024 * 1024
            {
                return Err(
                    "Esportazione Excel troppo grande. Dividi il documento in più parti.".into(),
                );
            }
            if tables.row >= 1_048_576 {
                return Err("Troppe righe per Excel. Dividi il documento in più parti.".into());
            }
        }
        if row == 0 {
            return Err("Nessun testo estraibile. Crea prima un PDF ricercabile con OCR.".into());
        }
        Self::workbook(&body, row, &tables)
    }
    fn workbook(body: &str, row: usize, tables: &Tables) -> Result<Vec<u8>> {
        let mut p = Parts::new("xl/workbook.xml")?;
        let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let page_title = crate::localization::tr("Pagina");
        let text_title = crate::localization::tr("Testo");
        let mut sheets = format!(r#"<sheet name="{text_title}" sheetId="1" r:id="rId1"/>"#);
        let mut relationships = rel(1, "worksheet", "worksheets/sheet1.xml");
        if tables.count > 0 {
            sheets.push_str(&format!(
                r#"<sheet name="{}" sheetId="2" r:id="rId2"/>"#,
                crate::localization::tr("Tabelle")
            ));
            relationships.push_str(&rel(2, "worksheet", "worksheets/sheet2.xml"));
            sheets.push_str(&format!(
                r#"<sheet name="{}" sheetId="3" r:id="rId3"/>"#,
                crate::localization::tr("Dati")
            ));
            relationships.push_str(&rel(3, "worksheet", "worksheets/sheet3.xml"));
            relationships.push_str(&rel(4, "styles", "styles.xml"));
            tables.data.write(&mut p, ns)?;
            p.xml(
                "xl/worksheets/sheet2.xml",
                "spreadsheetml.worksheet",
                &tables.xml(ns),
            )?;
        }
        p.xml(
            "xl/workbook.xml",
            "spreadsheetml.sheet.main",
            &format!(
                r#"<workbook xmlns="{ns}" xmlns:r="{OFFICE}"><sheets>{sheets}</sheets></workbook>"#
            ),
        )?;
        p.rels("xl/_rels/workbook.xml.rels", &relationships)?;
        p.xml("xl/worksheets/sheet1.xml","spreadsheetml.worksheet",&format!(r#"<worksheet xmlns="{ns}"><cols><col min="1" max="1" width="12" customWidth="1"/><col min="2" max="2" width="105" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{page_title}</t></is></c><c r="B1" t="inlineStr"><is><t>{text_title}</t></is></c></row>{body}</sheetData><autoFilter ref="A1:B{}"/></worksheet>"#,row+1))?;
        p.finish()
    }
    fn slides(&self, bytes: &[u8], doc: &PdfDocument<'_>, editable: bool) -> Result<Vec<u8>> {
        let count = doc.pages().len();
        let mut p = Parts::new("ppt/presentation.xml")?;
        let ns = format!(r#"xmlns:p="{PRESENTATION}" xmlns:a="{DRAWING}" xmlns:r="{OFFICE}""#);
        let mut ids = String::new();
        let mut rels = rel(1, "slideMaster", "slideMasters/slideMaster1.xml");
        p.xml("ppt/slideMasters/slideMaster1.xml","presentationml.slideMaster",&format!(r#"<p:sldMaster {ns}><p:cSld><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#))?;
        p.rels(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            &(rel(1, "slideLayout", "../slideLayouts/slideLayout1.xml")
                + &rel(2, "theme", "../theme/theme1.xml")),
        )?;
        let colors = [
            ("dk1", "142133"),
            ("lt1", "FFFFFF"),
            ("dk2", "263C52"),
            ("lt2", "EFF2F4"),
            ("accent1", "006D72"),
            ("accent2", "B82837"),
            ("accent3", "298C84"),
            ("accent4", "66458E"),
            ("accent5", "2B5984"),
            ("accent6", "E57829"),
            ("hlink", "2468A3"),
            ("folHlink", "644D79"),
        ];
        let palette = colors
            .into_iter()
            .map(|(key, v)| format!(r#"<a:{key}><a:srgbClr val="{v}"/></a:{key}>"#))
            .collect::<String>();
        let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
        let font = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
        let line = format!("<a:ln>{fill}</a:ln>").repeat(3);
        let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
        let fills = fill.repeat(3);
        p.xml("ppt/theme/theme1.xml","theme",&format!(r#"<a:theme xmlns:a="{DRAWING}" name="Studio PDF"><a:themeElements><a:clrScheme name="Studio PDF">{palette}</a:clrScheme><a:fontScheme name="Arial"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="Studio PDF"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{line}</a:lnStyleLst><a:effectStyleLst>{effect}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#))?;
        p.xml("ppt/slideLayouts/slideLayout1.xml","presentationml.slideLayout",&format!(r#"<p:sldLayout {ns} type="blank"><p:cSld name="Vuota"><p:spTree>{GROUP}</p:spTree></p:cSld></p:sldLayout>"#))?;
        p.rels(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            &rel(1, "slideMaster", "../slideMasters/slideMaster1.xml"),
        )?;
        let (width, height) = (12192000_i64, 6858000_i64);
        for i in 1..=count as usize {
            crate::worker::page_checkpoint()?;
            let img = self.render_page(bytes, i as i32 - 1, 1680)?;
            let scale =
                (width as f64 / img.width() as f64).min(height as f64 / img.height() as f64);
            let (w, h) = (
                (img.width() as f64 * scale) as i64,
                (img.height() as f64 * scale) as i64,
            );
            let (x, y) = ((width - w) / 2, (height - h) / 2);
            let layers = if editable {
                let page = doc.pages().get(i as i32 - 1)?;
                presentation::editable(&page, &img, [x, y], w)
                    .ok()
                    .flatten()
            } else {
                None
            };
            let (img, shapes) = layers.unwrap_or((img, String::new()));
            let mut data = Cursor::new(Vec::new());
            img.write_to(&mut data, image::ImageFormat::Png)?;
            p.put(&format!("ppt/media/page{i}.png"), data.get_ref())?;
            ids.push_str(&format!(
                r#"<p:sldId id="{}" r:id="rId{}"/>"#,
                i + 255,
                i + 1
            ));
            rels.push_str(&rel(i + 1, "slide", &format!("slides/slide{i}.xml")));
            let sr = rel(1, "slideLayout", "../slideLayouts/slideLayout1.xml")
                + &rel(2, "image", &format!("../media/page{i}.png"));
            p.rels(&format!("ppt/slides/_rels/slide{i}.xml.rels"), &sr)?;
            let page_title = crate::localization::tr("Pagina");
            p.xml(&format!("ppt/slides/slide{i}.xml"),"presentationml.slide",&format!(r#"<p:sld {ns}><p:cSld><p:spTree>{GROUP}<p:pic><p:nvPicPr><p:cNvPr id="2" name="{page_title} {i}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>{shapes}</p:spTree></p:cSld></p:sld>"#))?;
        }
        p.rels("ppt/_rels/presentation.xml.rels", &rels)?;
        p.xml("ppt/presentation.xml","presentationml.presentation.main",&format!(r#"<p:presentation {ns}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{width}" cy="{height}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#))?;
        p.finish()
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn word_keeps_a_numbered_scan_and_omits_only_the_ocr_background() -> Result<()> {
    use std::{io::Read, path::PathBuf};
    fn inspect(bytes: Vec<u8>, expected: &str, scan: bool) -> Result<()> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")?
            .read_to_string(&mut xml)?;
        assert!(
            xml.contains(&format!(">{expected}</w:t>")),
            "Testo modificabile mancante nel DOCX"
        );
        assert_eq!(xml.matches("<w:drawing>").count(), usize::from(scan));
        assert_eq!(
            archive
                .file_names()
                .filter(|n| n.starts_with("word/media/"))
                .count(),
            usize::from(scan)
        );
        if scan {
            let mut png = Vec::new();
            archive
                .by_name("word/media/immagine1.png")?
                .read_to_end(&mut png)?;
            let bitmap = image::load_from_memory(&png)?.into_rgb8();
            let center = bitmap.get_pixel(bitmap.width() / 2, bitmap.height() / 2);
            assert!(
                center[2] > 180 && center[0] < 80,
                "Contenuto della scansione mancante"
            );
        }
        Ok(())
    }
    let engine = Engine::load(&PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?,
    ))?;
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        100,
        130,
        image::Rgb([43, 121, 223]),
    ));
    let original = engine.image_document(&image, [400., 520.])?;
    let numbered = engine.insert_text(&original, 0, [192., 16.], "17", Style::default())?;
    let (ocr, pages) = engine.searchable_pdf(
        &original,
        &[vec![OcrLine {
            text: "Testo riconosciuto".into(),
            bounds: [0.1, 0.5, 0.8, 0.55],
        }]],
    )?;
    assert_eq!(pages, 1);
    for mode in [Office::Word, Office::WordTables] {
        inspect(engine.office(&numbered, mode)?, "17", true)?;
        inspect(engine.office(&ocr, mode)?, "Testo riconosciuto", false)?;
    }
    Ok(())
}

#[cfg(test)]
fn read_part(bytes: &[u8], name: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut value = Vec::new();
    archive.by_name(name)?.read_to_end(&mut value)?;
    Ok(value)
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn excel_tabelle_numeriche_filtrabili_e_copia_letterale() -> Result<()> {
    let e = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
    let mut doc = e.blank()?;
    for (row, cells) in [
        ["Codice", "Località", "Valore", "IVA"],
        ["12345", "A & B", "1.234,56", "22%"],
        ["00912", "=2+2", "12,50", "4,5%"],
        ["", "", "", ""],
        ["Nome", "Anno", "Prezzo", ""],
        ["Anna", "2014", "36,99", ""],
    ]
    .iter()
    .enumerate()
    {
        for (col, value) in cells.iter().enumerate() {
            if !value.is_empty() {
                let y = if row >= 4 { 640. } else { 780. };
                doc = e.insert_text(
                    &doc,
                    0,
                    [34. + col as f32 * 124., y - row as f32 * 26.],
                    value,
                    Style::default(),
                )?;
            }
        }
    }
    let bytes = e.office(&doc, Office::Excel)?;
    let part = |name| -> Result<String> { Ok(String::from_utf8(read_part(&bytes, name)?)?) };
    let raw = part("xl/worksheets/sheet2.xml")?;
    let sheet = part("xl/worksheets/sheet3.xml")?;
    assert!(raw.contains(">1.234,56</t>"));
    for expected in [
        r#"r="A3" t="inlineStr""#,
        r#"r="C3" s="3" t="n"><v>1234.56</v>"#,
        r#"r="D3" s="15" t="n"><v>0.22</v>"#,
        "00912",
        "A &amp; B",
        ">=2+2</t>",
        "<v>0.045</v>",
        r#"<tableParts count="2">"#,
    ] {
        assert!(sheet.contains(expected), "{expected} assente: {sheet}");
    }
    assert!(!sheet.contains("<f>"));
    let first = part("xl/tables/table1.xml")?;
    assert!(first.contains(r#"<autoFilter ref="A2:D4"/>"#));
    assert!(first.contains(r#"name="Località""#));
    assert!(part("xl/tables/table2.xml")?.contains(r#"ref="A7:C8""#));
    assert!(part("xl/styles.xml")?.contains(r#"<cellXfs count="22""#));
    assert!(part("xl/worksheets/_rels/sheet3.xml.rels")?.contains("../tables/table2.xml"));
    Ok(())
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn power_point_testo_modificabile_senza_duplicati_o_ocr_invisibile() -> Result<()> {
    let e = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
    let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        120,
        80,
        image::Rgb([49, 86, 129]),
    ));
    let original = e.image_document(&image, [600., 400.])?;
    let title = Style {
        face: Typeface::Bold,
        size: 27.,
        rgb: [244, 219, 127],
    };
    let pdf = e.insert_text(&original, 0, [48., 312.], "Città & Mare", title)?;
    let pdf = e.insert_text(&pdf, 0, [45., 250.], "Seconda riga", Style::default())?;
    let slide = |bytes: &[u8]| -> Result<String> {
        Ok(String::from_utf8(read_part(
            bytes,
            "ppt/slides/slide1.xml",
        )?)?)
    };
    let editable = e.office(&pdf, Office::Slides)?;
    let xml = slide(&editable)?;
    for expected in [
        r#"<a:t>Città &amp; Mare</a:t>"#,
        r#"b="1""#,
        r#"<a:srgbClr val="F4DB7F"/>"#,
        r#"<a:t>Seconda riga</a:t>"#,
    ] {
        assert!(xml.contains(expected), "{xml}");
    }
    assert_eq!(xml.matches("<p:sp>").count(), 2);
    let png = read_part(&editable, "ppt/media/page1.png")?;
    let background = image::load_from_memory(&png)?.into_rgba8();
    let reference = e.render_page(&original, 0, 1680)?;
    assert!(
        background.as_raw() == reference.as_raw(),
        "Lo sfondo deve contenere solo la grafica"
    );
    let masked = e.cover(&pdf, 0, [45., 300., 360., 364.])?;
    let partial = slide(&e.office(&masked, Office::Slides)?)?;
    assert!(!partial.contains("Città"));
    assert!(partial.contains("Seconda riga"));
    let rotated = e.page_op(&pdf, 0, PageOp::Rotate)?;
    assert!(!slide(&e.office(&rotated, Office::Slides)?)?.contains("<p:sp>"));
    let exact = e.office(&pdf, Office::SlideImages)?;
    assert!(!slide(&exact)?.contains("<p:sp>"));
    assert!(
        image::load_from_memory(&read_part(&exact, "ppt/media/page1.png")?)?
            .into_rgba8()
            .as_raw()
            == e.render_page(&pdf, 0, 1680)?.as_raw()
    );
    let (ocr, _) = e.searchable_pdf(
        &original,
        &[vec![OcrLine {
            text: "Livello invisibile".into(),
            bounds: [0.1, 0.5, 0.8, 0.56],
        }]],
    )?;
    let hidden = slide(&e.office(&ocr, Office::Slides)?)?;
    assert!(!hidden.contains("invisibile") && !hidden.contains("<p:sp>"));
    Ok(())
}
