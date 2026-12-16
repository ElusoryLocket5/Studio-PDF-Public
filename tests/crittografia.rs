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
    let cert = identity_info(&identity)?;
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
    assert_eq!(reports[0].certificate_trusted, None);
    assert_eq!(reports[0].name, options.name);
    assert_eq!(reports[0].signer, cert);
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
    assert!(!verify_signatures(&tampered)?[0].integrity_valid);
    let mut appended = signed.to_vec();
    appended.extend_from_slice(b"\n% Revisione aggiunta dopo la firma\n");
    let report = verify_signatures(&appended)?;
    assert!(report[0].integrity_valid);
    assert!(!report[0].covers_entire_document);
    assert_eq!(report[0].signed_bytes, signed.len());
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
