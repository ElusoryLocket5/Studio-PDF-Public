//! Copie per l'archiviazione. Costruiamo da zero un PDF 1.7 con le sole
//! pagine visibili, un profilo sRGB e metadati XMP, senza risorse del sorgente.
//! Solo il riscontro esterno di veraPDF consente di dichiarare la conformità.
use super::*;
use lopdf::{dictionary, xref::XrefType, Document, Object, ObjectId, Stream, StringFormat};
use sha2::{Digest, Sha256};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use xml::reader::{EventReader, XmlEvent};

const XMP: &str = r#"<?xpacket begin="﻿" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/">
   <pdfaid:part>2</pdfaid:part>
   <pdfaid:conformance>B</pdfaid:conformance>
  </rdf:Description>
  <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/">
   <dc:format>application/pdf</dc:format>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

fn profile() -> Result<Vec<u8>> {
    let path = Path::new("/System/Library/ColorSync/Profiles/sRGB Profile.icc");
    if !path.is_file() || path.metadata()?.len() > 4 * 1024 * 1024 {
        return Err("Profilo sRGB di macOS assente o non supportato.".into());
    }
    let bytes = fs::read(path)?;
    if bytes.len() < 132
        || bytes[0..4] != (bytes.len() as u32).to_be_bytes()
        || &bytes[36..40] != b"acsp"
        || &bytes[16..20] != b"RGB "
        || !matches!(bytes[8], 2 | 4)
        || !matches!(&bytes[12..16], b"mntr" | b"prtr")
    {
        return Err("Profilo ICC di sistema non valido.".into());
    }
    Ok(bytes)
}

struct PageCheck {
    image: ObjectId,
    width: u32,
    height: u32,
    digest: [u8; 32],
    points: [f32; 2],
}

impl Engine {
    /// L'output è un candidato PDF/A-2b. La verifica di conformità è separata.
    pub fn archive_copy(
        &self,
        bytes: &[u8],
        dpi: u16,
        mut progress: impl FnMut(i32, i32) -> bool,
    ) -> Result<Snapshot> {
        if !matches!(dpi, 144 | 200 | 300) {
            return Err("Risoluzione non supportata.".into());
        }
        let input = self.open(bytes)?;
        if !input.signatures().is_empty() || !self.allows_replacement(bytes)? {
            return Err(
                "Per conservare firme e permessi, usa un originale non firmato e non protetto."
                    .into(),
            );
        }
        self.check_extraction(bytes)?;
        if !self.redactions(bytes)?.is_empty() {
            return Err("Applica le redazioni prima di creare la copia per l’archivio.".into());
        }
        let count = input.pages().len();
        if !(1..=4096).contains(&count) {
            return Err("Documento vuoto o troppo lungo. Dividilo in più parti.".into());
        }
        let icc = profile()?;
        let mut doc = Document::with_version("1.7");
        doc.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
        let pages = doc.new_object_id();
        let profile_id = doc.add_object(Stream::new(dictionary! {"N"=>3}, icc.clone()));
        let intent = doc.add_object(dictionary! {
            "Type"=>"OutputIntent","S"=>"GTS_PDFA1",
            "OutputConditionIdentifier"=>Object::string_literal("sRGB IEC61966-2.1"),
            "Info"=>Object::string_literal("sRGB IEC61966-2.1"),
            "DestOutputProfile"=>profile_id
        });
        let metadata = doc.add_object(
            Stream::new(
                dictionary! {"Type"=>"Metadata","Subtype"=>"XML"},
                XMP.as_bytes().to_vec(),
            )
            .with_compression(false),
        );
        let mut kids = vec![];
        let mut checks = vec![];
        let mut total = 0usize;
        let mut hash = Sha256::new();
        hash.update(&icc);
        for i in 0..count {
            if !progress(i, count) {
                return Err("Creazione copia interrotta.".into());
            }
            let page = input.pages().get(i)?;
            let [w, h] = [page.width().value, page.height().value];
            if ![w, h].into_iter().all(|n| (3.0..=14400.).contains(&n)) {
                return Err(format!("Dimensioni non supportate a pagina {}.", i + 1).into());
            }
            let scale = dpi as f32 / 72.;
            let width = (w * scale).round() as i32;
            let height = (h * scale).round() as i32;
            if i64::from(width) * i64::from(height) > 26_000_000 {
                return Err(format!(
                    "Pagina {} troppo grande. Prova a ridurre la risoluzione.",
                    i + 1
                )
                .into());
            }
            let pixels = {
                let bitmap = page.render_with_config(
                    &PdfRenderConfig::new()
                        .set_target_width(width)
                        .set_target_height(height)
                        .render_form_data(true),
                )?;
                if bitmap.width() != width || bitmap.height() != height {
                    return Err("Dimensioni di rendering inattese.".into());
                }
                let rgba = bitmap.as_rgba_bytes();
                if rgba.len() != width as usize * height as usize * 4
                    || rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255)
                {
                    return Err("Impossibile creare uno sfondo opaco per la pagina.".into());
                }
                let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
                for pixel in rgba.as_chunks::<4>().0 {
                    rgb.extend_from_slice(&pixel[..3]);
                }
                rgb
            };
            let digest: [u8; 32] = Sha256::digest(&pixels).into();
            hash.update(digest);
            hash.update(w.to_be_bytes());
            hash.update(h.to_be_bytes());
            let mut image = Stream::new(
                dictionary! {
                    "Type"=>"XObject","Subtype"=>"Image","Width"=>width,"Height"=>height,
                    "ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8
                },
                pixels,
            );
            image.compress()?;
            total = total.saturating_add(image.content.len());
            if total > 256 * 1024 * 1024 {
                return Err(
                    "Copia troppo grande. Dividi il documento o riduci la risoluzione.".into(),
                );
            }
            let image = doc.add_object(image);
            checks.push(PageCheck {
                image,
                width: width as u32,
                height: height as u32,
                digest,
                points: [w, h],
            });
            let operations = format!("q\n{w:.5} 0 0 {h:.5} 0 0 cm\n/Im0 Do\nQ\n");
            let contents = doc.add_object(Stream::new(dictionary! {}, operations.into_bytes()));
            let page_id=doc.add_object(dictionary!{
                "Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),w.into(),h.into()],
                "Resources"=>dictionary!{"XObject"=>dictionary!{"Im0"=>image}},
                "Contents"=>contents
            });
            kids.push(page_id.into());
        }
        if !progress(count, count) {
            return Err("Creazione copia interrotta.".into());
        }
        doc.objects.insert(
            pages,
            Object::Dictionary(
                dictionary! {"Type"=>"Pages","Kids"=>Object::Array(kids),"Count"=>count},
            ),
        );
        let catalog=doc.add_object(dictionary!{"Type"=>"Catalog","Pages"=>pages,"Metadata"=>metadata,"OutputIntents"=>vec![intent.into()]});
        doc.trailer.set("Root", catalog);
        let id = Object::String(hash.finalize()[..16].to_vec(), StringFormat::Hexadecimal);
        doc.trailer.set("ID", vec![id.clone(), id]);
        let mut out = vec![];
        doc.save_to(&mut out)?;
        drop(doc);
        let saved = self.checked(out, count)?;
        inspect(&saved, &checks, &icc)?;
        Ok(saved)
    }
}

// Controlli di integrità propri del generatore, non un validatore ISO.
fn inspect(bytes: &[u8], checks: &[PageCheck], icc: &[u8]) -> Result<()> {
    let d = Document::load_mem(bytes)?;
    let catalog = d.catalog()?;
    let metadata = d
        .get_object(catalog.get(b"Metadata")?.as_reference()?)?
        .as_stream()?;
    let intent = d.get_dictionary(
        catalog
            .get(b"OutputIntents")?
            .as_array()?
            .first()
            .ok_or("Profilo assente.")?
            .as_reference()?,
    )?;
    let profile = d
        .get_object(intent.get(b"DestOutputProfile")?.as_reference()?)?
        .as_stream()?;
    let pages = d.get_pages();
    if d.version != "1.7"
        || d.is_encrypted()
        || d.trailer.get(b"ID")?.as_array()?.len() != 2
        || metadata.content != XMP.as_bytes()
        || profile.content != icc
        || profile.dict.get(b"N")?.as_i64()? != 3
        || intent.get(b"S")?.as_name()? != b"GTS_PDFA1"
        || pages.len() != checks.len()
    {
        return Err("Verifica di profilo colore, pagine o metadati non riuscita.".into());
    }
    for (id, check) in pages.into_values().zip(checks) {
        let page = d.get_dictionary(id)?;
        let media = page.get(b"MediaBox")?.as_array()?;
        let image_id = page
            .get(b"Resources")?
            .as_dict()?
            .get(b"XObject")?
            .as_dict()?
            .get(b"Im0")?
            .as_reference()?;
        let image = d.get_object(image_id)?.as_stream()?;
        if page.has(b"Annots")
            || media.len() != 4
            || (media[2].as_float()? - check.points[0]).abs() > 0.01
            || (media[3].as_float()? - check.points[1]).abs() > 0.01
            || image_id != check.image
            || image.dict.get(b"ColorSpace")?.as_name()? != b"DeviceRGB"
            || image.dict.get(b"BitsPerComponent")?.as_i64()? != 8
            || image.dict.get(b"Subtype")?.as_name()? != b"Image"
            || page.has(b"AA")
            || page.has(b"Rotate")
            || image.dict.get(b"Width")?.as_i64()? != check.width as i64
            || image.dict.get(b"Height")?.as_i64()? != check.height as i64
            || Sha256::digest(image.get_plain_content()?)[..] != check.digest
        {
            return Err("Verifica dei pixel della copia non riuscita.".into());
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Validation {
    Passed,
    Failed,
    Unchecked(String),
}

pub fn validator() -> Option<&'static Path> {
    [
        "/Applications/veraPDF/verapdf",
        "/opt/homebrew/bin/verapdf",
        "/usr/local/bin/verapdf",
    ]
    .into_iter()
    .map(Path::new)
    .find(|p| p.is_file())
}

fn read_report(bytes: &[u8]) -> Result<Validation> {
    // Non basta un exit code 0. Richiediamo un singolo esito per il profilo esatto.
    let mut jobs = 0;
    let mut report = None;
    let mut summary = None;
    let mut path = Vec::new();
    for e in EventReader::new(bytes) {
        match e? {
            XmlEvent::StartElement {
                name, attributes, ..
            } => {
                let attr = |name: &str| {
                    attributes
                        .iter()
                        .find(|a| a.name.local_name == name)
                        .map(|a| a.value.as_str())
                };
                path.push(name.local_name);
                if path == ["report", "jobs", "job"] {
                    jobs += 1;
                }
                if path == ["report", "jobs", "job", "validationReport"] {
                    if report.is_some()
                        || !attr("profileName")
                            .is_some_and(|s| s.eq_ignore_ascii_case("PDF/A-2B validation profile"))
                    {
                        return Err("Profilo veraPDF inatteso.".into());
                    }
                    report = match attr("isCompliant") {
                        Some("true") => Some(true),
                        Some("false") => Some(false),
                        _ => return Err("Esito veraPDF assente.".into()),
                    };
                }
                if path == ["report", "jobs", "job", "validationReport", "details"]
                    && report == Some(true)
                    && ["failedRules", "failedChecks"]
                        .iter()
                        .any(|key| attr(key).is_some_and(|n| n != "0"))
                {
                    return Err("Esito e dettagli veraPDF discordanti.".into());
                }
                if path == ["report", "batchSummary", "validationReports"] {
                    let totals = match report {
                        Some(true) => ("1", "0"),
                        Some(false) => ("0", "1"),
                        None => return Err("Esito veraPDF mancante.".into()),
                    };
                    if attr("compliant") != Some(totals.0)
                        || attr("nonCompliant") != Some(totals.1)
                        || attr("failedJobs").is_some_and(|n| n != "0")
                    {
                        return Err("Riepilogo veraPDF incoerente.".into());
                    }
                }
                if path == ["report", "batchSummary"] {
                    if summary.is_some()
                        || attr("totalJobs") != Some("1")
                        || [
                            "failedToParse",
                            "encrypted",
                            "outOfMemory",
                            "veraExceptions",
                        ]
                        .iter()
                        .any(|key| attr(key).is_some_and(|n| n != "0"))
                    {
                        return Err("Verifica veraPDF incompleta.".into());
                    }
                    summary = Some(());
                }
            }
            XmlEvent::EndElement { .. } => {
                path.pop();
            }
            _ => {}
        }
    }
    if jobs != 1 || summary.is_none() {
        return Err("Rapporto veraPDF incompleto.".into());
    }
    match report {
        Some(true) => Ok(Validation::Passed),
        Some(false) => Ok(Validation::Failed),
        None => Err("Nessuna verifica PDF/A-2b.".into()),
    }
}

pub fn validate(bytes: &[u8], cancelled: impl Fn() -> bool) -> Validation {
    let Some(program) = validator() else {
        return Validation::Unchecked("veraPDF non è installato.".into());
    };
    fn run(program: &Path, bytes: &[u8], cancelled: impl Fn() -> bool) -> Result<Validation> {
        let dir = crate::crypto::PrivateDirectory::new()?;
        let input = dir.file("copia.pdf", bytes)?;
        let result = dir.file("esito.xml", &[])?;
        let output = fs::File::options().write(true).open(&result)?;
        let mut child = Command::new(program)
            .args(["--format", "xml", "--flavour", "2b"])
            .arg(input)
            .stdin(Stdio::null())
            .stdout(output)
            .stderr(Stdio::null())
            .spawn()?;
        let start = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    return Err("veraPDF non ha completato la verifica.".into());
                }
                break;
            }
            if cancelled()
                || start.elapsed() > Duration::from_secs(120)
                || result
                    .metadata()
                    .map_or(true, |m| m.len() > 16 * 1024 * 1024)
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Verifica veraPDF interrotta o troppo lunga.".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if result.metadata()?.len() > 16 * 1024 * 1024 {
            return Err("Rapporto veraPDF troppo grande.".into());
        }
        read_report(&fs::read(result)?)
    }
    run(program, bytes, cancelled).unwrap_or_else(|e| Validation::Unchecked(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_richiede_profilo_esatto_esito_e_lavoro_unico() -> Result<()> {
        let sample = r#"<report><jobs><job><validationReport profileName="PDF/A-2B validation profile" isCompliant="true"/></job></jobs><batchSummary totalJobs="1" failedToParse="0" encrypted="0" outOfMemory="0" veraExceptions="0"/></report>"#;
        assert_eq!(read_report(sample.as_bytes())?, Validation::Passed);
        assert_eq!(
            read_report(sample.replace("true", "false").as_bytes())?,
            Validation::Failed
        );
        for bad in [
            sample.replace("2B", "1B"),
            sample.replace(
                "/></job>",
                r#"><details failedRules="1"/></validationReport></job>"#,
            ),
            sample.replace(
                "/></report>",
                r#"><validationReports compliant="0" nonCompliant="1"/></batchSummary></report>"#,
            ),
            sample.replace("</jobs>", "<job/></jobs>"),
            sample.replace("true", ""),
            sample.replace("totalJobs=\"1\"", "totalJobs=\"2\""),
            sample.replace("failedToParse=\"0\"", "failedToParse=\"1\""),
            sample.replace("</report>", ""),
            "isCompliant=\"true\"".into(),
        ] {
            assert!(read_report(bad.as_bytes()).is_err());
        }
        Ok(())
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "richiede PDFIUM_LIB e profilo sRGB di sistema"]
    fn archive_copy_riapertura_rotazione_pixel_e_tutele() -> Result<()> {
        let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(160, 110, |x, y| {
            image::Rgb([(x * y) as u8, x as u8, y as u8])
        }));
        let source = engine.image_document(&image, [180., 120.])?;
        let source = engine.insert_text(&source, 0, [12., 72.], "Visibile", Style::default())?;
        let turned = engine.page_op(&source, 0, PageOp::Rotate)?;
        let pages = engine.import_pages(&source, &turned, 1, false)?;
        let result = engine.archive_copy(&pages, 144, |_, _| true)?;
        assert_eq!(engine.page_count(&result)?, 2);
        let d = Document::load_mem(&result)?;
        assert_eq!(d.version, "1.7");
        assert!(!d.catalog()?.has(b"AcroForm"));
        assert!(!d.catalog()?.has(b"OpenAction"));
        assert!(!d.trailer.has(b"Info"));
        assert!(!d.is_encrypted());
        for (page, width) in [(0, 360), (1, 240)] {
            let from = engine.render_page(&pages, page, width)?;
            let to = engine.render_page(&result, page, width)?;
            assert_eq!(from.dimensions(), to.dimensions());
            assert!(
                from.as_raw() == to.as_raw(),
                "Differenze di rendering a pagina {page}"
            );
            assert!(engine.readable_text(&result, page)?.trim().is_empty());
        }
        assert!(engine.archive_copy(&pages, 145, |_, _| true).is_err());
        assert!(engine.archive_copy(&pages, 144, |_, _| false).is_err());
        let marks = engine.mark_redaction(&source, 0, [15., 15., 100., 50.])?;
        assert!(engine.archive_copy(&marks, 144, |_, _| true).is_err());
        let protected = crate::crypto::protect(
            &source,
            &crate::crypto::Protection {
                owner_password: "prova-archivio".into(),
                ..Default::default()
            },
        )?;
        assert!(engine.archive_copy(&protected, 144, |_, _| true).is_err());
        if validator().is_none() {
            assert!(matches!(
                validate(&result, || false),
                Validation::Unchecked(_)
            ));
        }
        Ok(())
    }
}
