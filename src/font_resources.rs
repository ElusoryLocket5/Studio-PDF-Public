//! PDFium keys regenerated font resources by their base name, removing subset
//! prefixes. Distinct embedded subsets with that name must remain distinct.
//! Temporary per-document aliases exist only in the working PDFium document;
//! every saved snapshot restores the exact original names before validation.
use crate::Result;
use lopdf::{Dictionary, Document, Object};

const ORIGINAL: &[u8] = b"StudioPDFOriginalBaseFont";
const SUFFIX: &[u8] = b"-StudioPDF-";

fn walk(object: &mut Object, visit: &mut impl FnMut(&mut Dictionary) -> Result<()>) -> Result<()> {
    let dict = match object {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&mut s.dict),
        Object::Array(a) => {
            for value in a {
                walk(value, visit)?;
            }
            None
        }
        _ => None,
    };
    if let Some(dict) = dict {
        visit(dict)?;
        for (_, value) in dict.iter_mut() {
            walk(value, visit)?;
        }
    }
    Ok(())
}

fn embedded(doc: &Document, dict: &Dictionary, depth: u8) -> bool {
    if depth >= 16 {
        return false;
    }
    if let Ok(descendants) = dict.get(b"DescendantFonts").and_then(Object::as_array) {
        return descendants.iter().any(|o| {
            doc.dereference(o)
                .ok()
                .and_then(|(_, o)| o.as_dict().ok())
                .is_some_and(|d| embedded(doc, d, depth + 1))
        });
    }
    dict.get(b"FontDescriptor")
        .ok()
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_dict().ok())
        .is_some_and(|d| {
            [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"]
                .into_iter()
                .any(|key| {
                    d.get(key)
                        .ok()
                        .and_then(|o| doc.dereference(o).ok())
                        .is_some_and(|(_, o)| o.as_stream().is_ok())
                })
        })
}

fn font(dict: &Dictionary) -> bool {
    dict.get(b"Type")
        .and_then(Object::as_name)
        .is_ok_and(|v| v == b"Font")
        && dict
            .get(b"Subtype")
            .and_then(Object::as_name)
            .is_ok_and(|v| matches!(v, b"TrueType" | b"Type1" | b"Type0"))
}

// A structural edit must reject private font aliases in an input file
// even when the edit does not need a temporary PDFium font table.
fn check_dict(dict: &Dictionary) -> Result<()> {
    if dict.has(ORIGINAL) {
        return Err("Risorsa font temporanea inattesa. Nessuna modifica applicata.".into());
    }
    Ok(())
}

// Incremental photo edits never call the font alias writer. Check the
// unchanged prefix once, then every dictionary read back from each suffix.
pub(crate) fn clean_for_append(doc: &mut Document) -> Result<()> {
    for object in doc.objects.values_mut() {
        walk(object, &mut |dict| {
            check_dict(dict)?;
            if dict
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .is_ok_and(|name| name.windows(SUFFIX.len()).any(|part| part == SUFFIX))
            {
                return Err("Identità del font temporaneo non verificabile.".into());
            }
            Ok(())
        })?;
    }
    Ok(())
}

pub(crate) fn check_original(doc: &mut Document) -> Result<()> {
    if doc.is_encrypted() {
        return Err("Decifra prima la copia di lavoro dei font protetti.".into());
    }
    for object in doc.objects.values_mut() {
        walk(object, &mut |dict| check_dict(dict))?;
    }
    Ok(())
}

pub(crate) fn prepare(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut doc = crate::pdf_index::load(bytes)?;
    if doc.is_encrypted() {
        return Err("Decifra prima la copia di lavoro dei font protetti.".into());
    }
    // Keep an immutable view for resolving FontDescriptor/DescendantFonts.
    // Only dictionary references and stream *types* are consulted here.
    // Avoid a second copy of all photographs and font programs.
    let original = crate::pdf_depth::append::inspection(bytes).unwrap_or_else(|| doc.clone());
    let digest = crate::pdf_depth::snapshot_digest(bytes)?;
    let tag = digest[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut count = 0usize;
    for object in doc.objects.values_mut() {
        walk(object, &mut |dict| {
            check_dict(dict)?;
            if !font(dict) || !embedded(&original, dict, 0) {
                return Ok(());
            }
            let Ok(name) = dict.get(b"BaseFont").and_then(Object::as_name) else {
                return Ok(());
            };
            let name = name.to_vec();
            let mut alias = name.clone();
            alias.extend(SUFFIX);
            alias.extend(format!("{tag}-{count}").bytes());
            count += 1;
            dict.set(ORIGINAL, Object::Name(name));
            dict.set("BaseFont", Object::Name(alias));
            Ok(())
        })?;
    }
    if count == 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(Some(out))
}

pub(crate) fn restore(bytes: Vec<u8>) -> Result<Vec<u8>> {
    Ok(restored(&bytes)?.unwrap_or(bytes))
}

pub(crate) fn restored(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut doc = crate::pdf_index::exact(bytes)?;
    let mut names = std::collections::BTreeMap::new();
    let mut temporary = false;
    for object in doc.objects.values_mut() {
        walk(object, &mut |dict| {
            temporary |= dict
                .get(b"BaseFont")
                .and_then(Object::as_name)
                .is_ok_and(|name| name.windows(SUFFIX.len()).any(|part| part == SUFFIX));
            if let Ok(original) = dict.get(ORIGINAL) {
                let name = original.as_name()?.to_vec();
                let alias = dict.get(b"BaseFont")?.as_name()?;
                if !alias.starts_with(&name) || !alias[name.len()..].starts_with(SUFFIX) {
                    return Err(
                        "Identità del font non verificabile. Nessuna modifica applicata.".into(),
                    );
                }
                names.insert(alias.to_vec(), name);
            }
            Ok(())
        })?;
    }
    if names.is_empty() {
        if temporary {
            return Err("Identità del font temporaneo non verificabile.".into());
        }
        crate::pdf_depth::cache_photos(bytes, &doc, None);
        return Ok(None);
    }
    for object in doc.objects.values_mut() {
        walk(object, &mut |dict| {
            if let Ok(alias) = dict.get(b"BaseFont").and_then(Object::as_name) {
                if let Some(name) = names.get(alias) {
                    dict.set("BaseFont", Object::Name(name.clone()));
                } else if alias.windows(SUFFIX.len()).any(|part| part == SUFFIX) {
                    return Err("Identità del font temporaneo non verificabile.".into());
                }
            }
            dict.remove(ORIGINAL);
            Ok(())
        })?;
    }
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    Ok(Some(out))
}
