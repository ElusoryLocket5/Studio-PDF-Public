//! Recover a displaced startxref, never infer missing objects or discard a revision.
//! Only the structural reader sees the temporary pointer. The original snapshot
//! stays intact for display, signatures, comparison, and Undo.
use lopdf::{xref::XrefEntry, Document};

pub(crate) fn load(bytes: &[u8]) -> crate::Result<Document> {
    crate::pdf_depth::load(bytes, parse)
}

pub(crate) fn exact(bytes: &[u8]) -> crate::Result<Document> {
    crate::pdf_depth::load(bytes, |b| Ok(Document::load_mem(b)?))
}

pub(crate) fn parse(bytes: &[u8]) -> crate::Result<Document> {
    match Document::load_mem(bytes) {
        Ok(doc) => Ok(doc),
        Err(lopdf::Error::Parse(_) | lopdf::Error::Xref(_)) => recover(bytes).ok_or_else(|| {
            "L’indice del PDF è danneggiato o ambiguo. Nessuna modifica applicata.".into()
        }),
        Err(error) => Err(error.into()),
    }
}

fn single(data: &[u8], token: &[u8]) -> Option<usize> {
    let mut positions = data
        .windows(token.len())
        .enumerate()
        .filter(|(_, s)| *s == token);
    let at = positions.next()?.0;
    positions.next().is_none().then_some(at)
}

fn recover(bytes: &[u8]) -> Option<Document> {
    let header = bytes
        .get(..bytes.len().min(1024))?
        .windows(5)
        .position(|s| s == b"%PDF-")?;
    let data = &bytes[header..];
    let marker = single(data, b"startxref")?;
    let end = single(data, b"%%EOF")?;
    let value = data.get(marker + 9..end)?.trim_ascii();
    if value.is_empty()
        || value.len() > 10
        || !value.iter().all(u8::is_ascii_digit)
        || data.len() - end > 512
        || data.windows(10).any(|s| s == b"/ByteRange")
    {
        return None;
    }
    let old: usize = std::str::from_utf8(value).ok()?.parse().ok()?;
    // Only a conventional cross-reference table with one contiguous section.
    let index = single(data, b"\nxref")? + 1;
    if index >= marker {
        return None;
    }
    if index.abs_diff(old) > 1024 || index == old {
        return None;
    }
    let trailer = single(&data[index..marker], b"trailer")? + index;
    let tail = &data[trailer..marker];
    if [b"/Encrypt".as_slice(), b"/Prev", b"/XRefStm"]
        .iter()
        .any(|k| tail.windows(k.len()).any(|s| s == *k))
    {
        return None;
    }
    let mut items = std::str::from_utf8(&data[index..trailer])
        .ok()?
        .split_ascii_whitespace();
    if items.next()? != "xref" || items.next()? != "0" {
        return None;
    }
    let size = items.next()?.parse::<u32>().ok()?;
    if size < 2 || size as usize > (trailer - index) / 16 {
        return None;
    }
    let mut live = 0;
    for id in 0..size {
        let offset = items.next()?.parse::<usize>().ok()?;
        let generation = items.next()?.parse::<u16>().ok()?;
        match items.next()? {
            "f" => continue,
            "n" if id > 0 && offset < index => {
                let name = format!("{id} {generation} obj");
                let rest = data.get(offset..index)?.strip_prefix(name.as_bytes())?;
                if !rest.first()?.is_ascii_whitespace() {
                    return None;
                }
                live += 1;
            }
            _ => return None,
        }
    }
    if items.next().is_some() || live == 0 {
        return None;
    }
    let mut candidate = data[..marker].to_vec();
    candidate.extend_from_slice(format!("startxref\n{index}\n").as_bytes());
    candidate.extend_from_slice(&data[end..]);
    let doc = Document::load_mem(&candidate).ok()?;
    if doc.is_encrypted()
        || doc.trailer.get(b"Size").ok()?.as_i64().ok()? != i64::from(size)
        || doc.objects.len() != live
        || doc
            .reference_table
            .entries
            .iter()
            .any(|(&id, entry)| match entry {
                XrefEntry::Normal { generation, .. } => {
                    !doc.objects.contains_key(&(id, *generation))
                }
                XrefEntry::Compressed { .. } => true,
                _ => false,
            })
    {
        return None;
    }
    let root = doc.catalog().ok()?;
    let pages = doc
        .dereference(root.get(b"Pages").ok()?)
        .ok()?
        .1
        .as_dict()
        .ok()?;
    let count = pages.get(b"Count").ok()?.as_i64().ok()?;
    if count <= 0 || doc.page_iter().count() as i64 != count {
        return None;
    }
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Vec<u8> {
        use lopdf::dictionary;
        let mut d = Document::with_version("1.5");
        let parent = d.new_object_id();
        let page=d.add_object(dictionary!{"Type"=>"Page","Parent"=>parent,"MediaBox"=>vec![0.into(),0.into(),600.into(),850.into()]});
        d.objects.insert(
            parent,
            dictionary! {"Type"=>"Pages","Count"=>1,"Kids"=>vec![page.into()]}.into(),
        );
        let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>parent});
        d.trailer.set("Root", root);
        let mut out = vec![];
        d.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
        d.save_to(&mut out).unwrap();
        let at = single(&out, b"startxref").unwrap();
        let offset = single(&out, b"\nxref").unwrap() + 1;
        out.truncate(at);
        out.extend_from_slice(format!("startxref\n{}\n%%EOF\n% comment\n", offset + 9).as_bytes());
        [b"% prefix\n".as_slice(), &out].concat()
    }
    #[test]
    fn displaced_pointer_requires_a_complete_single_revision() {
        let bytes = fixture();
        assert!(Document::load_mem(&bytes).is_err());
        assert_eq!(load(&bytes).unwrap().get_pages().len(), 1);
        for extra in [
            b"\nstartxref\n11\n%%EOF".as_slice(),
            b"\n/ByteRange",
            b"\nxref\n",
        ] {
            assert!(load(&[&bytes[..], extra].concat()).is_err());
        }
        let mut missing = bytes;
        let pos = single(&missing, b"1 0 obj").unwrap();
        missing[pos] = b'9';
        assert!(load(&missing).is_err());
    }
}
