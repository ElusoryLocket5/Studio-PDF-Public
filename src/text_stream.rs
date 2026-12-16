//! Conserva le istruzioni grafiche originali. PDFium serializza solo il testo
//! aggiunto in fondo alla pagina, senza rigenerare maschere, colori o immagini.
use super::*;
use lopdf::{Dictionary, Document, Stream};

const UNSAFE: &str = "La modifica coinvolgerebbe altri elementi. Il PDF è invariato. Prova a modificare una sola riga.";

pub(super) fn kinds(p: &PdfPage<'_>) -> Vec<u8> {
    p.objects().iter().map(|o| graphics::kind(&o)).collect()
}

fn content(pdf: &Document, id: lopdf::ObjectId) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    for stream in overlays::streams(pdf, id)? {
        let data = image_move::content(pdf.dereference(&stream)?.1.as_stream()?)?;
        if buffer.len().saturating_add(data.len()) > 64 * 1024 * 1024 {
            return Err(UNSAFE.into());
        }
        buffer.extend(data);
        buffer.push(b'\n');
    }
    Ok(buffer)
}

// Il motore genera i codici dei glifi per il font esistente su una
// copia usa e getta. Della copia utilizziamo solo gli operandi di testo.
pub(super) fn encoded_text(bytes: &[u8], page: i32, kinds: &[u8], index: usize) -> Result<Vec<u8>> {
    use lopdf::content::Content;
    let doc = Document::load_mem(bytes)?;
    let id = structure::page_id(&doc, page)?;
    let mut ops = Content::decode(&content(&doc, id)?)?.operations;
    ops.retain(|op| matches!(op.operator.as_str(), "Tj" | "TJ" | "'" | "\""));
    if ops.len() != kinds.iter().filter(|&&k| k == b't').count() {
        return Err(UNSAFE.into());
    }
    let pos = kinds[..index].iter().filter(|&&k| k == b't').count();
    let op = ops.get(pos).ok_or(UNSAFE)?;
    if !matches!(op.operator.as_str(), "Tj" | "TJ") || op.operands.len() != 1 {
        return Err(UNSAFE.into());
    }
    Ok(Content {
        operations: vec![op.clone()],
    }
    .encode()?)
}

pub(super) fn following(p: &PdfPage<'_>, index: usize) -> Result<Option<([f32; 6], f32)>> {
    // Un altro frammento di testo può iniziare esattamente dove termina
    // quello selezionato. Il motore conosce l'avanzamento reale dei glifi
    // anche per i sottoinsiemi di font con spaziature personalizzate.
    Ok(if index + 1 < p.objects().len() {
        let object = p.objects().get(index + 1)?;
        if let Some(text) = object.as_text_object() {
            let m = text.matrix()?;
            Some((
                [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()],
                text.unscaled_font_size().value,
            ))
        } else {
            None
        }
    } else {
        None
    })
}

impl Engine {
    // Anche se due pagine condividono Contents non si scrive mai sul vecchio stream.
    pub(super) fn patch_text(
        &self,
        before: &[u8],
        page: i32,
        kinds: &[u8],
        old: &[usize],
        appended: Option<&Snapshot>,
    ) -> Result<Snapshot> {
        let mut pdf = Document::load_mem(appended.map_or(before, |s| s.as_ref()))?;
        let id = structure::page_id(&pdf, page)?;
        // Mantieni separati tutti i flussi originali, comprese numerazione
        // e filigrana. Il testo nuovo è generato da PDFium in coda, fuori
        // dagli indici di oggetto da sostituire.
        let added = if appended.is_some() {
            let src = Document::load_mem(before)?;
            let original_id = structure::page_id(&src, page)?;
            let n = overlays::streams(&src, original_id)?.len();
            let mut entries = overlays::streams(&pdf, id)?;
            if n == 0 || entries.len() <= n {
                return Err(UNSAFE.into());
            }
            let extra = entries.split_off(n);
            pdf.get_dictionary_mut(id)?.set("Contents", entries);
            if content(&pdf, id)? != content(&src, original_id)? {
                return Err(UNSAFE.into());
            }
            extra
        } else {
            Vec::new()
        };
        graphics::edit_streams(&mut pdf, id, |data| {
            graphic_stream::patch(data, kinds, old, None, &[])
        })?;
        if !added.is_empty() {
            // Isola i nuovi glifi da matrici, ritagli e colori preesistenti.
            let mut entries = overlays::streams(&pdf, id)?;
            let open = pdf.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
            let close = pdf.add_object(Stream::new(Dictionary::new(), b"\nQ\n".to_vec()));
            entries.insert(0, open.into());
            entries.push(close.into());
            entries.extend(added);
            pdf.get_dictionary_mut(id)?.set("Contents", entries);
        }
        let pages = self.page_count(before)?;
        self.write_structured(pdf, pages)
    }

    pub(super) fn restyle_text(
        &self,
        bytes: &[u8],
        page: i32,
        index: usize,
        matrix: [f32; 6],
        rgb: Option<[u8; 3]>,
        encoded: Option<&[u8]>,
    ) -> Result<Snapshot> {
        let source = self.open(bytes)?;
        let p = source.pages().get(page)?;
        let mut pdf = Document::load_mem(bytes)?;
        let id = structure::page_id(&pdf, page)?;
        let next = following(&p, index)?;
        graphics::edit_streams(&mut pdf, id, |data| {
            graphic_stream::restyle(data, &kinds(&p), index, matrix, rgb, encoded, next)
        })?;
        self.write_structured(pdf, source.pages().len())
    }

    // Confronta le pagine rilette dai byte che verranno salvati, nascondendo
    // solo i glifi modificati. Anche la grafica sotto le lettere deve coincidere.
    pub(super) fn verify_text_edit(
        &self,
        before: &[u8],
        after: &[u8],
        page: i32,
        removed: &[usize],
        added: std::ops::Range<usize>,
    ) -> Result<()> {
        type Background = (usize, ([usize; 2], Vec<u8>));
        fn background(
            engine: &Engine,
            data: &[u8],
            page: i32,
            indices: impl Iterator<Item = usize>,
        ) -> Result<Background> {
            let doc = engine.open(data)?;
            let mut p = doc.pages().get(page)?;
            p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            let mut count = p.objects().len();
            for index in indices {
                let mut obj = p.objects().get(index)?;
                let text = obj.as_text_object().ok_or(UNSAFE)?;
                if !text.is_visible() || !obj.is_active()? {
                    return Err(UNSAFE.into());
                }
                obj.set_inactive()?;
                count = count.checked_sub(1).ok_or(UNSAFE)?;
            }
            Ok((count, Engine::display_bitmap(&p)?))
        }
        if background(self, before, page, removed.iter().copied())?
            != background(self, after, page, added)?
        {
            return Err(UNSAFE.into());
        }
        Ok(())
    }
}
