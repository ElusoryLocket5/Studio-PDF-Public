//! Conserva le istruzioni grafiche originali. PDFium serializza solo il testo
//! aggiunto in fondo alla pagina, senza rigenerare maschere, colori o immagini.
use super::*;
use lopdf::{Dictionary, Document, Stream};

const UNSAFE: &str = "La modifica coinvolgerebbe altri elementi. Il PDF è invariato. Prova a modificare una sola riga.";

pub(super) fn kinds(p: &PdfPage<'_>) -> Vec<u8> {
    p.objects().iter().map(|o| graphics::kind(&o)).collect()
}

pub(super) fn content(pdf: &Document, id: lopdf::ObjectId) -> Result<Vec<u8>> {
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

// PDFium accorpa gli spazi U+0020 contigui durante l’estrazione, anche
// quando il PDF li contiene e li disegna tutti. Recuperiamo solo le ripetizioni
// effettivamente scritte nei Tj/TJ, mai gli spazi stimati dalla larghezza.
#[derive(Default)]
pub(super) struct Spacing(std::cell::OnceCell<std::collections::HashMap<usize, String>>);

impl Spacing {
    // Nell’anteprima evita una seconda lettura dell’intero documento in
    // assenza di spazi sospetti. La geometria serve solo per decidere se
    // controllare lo stream. Non viene usata per ricostruire il testo.
    pub(super) fn possible(chars: &PdfPageTextChars<'_>) -> bool {
        chars.iter().enumerate().any(|(i, ch)| {
            if ch.unicode_char() != Some(' ') || ch.is_generated().unwrap_or(false) {
                return false;
            }
            let Ok(next) = chars.get(i + 1) else {
                return true;
            };
            if next.is_generated().unwrap_or(true) {
                return true;
            }
            let (Ok(r), Ok(x)) = (ch.loose_bounds(), next.origin_x()) else {
                return true;
            };
            (r.right().value - x.value).abs() > 0.1
        })
    }

    pub(super) fn restore(
        &self,
        bytes: &[u8],
        page: i32,
        p: &PdfPage<'_>,
        index: usize,
        observed: String,
    ) -> String {
        self.restore_from(
            &crate::pdf_index::Inspection::new(bytes),
            page,
            p,
            index,
            observed,
        )
    }

    pub(super) fn restore_from(
        &self,
        source: &crate::pdf_index::Inspection<'_>,
        page: i32,
        p: &PdfPage<'_>,
        index: usize,
        observed: String,
    ) -> String {
        if !observed.contains(' ') {
            return observed;
        }
        let rows = self.0.get_or_init(|| {
            source
                .with_document(Some(page), |doc| Self::read(doc, page, p))
                .unwrap_or_default()
        });
        if let Some(raw) = rows.get(&index) {
            let mut last_space = false;
            let collapsed = raw.chars().filter(move |&c| {
                let repeated = last_space && c == ' ';
                last_space = c == ' ';
                !repeated
            });
            // Unica eccezione oltre agli spazi ripetuti: PDFium può
            // aggiungere un separatore di colonna assente nel Tj originale.
            // Non eliminare mai spazi reali inseriti dall’utente.
            if collapsed.clone().eq(observed.chars())
                || (!raw.ends_with(' ')
                    && observed
                        .strip_suffix(' ')
                        .is_some_and(|s| collapsed.eq(s.chars())))
            {
                return raw.clone();
            }
        }
        observed
    }

    fn read(
        doc: &Document,
        page: i32,
        p: &PdfPage<'_>,
    ) -> Result<std::collections::HashMap<usize, String>> {
        let id = structure::page_id(doc, page)?;
        let fonts = doc.get_page_fonts(id)?;
        let mut encodings = std::collections::HashMap::new();
        let mut positions = kinds(p).into_iter().enumerate().filter(|(_, k)| *k == b't');
        let mut font = None;
        let mut stack = Vec::new();
        let mut rows = std::collections::HashMap::new();
        let stream = crate::pdf_depth::spacing_content(&content(doc, id)?)?;
        for op in &stream.operations {
            match op.operator.as_str() {
                "q" => stack.push(font),
                "Q" => font = stack.pop().ok_or(UNSAFE)?,
                "Tf" => font = op.operands.first().and_then(|v| v.as_name().ok()),
                "Tj" | "TJ" | "'" | "\"" => {
                    let mut data = Vec::new();
                    let arg = op.operands.last().ok_or(UNSAFE)?;
                    if op.operator == "TJ" {
                        for value in arg.as_array()? {
                            if let Ok(part) = value.as_str() {
                                data.extend_from_slice(part);
                            }
                        }
                    } else {
                        data.extend_from_slice(arg.as_str()?);
                    }
                    if data.is_empty() {
                        continue;
                    }
                    let (i, _) = positions.next().ok_or(UNSAFE)?;
                    let Some(name) = font else { continue };
                    let Some(f) = fonts.get(name) else { continue };
                    let cid = f
                        .get(b"Subtype")
                        .and_then(lopdf::Object::as_name)
                        .is_ok_and(|s| s == b"Type0");
                    if data.len() > 65_536 {
                        continue;
                    }
                    let Some(enc) = encodings
                        .entry(name)
                        .or_insert_with(|| f.get_font_encoding(doc).ok())
                    else {
                        continue;
                    };
                    if let Ok(raw) = Document::decode_text(enc, &data) {
                        // Alcuni font CID assegnano lo stesso glifo a spazio
                        // e spazio non separabile. PDFium decide quale legge.
                        let raw = if cid { raw.replace('\u{a0}', " ") } else { raw };
                        if raw.chars().count() * if cid { 2 } else { 1 } == data.len() {
                            rows.insert(i, raw);
                        }
                    }
                }
                _ => {}
            }
        }
        if positions.next().is_some() {
            return Err(UNSAFE.into());
        }
        Ok(rows)
    }
}

// Il motore genera i codici dei glifi per il font esistente su una
// copia usa e getta. Della copia utilizziamo solo gli operandi di testo.
pub(super) fn encoded_text(bytes: &[u8], page: i32, kinds: &[u8], index: usize) -> Result<Vec<u8>> {
    use lopdf::content::Content;
    let doc = crate::pdf_index::load(bytes)?;
    let id = structure::page_id(&doc, page)?;
    let mut ops = crate::pdf_depth::content(&content(&doc, id)?)?.operations;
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
        let mut pdf = crate::pdf_index::load(appended.map_or(before, |s| s.as_ref()))?;
        let id = structure::page_id(&pdf, page)?;
        // Mantieni separati tutti i flussi originali, comprese numerazione
        // e filigrana. Il testo nuovo è generato da PDFium in coda, fuori
        // dagli indici di oggetto da sostituire.
        let added = if appended.is_some() {
            let src = crate::pdf_index::load(before)?;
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
            let normal = graphic_stream::patch(data, kinds, old, None, &[]);
            // Due Tj consecutivi possono dipendere dalla stessa origine.
            // Se cambia il font, fissa il frammento successivo alla posizione
            // originale prima di sostituire i glifi selezionati.
            if normal.is_err() && old.len() == 1 && kinds.get(old[0]) == Some(&b't') {
                let source = self.open(before)?;
                let p = source.pages().get(page)?;
                if let Some(next) = following(&p, old[0])? {
                    return graphic_stream::restyle(
                        data,
                        kinds,
                        old[0],
                        [1., 0., 0., 1., 0., 0.],
                        None,
                        Some(b""),
                        Some(next),
                    );
                }
            }
            normal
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
        let mut pdf = crate::pdf_index::load(bytes)?;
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
            return Err(Incident::TextBackdrop.classify(UNSAFE));
        }
        Ok(())
    }
}
