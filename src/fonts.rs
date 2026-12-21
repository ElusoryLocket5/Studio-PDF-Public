//! Font installati: catalogo locale, facce statiche TrueType e incorporazione verificata.
//! I file del sistema non vengono copiati nel pacchetto dell'applicazione.
use crate::{Result, Typeface};
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    sync::{Mutex, OnceLock},
};
use ttf_parser::{Face, Tag};

#[derive(Debug)]
pub struct InstalledFont {
    pub id: u32,
    pub family: String,
    pub style: String,
    pub postscript: String,
    pub label: String,
    pub bold: bool,
    pub italic: bool,
    pub unavailable: Option<&'static str>,
    pub collection: bool,
    path: PathBuf,
    index: u32,
    weight: u16,
}
static CATALOG: OnceLock<Vec<InstalledFont>> = OnceLock::new();
static ORIGINALS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

pub fn installed() -> &'static [InstalledFont] {
    CATALOG.get_or_init(discover)
}
fn get(id: u32) -> Option<&'static InstalledFont> {
    installed().get(id as usize)
}
fn normalized(name: &str) -> String {
    let name = name
        .split_once('+')
        .filter(|(prefix, _)| prefix.len() == 6 && prefix.bytes().all(|c| c.is_ascii_uppercase()))
        .map_or(name, |(_, n)| n);
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn known(name: &str) -> Option<u32> {
    let n = normalized(name);
    installed()
        .iter()
        .find(|f| normalized(&f.postscript) == n || normalized(&f.label) == n)
        .map(|f| f.id)
}
fn original(name: &str) -> u32 {
    let mut list = ORIGINALS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = list.iter().position(|v| *v == name) {
        return i as u32;
    }
    // Un nome PDF è limitato per evitare memorizzazioni illimitate da file ostili.
    if list.len() >= 4096 || name.len() > 1024 {
        return u32::MAX;
    }
    list.push(Box::leak(name.to_owned().into_boxed_str()));
    list.len() as u32 - 1
}
fn original_label(id: u32) -> &'static str {
    ORIGINALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id as usize)
        .copied()
        .unwrap_or(crate::localization::tr("Carattere originale"))
}

#[cfg(test)]
thread_local! {
    pub(super) static FONT_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Typeface {
    pub fn from_name(name: &str) -> Self {
        #[cfg(test)]
        FONT_LOOKUPS.set(FONT_LOOKUPS.get() + 1);
        match normalized(name).as_str() {
            "helvetica" => Self::Regular,
            "helveticabold" => Self::Bold,
            "helveticaoblique" => Self::Italic,
            "helveticaboldoblique" => Self::BoldItalic,
            "timesroman" => Self::Times,
            "timesbold" => Self::TimesBold,
            "timesitalic" => Self::TimesItalic,
            "timesbolditalic" => Self::TimesBoldItalic,
            "courier" => Self::Courier,
            "courierbold" => Self::CourierBold,
            "courieroblique" => Self::CourierItalic,
            "courierboldoblique" => Self::CourierBoldItalic,
            _ => known(name)
                .map(Self::Document)
                .unwrap_or_else(|| Self::Original(original(name))),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Regular => "Helvetica",
            Self::Bold => "Helvetica Bold",
            Self::Italic => "Helvetica Oblique",
            Self::BoldItalic => "Helvetica Bold Oblique",
            Self::Times => "Times Roman",
            Self::TimesBold => "Times Bold",
            Self::TimesItalic => "Times Italic",
            Self::TimesBoldItalic => "Times Bold Italic",
            Self::Courier => "Courier",
            Self::CourierBold => "Courier Bold",
            Self::CourierItalic => "Courier Oblique",
            Self::CourierBoldItalic => "Courier Bold Oblique",
            Self::System(id) | Self::Document(id) => get(id)
                .map_or(crate::localization::tr("Carattere non disponibile"), |f| {
                    f.label.as_str()
                }),
            Self::Original(id) => original_label(id),
        }
    }
    pub fn bold(self) -> bool {
        match self {
            Self::Bold
            | Self::BoldItalic
            | Self::TimesBold
            | Self::TimesBoldItalic
            | Self::CourierBold
            | Self::CourierBoldItalic => true,
            Self::System(id) | Self::Document(id) => get(id).is_some_and(|f| f.bold),
            _ => false,
        }
    }
    pub fn italic(self) -> bool {
        match self {
            Self::Italic
            | Self::BoldItalic
            | Self::TimesItalic
            | Self::TimesBoldItalic
            | Self::CourierItalic
            | Self::CourierBoldItalic => true,
            Self::System(id) | Self::Document(id) => get(id).is_some_and(|f| f.italic),
            _ => false,
        }
    }
    /// Nessuno stile sintetico: si sceglie una faccia reale nella stessa famiglia.
    pub fn with_traits(self, bold: bool, italic: bool) -> Self {
        match self {
            Self::Regular | Self::Bold | Self::Italic | Self::BoldItalic => match (bold, italic) {
                (false, false) => Self::Regular,
                (true, false) => Self::Bold,
                (false, true) => Self::Italic,
                _ => Self::BoldItalic,
            },
            Self::Times | Self::TimesBold | Self::TimesItalic | Self::TimesBoldItalic => {
                match (bold, italic) {
                    (false, false) => Self::Times,
                    (true, false) => Self::TimesBold,
                    (false, true) => Self::TimesItalic,
                    _ => Self::TimesBoldItalic,
                }
            }
            Self::Courier | Self::CourierBold | Self::CourierItalic | Self::CourierBoldItalic => {
                match (bold, italic) {
                    (false, false) => Self::Courier,
                    (true, false) => Self::CourierBold,
                    (false, true) => Self::CourierItalic,
                    _ => Self::CourierBoldItalic,
                }
            }
            Self::System(id) | Self::Document(id) => {
                let Some(current) = get(id) else { return self };
                installed()
                    .iter()
                    .filter(|f| {
                        f.family == current.family
                            && f.bold == bold
                            && f.italic == italic
                            && f.unavailable.is_none()
                    })
                    .min_by_key(|f| f.weight.abs_diff(if bold { 700 } else { 400 }))
                    .map_or(self, |f| Self::System(f.id))
            }
            Self::Original(_) => self,
        }
    }
    pub fn available_traits(self, bold: bool, italic: bool) -> bool {
        let choice = self.with_traits(bold, italic);
        choice.bold() == bold && choice.italic() == italic && !matches!(choice, Self::Original(_))
    }
}

fn font_name(face: &Face<'_>, ids: &[u16]) -> Option<String> {
    for id in ids {
        for name in face
            .names()
            .into_iter()
            .filter(|n| n.name_id == *id && n.language_id == 0x409)
        {
            if let Some(s) = name.to_string().filter(|s| !s.trim().is_empty()) {
                return Some(s);
            }
        }
        for name in face.names().into_iter().filter(|n| n.name_id == *id) {
            if let Some(s) = name.to_string().filter(|s| !s.trim().is_empty()) {
                return Some(s);
            }
        }
    }
    None
}
fn unsupported(face: &Face<'_>) -> Option<&'static str> {
    if face.raw_face().table(Tag::from_bytes(b"glyf")).is_none() {
        return Some(crate::localization::tr(
            "Questo carattere non è ancora disponibile per il testo del PDF",
        ));
    }
    if face.is_variable() {
        return Some(crate::localization::tr(
            "Questa versione del carattere non è ancora disponibile per il testo del PDF",
        ));
    }
    if let Some(os2) = face.raw_face().table(Tag::from_bytes(b"OS/2")) {
        if let Some(bytes) = os2.get(8..10) {
            let flag = u16::from_be_bytes([bytes[0], bytes[1]]);
            if flag & 0x0002 != 0 || flag & 0x0200 != 0 || flag & 0x0004 != 0 && flag & 0x0008 == 0
            {
                return Some(crate::localization::tr(
                    "Incorporazione in documenti modificabili non consentita dal font",
                ));
            }
            if flag & 0x0100 != 0 {
                return Some(crate::localization::tr(
                    "Questo font richiede una modalità di incorporazione non ancora disponibile",
                ));
            }
        }
    }
    None
}
fn discover() -> Vec<InstalledFont> {
    let mut paths = font_paths();
    paths.sort();
    paths.dedup();
    let mut fonts = Vec::new();
    let mut seen = BTreeSet::new();
    for path in paths {
        if fs::metadata(&path).map_or(true, |m| m.len() > 64 * 1024 * 1024) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        for index in 0..ttf_parser::fonts_in_collection(&bytes)
            .unwrap_or(1)
            .min(256)
        {
            let Ok(face) = Face::parse(&bytes, index) else {
                continue;
            };
            let Some(postscript) = font_name(&face, &[6]) else {
                continue;
            };
            if !seen.insert(postscript.clone()) {
                continue;
            }
            let family = font_name(&face, &[16, 1]).unwrap_or_else(|| postscript.clone());
            let style = font_name(&face, &[17, 2]).unwrap_or_else(|| "Regular".into());
            if family.starts_with('.') || postscript.starts_with('.') {
                continue;
            }
            let label = if matches!(style.as_str(), "Regular" | "Normal" | "Roman") {
                family.clone()
            } else {
                format!("{family} {style}")
            };
            fonts.push(InstalledFont {
                id: 0,
                family,
                style,
                postscript,
                label,
                bold: face.is_bold() || face.weight().to_number() >= 600,
                italic: face.is_italic() || face.is_oblique(),
                unavailable: unsupported(&face),
                collection: bytes.starts_with(b"ttcf"),
                path: path.clone(),
                index,
                weight: face.weight().to_number(),
            });
        }
    }
    fonts.sort_by(|a, b| {
        a.family
            .to_lowercase()
            .cmp(&b.family.to_lowercase())
            .then(a.weight.cmp(&b.weight))
            .then(a.italic.cmp(&b.italic))
            .then(a.style.cmp(&b.style))
    });
    for (i, font) in fonts.iter_mut().enumerate() {
        font.id = i as u32;
    }
    fonts
}

#[cfg(target_os = "macos")]
fn font_paths() -> Vec<PathBuf> {
    use std::{ffi::c_void, os::unix::ffi::OsStrExt};
    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontManagerCopyAvailableFontURLs() -> *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        fn CFURLGetFileSystemRepresentation(
            url: *const c_void,
            resolve: u8,
            buffer: *mut u8,
            max: isize,
        ) -> u8;
        fn CFRelease(value: *const c_void);
    }
    let mut out = Vec::new();
    // SAFETY: Create/Copy returns a retained CFArray of CFURLs. Every value is
    // borrowed until the array is released; the filesystem paths are copied.
    unsafe {
        let urls = CTFontManagerCopyAvailableFontURLs();
        if urls.is_null() {
            return out;
        }
        for i in 0..CFArrayGetCount(urls) {
            let url = CFArrayGetValueAtIndex(urls, i);
            let mut buffer = [0u8; 4096];
            if CFURLGetFileSystemRepresentation(url, 1, buffer.as_mut_ptr(), buffer.len() as isize)
                != 0
            {
                if let Some(end) = buffer.iter().position(|b| *b == 0) {
                    out.push(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..end])))
                }
            }
        }
        CFRelease(urls);
    }
    out
}
#[cfg(not(target_os = "macos"))]
fn font_paths() -> Vec<PathBuf> {
    let roots = if cfg!(target_os = "windows") {
        vec![std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Fonts")]
    } else {
        vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
        ]
    };
    let mut out = Vec::new();
    let mut stack = roots;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p)
            } else if p.extension().is_some_and(|e| {
                matches!(
                    e.to_string_lossy().to_ascii_lowercase().as_str(),
                    "ttf" | "otf" | "ttc"
                )
            }) {
                out.push(p)
            }
        }
    }
    out
}

/// Estrae una faccia dalla collezione usando offset e checksum sfnt indipendenti.
/// Non contiene algoritmi di conversione CFF, bitmap o font variabili.
fn standalone(bytes: &[u8], index: u32) -> Result<Vec<u8>> {
    if !bytes.starts_with(b"ttcf") {
        return Ok(bytes.to_vec());
    }
    let raw = ttf_parser::RawFace::parse(bytes, index)?;
    let tables: Vec<_> = raw
        .table_records
        .into_iter()
        .filter(|r| r.tag != Tag::from_bytes(b"DSIG"))
        .collect();
    let count = u16::try_from(tables.len())?;
    if count == 0 || count > 4095 {
        return Err("Tabella font non valida.".into());
    }
    let power = 1u16 << count.ilog2();
    let mut out = vec![0u8; 12 + tables.len() * 16];
    out[..4].copy_from_slice(&0x00010000u32.to_be_bytes());
    out[4..6].copy_from_slice(&count.to_be_bytes());
    out[6..8].copy_from_slice(&(power * 16).to_be_bytes());
    out[8..10].copy_from_slice(&(power.ilog2() as u16).to_be_bytes());
    out[10..12].copy_from_slice(&(count * 16 - power * 16).to_be_bytes());
    let mut head = None;
    for (i, table) in tables.into_iter().enumerate() {
        let data = raw.table(table.tag).ok_or("Tabella font incompleta.")?;
        let start = out.len();
        out.extend_from_slice(data);
        while !out.len().is_multiple_of(4) {
            out.push(0)
        }
        if table.tag == Tag::from_bytes(b"head") {
            if data.len() < 12 {
                return Err("Testata font non valida.".into());
            }
            out[start + 8..start + 12].fill(0);
            head = Some(start);
        }
        let checksum = sum(&out[start..]);
        let record = 12 + i * 16;
        out[record..record + 4].copy_from_slice(&table.tag.to_bytes());
        out[record + 4..record + 8].copy_from_slice(&checksum.to_be_bytes());
        out[record + 8..record + 12].copy_from_slice(&(start as u32).to_be_bytes());
        out[record + 12..record + 16].copy_from_slice(&(data.len() as u32).to_be_bytes());
    }
    let head = head.ok_or("Testata font mancante.")?;
    let adjustment = 0xB1B0AFBAu32.wrapping_sub(sum(&out));
    out[head + 8..head + 12].copy_from_slice(&adjustment.to_be_bytes());
    Ok(out)
}
fn sum(bytes: &[u8]) -> u32 {
    bytes.chunks(4).fold(0u32, |s, b| {
        let mut n = [0; 4];
        n[..b.len()].copy_from_slice(b);
        s.wrapping_add(u32::from_be_bytes(n))
    })
}

/// Nei tre intervalli Unicode a uso privato lo stesso codice può indicare
/// disegni diversi a seconda del font, anche se entrambi contengono il glifo.
pub fn has_private_symbols(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}'
        )
    })
}

pub const PRIVATE_SYMBOL_MESSAGE: &str =
    "Questo simbolo richiede il font originale. Per cambiare carattere, seleziona solo il testo accanto al simbolo.";

pub fn font_bytes(id: u32, text: &str) -> Result<Vec<u8>> {
    if has_private_symbols(text) {
        return Err(PRIVATE_SYMBOL_MESSAGE.into());
    }
    let font = get(id).ok_or("Font non disponibile.")?;
    if let Some(reason) = font.unavailable {
        return Err(reason.into());
    }
    let bytes = fs::read(&font.path)?;
    if bytes.len() > 64 * 1024 * 1024 {
        return Err("File font troppo grande.".into());
    }
    let face = Face::parse(&bytes, font.index)?;
    if let Some(reason) = unsupported(&face) {
        return Err(reason.into());
    }
    if font_name(&face, &[6]).as_deref() != Some(&font.postscript) {
        return Err("Il font installato è cambiato. Riavvia Studio PDF.".into());
    }
    if let Some(c) = text
        .chars()
        .find(|c| !c.is_control() && face.glyph_index(*c).is_none())
    {
        return Err(crate::localized!("Il font {} non contiene il carattere «{}». Scegli un altro font." => "The font {} doesn’t include “{}”. Choose another font.",
            font.label, c
        )
        .into());
    }
    standalone(&bytes, font.index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distingue_i_simboli_privati_dai_normali_caratteri_unicode() {
        for c in [
            '\u{E000}',
            '\u{F058}',
            '\u{F8FF}',
            '\u{F0000}',
            '\u{FFFFD}',
            '\u{100000}',
            '\u{10FFFD}',
        ] {
            assert!(has_private_symbols(&format!("A{c}B")));
        }
        assert!(!has_private_symbols(""));
        assert!(!has_private_symbols("È già un’altra città • ✓ € 日本語 🌈"));
        assert!(!has_private_symbols(
            "\u{D7FF}\u{F900}\u{EFFFF}\u{FFFFE}\u{FFFFF}\u{10FFFE}"
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn evita_di_sostituire_una_spunta_privata_con_un_altro_glifo() {
        let arial = installed()
            .iter()
            .find(|f| f.unavailable.is_none() && f.family == "Arial")
            .expect("Arial di macOS");
        assert_eq!(
            font_bytes(arial.id, "\u{F058}").unwrap_err().to_string(),
            PRIVATE_SYMBOL_MESSAGE
        );
        assert!(font_bytes(arial.id, "Città di Forlì").is_ok());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn incorporazione_rifiuta_font_restritti_e_solo_stampa() {
        let font = installed()
            .iter()
            .find(|f| f.unavailable.is_none() && f.family == "Arial")
            .expect("Arial di macOS");
        let bytes = fs::read(&font.path).unwrap();
        let face = Face::parse(&bytes, font.index).unwrap();
        let table = face
            .raw_face()
            .table_records
            .into_iter()
            .find(|t| t.tag == Tag::from_bytes(b"OS/2"))
            .unwrap();
        let offset = table.offset as usize + 8;
        for (flag, rejected) in [
            (0u16, false),
            (2, true),
            (4, true),
            (8, false),
            (0x100, true),
            (0x200, true),
        ] {
            let mut changed = bytes.clone();
            changed[offset..offset + 2].copy_from_slice(&flag.to_be_bytes());
            let changed = Face::parse(&changed, font.index).unwrap();
            assert_eq!(
                unsupported(&changed).is_some(),
                rejected,
                "fsType {flag:#x}"
            );
        }
    }
}
