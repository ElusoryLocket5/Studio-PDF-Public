//! Protezioni PDF AES-256 e firma CMS detached con identità PKCS#12 locale.
//! La verifica dell'integrità non implica fiducia nel certificato o qualificazione della firma.
use crate::{Result, Snapshot};
use lopdf::{
    content::{Content, Operation},
    dictionary,
    encryption::crypt_filters::{Aes256CryptFilter, CryptFilter},
    Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, Stream,
    StringFormat,
};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::Arc,
};

#[derive(Default)]
pub struct Protection {
    pub opening_password: String,
    pub owner_password: String,
    pub allow_printing: bool,
    pub allow_copying: bool,
    pub allow_modifying: bool,
    pub allow_annotations: bool,
    pub allow_forms: bool,
    pub allow_assembly: bool,
}

/// Nuovo PDF cifrato: il documento di partenza non viene modificato.
pub fn protect(bytes: &[u8], options: &Protection) -> Result<Snapshot> {
    if options.owner_password.is_empty() {
        return Err("Specifica una password per modificare i permessi.".into());
    }
    if options.opening_password == options.owner_password {
        return Err("La password di apertura deve differire da quella dei permessi.".into());
    }
    if options.owner_password.len() > 127 || options.opening_password.len() > 127 {
        return Err("Le password possono occupare al massimo 127 byte UTF-8.".into());
    }
    let mut doc = unsigned_document(bytes)?;
    let mut permissions = Permissions::COPYABLE_FOR_ACCESSIBILITY;
    for (enabled, permission) in [
        (
            options.allow_printing,
            Permissions::PRINTABLE | Permissions::PRINTABLE_IN_HIGH_QUALITY,
        ),
        (options.allow_copying, Permissions::COPYABLE),
        (options.allow_modifying, Permissions::MODIFIABLE),
        (options.allow_annotations, Permissions::ANNOTABLE),
        (options.allow_forms, Permissions::FILLABLE),
        (options.allow_assembly, Permissions::ASSEMBLABLE),
    ] {
        if enabled {
            permissions |= permission;
        }
    }
    let mut key = [0; 32];
    random_bytes(&mut key)?;
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let state = EncryptionState::try_from(EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
        file_encryption_key: &key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: &options.owner_password,
        user_password: &options.opening_password,
        permissions,
    })?;
    key.fill(0);
    doc.version = "2.0".into();
    doc.encrypt(&state)?;
    let mut output = Vec::new();
    doc.save_to(&mut output)?;
    // Verifica con la password proprietario prima di consegnare l'uscita.
    let check = Document::load_mem(&output)?;
    check.authenticate_owner_password(&options.owner_password)?;
    Ok(output.into())
}

pub struct SigningIdentity {
    pub pkcs12: PathBuf,
    pub password: String,
}

#[derive(Default)]
pub struct SignatureOptions {
    pub name: String,
    pub reason: String,
    pub location: String,
    /// Indice pagina a partire da zero.
    pub page: usize,
    /// Coordinate PDF: sinistra, basso, destra, alto. None crea una firma invisibile.
    pub rect: Option<[f32; 4]>,
}

#[derive(Debug)]
pub struct SignatureVerification {
    pub name: String,
    pub integrity_valid: bool,
    pub covers_entire_document: bool,
    /// None: la catena, la revoca e l'attendibilità del certificato non sono verificate.
    pub certificate_trusted: Option<bool>,
    pub signer: String,
    pub detail: String,
}

/// Firma il primo PDF non protetto/non firmato con una vera busta CMS detached.
/// Non è un servizio E-Sign, una firma qualificata o una marca temporale.
pub fn sign_pdf(
    bytes: &[u8],
    identity: &SigningIdentity,
    options: &SignatureOptions,
) -> Result<Snapshot> {
    if identity.password.contains(['\n', '\r', '\0']) {
        return Err(
            "La password PKCS#12 non può contenere ritorni a capo o caratteri nulli.".into(),
        );
    }
    if !identity.pkcs12.is_file() {
        return Err("Seleziona un'identità PKCS#12 (.p12 o .pfx) esistente.".into());
    }
    let mut doc = unsigned_document(bytes)?;
    let pages: Vec<_> = doc.get_pages().values().copied().collect();
    let page = *pages
        .get(options.page)
        .ok_or("Pagina della firma assente.")?;
    if let Some([l, b, r, t]) = options.rect {
        if ![l, b, r, t].iter().all(|n| n.is_finite()) || r - l < 80. || t - b < 30. {
            return Err("Disegna un riquadro di firma di almeno 80 × 30 punti.".into());
        }
    }
    let work = PrivateDirectory::new()?;
    let certificate = work.file("certificato.pem", &[])?;
    let key = work.file("chiave-cifrata.pem", &[])?;
    let chain = work.file("catena.pem", &[])?;
    let password_file = work.file("password-temporanea", &[])?;
    let mut random = [0; 32];
    random_bytes(&mut random)?;
    let mut temporary_password = hex(&random).into_bytes();
    random.fill(0);
    fs::write(&password_file, &temporary_password)?;
    temporary_password.fill(0);
    let mut input_password = identity.password.as_bytes().to_vec();
    input_password.push(b'\n');
    let extract = |private: bool| -> Result<()> {
        let mut cmd = openssl();
        cmd.arg("pkcs12")
            .arg("-in")
            .arg(&identity.pkcs12)
            .arg("-passin")
            .arg("stdin");
        if private {
            cmd.arg("-nocerts")
                .arg("-out")
                .arg(&key)
                .arg("-passout")
                .arg(format!("file:{}", password_file.display()));
        } else {
            cmd.arg("-clcerts")
                .arg("-nokeys")
                .arg("-out")
                .arg(&certificate);
        }
        successful(
            run_with_input(cmd, &input_password)?,
            "Impossibile leggere l'identità PKCS#12: password errata o formato non supportato",
        )?;
        Ok(())
    };
    let extraction = extract(false).and_then(|_| extract(true)).and_then(|_| {
        let mut cmd = openssl();
        cmd.args(["pkcs12", "-in"])
            .arg(&identity.pkcs12)
            .args(["-cacerts", "-nokeys", "-passin", "stdin", "-out"])
            .arg(&chain);
        successful(
            run_with_input(cmd, &input_password)?,
            "Catena dei certificati PKCS#12 non leggibile",
        )?;
        Ok(())
    });
    input_password.fill(0);
    extraction?;

    const CAPACITY: usize = 65536;
    const SLOT: i64 = 1111111111111111111;
    let signature = doc.add_object(dictionary! {
        "Type"=>"Sig", "Filter"=>"Adobe.PPKLite", "SubFilter"=>"adbe.pkcs7.detached",
        "ByteRange"=>Object::Array(vec![Object::Integer(SLOT);4]),
        "Contents"=>Object::String(vec![0;CAPACITY],StringFormat::Hexadecimal),
        "Name"=>pdf_string(&options.name), "Reason"=>pdf_string(&options.reason), "Location"=>pdf_string(&options.location),
    });
    let rect = options.rect.unwrap_or([0.; 4]);
    let mut field = dictionary! {
        "Type"=>"Annot", "Subtype"=>"Widget", "FT"=>"Sig", "F"=>4,
        "T"=>Object::string_literal(format!("Firma-StudioPDF-{}",signature.0)),
        "V"=>signature, "P"=>page,
        "Rect"=>Object::Array(rect.into_iter().map(Object::Real).collect()),
    };
    if options.rect.is_some() {
        let appearance = signature_appearance(&options.name, rect)?;
        let appearance = doc.add_object(appearance);
        field.set("AP", dictionary! {"N"=>appearance});
    }
    let field = doc.add_object(field);
    let mut annotations =
        resolved_array(&doc, doc.get_object(page)?.as_dict()?.get(b"Annots").ok())?;
    annotations.push(field.into());
    doc.get_object_mut(page)?
        .as_dict_mut()?
        .set("Annots", annotations);
    let old_form = doc.catalog()?.get(b"AcroForm").ok().cloned();
    let mut form = if let Some(value) = old_form {
        doc.dereference(&value)?.1.as_dict()?.clone()
    } else {
        Dictionary::new()
    };
    if form.has(b"XFA") {
        return Err("La firma di documenti con moduli XFA non è supportata.".into());
    }
    if form
        .get(b"NeedAppearances")
        .and_then(Object::as_bool)
        .unwrap_or(false)
    {
        return Err("Il modulo richiede la rigenerazione delle apparenze: prepara prima una copia con i campi visibili.".into());
    }
    let mut fields = resolved_array(&doc, form.get(b"Fields").ok())?;
    fields.push(field.into());
    form.set("Fields", fields);
    form.set("SigFlags", 3);
    form.set("NeedAppearances", false);
    let form = doc.add_object(form);
    doc.catalog_mut()?.set("AcroForm", form);
    let mut output = Vec::new();
    doc.save_to(&mut output)?;
    let object_start = unique_offset(
        &output,
        format!("{} {} obj\n", signature.0, signature.1).as_bytes(),
    )?;
    let object_end = object_start
        + find(&output[object_start..], b"\nendobj").ok_or("Oggetto firma non trovato.")?;
    let contents_at = object_start
        + unique_offset(&output[object_start..object_end], b"/Contents<")?
        + b"/Contents".len();
    let contents_end = contents_at + 2 + CAPACITY * 2;
    if output.get(contents_end - 1) != Some(&b'>') {
        return Err("Riserva della firma non valida.".into());
    }
    let range = [0, contents_at, contents_end, output.len() - contents_end];
    let range_at = object_start
        + unique_offset(&output[object_start..object_end], b"/ByteRange[")?
        + b"/ByteRange".len();
    let encoded = format!(
        "[{:<19} {:<19} {:<19} {:<19}]",
        range[0], range[1], range[2], range[3]
    );
    let reserved = format!("[{SLOT} {SLOT} {SLOT} {SLOT}]");
    if encoded.len() != reserved.len()
        || output[range_at..range_at + reserved.len()] != *reserved.as_bytes()
    {
        return Err("ByteRange della firma non valido.".into());
    }
    output[range_at..range_at + encoded.len()].copy_from_slice(encoded.as_bytes());
    let mut signed_data = output[..contents_at].to_vec();
    signed_data.extend_from_slice(&output[contents_end..]);
    let payload = work.file("contenuto-firmato.bin", &signed_data)?;
    let signature_file = work.file("firma.der", &[])?;
    let mut cmd = openssl();
    cmd.args(["cms", "-sign", "-binary", "-md", "sha256", "-in"])
        .arg(&payload)
        .arg("-signer")
        .arg(&certificate)
        .arg("-inkey")
        .arg(&key)
        .arg("-passin")
        .arg(format!("file:{}", password_file.display()))
        .args(["-outform", "DER", "-out"])
        .arg(&signature_file);
    if fs::read(&chain)?
        .windows(b"-----BEGIN CERTIFICATE-----".len())
        .any(|p| p == b"-----BEGIN CERTIFICATE-----")
    {
        cmd.arg("-certfile").arg(&chain);
    }
    successful(cmd.output()?, "Firma CMS non riuscita")?;
    let cms = fs::read(&signature_file)?;
    if cms.len() > CAPACITY {
        return Err("La catena dei certificati supera lo spazio disponibile per la firma.".into());
    }
    let encoded = hex(&cms);
    output[contents_at + 1..contents_at + 1 + encoded.len()].copy_from_slice(encoded.as_bytes());
    let verified = verify_signatures(&output)?;
    if verified.len() != 1 || !verified[0].integrity_valid || !verified[0].covers_entire_document {
        return Err("La verifica della firma appena creata non è riuscita.".into());
    }
    Ok(output.into())
}

/// Verifica CMS e ByteRange. Non certifica la fiducia nella catena o la revoca.
pub fn verify_signatures(bytes: &[u8]) -> Result<Vec<SignatureVerification>> {
    let doc = Document::load_mem(bytes)?;
    let mut result = Vec::new();
    for object in doc.objects.values() {
        let Ok(dict) = object.as_dict() else { continue };
        if !dict.has(b"ByteRange") || !dict.has(b"Contents") {
            continue;
        }
        let name = dict
            .get(b"Name")
            .ok()
            .and_then(|o| o.as_str().ok())
            .map(decode_string)
            .unwrap_or_default();
        let mut report = SignatureVerification {
            name,
            integrity_valid: false,
            covers_entire_document: false,
            certificate_trusted: None,
            signer: String::new(),
            detail: String::new(),
        };
        match verify_one(bytes, dict) {
            Ok((covers, signer)) => {
                report.integrity_valid = true;
                report.covers_entire_document = covers;
                report.signer = signer;
                report.detail = if covers { "Integrità della firma valida. Attendibilità, revoca e qualificazione del certificato non verificate." } else { "Firma valida sulla revisione originale; il documento contiene dati aggiunti successivamente. Attendibilità del certificato non verificata." }.into();
            }
            Err(e) => {
                report.detail = e.to_string();
            }
        }
        result.push(report);
    }
    Ok(result)
}

fn verify_one(bytes: &[u8], dict: &Dictionary) -> Result<(bool, String)> {
    let kind = dict.get(b"SubFilter")?.as_name()?;
    if kind != b"adbe.pkcs7.detached" && kind != b"ETSI.CAdES.detached" {
        return Err("Formato della firma non supportato.".into());
    }
    let raw = dict.get(b"ByteRange")?.as_array()?;
    if raw.len() != 4 {
        return Err("ByteRange della firma non valido.".into());
    }
    let mut r = [0usize; 4];
    for (dest, source) in r.iter_mut().zip(raw) {
        *dest = usize::try_from(source.as_i64()?)?;
    }
    let end = r[2].checked_add(r[3]).ok_or("ByteRange oltre i limiti.")?;
    if r[0] != 0 || r[1] >= r[2] || r[2] > bytes.len() || end > bytes.len() {
        return Err("ByteRange della firma oltre i limiti.".into());
    }
    let gap = &bytes[r[1]..r[2]];
    if gap.first() != Some(&b'<') || gap.last() != Some(&b'>') {
        return Err("La firma esclude dati diversi dal proprio contenuto.".into());
    }
    let raw_contents = dict.get(b"Contents")?.as_str()?;
    if unhex(&gap[1..gap.len() - 1])? != raw_contents {
        return Err("Contenuto della firma incoerente con ByteRange.".into());
    }
    let len = der_length(raw_contents)?;
    if raw_contents[len..].iter().any(|b| *b != 0) {
        return Err("Dati inattesi dopo la busta CMS.".into());
    }
    let work = PrivateDirectory::new()?;
    let signature = work.file("firma.der", &raw_contents[..len])?;
    let mut payload = bytes[..r[1]].to_vec();
    payload.extend_from_slice(&bytes[r[2]..end]);
    let payload = work.file("contenuto.bin", &payload)?;
    let signer = work.file("firmatario.pem", &[])?;
    let mut cmd = openssl();
    cmd.args(["cms", "-verify", "-binary", "-inform", "DER", "-in"])
        .arg(signature)
        .arg("-content")
        .arg(payload)
        .arg("-noverify")
        .arg("-signer")
        .arg(&signer)
        .arg("-out")
        .arg(work.0.join("verificato.bin"));
    successful(cmd.output()?, "Integrità della firma non valida")?;
    let mut cmd = openssl();
    cmd.args(["x509", "-in"])
        .arg(signer)
        .args(["-noout", "-subject", "-issuer"]);
    let output = successful(cmd.output()?, "Certificato del firmatario non leggibile")?;
    Ok((
        end == bytes.len(),
        String::from_utf8_lossy(&output.stdout).trim().to_owned(),
    ))
}

fn unsigned_document(bytes: &[u8]) -> Result<Document> {
    let doc = Document::load_mem(bytes)?;
    if doc.is_encrypted() || doc.encryption_state.is_some() {
        return Err("Apri una copia non protetta prima di applicare questa operazione.".into());
    }
    if doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .any(|d| {
            d.has(b"ByteRange")
                || d.get(b"Type")
                    .and_then(Object::as_name)
                    .is_ok_and(|v| v == b"Sig")
        })
    {
        return Err(
            "Il documento contiene già una firma: questa operazione la invaliderebbe.".into(),
        );
    }
    Ok(doc)
}
fn resolved_array(doc: &Document, value: Option<&Object>) -> Result<Vec<Object>> {
    value.map_or_else(
        || Ok(vec![]),
        |o| Ok(doc.dereference(o)?.1.as_array()?.clone()),
    )
}
fn pdf_string(s: &str) -> Object {
    let bytes = std::iter::once(0xfe)
        .chain(std::iter::once(0xff))
        .chain(s.encode_utf16().flat_map(u16::to_be_bytes))
        .collect();
    Object::String(bytes, StringFormat::Hexadecimal)
}
fn decode_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xfe, 0xff]) {
        let utf: Vec<_> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_be_bytes([p[0], p[1]]))
            .collect();
        String::from_utf16_lossy(&utf)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}
fn signature_appearance(name: &str, rect: [f32; 4]) -> Result<Stream> {
    let w = rect[2] - rect[0];
    let h = rect[3] - rect[1];
    let printable: Vec<u8> = name
        .chars()
        .take(100)
        .map(|c| if c as u32 <= 255 { c as u8 } else { b'?' })
        .collect();
    let operations = vec![
        Operation::new("q", vec![]),
        Operation::new("rg", vec![0.96.into(), 0.97.into(), 0.98.into()]),
        Operation::new("re", vec![0.into(), 0.into(), w.into(), h.into()]),
        Operation::new("f", vec![]),
        Operation::new("BT", vec![]),
        Operation::new("rg", vec![0.into(), 0.into(), 0.into()]),
        Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 10.into()]),
        Operation::new("Td", vec![6.into(), (h - 13.).into()]),
        Operation::new("Tj", vec![Object::string_literal("Firmato digitalmente")]),
        Operation::new("Td", vec![0.into(), (-13).into()]),
        Operation::new("Tj", vec![Object::String(printable, StringFormat::Literal)]),
        Operation::new("ET", vec![]),
        Operation::new("Q", vec![]),
    ];
    Ok(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),w.into(),h.into()],"Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"}}}},
        Content { operations }.encode()?,
    ))
}
fn random_bytes(bytes: &mut [u8]) -> Result<()> {
    #[cfg(unix)]
    {
        File::open("/dev/urandom")?.read_exact(bytes)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = bytes;
        Err("Operazione crittografica disponibile nella versione macOS.".into())
    }
}
struct PrivateDirectory(PathBuf);
impl PrivateDirectory {
    fn new() -> Result<Self> {
        let mut random = [0; 16];
        random_bytes(&mut random)?;
        let path = std::env::temp_dir().join(format!("studio-pdf-crypto-{}", hex(&random)));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
    fn file(&self, name: &str, bytes: &[u8]) -> Result<PathBuf> {
        let path = self.0.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        file.write_all(bytes)?;
        Ok(path)
    }
}
impl Drop for PrivateDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn openssl() -> Command {
    Command::new(if cfg!(target_os = "macos") {
        "/usr/bin/openssl"
    } else {
        "openssl"
    })
}
fn run_with_input(mut cmd: Command, input: &[u8]) -> Result<Output> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input)?;
    }
    Ok(child.wait_with_output()?)
}
fn successful(output: Output, action: &str) -> Result<Output> {
    if output.status.success() {
        Ok(output)
    } else {
        let message = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "{action}: {}",
            message.trim().chars().take(300).collect::<String>()
        )
        .into())
    }
}
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|v| v == needle)
}
fn unique_offset(haystack: &[u8], needle: &[u8]) -> Result<usize> {
    let mut matches = haystack
        .windows(needle.len())
        .enumerate()
        .filter(|(_, v)| *v == needle);
    let at = matches
        .next()
        .map(|(i, _)| i)
        .ok_or("Riserva della firma non trovata.")?;
    if matches.next().is_some() {
        return Err("Riserva della firma ambigua.".into());
    }
    Ok(at)
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
fn unhex(bytes: &[u8]) -> Result<Vec<u8>> {
    let digits: Vec<_> = bytes
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if digits.len() % 2 != 0 {
        return Err("Contenuto esadecimale della firma non valido.".into());
    }
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| Ok(u8::from_str_radix(std::str::from_utf8(p)?, 16)?))
        .collect()
}
fn der_length(bytes: &[u8]) -> Result<usize> {
    if bytes.first() != Some(&0x30) || bytes.len() < 2 {
        return Err("Busta CMS non valida.".into());
    }
    let (header, length) = if bytes[1] < 128 {
        (2, bytes[1] as usize)
    } else {
        let count = (bytes[1] & 127) as usize;
        if count == 0 || count > 4 || bytes.len() < 2 + count {
            return Err("Lunghezza CMS non valida.".into());
        }
        let length = bytes[2..2 + count]
            .iter()
            .fold(0usize, |n, b| (n << 8) | (*b as usize));
        (2 + count, length)
    };
    let total = header + length;
    if total > bytes.len() {
        return Err("Busta CMS troncata.".into());
    }
    Ok(total)
}
