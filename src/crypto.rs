//! Protezioni PDF AES-256 e firma CMS detached con identità PKCS#12 locale.
//! La verifica dell'integrità non implica fiducia nel certificato o qualificazione della firma.
#[path = "crypto_certificates.rs"]
mod certificates;
pub use certificates::CertificatePeriod;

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

// Alcuni produttori specificano esplicitamente la lunghezza fissa di
// 40 bit per V1. lopdf accetta solo il valore implicito equivalente.
// Normalizzare nella copia di lavoro senza alterare credenziali o permessi.
pub(crate) fn normalize_legacy_length(doc: &mut Document) -> Result<()> {
    let id = doc.trailer.get(b"Encrypt")?.as_reference()?;
    let d = doc.get_dictionary_mut(id)?;
    if d.get(b"V").and_then(Object::as_i64).ok() == Some(1)
        && d.get(b"R").and_then(Object::as_i64).ok() == Some(2)
        && d.get(b"Length").and_then(Object::as_i64).ok() == Some(40)
    {
        d.remove(b"Length");
    }
    Ok(())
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
    /// Catena X.509 locale alla verifica. None indica che non è stato possibile valutarla.
    pub certificate_trusted: Option<bool>,
    pub certificate_period: Option<CertificatePeriod>,
    pub certificate_sha256: Option<String>,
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
    sign_pdf_checked(bytes, identity, options, None)
}

/// Se l’utente ha già esaminato il certificato, controlla l’impronta sulla
/// stessa istantanea PKCS#12 usata per la firma prima di estrarre la chiave.
pub fn sign_pdf_checked(
    bytes: &[u8],
    identity: &SigningIdentity,
    options: &SignatureOptions,
    expected: Option<&IdentityReport>,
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
    let (bundle, certificate, chain) = public_parts(&work, identity)?;
    // Controlla l'identità selezionata prima di estrarre la chiave e toccare il PDF.
    // Una catena locale non confermata non vieta l'uso di un certificato autofirmato.
    let preflight = certificates::inspect(&certificate, &chain)?;
    if expected.is_some_and(|cert| cert.fingerprint != preflight.fingerprint) {
        return Err("Il certificato è cambiato. Controlla nuovamente l’identità.".into());
    }
    preflight.period.check_before_signing()?;
    let key = work.file("chiave-cifrata.pem", &[])?;
    let mut random = [0; 32];
    random_bytes(&mut random)?;
    let mut temporary_password = Passphrase(hex(&random).into_bytes());
    temporary_password.0.push(b'\n');
    random.fill(0);
    {
        let mut input = Passphrase(identity.password.as_bytes().to_vec());
        input.0.push(b'\n');
        input.0.extend_from_slice(&temporary_password.0);
        let mut cmd = openssl();
        cmd.args(["pkcs12", "-in"])
            .arg(&bundle)
            .args(["-passin", "stdin", "-nocerts", "-out"])
            .arg(&key)
            .args(["-passout", "stdin"]);
        successful(
            run_with_input(cmd, &input.0)?,
            crate::localization::tr("Impossibile leggere la chiave di firma"),
        )?;
    }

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
        crate::localization::tr("Firma CMS non riuscita"),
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
    if verified[0].certificate_sha256.as_deref() != Some(preflight.fingerprint.as_str())
        || verified[0].certificate_period != Some(CertificatePeriod::Current)
    {
        return Err(
            "Il certificato della firma non coincide con l’identità controllata o è scaduto."
                .into(),
        );
    }
    Ok(output.into())
}

/// Verifica CMS e ByteRange separatamente dalla catena X.509 locale.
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
            certificate_period: None,
            certificate_sha256: None,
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
            Ok((end, cert)) => {
                let covers = end == bytes.len();
                report.signed_bytes = end;
                report.integrity_valid = true;
                report.covers_entire_document = covers;
                report.detail = if covers {
                    crate::localization::tr("Il contenuto firmato coincide con la revisione attuale.")
                } else {
                    crate::localization::tr("La verifica riguarda una revisione precedente. I dati successivi sono esclusi.")
                }
                .into();
                if let Some(cert) = cert {
                    report.certificate_trusted = cert.trusted;
                    report.certificate_period = Some(cert.period);
                    report.certificate_sha256 = Some(cert.fingerprint);
                    report.signer = cert.description;
                } else {
                    report.detail.push_str(crate::localization::tr(
                        " Certificato non identificabile in modo univoco. Catena non verificata.",
                    ));
                }
            }
            Err(e) => {
                report.detail = crate::localization::message(e);
            }
        }
        result.push(report);
    }
    Ok(result)
}

fn verify_one(
    bytes: &[u8],
    dict: &Dictionary,
    position: Option<usize>,
) -> Result<(usize, Option<certificates::Certificate>)> {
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
    let chain = work.file("catena.pem", &[])?;
    let mut cmd = openssl();
    cmd.args(["cms", "-verify", "-binary", "-inform", "DER", "-in"])
        .arg(signature)
        .arg("-content")
        .arg(payload)
        .arg("-noverify")
        .arg("-signer")
        .arg(&signer)
        .arg("-certsout")
        .arg(&chain)
        .arg("-out")
        .arg(work.0.join("verificato.bin"));
    successful(
        cmd.output()?,
        crate::localization::tr("Integrità della firma non valida"),
    )?;
    // L'assenza del servizio di fiducia non falsifica il risultato matematico CMS.
    Ok((end, certificates::inspect(&signer, &chain).ok()))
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

fn public_parts(
    work: &PrivateDirectory,
    identity: &SigningIdentity,
) -> Result<(PathBuf, PathBuf, PathBuf)> {
    // Un'unica istantanea privata impedisce di mescolare certificati e chiavi
    // se il file selezionato viene sostituito durante la verifica.
    let mut bytes = Passphrase(Vec::new());
    File::open(&identity.pkcs12)?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes.0)?;
    if bytes.0.len() > 16 * 1024 * 1024 {
        return Err("Identità PKCS#12 troppo grande.".into());
    }
    let bundle = work.file("identita.p12", &bytes.0)?;
    let certificate = work.file("certificato.pem", &[])?;
    let chain = work.file("catena.pem", &[])?;
    let mut input = Passphrase(identity.password.as_bytes().to_vec());
    input.0.push(b'\n');
    for (selector, output) in [("-clcerts", &certificate), ("-cacerts", &chain)] {
        let mut cmd = openssl();
        cmd.args(["pkcs12", "-in"])
            .arg(&bundle)
            .args(["-passin", "stdin", selector, "-nokeys", "-out"])
            .arg(output);
        successful(
            run_with_input(cmd, &input.0)?,
            crate::localization::tr("Certificato o password PKCS#12 non validi"),
        )?;
    }
    Ok((bundle, certificate, chain))
}

/// L’esito della fiducia locale può cambiare senza che cambi l’identità.
/// L’impronta è distinta dal testo mostrato nel pannello e negli appunti.
pub struct IdentityReport {
    pub description: String,
    fingerprint: String,
}
impl IdentityReport {
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

pub fn identity_report(identity: &SigningIdentity) -> Result<IdentityReport> {
    identity_check(identity)?;
    let dir = PrivateDirectory::new()?;
    let (_, certificate, chain) = public_parts(&dir, identity)?;
    let cert = certificates::inspect(&certificate, &chain)?;
    Ok(IdentityReport {
        description: cert.description,
        fingerprint: cert.fingerprint,
    })
}

pub fn identity_info(identity: &SigningIdentity) -> Result<String> {
    Ok(identity_report(identity)?.description)
}

pub const CERTIFICATE_LIMITS: &str =
    "Verifica locale alla data attuale. Revoca, marca temporale e qualifica della firma non accertate.";

impl SignatureVerification {
    pub fn status(&self) -> &'static str {
        if !self.integrity_valid {
            crate::localization::tr("Integrità non verificata")
        } else if !self.covers_entire_document {
            crate::localization::tr("Integrità valida solo sulla revisione firmata")
        } else {
            crate::localization::tr("Integrità valida su tutto il documento")
        }
    }

    /// Solo risultati e dati pubblici del certificato, senza percorsi o contenuto del PDF.
    pub fn summary(&self) -> String {
        let mut text = self.status().to_owned();
        if self.integrity_valid {
            text.push_str(&crate::localized!("\n{}\nRevisione firmata di {} byte" => "\n{}\nSigned revision of {} bytes",
                self.detail, self.signed_bytes
            ));
            if !self.signer.is_empty() {
                text.push('\n');
                text.push_str(&self.signer);
            }
        }
        text.push('\n');
        text.push_str(crate::localization::tr(CERTIFICATE_LIMITS));
        text
    }
}

pub(crate) fn unsigned_document(bytes: &[u8]) -> Result<Document> {
    let doc = crate::pdf_index::exact(bytes)?;
    check_unsigned(&doc)?;
    Ok(doc)
}

pub(crate) fn check_unsigned(doc: &Document) -> Result<()> {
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
    Ok(())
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
            crate::localization::tr("Vedi firma")
        } else {
            crate::localization::tr("Vedi certificato")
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
        normalize_legacy_length(&mut document)?;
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
                // Con sole restrizioni la password di lettura è vuota.
                // Verificarla comunque, dopo il controllo del proprietario.
                let reader = cache.get(&key).map(String::as_str).unwrap_or_default();
                document
                    .authenticate_user_password(reader)
                    .map_err(|_| "Riapri il PDF con la password di lettura.")?;
                crate::pdf_depth::before_open(bytes, Some(reader))?;
                document.decrypt(reader)
            } else {
                crate::pdf_depth::before_open(bytes, Some(password))?;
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
