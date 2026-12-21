//! Campi firma non compilati. Il nome è l’etichetta del riquadro, mai una firma.
use super::*;

pub(super) fn independent_blank(f: &Dictionary) -> bool {
    f.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget")
        && f.get(b"FT").and_then(Object::as_name).ok() == Some(b"Sig")
        && matches!(f.get(b"V").ok(), None | Some(Object::Null))
        && !f.has(b"DV")
        && !f.has(b"Parent")
        && !f.has(b"Kids")
        && !f.has(b"Lock")
        && !f.has(b"SV")
        && !f.has(b"AA")
        && !f.has(b"A")
        && !f.has(b"ByteRange")
        && (!f.has(b"Ff")
            || f.get(b"Ff")
                .and_then(Object::as_i64)
                .is_ok_and(|flags| flags & 1 == 0))
        && (!f.has(b"F")
            || f.get(b"F")
                .and_then(Object::as_i64)
                .is_ok_and(|flags| flags & (1 | 2 | 32 | 64 | 128 | 512) == 0))
}

// Se PDFium vede firme, ogni voce deve corrispondere a un widget vuoto
// indipendente. Strutture ambigue, firme presenti o danneggiate restano protette.
fn blank_ids(doc: &Document) -> Result<Vec<ObjectId>> {
    let root = doc.catalog()?;
    let form = doc.dereference(root.get(b"AcroForm")?)?.1.as_dict()?;
    if root.has(b"Perms")
        || form.has(b"XFA")
        || (form.has(b"SigFlags") && form.get(b"SigFlags")?.as_i64()? & !1 != 0)
    {
        return Err("Documento firmato o protetto.".into());
    }
    let mut ids = Vec::new();
    for field in read_list(doc, form, b"Fields")? {
        let f = doc.dereference(&field)?.1.as_dict()?;
        if f.get(b"FT").and_then(Object::as_name).ok() == Some(b"Sig") {
            if !independent_blank(f) {
                return Err("Campo firma protetto o già firmato.".into());
            }
            ids.push(field.as_reference()?);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub(crate) fn only_blank_signatures(bytes: &[u8], count: usize) -> Result<bool> {
    let doc = crypto::unsigned_document(bytes)?;
    Ok(count > 0 && blank_ids(&doc)?.len() == count)
}

impl Engine {
    pub fn edit_signature_field(
        &self,
        bytes: &[u8],
        page: i32,
        id: ObjectId,
        change: SignatureFieldEdit<'_>,
    ) -> Result<Snapshot> {
        let original = self.structural_source(bytes)?;
        let mut d = crypto::unsigned_document(bytes)?;
        let ids = blank_ids(&d)?;
        let p = page_id(&d, page)?;
        let field = fields(&d, page)?
            .into_iter()
            .find(|f| f.id == id && f.empty_signature && ids.contains(&id))
            .ok_or("Seleziona un campo firma vuoto.")?;
        let mut form = d
            .dereference(d.catalog()?.get(b"AcroForm")?)?
            .1
            .as_dict()?
            .clone();
        let mut roots = read_list(&d, &form, b"Fields")?;
        let target = |a: &Object| a.as_reference().ok() == Some(id);
        if roots.iter().filter(|v| target(v)).count() != 1
            || d.get_dictionary(id)?
                .get(b"P")
                .is_ok_and(|v| v.as_reference().ok() != Some(p))
        {
            return Err("Riferimento al campo firma ambiguo.".into());
        }
        for &page_id in d.get_pages().values() {
            let refs = read_list(&d, d.get_dictionary(page_id)?, b"Annots")?;
            if refs.iter().filter(|v| target(v)).count() != usize::from(page_id == p) {
                return Err("Il campo firma è condiviso fra più annotazioni.".into());
            }
        }
        match change {
            SignatureFieldEdit::Remove => {
                roots.retain(|v| !target(v));
                form.set("Fields", roots);
                if ids.len() == 1 {
                    form.remove(b"SigFlags");
                }
                let form_id = d.add_object(form);
                d.catalog_mut()?.set("AcroForm", form_id);
                let mut annots = read_list(&d, d.get_dictionary(p)?, b"Annots")?;
                annots.retain(|v| !target(v));
                d.get_dictionary_mut(p)?.set("Annots", annots);
                if d.traverse_objects(|_| {}).contains(&id) {
                    return Err("Altri elementi fanno riferimento al campo firma.".into());
                }
                d.prune_objects();
            }
            SignatureFieldEdit::Rename(label) => {
                let name = label.trim();
                if name.is_empty() || name.chars().any(char::is_control) {
                    return Err("Inserisci l’etichetta del campo firma su una sola riga.".into());
                }
                for entry in roots {
                    let f = d.dereference(&entry)?.1.as_dict()?;
                    if !target(&entry) && f.get(b"T").ok().map(value).as_deref() == Some(name) {
                        return Err("Nome di campo già usato.".into());
                    }
                }
                let ap = field_appearance(&mut d, field.rect, name)?;
                let f = d.get_dictionary_mut(id)?;
                f.set("T", string(name));
                f.set("AP", dictionary! {"N"=>ap});
            }
            SignatureFieldEdit::Place(rect) => {
                let pg = original.pages().get(page)?;
                if !inside(rect)
                    || rect[0] < 0.
                    || rect[1] < 0.
                    || rect[2] > pg.width().value
                    || rect[3] > pg.height().value
                    || rect[2] - rect[0] < 12.
                    || rect[3] - rect[1] < 8.
                {
                    return Err("Mantieni il campo firma dentro la pagina. La dimensione minima è 12 × 8 punti.".into());
                }
                // Ricrea l’aspetto del segnaposto di Studio PDF, anche per
                // le vecchie versioni che stampavano sempre «Firma».
                if studio_placeholder(&d, &field) {
                    let ap = field_appearance(&mut d, rect, &field.name)?;
                    d.get_dictionary_mut(id)?.set("AP", dictionary! {"N"=>ap});
                }
                d.get_dictionary_mut(id)?.set("Rect", array(rect));
            }
        }
        self.write_structured(d, original.pages().len())
    }
}

fn studio_placeholder(d: &Document, field: &Field) -> bool {
    let normal = || -> Result<&Stream> {
        let ap = d
            .dereference(d.get_dictionary(field.id)?.get(b"AP")?)?
            .1
            .as_dict()?;
        Ok(d.dereference(ap.get(b"N")?)?.1.as_stream()?)
    };
    normal().is_ok_and(|s| {
        let Ok(bytes) = s.get_plain_content() else {
            return false;
        };
        // Conserva l'aspetto personalizzato di un altro editor.
        ["Firma", field.name.as_str()]
            .into_iter()
            .any(|label| field_body(field.rect, label).is_ok_and(|body| body.as_bytes() == bytes))
    })
}

impl Engine {
    /// Move only a previously recognized ink signature or an independent,
    /// unsigned widget. Keep its field ID, AcroForm membership and appearance.
    pub fn transfer_signature(
        &self,
        bytes: &Snapshot,
        from: i32,
        to: i32,
        field: &Field,
        rect: [f32; 4],
    ) -> Result<Snapshot> {
        if from == to || !field.movable_signature() || !self.allows_replacement(bytes)? {
            return Err("Campo firma protetto o già firmato.".into());
        }
        let original = self.structural_source(bytes)?;
        let mut doc = crypto::unsigned_document(bytes)?;
        let old = page_id(&doc, from)?;
        let target = page_id(&doc, to)?;
        if old == target {
            return Err("Pagina non valida.".into());
        }
        let id = field.id;
        let candidates = if field.ink_signature {
            self.ink_signatures(bytes, from)?
        } else {
            self.fields(bytes, from)?
        };
        if !candidates
            .iter()
            .any(|f| f.id == id && f.movable_signature())
        {
            return Err("Seleziona un campo firma vuoto.".into());
        }
        let matches = |v: &Object| v.as_reference().ok() == Some(id);
        for &page in doc.get_pages().values() {
            let refs = read_list(&doc, doc.get_dictionary(page)?, b"Annots")?;
            if refs.iter().filter(|v| matches(v)).count() != usize::from(page == old) {
                return Err("Il campo firma è condiviso fra più annotazioni.".into());
            }
        }
        let mut refs = read_list(&doc, doc.get_dictionary(old)?, b"Annots")?;
        refs.retain(|v| !matches(v));
        doc.get_dictionary_mut(old)?.set("Annots", refs);
        let mut refs = read_list(&doc, doc.get_dictionary(target)?, b"Annots")?;
        refs.push(Object::Reference(id));
        doc.get_dictionary_mut(target)?.set("Annots", refs);
        doc.get_dictionary_mut(id)?.set("P", target);
        let next = self.write_structured(doc, original.pages().len())?;
        let edit = SignatureFieldEdit::Place(rect);
        if field.ink_signature {
            self.edit_ink_signature(&next, to, id, edit)
        } else {
            self.edit_signature_field(&next, to, id, edit)
        }
    }
}
