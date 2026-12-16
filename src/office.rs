//! Esportazioni locali OOXML. Word contiene paragrafi, Excel righe di testo,
//! PowerPoint una resa grafica della pagina per diapositiva.
use super::*;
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
        .filter(|c| !c.is_control() || *c == '\t')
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
    Excel,
    Slides,
}
struct Parts {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    types: String,
}
impl Parts {
    fn new(main: &str) -> Result<Self> {
        let mut p = Self {
            zip: ZipWriter::new(Cursor::new(vec![])),
            types: String::new(),
        };
        p.rels("_rels/.rels", &rel(1, "officeDocument", main))?;
        Ok(p)
    }
    fn put(&mut self, path: &str, data: &[u8]) -> Result<()> {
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
impl Engine {
    pub fn readable_text(&self, bytes: &[u8], page: i32) -> Result<String> {
        let doc = self.open(bytes)?;
        if !doc.permissions().can_extract_text_and_graphics()? || page < 0 {
            return Err("Estrazione non consentita.".into());
        }
        let p = doc.pages().get(page)?;
        let text = p.text()?.all();
        Ok(text)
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
        if format == Office::Slides {
            return self.slides(bytes, count);
        }
        let mut body = String::new();
        let mut row = 0;
        for i in 0..count {
            let text = self.readable_text(bytes, i)?;
            if i > 0 && format == Office::Word {
                body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#);
            }
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                row += 1;
                let s = escape(line);
                if format == Office::Word {
                    body.push_str(&format!(
                        r#"<w:p><w:r><w:t xml:space="preserve">{s}</w:t></w:r></w:p>"#
                    ));
                } else {
                    let n = row + 1;
                    body.push_str(&format!(r#"<row r="{n}"><c r="A{n}"><v>{}</v></c><c r="B{n}" t="inlineStr"><is><t xml:space="preserve">{s}</t></is></c></row>"#,i+1));
                }
            }
        }
        if row == 0 {
            return Err("Nessun testo estraibile. Esegui prima il riconoscimento OCR.".into());
        }
        if format == Office::Word {
            let mut p = Parts::new("word/document.xml")?;
            p.xml("word/document.xml","wordprocessingml.document.main",&format!(r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr></w:body></w:document>"#))?;
            p.finish()
        } else {
            let mut p = Parts::new("xl/workbook.xml")?;
            let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
            p.xml("xl/workbook.xml","spreadsheetml.sheet.main",&format!(r#"<workbook xmlns="{ns}" xmlns:r="{OFFICE}"><sheets><sheet name="Testo" sheetId="1" r:id="rId1"/></sheets></workbook>"#))?;
            p.rels(
                "xl/_rels/workbook.xml.rels",
                &rel(1, "worksheet", "worksheets/sheet1.xml"),
            )?;
            p.xml("xl/worksheets/sheet1.xml","spreadsheetml.worksheet",&format!(r#"<worksheet xmlns="{ns}"><cols><col min="1" max="1" width="12" customWidth="1"/><col min="2" max="2" width="105" customWidth="1"/></cols><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Pagina</t></is></c><c r="B1" t="inlineStr"><is><t>Testo</t></is></c></row>{body}</sheetData><autoFilter ref="A1:B{}"/></worksheet>"#,row+1))?;
            p.finish()
        }
    }
    fn slides(&self, bytes: &[u8], count: i32) -> Result<Vec<u8>> {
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
            let img = self.render_page(bytes, i as i32 - 1, 1680)?;
            let scale =
                (width as f64 / img.width() as f64).min(height as f64 / img.height() as f64);
            let (w, h) = (
                (img.width() as f64 * scale) as i64,
                (img.height() as f64 * scale) as i64,
            );
            let (x, y) = ((width - w) / 2, (height - h) / 2);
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
            p.xml(&format!("ppt/slides/slide{i}.xml"),"presentationml.slide",&format!(r#"<p:sld {ns}><p:cSld><p:spTree>{GROUP}<p:pic><p:nvPicPr><p:cNvPr id="2" name="Pagina {i}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:spTree></p:cSld></p:sld>"#))?;
        }
        p.rels("ppt/_rels/presentation.xml.rels", &rels)?;
        p.xml("ppt/presentation.xml","presentationml.presentation.main",&format!(r#"<p:presentation {ns}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{width}" cy="{height}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#))?;
        p.finish()
    }
}
