//! Verifica i PDF prodotti con il lettore PDFium e la firma CMS con OpenSSL.
#![cfg(unix)]
use pdfium_render::prelude::*;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use studio_pdf::{crypto::*, Result};
static PDFIUM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const SAMPLE: &[u8] = include_bytes!("../output/pdf/B-destinazione.pdf");

fn artifact(name: &str, bytes: &[u8]) -> Result<()> {
    if let Some(folder) = std::env::var_os("STUDIO_TEST_CRYPTO_OUTPUT") {
        let folder = PathBuf::from(folder);
        fs::create_dir_all(&folder)?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.join(name))?;
        file.write_all(bytes)?;
    }
    Ok(())
}
fn pdfium() -> Result<Pdfium> {
    let path = std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?;
    match Pdfium::bind_to_library(Path::new(&path)) {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => Ok(Pdfium::default()),
        Err(e) => Err(e.into()),
    }
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn cifratura_aes256_password_e_permessi() -> Result<()> {
    let _guard = PDFIUM_LOCK.lock().unwrap();
    let options = Protection {
        opening_password: "Apri-Città-2026".into(),
        owner_password: "Gestione-Forlì-2026".into(),
        allow_printing: true,
        allow_forms: true,
        ..Default::default()
    };
    let encrypted = protect(SAMPLE, &options)?;
    let info = restrictions(&encrypted)?.unwrap();
    assert_eq!(info.revision, 6);
    assert_eq!(info.flags, [true, false, false, false, true, false]);
    assert!(!info.low_quality_print);
    assert!(restrictions(SAMPLE)?.is_none());
    artifact("cifrato.pdf", &encrypted)?;
    let engine = pdfium()?;
    assert!(engine.load_pdf_from_byte_slice(&encrypted, None).is_err());
    assert!(engine
        .load_pdf_from_byte_slice(&encrypted, Some("errata"))
        .is_err());
    let doc = engine.load_pdf_from_byte_slice(&encrypted, Some(&options.opening_password))?;
    assert_eq!(doc.pages().len(), 2);
    assert!(doc.pages().get(0)?.text()?.all().contains("Roma"));
    let parsed = lopdf::Document::load_mem(&encrypted)?;
    parsed.authenticate_owner_password(&options.owner_password)?;
    let encrypted_dictionary = parsed.trailer.get(b"Encrypt")?.as_reference()?;
    let dictionary = parsed.get_dictionary(encrypted_dictionary)?;
    assert_eq!(dictionary.get(b"R")?.as_i64()?, 6);
    assert_eq!(dictionary.get(b"V")?.as_i64()?, 5);
    let filter = dictionary.get(b"CF")?.as_dict()?.get(b"StdCF")?.as_dict()?;
    assert_eq!(filter.get(b"CFM")?.as_name()?, b"AESV3");
    let permissions = dictionary.get(b"P")?.as_i64()? as u32;
    assert_ne!(permissions & (1 << 2), 0);
    assert_ne!(permissions & (1 << 11), 0);
    assert_ne!(permissions & (1 << 8), 0);
    for bit in [3, 4, 5, 10] {
        assert_eq!(permissions & (1 << bit), 0);
    }

    assert!(protect(&encrypted, &options).is_err());
    Ok(())
}
#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn soli_permessi_apertura_senza_password() -> Result<()> {
    let _guard = PDFIUM_LOCK.lock().unwrap();
    let options = Protection {
        owner_password: "Solo permessi".into(),
        allow_copying: true,
        ..Default::default()
    };
    let protected = protect(SAMPLE, &options)?;
    artifact("permessi.pdf", &protected)?;
    let engine = pdfium()?;
    let doc = engine.load_pdf_from_byte_slice(&protected, None)?;
    assert_eq!(doc.pages().len(), 2);
    assert!(doc.pages().get(0)?.text()?.all().contains("Roma"));

    let parsed = lopdf::Document::load_mem(&protected)?;
    let dictionary = parsed.get_dictionary(parsed.trailer.get(b"Encrypt")?.as_reference()?)?;
    let permissions = dictionary.get(b"P")?.as_i64()? as u32;
    assert_ne!(permissions & (1 << 4), 0);
    assert_eq!(permissions & (1 << 2), 0);
    assert_eq!(permissions & (1 << 3), 0);
    Ok(())
}

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run(cmd: &mut Command) -> Result<()> {
    let result = cmd.output()?;
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).into_owned().into())
    }
}
fn identity() -> Result<(Fixture, SigningIdentity)> {
    identity_for(CertificatePeriod::Current)
}
fn identity_for(period: CertificatePeriod) -> Result<(Fixture, SigningIdentity)> {
    let mut random = [0; 12];
    use std::io::Read;
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    let nonce: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let folder = std::env::temp_dir().join(format!("studio-pdf-test-cert-{nonce}"));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&folder)?;
    let fixture = Fixture(folder);
    let openssl = if cfg!(target_os = "macos") {
        "/usr/bin/openssl"
    } else {
        "openssl"
    };
    run(Command::new(openssl)
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "2",
            "-subj",
            "/CN=Studio PDF prova/O=Solo test",
        ])
        .arg("-keyout")
        .arg(fixture.0.join("chiave.pem"))
        .arg("-out")
        .arg(fixture.0.join("cert.pem")))?;
    if period != CertificatePeriod::Current {
        let (from, until) = match period {
            CertificatePeriod::Expired => ("200101000000Z", "210101000000Z"),
            CertificatePeriod::Future => ("20900101000000Z", "20910101000000Z"),
            _ => unreachable!(),
        };
        fs::write(fixture.0.join("ca.conf"), "[ca]\ndefault_ca = example\n[example]\ndatabase = index.txt\nserial = serial.txt\nnew_certs_dir = .\ndefault_md = sha256\npolicy = minimal\n[minimal]\ncommonName = supplied\n")?;
        fs::write(fixture.0.join("serial.txt"), "01\n")?;
        fs::write(fixture.0.join("index.txt"), "")?;
        run(Command::new(openssl).current_dir(&fixture.0).args([
            "req",
            "-new",
            "-key",
            "chiave.pem",
            "-out",
            "req.pem",
            "-subj",
            "/CN=Studio PDF prova",
        ]))?;
        run(Command::new(openssl).current_dir(&fixture.0).args([
            "ca",
            "-batch",
            "-selfsign",
            "-keyfile",
            "chiave.pem",
            "-config",
            "ca.conf",
            "-in",
            "req.pem",
            "-out",
            "cert.pem",
            "-notext",
            "-startdate",
            from,
            "-enddate",
            until,
        ]))?;
    }
    let pkcs12 = fixture.0.join("identita.p12");
    let mut child = Command::new(openssl)
        .args(["pkcs12", "-export", "-inkey"])
        .arg(fixture.0.join("chiave.pem"))
        .arg("-in")
        .arg(fixture.0.join("cert.pem"))
        .arg("-out")
        .arg(&pkcs12)
        .args(["-passout", "stdin"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"prova-localizzata\n")?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    Ok((
        fixture,
        SigningIdentity {
            pkcs12,
            password: "prova-localizzata".into(),
        },
    ))
}
#[test]
#[ignore = "richiede PDFIUM_LIB e OpenSSL"]
fn firma_cms_valida_tamper_e_revisioni() -> Result<()> {
    let _guard = PDFIUM_LOCK.lock().unwrap();
    let (_fixture, identity) = identity()?;
    let options = SignatureOptions {
        name: "Città di Forlì".into(),
        reason: "Prova del documento".into(),
        location: "Italia".into(),
        page: 0,
        rect: Some([50., 60., 270., 110.]),
    };
    let checked = identity_report(&identity)?;
    let cert = &checked.description;
    assert!(cert.contains("Studio PDF prova"));
    assert!(cert.contains("Impronta SHA-256"));
    assert!(cert.contains("Valido fino al"));
    let area = signing_area(SAMPLE, 0)?;
    let outside = SignatureOptions {
        rect: Some([area[0] - 1., 10., area[0] + 120., 60.]),
        ..Default::default()
    };
    assert!(sign_pdf(SAMPLE, &identity, &outside).is_err());
    let signed = sign_pdf(SAMPLE, &identity, &options)?;
    artifact("firmato.pdf", &signed)?;
    let reports = verify_signatures(&signed)?;
    assert_eq!(reports.len(), 1);
    assert!(reports[0].integrity_valid);
    assert!(reports[0].covers_entire_document);
    assert_ne!(reports[0].certificate_trusted, Some(true));
    assert_eq!(
        reports[0].certificate_period,
        Some(CertificatePeriod::Current)
    );
    assert_eq!(reports[0].certificate_sha256.as_deref().unwrap().len(), 95);
    let summary = reports[0].summary();
    assert!(summary.contains("Catena X.509 locale"));
    assert!(summary.contains("Revoca, marca temporale e qualifica"));
    assert!(!summary.contains(&identity.password));
    assert!(!summary.contains(&options.location));
    assert!(!summary.contains(&options.name));
    assert!(!summary.contains(&options.reason));
    assert_eq!(reports[0].name, options.name);
    assert_eq!(
        reports[0].certificate_sha256.as_deref(),
        Some(checked.fingerprint())
    );
    assert_eq!(reports[0].reason, options.reason);
    assert_eq!(reports[0].location, options.location);
    assert_eq!(reports[0].signed_bytes, signed.len());
    assert!(reports[0].signer.contains("Studio PDF prova"));
    let engine = pdfium()?;
    let doc = engine.load_pdf_from_byte_slice(&signed, None)?;
    assert_eq!(doc.pages().len(), 2);
    assert_eq!(doc.signatures().len(), 1);
    assert!(doc.pages().get(0)?.text()?.all().contains("Roma"));
    let parsed = lopdf::Document::load_mem(&signed)?;
    assert_eq!(
        parsed.get_page_annotations(parsed.get_pages()[&1])?.len(),
        3
    );
    assert!(sign_pdf(&signed, &identity, &options).is_err());
    let mut tampered = signed.to_vec();
    let location = tampered
        .windows(b"Firmato digitalmente".len())
        .position(|v| v == b"Firmato digitalmente")
        .unwrap();
    tampered[location] = b'G';
    let rejected = verify_signatures(&tampered)?;
    assert!(!rejected[0].integrity_valid);
    assert_eq!(rejected[0].certificate_trusted, None);
    assert!(rejected[0].certificate_sha256.is_none());
    let mut appended = signed.to_vec();
    appended.extend_from_slice(b"\n% Revisione aggiunta dopo la firma\n");
    let report = verify_signatures(&appended)?;
    assert!(report[0].integrity_valid);
    assert!(!report[0].covers_entire_document);
    assert_eq!(report[0].signed_bytes, signed.len());
    assert!(report[0].summary().contains("revisione precedente"));
    let bad = SigningIdentity {
        pkcs12: identity.pkcs12.clone(),
        password: "non corretta".into(),
    };
    assert!(identity_info(&bad).is_err());
    assert!(sign_pdf(SAMPLE, &bad, &options).is_err());
    Ok(())
}

#[test]
fn protezione_password_ambigue_o_vuote() {
    for (open, owner) in [
        ("", "   "),
        ("  ", "prova"),
        ("A\0B", "owner"),
        ("apri", "apri"),
        ("prova", "abc\nxyz"),
    ] {
        assert!(protect(
            SAMPLE,
            &Protection {
                opening_password: open.into(),
                owner_password: owner.into(),
                ..Default::default()
            }
        )
        .is_err());
    }
}

#[test]
#[ignore = "richiede PDFIUM_LIB e OpenSSL"]
fn campo_firma_vuoto_salva_riapre_e_protegge_le_firme_verificate() -> Result<()> {
    use studio_pdf::{Engine, History, Mark, SignatureFieldEdit::*};
    let _guard = PDFIUM_LOCK.lock().unwrap();
    let engine = Engine::load(Path::new(&std::env::var_os("PDFIUM_LIB").unwrap()))?;
    let (_fixture, identity) = identity()?;
    let blank = engine.blank()?;
    let a = [45., 600., 235., 635.];
    let b = [62., 520., 265., 557.];
    let base = engine.annotate(
        &blank,
        0,
        Mark::TextField,
        [50., 220., 340., 250.],
        "Importo",
        &[],
    )?;
    let input_id = engine.fields(&base, 0)?[0].id;
    let base = engine.fill(&base, 0, input_id, "123,45")?;
    let first = engine.annotate(&base, 0, Mark::SignatureField, a, "Firma del cliente", &[])?;
    let id = engine.fields(&first, 0)?[1].id;
    assert!(engine.allows_replacement(&first)?);
    assert!(!engine.preview(&first, 0)?.read_only);
    assert!(engine.fill(&first, 0, id, "Testo").is_err());
    assert!(engine
        .edit_signature_field(&first, 0, id, Rename("Importo"))
        .is_err());
    assert!(engine
        .edit_signature_field(&first, 0, id, Place([-1., 9., 140., 23.]))
        .is_err());
    let last = engine.edit_signature_field(&first, 0, id, Rename("Firma società"))?;
    let label_a = engine.render_page(&first, 0, 800)?;
    let label_b = engine.render_page(&last, 0, 800)?;
    assert!(label_a != label_b, "L’etichetta visibile deve cambiare.");
    let moved = engine.edit_signature_field(&last, 0, id, Place(b))?;
    let path = identity.pkcs12.with_file_name("campo-firma.pdf");
    History::new(moved).save_copy(&path)?;
    let saved = fs::read(path)?;
    assert!(engine.allows_replacement(&saved)?);
    let fs = engine.fields(&saved, 0)?;
    assert_eq!(fs.len(), 2);
    assert_eq!(fs[0].value, "123,45");
    assert_eq!(fs[1].rect, b);
    assert_eq!(fs[1].name, "Firma società");
    assert!(fs[1].empty_signature && !fs[1].editable && fs[1].value.is_empty());
    let expected = engine.annotate(&base, 0, Mark::SignatureField, b, "Firma società", &[])?;
    assert!(engine.render_page(&saved, 0, 800)? == engine.render_page(&expected, 0, 800)?);
    // La 2.0.12 conservava il nome nel campo ma mostrava sempre «Firma».
    let old = engine.annotate(&base, 0, Mark::SignatureField, a, "Firma", &[])?;
    let legacy_id = engine.fields(&old, 0)?[1].id;
    let mut legacy = lopdf::Document::load_mem(&old)?;
    legacy
        .get_dictionary_mut(legacy_id)?
        .set("T", lopdf::Object::string_literal("Firma del cliente"));
    let mut bytes = Vec::new();
    legacy.save_to(&mut bytes)?;
    let corrected = engine.edit_signature_field(&bytes, 0, legacy_id, Place(b))?;
    let expected = engine.annotate(&base, 0, Mark::SignatureField, b, "Firma del cliente", &[])?;
    assert!(engine.render_page(&corrected, 0, 800)? == engine.render_page(&expected, 0, 800)?);
    let removed = engine.edit_signature_field(&saved, 0, id, Remove)?;
    assert_eq!(engine.fields(&removed, 0)?.len(), 1);
    assert!(engine.render_page(&removed, 0, 800)? == engine.render_page(&base, 0, 800)?);
    let signed = sign_pdf(
        &saved,
        &identity,
        &SignatureOptions {
            name: "Certificato di prova".into(),
            ..Default::default()
        },
    )?;
    assert!(verify_signatures(&signed)?[0].integrity_valid);
    assert!(!engine.allows_replacement(&signed)?);
    assert!(engine.preview(&signed, 0)?.read_only);
    assert!(engine
        .edit_signature_field(&signed, 0, id, Place(a))
        .is_err());
    assert!(engine.fill(&signed, 0, input_id, "9").is_err());
    for key in ["V", "DV", "Lock", "Parent"] {
        let mut d = lopdf::Document::load_mem(&saved)?;
        d.get_dictionary_mut(id)?.set(key, lopdf::Dictionary::new());
        let mut data = Vec::new();
        d.save_to(&mut data)?;
        assert!(!engine.allows_replacement(&data)?, "chiave {key}");
        assert!(engine.edit_signature_field(&data, 0, id, Remove).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "richiede OpenSSL"]
fn firma_respinge_certificati_fuori_periodo_e_verifica_archivio() -> Result<()> {
    let (_valid, current) = identity()?;
    let signed = sign_pdf(SAMPLE, &current, &SignatureOptions::default())?;
    for (period, expected) in [
        (CertificatePeriod::Expired, "scaduto"),
        (CertificatePeriod::Future, "non ancora valido"),
    ] {
        let (fixture, id) = identity_for(period)?;
        let info = identity_info(&id)?;
        assert!(info.contains(expected));
        let err = sign_pdf(SAMPLE, &id, &SignatureOptions::default()).unwrap_err();
        assert!(err.to_string().contains(expected));
        // Simula un documento esistente, firmato al di fuori dell'app. Il tempo del
        // certificato non determina l'integrità dei byte della revisione.
        let doc = lopdf::Document::load_mem(&signed)?;
        let range = doc
            .objects
            .values()
            .filter_map(|obj| obj.as_dict().ok())
            .find_map(|dict| dict.get(b"ByteRange").ok())
            .unwrap()
            .as_array()?;
        let left = usize::try_from(range[1].as_i64()?)?;
        let right = usize::try_from(range[2].as_i64()?)?;
        fs::write(
            fixture.0.join("payload"),
            [&signed[..left], &signed[right..]].concat(),
        )?;
        let openssl = if cfg!(target_os = "macos") {
            "/usr/bin/openssl"
        } else {
            "openssl"
        };
        run(Command::new(openssl).current_dir(&fixture.0).args([
            "cms",
            "-sign",
            "-binary",
            "-md",
            "sha256",
            "-in",
            "payload",
            "-signer",
            "cert.pem",
            "-inkey",
            "chiave.pem",
            "-outform",
            "DER",
            "-out",
            "archive.der",
        ]))?;
        let cms: String = fs::read(fixture.0.join("archive.der"))?
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();
        let mut archive = signed.to_vec();
        archive[left + 1..right - 1].fill(b'0');
        archive[left + 1..left + 1 + cms.len()].copy_from_slice(cms.as_bytes());
        let report = verify_signatures(&archive)?;
        assert!(report[0].integrity_valid && report[0].covers_entire_document);
        assert_eq!(report[0].certificate_period, Some(period));
        assert_ne!(report[0].certificate_trusted, Some(true));
        assert!(report[0].summary().contains(expected));
    }
    Ok(())
}

#[test]
#[ignore = "richiede OpenSSL"]
fn firma_identita_stabile_anche_se_cambia_il_giudizio_locale() -> Result<()> {
    let (_a, first) = identity()?;
    let (_b, second) = identity()?;
    let mut checked = identity_report(&first)?;
    // Entrambi hanno gli stessi dati anagrafici e la stessa password.
    // Una variazione di presentazione non deve né impedire la firma né
    // consentire una sostituzione del certificato già controllato.
    checked.description = "Catena X.509 locale macOS · verifica non disponibile".into();
    let options = SignatureOptions::default();
    let signed = sign_pdf_checked(SAMPLE, &first, &options, Some(&checked))?;
    let reports = verify_signatures(&signed)?;
    assert_eq!(
        reports[0].certificate_sha256.as_deref(),
        Some(checked.fingerprint())
    );
    assert!(reports[0].integrity_valid && reports[0].covers_entire_document);
    fs::copy(&second.pkcs12, &first.pkcs12)?;
    let err = sign_pdf_checked(SAMPLE, &first, &options, Some(&checked)).unwrap_err();
    assert!(err.to_string().contains("certificato è cambiato"));
    Ok(())
}
