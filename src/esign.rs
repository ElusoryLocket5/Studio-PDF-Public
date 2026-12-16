//! Profili e pacchetti locali. Nessun accesso al servizio remoto di PDF Architect.
use crate::{Result, Snapshot};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};

const MAX_PDF: usize = 10 * 1024 * 1024;
const MAX_STORE: usize = 20 * 1024 * 1024;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub initials: String,
    pub email: String,
    pub mode: usize,
    pub color: [u8; 3],
    pub strokes: Vec<Vec<[f32; 2]>>,
    pub image: Vec<u8>,
    /// Rapporto larghezza/altezza del foglio di disegno. I vecchi profili
    /// non lo salvavano e continuano ad adattarsi al riquadro di posa.
    #[serde(default)]
    pub aspect: f32,
    /// Spessore in punti PDF. Zero conserva i 2 punti delle versioni precedenti.
    #[serde(default)]
    pub pen_width: f32,
}
impl Profile {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.len() > 200
            || self.initials.len() > 40
            || self.mode > 2
        {
            return Err("Inserisci un nome valido per la firma.".into());
        }
        if self.mode == 1
            && ((self.aspect != 0. && !(0.01..=100.).contains(&self.aspect))
                || (self.pen_width != 0. && !(0.5..=6.).contains(&self.pen_width)))
        {
            return Err("Proporzioni o spessore della firma non validi.".into());
        }
        if self.mode == 1
            && (!self
                .strokes
                .iter()
                .any(|line| line.windows(2).any(|p| p[0] != p[1]))
                || self.strokes.iter().flatten().count() > 20_000
                || self
                    .strokes
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)))
        {
            return Err("Disegna la firma nel riquadro.".into());
        }
        if self.mode == 2 && (self.image.is_empty() || self.image.len() > 4 * 1024 * 1024) {
            return Err("Carica un’immagine di firma inferiore a 4 MB.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Contact {
    pub name: String,
    pub email: String,
}
impl Contact {
    pub fn validate(&self) -> Result<()> {
        let valid = self
            .email
            .split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.starts_with('.'));
        if self.name.trim().is_empty()
            || self.name.len() > 200
            || self.email.len() > 320
            || self.email.chars().any(char::is_whitespace)
            || !valid
        {
            return Err("Inserisci nome e indirizzo email validi.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Request {
    pub schema: u32,
    pub id: String,
    pub title: String,
    pub message: String,
    pub recipients: Vec<Contact>,
    pub ordered: bool,
    pub document_sha256: String,
    pub state: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Store {
    pub profile: Profile,
    pub contacts: Vec<Contact>,
    pub requests: Vec<Request>,
}
pub fn directory() -> Result<PathBuf> {
    #[cfg(target_os = "macos")]
    let path = PathBuf::from(std::env::var_os("HOME").ok_or("Cartella utente assente.")?)
        .join("Library/Application Support/Studio PDF");
    #[cfg(not(target_os = "macos"))]
    let path = PathBuf::from(
        std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("HOME"))
            .ok_or("Cartella utente assente.")?,
    )
    .join("Studio PDF");
    Ok(path)
}
impl Store {
    pub fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("firme.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        if fs::metadata(&path)?.len() > MAX_STORE as u64 {
            return Err("Archivio firme troppo grande.".into());
        }
        let store: Self = serde_json::from_slice(&fs::read(path)?)?;
        if store.contacts.len() > 200 || store.requests.len() > 100 {
            return Err("Archivio firme oltre il limite.".into());
        }
        Ok(store)
    }
    fn encoded(&self) -> Result<Vec<u8>> {
        if self.contacts.len() > 200 || self.requests.len() > 100 {
            return Err("Archivio firme oltre il limite.".into());
        }
        for contact in &self.contacts {
            contact.validate()?;
        }
        let encoded = serde_json::to_vec(self)?;
        if encoded.len() > MAX_STORE {
            return Err("Archivio firme troppo grande.".into());
        }
        Ok(encoded)
    }
    pub fn validate(&self) -> Result<()> {
        self.encoded().map(|_| ())
    }
    pub fn save(&self, directory: &Path) -> Result<()> {
        let encoded = self.encoded()?;
        fs::create_dir_all(directory)?;
        let temporary = directory.join(format!("firme-{}.tmp", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let result = (|| -> Result<()> {
            file.write_all(&encoded)?;
            file.sync_all()?;
            fs::rename(&temporary, directory.join("firme.json"))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}
pub fn package(
    pdf: &[u8],
    title: &str,
    message: &str,
    recipients: &[Contact],
    ordered: bool,
) -> Result<(Vec<u8>, Request)> {
    if pdf.len() > MAX_PDF
        || !pdf.starts_with(b"%PDF-")
        || title.trim().is_empty()
        || title.len() > 200
        || message.len() > 10_000
        || recipients.is_empty()
        || recipients.len() > 200
    {
        return Err("Controlla documento (massimo 10 MB), titolo e firmatari.".into());
    }
    for contact in recipients {
        contact.validate()?;
    }
    let hash = format!("{:x}", Sha256::digest(pdf));
    let moment = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let request = Request {
        schema: 1,
        id: format!("{}-{moment:x}", &hash[..16]),
        title: title.trim().into(),
        message: message.into(),
        recipients: recipients.to_vec(),
        ordered,
        document_sha256: hash,
        state: "Bozza esportata".into(),
    };
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("richiesta.json", options)?;
    zip.write_all(&serde_json::to_vec(&request)?)?;
    zip.start_file("documento.pdf", options)?;
    zip.write_all(pdf)?;
    Ok((zip.finish()?.into_inner(), request))
}
pub fn import_package(bytes: &[u8]) -> Result<(Request, Snapshot)> {
    if bytes.len() > MAX_PDF + 128 * 1024 {
        return Err("Pacchetto troppo grande.".into());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    if zip.len() != 2 {
        return Err("Pacchetto di firma non riconosciuto.".into());
    }
    let mut metadata = String::new();
    zip.by_name("richiesta.json")?
        .take(64 * 1024 + 1)
        .read_to_string(&mut metadata)?;
    if metadata.len() > 64 * 1024 {
        return Err("Dati del pacchetto troppo grandi.".into());
    }
    let mut request: Request = serde_json::from_str(&metadata)?;
    if request.schema != 1
        || request.recipients.is_empty()
        || request.recipients.len() > 200
        || request.title.len() > 200
        || request.message.len() > 10_000
        || request.id.len() > 100
    {
        return Err("Versione o dati del pacchetto non validi.".into());
    }
    for c in &request.recipients {
        c.validate()?;
    }
    let mut pdf = Vec::new();
    zip.by_name("documento.pdf")?
        .take((MAX_PDF + 1) as u64)
        .read_to_end(&mut pdf)?;
    if pdf.len() > MAX_PDF
        || !pdf.starts_with(b"%PDF-")
        || format!("{:x}", Sha256::digest(&pdf)) != request.document_sha256
    {
        return Err("Il documento non corrisponde al pacchetto.".into());
    }
    request.state = "Ricevuta localmente".into();
    Ok((request, pdf.into()))
}
