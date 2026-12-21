//! Some incremental PDF writers end an XRef stream at Z_SYNC_FLUSH instead
//! of Z_FINISH. Accept only a complete, bounded table. Never repair offsets,
//! ignore checksum errors, or feed rewritten document bytes to the editor.
use super::MAX_OBJECTS;
use lopdf::{xref::XrefEntry, Document, Object, Reader};
use std::io::Read;

fn integer(o: &Object) -> Option<usize> {
    usize::try_from(o.as_i64().ok()?).ok()
}

fn rows(header: &[u8], encoded: usize, data: &[u8]) -> Option<()> {
    // Only the already depth-checked dictionary is exposed to the parser.
    // No PDF object outside this slice is reachable by indirect reference.
    if header.len() > 64 * 1024
        || !header.trim_ascii().starts_with(b"<<")
        || !header.trim_ascii().ends_with(b">>")
    {
        return None;
    }
    let one = [b"1 0 obj\n".as_slice(), header, b"\nendobj"].concat();
    let mut document = Document::new();
    document.reference_table.insert(
        1,
        XrefEntry::Normal {
            offset: 0,
            generation: 0,
        },
    );
    let reader = Reader {
        buffer: &one,
        document,
        encryption_state: None,
        raw_objects: Default::default(),
    };
    let obj = reader.get_object((1, 0), &mut Default::default()).ok()?;
    let dict = obj.as_dict().ok()?;
    if dict.get_type().ok()? != b"XRef"
        || integer(dict.get(b"Length").ok()?)? != encoded
        || dict.has(b"DecodeParms")
    {
        return None;
    }
    let filter = match dict.get(b"Filter").ok()? {
        Object::Array(a) if a.len() == 1 => &a[0],
        f => f,
    };
    if !matches!(filter.as_name().ok()?, b"FlateDecode" | b"Fl") {
        return None;
    }
    let size = integer(dict.get(b"Size").ok()?)?;
    if size == 0 || size > MAX_OBJECTS {
        return None;
    }
    let [t, a, b] = dict.get(b"W").ok()?.as_array().ok()?.as_slice() else {
        return None;
    };
    let widths = [integer(t)?, integer(a)?, integer(b)?];
    if widths.iter().any(|&v| v > 8) || widths[1] == 0 {
        return None;
    }
    let width: usize = widths.iter().sum();
    let count = if let Ok(index) = dict.get(b"Index") {
        let parts = index.as_array().ok()?;
        let (ranges, remainder) = parts.as_chunks::<2>();
        if ranges.is_empty() || !remainder.is_empty() {
            return None;
        }
        let (mut stop, mut total) = (0, 0usize);
        for pair in ranges {
            let first = integer(&pair[0])?;
            let n = integer(&pair[1])?;
            if first < stop || n == 0 {
                return None;
            }
            stop = first.checked_add(n)?;
            if stop > size {
                return None;
            }
            total = total.checked_add(n)?;
        }
        total
    } else {
        size
    };
    if count.checked_mul(width)? != data.len() {
        return None;
    }
    if widths[0] > 0
        && data.chunks_exact(width).any(|row| {
            let kind = &row[..widths[0]];
            kind[..kind.len() - 1].iter().any(|&v| v != 0) || kind[kind.len() - 1] > 2
        })
    {
        return None;
    }
    Some(())
}

pub(super) fn complete(header: &[u8], input: &[u8], data: &[u8]) -> bool {
    if input.len() < 7
        || input[1] & 0x20 != 0
        || !input.ends_with(&[0, 0, 255, 255])
        || rows(header, input.len(), data).is_none()
    {
        return false;
    }
    // Prove the decoder stopped at a block boundary. The last, empty
    // stored block must finish the raw stream without adding a single byte.
    let last = [1u8, 0, 0, 255, 255];
    let mut decoder = flate2::read::DeflateDecoder::new(input[2..].chain(&last[..]));
    let mut bounded = (&mut decoder).take(data.len() as u64 + 1);
    matches!(std::io::copy(&mut bounded,&mut std::io::sink()),Ok(n) if n==data.len() as u64)
        && decoder.total_in() == (input.len() - 2 + last.len()) as u64
}

#[cfg(test)]
mod tests {
    use super::super::{before_pdfium, Budget};
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;

    fn flushed(bytes: &[u8]) -> Vec<u8> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(bytes).unwrap();
        z.flush().unwrap();
        z.get_ref().clone()
    }

    #[test]
    fn flushed_index_preserves_all_direct_entries() -> crate::Result<()> {
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut rows = vec![0, 0, 0, 0, 0, 255, 255];
        for (i, obj) in [
            "<</Type/Catalog/Pages 2 0 R>>",
            "<</Type/Pages/Count 1/Kids[3 0 R]>>",
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 500]>>",
            "",
        ]
        .iter()
        .enumerate()
        {
            rows.push(1);
            rows.extend_from_slice(&(pdf.len() as u32).to_be_bytes());
            rows.extend_from_slice(&[0, 0]);
            if !obj.is_empty() {
                writeln!(pdf, "{} 0 obj\n{obj}\nendobj", i + 1)?;
            }
        }
        let last = pdf.len();
        let encoded = flushed(&rows);
        writeln!(pdf,"4 0 obj\n<</Type/XRef/Size 5/Root 1 0 R/W[1 4 2]/Index[0 2 2 3]/Filter/FlateDecode/Length {}>>\nstream", encoded.len())?;
        pdf.extend(&encoded);
        writeln!(pdf, "\nendstream\nendobj\nstartxref\n{last}\n%%EOF")?;
        before_pdfium(&pdf)?;
        let parsed = crate::pdf_index::load(&pdf)?;
        assert_eq!(parsed.get_pages().get(&1), Some(&(3, 0)));
        Ok(())
    }

    #[test]
    fn flushed_stream_requires_exact_table_and_normal_budget() {
        let data = [1, 0, 10, 0, 1, 1, 5, 0];
        let encoded = flushed(&data);
        let header = format!(
            "<</Type/XRef/Size 10/W[1 2 1]/Index[1 1 5 1]/Filter/FlateDecode/Length {}>>",
            encoded.len()
        );
        let check = |bytes: &[u8], h: &str, n: usize| {
            let mut budget = Budget::new();
            budget.remaining = n;
            let out = budget.decode_stream(bytes, true, Some(h.as_bytes()));
            (out, budget.remaining)
        };
        let (actual, left) = check(&encoded, &header, 8);
        assert_eq!(actual.unwrap(), data);
        assert_eq!(left, 0);
        assert!(Budget::new().decoded(&encoded, true).is_err());
        assert!(check(&encoded, &header, 7).0.is_err());
        for wrong in [
            header.replace("XRef", "ObjStm"),
            header.replace("5 1]", "5 2]"),
            header.replace("5 1]", "1 1]"),
            header.replace("5 1]", "10 1]"),
            header.replace("1 2 1", "1 3 1"),
            header.replace("Length ", "Length 2 /Other "),
        ] {
            assert!(check(&encoded, &wrong, 32).0.is_err(), "{wrong}");
        }
        let short = &encoded[..encoded.len() - 1];
        assert!(check(
            short,
            &header.replace(
                &format!("Length {}", encoded.len()),
                &format!("Length {}", short.len())
            ),
            32
        )
        .0
        .is_err());
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(&data).unwrap();
        let mut corrupt = z.finish().unwrap();
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(check(&corrupt, &header, 32).0.is_err());
    }
}
