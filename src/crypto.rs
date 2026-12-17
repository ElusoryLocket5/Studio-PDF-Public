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

/// Permessi dichiarati nel dizionario Encrypt, anche con una password proprietario.
pub struct Restrictions {
    pub flags: [bool; 6],
    pub low_quality_print: bool,
    pub revision: i64,
}

pub fn encrypted(bytes: &[u8]) -> Result<bool> {
    Ok(crate::pdf_index::exact(bytes)?.is_encrypted())
}

pub fn restrictions(bytes: &[u8]) -> Result<Option<Restrictions>> {
    let doc = crate::pdf_index::exact(bytes)?;
    let Ok(value) = doc.trailer.get(b"Encrypt") else {
        return Ok(None);
    };
    let encryption = doc.dereference(value)?.1.as_dict()?;
    if encryption.get(b"Filter")?.as_name()? != b"Standard" {
        return Err("Tipo di protezione non supportato.".into());
    }
    let raw = encryption.get(b"P")?.as_i64()? as u32;
    let revision = encryption.get(b"R")?.as_i64()?;
    let has = |p: Permissions| raw & p.bits() as u32 != 0;
    let printing = has(Permissions::PRINTABLE);
    let editing = has(Permissions::MODIFIABLE);
    let comments = has(Permissions::ANNOTABLE);
    Ok(Some(Restrictions {
        flags: [
            printing,
            has(Permissions::COPYABLE),
            editing,
            comments,
            if revision < 3 {
                comments
            } else {
                has(Permissions::FILLABLE) || comments
            },
            if revision < 3 {
                editing
            } else {
                has(Permissions::ASSEMBLABLE) || editing
            },
        ],
        low_quality_print: printing
            && revision >= 3
            && !has(Permissions::PRINTABLE_IN_HIGH_QUALITY),
        revision,
    }))
}

/// Nuovo PDF cifrato: il documento di partenza non viene modificato.
pub fn protect(bytes: &[u8], options: &Protection) -> Result<Snapshot> {
    if options.owner_password.trim().is_empty() {
        return Err("Specifica una password per modificare i permessi.".into());
    }
    if (!options.opening_password.is_empty() && options.opening_password.trim().is_empty())
        || options
            .opening_password
            .chars()
            .chain(options.owner_password.chars())
            .any(char::is_control)
    {
        return Err("Evita password di soli spazi o con caratteri di controllo.".into());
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
    // Verifica entrambi gli accessi e i bit dei permessi prima di consegnare la copia.
    let check = crate::pdf_index::exact(&output)?;
    check.authenticate_owner_password(&options.owner_password)?;
    check.authenticate_user_password(&options.opening_password)?;
    if check
        .authenticate_owner_password(&options.opening_password)
        .is_ok()
        || (!options.opening_password.is_empty() && check.authenticate_user_password("").is_ok())
    {
        return Err("Le password risultano equivalenti o vuote dopo la normalizzazione. Scegline due differenti.".into());
    }
    let dict = check.get_dictionary(check.trailer.get(b"Encrypt")?.as_reference()?)?;
    let actual = dict.get(b"P")?.as_i64()? as u32;
    const SETTINGS: u32 = 0x0f3c;
    if dict.get(b"R")?.as_i64()? != 6
        || actual & SETTINGS != permissions.bits() as u32 & SETTINGS
        || dict
            .get(b"CF")?
            .as_dict()?
            .get(b"StdCF")?
            .as_dict()?
            .get(b"CFM")?
            .as_name()?
            != b"AESV3"
    {
        return Err(
            "La verifica di cifratura e permessi non è riuscita. Copia non salvata.".into(),
        );
    }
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
    pub reason: String,
    pub location: String,
    pub signed_bytes: usize,
    pub detail: String,
}

/// Riquadro utile della pagina PDF, senza convertire fra sistemi di coordinate.
pub fn signing_area(bytes: &[u8], page: usize) -> Result<[f32; 4]> {
    let doc = unsigned_document(bytes)?;
    let id = doc
        .get_pages()
        .values()
        .nth(page)
        .copied()
        .ok_or("Pagina della firma assente.")?;
    visible_area(&doc, id)
}

fn visible_area(doc: &Document, page: lopdf::ObjectId) -> Result<[f32; 4]> {
    fn inherited<'a>(
        doc: &'a Document,
        mut id: lopdf::ObjectId,
        key: &[u8],
    ) -> Result<Option<&'a Object>> {
        for _ in 0..64 {
            let item = doc.get_dictionary(id)?;
            if let Ok(value) = item.get(key) {
                return Ok(Some(doc.dereference(value)?.1));
            }
            let Ok(parent) = item.get(b"Parent") else {
                return Ok(None);
            };
            id = parent.as_reference()?;
        }
        Err("Albero delle pagine non valido.".into())
    }
    fn rect(value: &Object) -> Result<[f32; 4]> {
        let r = value.as_array()?;
        if r.len() != 4 {
            return Err("Dimensioni della pagina assenti.".into());
        }
        let mut out = [0.; 4];
        for (i, v) in r.iter().enumerate() {
            out[i] = v.as_float()?;
        }
        if !crate::operations::inside(out) {
            return Err("Riquadro della pagina non valido.".into());
        }
        Ok(out)
    }
    if let Some(angle) = inherited(doc, page, b"Rotate")? {
        if angle.as_i64()?.rem_euclid(360) != 0 {
            return Err("Per una pagina ruotata usa la firma invisibile.".into());
        }
    }
    let media =
        rect(inherited(doc, page, b"MediaBox")?.ok_or("Dimensioni della pagina assenti.")?)?;
    let crop = if let Some(value) = inherited(doc, page, b"CropBox")? {
        rect(value)?
    } else {
        media
    };
    let visible = [
        media[0].max(crop[0]),
        media[1].max(crop[1]),
        media[2].min(crop[2]),
        media[3].min(crop[3]),
    ];
    if visible[2] - visible[0] < 80. || visible[3] - visible[1] < 30. {
        return Err("Pagina troppo piccola per la firma visibile.".into());
    }
    Ok(visible)
}

struct Passphrase(Vec<u8>);
impl Drop for Passphrase {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

/// Firma il primo PDF non protetto/non firmato con una vera busta CMS detached.
/// Non è un servizio E-Sign, una firma qualificata o una marca temporale.
pub fn sign_pdf(
    bytes: &[u8],
    identity: &SigningIdentity,
    options: &SignatureOptions,
) -> Result<Snapshot> {
    identity_check(identity)?;
    if [&options.name, &options.reason, &options.location]
        .iter()
        .any(|text| {
            text.chars().count() > 512
                || text.chars().any(|ch| {
                    ch.is_control() || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
    {
        return Err("Usa campi di firma su una sola riga, fino a 512 caratteri.".into());
    }
    let mut doc = unsigned_document(bytes)?;
    let pages: Vec<_> = doc.get_pages().values().copied().collect();
    let page = *pages
        .get(options.page)
        .ok_or("Pagina della firma assente.")?;
    if let Some([l, b, r, t]) = options.rect {
        let area = visible_area(&doc, page)?;
        if l < area[0] || b < area[1] || r > area[2] || t > area[3] {
            return Err("Il riquadro di firma uscirebbe dalla pagina visibile.".into());
        }
        if ![l, b, r, t].iter().all(|n| n.is_finite()) || r - l < 80. || t - b < 30. {
            return Err("Disegna un riquadro di firma di almeno 80 × 30 punti.".into());
        }
    }
    let work = PrivateDirectory::new()?;
    let certificate = work.file("certificato.pem", &[])?;
    let key = work.file("chiave-cifrata.pem", &[])?;
    let chain = work.file("catena.pem", &[])?;
    let mut random = [0; 32];
    random_bytes(&mut random)?;
    let mut temporary_password = Passphrase(hex(&random).into_bytes());
    temporary_password.0.push(b'\n');
    random.fill(0);
    let mut input_password = identity.password.as_bytes().to_vec();
    input_password.push(b'\n');
    let extract = |private: bool| -> Result<()> {
        let mut cmd = openssl();
        cmd.arg("pkcs12")
            .arg("-in")
            .arg(&identity.pkcs12)
            .arg("-passin")
            .arg("stdin");
        let mut input = Passphrase(input_password.clone());
        if private {
            input.0.extend_from_slice(&temporary_password.0);
            cmd.arg("-nocerts")
                .arg("-out")
                .arg(&key)
                .args(["-passout", "stdin"]);
        } else {
            cmd.arg("-clcerts")
                .arg("-nokeys")
                .arg("-out")
                .arg(&certificate);
        }
        successful(
            run_with_input(cmd, &input.0)?,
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
        .args(["-passin", "stdin"])
        .args(["-outform", "DER", "-out"])
        .arg(&signature_file);
    if fs::read(&chain)?
        .windows(b"-----BEGIN CERTIFICATE-----".len())
        .any(|p| p == b"-----BEGIN CERTIFICATE-----")
    {
        cmd.arg("-certfile").arg(&chain);
    }
    successful(
        run_with_input(cmd, &temporary_password.0)?,
        "Firma CMS non riuscita",
    )?;
    drop(temporary_password);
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
    let doc = crate::pdf_index::exact(bytes)?;
    let mut result = Vec::new();
    for (&id, object) in &doc.objects {
        let Ok(dict) = object.as_dict() else { continue };
        if !dict.has(b"ByteRange") || !dict.has(b"Contents") {
            continue;
        }
        let declared = |key: &[u8]| -> String {
            dict.get(key)
                .ok()
                .and_then(|o| o.as_str().ok())
                .map(decode_string)
                .unwrap_or_default()
                .chars()
                .filter(|c| {
                    !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
                .take(512)
                .collect()
        };
        let name = declared(b"Name");
        let mut report = SignatureVerification {
            name,
            integrity_valid: false,
            covers_entire_document: false,
            certificate_trusted: None,
            signer: String::new(),
            reason: declared(b"Reason"),
            location: declared(b"Location"),
            signed_bytes: 0,
            detail: String::new(),
        };
        let pos = match doc.reference_table.get(id.0) {
            Some(lopdf::xref::XrefEntry::Normal { offset, generation }) if *generation == id.1 => {
                Some(*offset as usize)
            }
            _ => None,
        };
        match verify_one(bytes, dict, pos) {
            Ok((end, signer)) => {
                let covers = end == bytes.len();
                report.signed_bytes = end;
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

fn verify_one(bytes: &[u8], dict: &Dictionary, position: Option<usize>) -> Result<(usize, String)> {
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
    let object_start = position.ok_or("Posizione dell’oggetto firma non verificabile.")?;
    let prefix = bytes
        .get(object_start..r[1])
        .ok_or("Intervallo firma non riferito al proprio oggetto.")?;
    if r[3] == 0
        || !prefix.trim_ascii_end().ends_with(b"/Contents")
        || find(prefix, b"endobj").is_some()
    {
        return Err("L’intervallo escluso non corrisponde al contenuto della firma.".into());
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
    Ok((end, certificate_output(&signer)?))
}

fn identity_check(identity: &SigningIdentity) -> Result<()> {
    if identity.password.contains(['\n', '\r', '\0']) {
        return Err(
            "La password PKCS#12 non può contenere ritorni a capo o caratteri nulli.".into(),
        );
    }
    if !identity.pkcs12.is_file() {
        return Err("Seleziona un'identità PKCS#12 (.p12 o .pfx) esistente.".into());
    }
    if identity.pkcs12.metadata()?.len() > 16 * 1024 * 1024 || identity.password.len() > 1023 {
        return Err("Identità o password PKCS#12 troppo grande.".into());
    }
    Ok(())
}

pub fn identity_info(identity: &SigningIdentity) -> Result<String> {
    identity_check(identity)?;
    let dir = PrivateDirectory::new()?;
    let certificate = dir.file("certificato.pem", &[])?;
    let mut input = Passphrase(identity.password.as_bytes().to_vec());
    input.0.push(b'\n');
    let mut cmd = openssl();
    cmd.args(["pkcs12", "-in"])
        .arg(&identity.pkcs12)
        .args(["-passin", "stdin", "-clcerts", "-nokeys", "-out"])
        .arg(&certificate);
    successful(
        run_with_input(cmd, &input.0)?,
        "Certificato o password PKCS#12 non validi",
    )?;
    certificate_output(&certificate)
}

fn certificate_output(signer: &std::path::Path) -> Result<String> {
    let mut cmd = openssl();
    cmd.args(["x509", "-in"]).arg(signer).args([
        "-noout",
        "-subject",
        "-issuer",
        "-serial",
        "-dates",
        "-sha256",
        "-fingerprint",
    ]);
    let output = successful(cmd.output()?, "Certificato del firmatario non leggibile")?;
    let value = String::from_utf8_lossy(&output.stdout);
    let lines = value
        .lines()
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap_or(("", line));
            let label = match key.trim() {
                "subject" => "Intestatario",
                "issuer" => "Emittente",
                "serial" => "Numero di serie",
                "notBefore" => "Valido dal",
                "notAfter" => "Valido fino al",
                s if s.to_ascii_lowercase().contains("fingerprint") => "Impronta SHA-256",
                other => other,
            };
            format!("{label} · {}", value.trim())
        })
        .collect::<Vec<_>>();
    Ok(lines.join("\n"))
}

pub(crate) fn unsigned_document(bytes: &[u8]) -> Result<Document> {
    let doc = crate::pdf_index::exact(bytes)?;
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
    let label = if name.trim().is_empty()
        || name.chars().any(|c| c as u32 > 255)
        || name.chars().count() as f32 * 6. > w - 12.
    {
        if w < 132. {
            "Vedi firma"
        } else {
            "Vedi certificato"
        }
    } else {
        name
    };
    let printable: Vec<u8> = label.chars().map(|c| c as u8).collect();
    let title_size = ((w - 12.) / 10.).min(10.);
    let label_size = ((w - 12.) / printable.len() as f32).min(10.);
    let operations = vec![
        Operation::new("q", vec![]),
        Operation::new("rg", vec![0.96.into(), 0.97.into(), 0.98.into()]),
        Operation::new("re", vec![0.into(), 0.into(), w.into(), h.into()]),
        Operation::new("f", vec![]),
        Operation::new("BT", vec![]),
        Operation::new("rg", vec![0.into(), 0.into(), 0.into()]),
        Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), title_size.into()]),
        Operation::new("Td", vec![6.into(), (h - 13.).into()]),
        Operation::new("Tj", vec![Object::string_literal("Firmato digitalmente")]),
        Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), label_size.into()]),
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
pub(crate) struct PrivateDirectory(PathBuf);
impl PrivateDirectory {
    pub(crate) fn new() -> Result<Self> {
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
    pub(crate) fn file(&self, name: &str, bytes: &[u8]) -> Result<PathBuf> {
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

/// A password used for reading or kept for a session is never sufficient
/// authorization. Authenticate the owner against the original encrypted bytes.
impl crate::Engine {
    pub fn authorized_edit_copy(&self, bytes: &[u8], password: &str) -> Result<Snapshot> {
        if password.trim().is_empty() || password.contains('\0') {
            return Err("Inserisci la password del proprietario.".into());
        }
        let mut document = crate::pdf_index::exact(bytes)?;
        if !document.is_encrypted() {
            return Err("Il PDF non è cifrato.".into());
        }
        document
            .authenticate_owner_password(password)
            .map_err(|_| "Password del proprietario non valida o protezione non supportata.")?;
        // lopdf has already decoded readable encrypted streams during
        // parsing. Only after explicit owner authentication may that view
        // be exported. A second decryption corrupts the page streams.
        if document.encryption_state.is_some() {
            let id = document.trailer.get(b"Encrypt")?.as_reference()?;
            document.trailer.remove(b"Encrypt");
            document.objects.remove(&id);
        } else {
            // With a separate opening password the loader retains the xref
            // and the encryption dictionary only. Resolve the encrypted objects
            // before decrypting and expanding any compressed object streams.
            let mut reader = lopdf::Reader {
                buffer: bytes,
                document,
                encryption_state: None,
                raw_objects: Default::default(),
            };
            for (&number, entry) in &reader.document.reference_table.entries {
                let lopdf::xref::XrefEntry::Normal { generation, .. } = entry else {
                    continue;
                };
                let id = (number, *generation);
                if !reader.document.objects.contains_key(&id) {
                    let obj = reader.get_object(id, &mut Default::default())?;
                    reader.document.objects.insert(id, obj);
                }
            }
            document = reader.document;
            let info = document
                .dereference(document.trailer.get(b"Encrypt")?)?
                .1
                .as_dict()?;
            let result = if info.get(b"R")?.as_i64()? <= 4 {
                use sha2::{Digest, Sha256};
                let key: [u8; 32] = Sha256::digest(bytes).into();
                let cache = self.1.borrow();
                let reader = cache
                    .get(&key)
                    .ok_or("Riapri il PDF con la password di lettura.")?;
                document
                    .authenticate_user_password(reader)
                    .map_err(|_| "Riapri il PDF con la password di lettura.")?;
                document.decrypt(reader)
            } else {
                document.decrypt(password)
            };
            result.map_err(|_| "Impossibile decifrare il PDF. L’originale è invariato.")?;
        }
        crate::pdf_depth::decrypted(&document)?;
        // Never rewrite a signed PDF, even if the signer used an inline
        // signature dictionary or the signature is not recognized by PDFium.
        fn signed(value: &Object) -> bool {
            match value {
                Object::Array(a) => a.iter().any(signed),
                Object::Dictionary(d) => {
                    d.has(b"ByteRange")
                        || d.has(b"DocMDP")
                        || d.get(b"Type")
                            .and_then(Object::as_name)
                            .is_ok_and(|t| matches!(t, b"Sig" | b"DocTimeStamp"))
                        || (d
                            .get(b"FT")
                            .and_then(Object::as_name)
                            .is_ok_and(|t| t == b"Sig")
                            && d.get(b"V").is_ok_and(|v| !matches!(v, Object::Null)))
                        || d.iter().any(|(_, v)| signed(v))
                }
                _ => false,
            }
        }
        if document.objects.values().any(signed) {
            return Err("Il PDF contiene una firma digitale. Per modificarlo serve l’originale non firmato.".into());
        }
        let pages = document.get_pages().len();
        document.encryption_state = None;
        let mut data = Vec::new();
        document.save_to(&mut data)?;
        let check = unsigned_document(&data)?;
        if pages == 0
            || check.get_pages().len() != pages
            || self.page_count(&data)? as usize != pages
            || !self.allows_replacement(&data)?
        {
            return Err("La verifica della copia non è riuscita. L’originale è invariato.".into());
        }
        Ok(data.into())
    }
}
