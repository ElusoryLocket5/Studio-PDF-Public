//! Redazioni e rimozione dei dati nascosti su una nuova revisione completa.
//! Il percorso vettoriale rimuove oggetti interi; la rasterizzazione è sempre esplicita.
use super::*;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RedactionMode {
    #[default]
    PreserveObjects,
    RasterizePages,
}

#[derive(Clone, Debug)]
pub struct Redaction {
    pub page: i32,
    pub rect: [f32; 4],
}

#[derive(Clone, Debug, Default)]
pub struct SanitizationReport {
    pub metadata: usize,
    pub attachments: usize,
    pub actions: usize,
    pub comments: usize,
    pub hidden_fields: usize,
    pub thumbnails: usize,
    pub private_data: usize,
    pub unused_objects: usize,
    pub flattened_pages: usize,
}
impl SanitizationReport {
    pub fn summary(&self) -> String {
        crate::localized!("Metadati: {}; allegati: {}; azioni: {}; annotazioni: {}; campi nascosti: {}; miniature: {}; dati applicativi: {}; oggetti non usati: {}; pagine appiattite: {}." => "Metadata {} · Attachments {} · Actions {} · Annotations {} · Hidden fields {} · Thumbnails {} · App data {} · Unused objects {} · Flattened pages {}",
            self.metadata, self.attachments, self.actions, self.comments,
            self.hidden_fields, self.thumbnails, self.private_data,
            self.unused_objects, self.flattened_pages
        )
    }
}

fn rect_object(r: [f32; 4]) -> Object {
    Object::Array(r.map(Object::Real).into())
}
fn rectangle(d: &Dictionary) -> Option<[f32; 4]> {
    let a = d.get(b"Rect").ok()?.as_array().ok()?;
    if a.len() != 4 {
        return None;
    }
    Some([
        a[0].as_float().ok()?,
        a[1].as_float().ok()?,
        a[2].as_float().ok()?,
        a[3].as_float().ok()?,
    ])
}
fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}
fn name_is(d: &Dictionary, key: &[u8], value: &[u8]) -> bool {
    d.get(key).and_then(Object::as_name).ok() == Some(value)
}
fn hidden_structure(o: &Object) -> bool {
    match o {
        Object::Dictionary(d) => {
            [
                b"OCProperties".as_slice(),
                b"OC",
                b"XFA",
                b"ActualText",
                b"StructTreeRoot",
            ]
            .iter()
            .any(|key| d.has(key))
                || d.iter().any(|(_, child)| hidden_structure(child))
        }
        Object::Stream(s) => hidden_structure(&Object::Dictionary(s.dict.clone())),
        Object::Array(a) => a.iter().any(hidden_structure),
        _ => false,
    }
}
fn list(d: &Document, item: &Dictionary, key: &[u8]) -> Result<Vec<Object>> {
    match item.get(key) {
        Ok(o) => Ok(d.dereference(o)?.1.as_array()?.clone()),
        Err(_) => Ok(vec![]),
    }
}
fn page_id(d: &Document, page: i32) -> Result<ObjectId> {
    d.get_pages()
        .get(&(u32::try_from(page)? + 1))
        .copied()
        .ok_or_else(|| "Pagina non valida.".into())
}
fn annotations(d: &Document, page: ObjectId) -> Result<Vec<Object>> {
    list(d, d.get_dictionary(page)?, b"Annots")
}
fn markers(d: &Document) -> Result<Vec<Redaction>> {
    let mut result = vec![];
    for (number, id) in d.get_pages() {
        for item in annotations(d, id)? {
            let a = d.dereference(&item)?.1.as_dict()?;
            if name_is(a, b"Subtype", b"Redact") {
                let rect = rectangle(a)
                    .filter(|r| crate::operations::inside(*r))
                    .ok_or("Marcatura di redazione non valida.")?;
                result.push(Redaction {
                    page: number as i32 - 1,
                    rect,
                });
            }
        }
    }
    Ok(result)
}
fn remove_redact_annotations(d: &mut Document) -> Result<()> {
    for (_, id) in d.get_pages() {
        let keep = annotations(d, id)?
            .into_iter()
            .filter(|o| {
                !d.dereference(o)
                    .ok()
                    .and_then(|(_, o)| o.as_dict().ok())
                    .is_some_and(|a| name_is(a, b"Subtype", b"Redact"))
            })
            .collect::<Vec<_>>();
        d.get_dictionary_mut(id)?.set("Annots", keep);
    }
    Ok(())
}

// Ogni pagina riceve le risorse ereditate prima di eliminare quelle dei nodi /Pages.
// Senza questo passaggio una vecchia immagine potrebbe restare raggiungibile nel padre.
fn inherited_resources(d: &Document, page: ObjectId) -> Result<Dictionary> {
    let mut id = page;
    let mut seen = BTreeSet::new();
    while seen.insert(id) {
        let node = d.get_dictionary(id)?;
        if let Ok(resources) = node.get(b"Resources") {
            return Ok(d.dereference(resources)?.1.as_dict()?.clone());
        }
        match node.get(b"Parent").and_then(Object::as_reference) {
            Ok(parent) => id = parent,
            Err(_) => return Ok(Dictionary::new()),
        }
    }
    Err("Risorse ereditate cicliche.".into())
}
fn content_names(bytes: &[u8]) -> Result<BTreeSet<Vec<u8>>> {
    fn names(o: &Object, result: &mut BTreeSet<Vec<u8>>) {
        match o {
            Object::Name(n) => {
                result.insert(n.clone());
            }
            Object::Array(a) => a.iter().for_each(|o| names(o, result)),
            _ => {}
        }
    }
    let content = crate::pdf_depth::content(bytes)?;
    let mut result = BTreeSet::new();
    for operation in content.operations {
        for operand in operation.operands {
            names(&operand, &mut result);
        }
    }
    Ok(result)
}
fn used_resources(
    d: &Document,
    resources: &Dictionary,
    names: &BTreeSet<Vec<u8>>,
) -> Result<Dictionary> {
    let mut result = resources.clone();
    for key in [
        b"Font".as_slice(),
        b"XObject",
        b"ExtGState",
        b"ColorSpace",
        b"Pattern",
        b"Shading",
        b"Properties",
    ] {
        if let Ok(collection) = resources.get(key) {
            let original = d.dereference(collection)?.1.as_dict()?;
            let mut keep = Dictionary::new();
            for (name, value) in original.iter() {
                if names.contains(name) {
                    keep.set(name.clone(), value.clone());
                }
            }
            result.set(key, keep);
        }
    }
    Ok(result)
}
fn clean_resources(d: &mut Document) -> Result<()> {
    let pages: Vec<_> = d.get_pages().values().copied().collect();
    for id in pages {
        let resources = inherited_resources(d, id)?;
        let names = content_names(&d.get_page_content(id)?)?;
        let resources = used_resources(d, &resources, &names)?;
        d.get_dictionary_mut(id)?.set("Resources", resources);
    }
    // Anche i Form XObject possono possedere risorse non più richiamate.
    let forms: Vec<_> = d
        .objects
        .iter()
        .filter_map(|(&id, object)| {
            object
                .as_stream()
                .ok()
                .filter(|s| name_is(&s.dict, b"Subtype", b"Form") && s.dict.has(b"Resources"))
                .map(|_| id)
        })
        .collect();
    for id in forms {
        let stream = d.get_object(id)?.as_stream()?;
        let bytes = stream
            .decompressed_content()
            .unwrap_or_else(|_| stream.content.clone());
        let names = content_names(&bytes)?;
        let resources = d
            .dereference(stream.dict.get(b"Resources")?)?
            .1
            .as_dict()?
            .clone();
        let resources = used_resources(d, &resources, &names)?;
        d.get_object_mut(id)?
            .as_stream_mut()?
            .dict
            .set("Resources", resources);
    }
    for object in d.objects.values_mut() {
        if let Ok(dict) = object.as_dict_mut() {
            if name_is(dict, b"Type", b"Pages") {
                dict.remove(b"Resources");
            }
        }
    }
    Ok(())
}

fn prune_fields(d: &mut Document, report: &mut SanitizationReport) -> Result<()> {
    let Some(form) = d.catalog()?.get(b"AcroForm").ok().cloned() else {
        return Ok(());
    };
    let mut form = d.dereference(&form)?.1.as_dict()?.clone();
    let mut keep = BTreeSet::new();
    for id in d.get_pages().values() {
        for a in annotations(d, *id)? {
            let Ok(mut id) = a.as_reference() else {
                continue;
            };
            let dict = d.get_dictionary(id)?;
            if !name_is(dict, b"Subtype", b"Widget") {
                continue;
            }
            let mut seen = BTreeSet::new();
            while seen.insert(id) {
                keep.insert(id);
                match d
                    .get_dictionary(id)?
                    .get(b"Parent")
                    .and_then(Object::as_reference)
                {
                    Ok(parent) => id = parent,
                    Err(_) => break,
                }
            }
        }
    }
    fn retain(
        items: Vec<Object>,
        keep: &BTreeSet<ObjectId>,
        report: &mut SanitizationReport,
    ) -> Vec<Object> {
        items
            .into_iter()
            .filter(|o| {
                let yes = o.as_reference().is_ok_and(|id| keep.contains(&id));
                if !yes {
                    report.hidden_fields += 1;
                }
                yes
            })
            .collect()
    }
    form.set("Fields", retain(list(d, &form, b"Fields")?, &keep, report));
    if form.has(b"CO") {
        // L'ordine di calcolo può tenere raggiungibile un campo nascosto eliminato.
        let order = list(d, &form, b"CO")?
            .into_iter()
            .filter(|o| o.as_reference().is_ok_and(|id| keep.contains(&id)))
            .collect::<Vec<_>>();
        form.set("CO", order);
    }
    for id in keep.iter().copied().collect::<Vec<_>>() {
        let dict = d.get_dictionary(id)?;
        if dict.has(b"Kids") {
            let kids = retain(list(d, dict, b"Kids")?, &keep, report);
            d.get_dictionary_mut(id)?.set("Kids", kids);
        }
    }
    d.catalog_mut()?.set("AcroForm", form);
    Ok(())
}

/// Only canonical, explicit external destinations can be encoded in new annotations.
pub(crate) fn external_url(raw: &str) -> Result<String> {
    let bad = "Usa un indirizzo http://, https:// o mailto: valido.";
    if raw.len() > 4096
        || raw.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c,'\\'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return Err(bad.into());
    }
    for (i, b) in raw.bytes().enumerate() {
        if b == b'%' {
            let code = raw
                .get(i + 1..i + 3)
                .and_then(|v| u8::from_str_radix(v, 16).ok())
                .ok_or(bad)?;
            if code.is_ascii_control() || code == b'\\' {
                return Err(bad.into());
            }
        }
    }
    let url = url::Url::parse(raw).map_err(|_| bad)?;
    let (_, tail) = raw.split_once(':').ok_or(bad)?;
    match url.scheme() {
        "http" | "https"
            if url.host().is_some()
                && tail.strip_prefix("//").is_some_and(|s| {
                    !s.starts_with('/')
                        && !s.split(['/', '?', '#']).next().unwrap_or("").contains('@')
                })
                && url.username().is_empty()
                && url.password().is_none() => {}
        "mailto"
            if tail.split_once('@').is_some_and(|(user, domain)| {
                !user.is_empty()
                    && !domain.is_empty()
                    && user
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
                    && domain.split('.').all(|label| {
                        !label.is_empty()
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
            }) => {}
        _ => return Err(bad.into()),
    }
    Ok(url.into())
}

// Strip action dictionaries by type, not by their position. Indirect names,
// nested /Next arrays and cycles in indirect references do not require walking
// the graph recursively. /Next on outline siblings remains untouched.
fn disable_actions(doc: &mut Document) -> usize {
    fn is_action(n: &[u8]) -> bool {
        matches!(
            n,
            b"GoTo"
                | b"GoToR"
                | b"GoToE"
                | b"Launch"
                | b"Thread"
                | b"URI"
                | b"Sound"
                | b"Movie"
                | b"Hide"
                | b"Named"
                | b"SubmitForm"
                | b"ResetForm"
                | b"ImportData"
                | b"JavaScript"
                | b"SetOCGState"
                | b"Rendition"
                | b"Trans"
                | b"GoTo3DView"
                | b"RichMediaExecute"
                | b"SetState"
                | b"NOP"
        )
    }
    let names: BTreeMap<ObjectId, bool> = doc
        .objects
        .iter()
        .filter_map(|(&id, o)| {
            let n = doc.dereference(o).ok()?.1.as_name().ok()?;
            (is_action(n) || n == b"Action").then_some((id, n == b"Action"))
        })
        .collect();
    fn dictionary(d: &mut Dictionary, names: &BTreeMap<ObjectId, bool>) -> usize {
        let matches = |key: &[u8], kind: bool| match d.get(key) {
            Ok(Object::Reference(id)) => names.get(id) == Some(&kind),
            Ok(Object::Name(n)) => {
                if kind {
                    n == b"Action"
                } else {
                    is_action(n)
                }
            }
            _ => false,
        };
        if matches(b"Type", true) || matches(b"S", false) {
            *d = Dictionary::new();
            return 1;
        }
        let mut count = 0;
        for key in [
            b"OpenAction".as_slice(),
            b"AA",
            b"JavaScript",
            b"JS",
            b"XFA",
            b"RichMediaContent",
            b"RichMediaSettings",
            b"EmbeddedFiles",
            b"AF",
            b"EF",
        ] {
            count += usize::from(d.remove(key).is_some());
        }
        count + d.iter_mut().map(|(_, o)| strip(o, names)).sum::<usize>()
    }
    fn strip(o: &mut Object, names: &BTreeMap<ObjectId, bool>) -> usize {
        match o {
            Object::Dictionary(d) => dictionary(d, names),
            Object::Stream(s) => dictionary(&mut s.dict, names),
            Object::Array(a) => a.iter_mut().map(|o| strip(o, names)).sum(),
            _ => 0,
        }
    }
    dictionary(&mut doc.trailer, &names)
        + doc
            .objects
            .values_mut()
            .map(|o| strip(o, &names))
            .sum::<usize>()
}

fn verify_actions(bytes: &[u8]) -> Result<()> {
    if disable_actions(&mut crate::pdf_index::load(bytes)?) != 0 {
        return Err("Il PDF contiene ancora azioni attive.".into());
    }
    Ok(())
}

/// Give interactive PDFKit views only a temporary, inert copy, never editing the source.
pub fn passive_pdfkit_copy(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut doc = crate::pdf_index::load(bytes)?;
    if doc.is_encrypted() {
        return Err("La finestra PDFKit non è disponibile per PDF cifrati.".into());
    }
    for page in doc.get_pages().into_values() {
        let mut keep = Vec::new();
        for entry in annotations(&doc, page)? {
            let a = doc.dereference(&entry)?.1.as_dict()?;
            if let Ok(value) = a.get(b"Subtype") {
                if matches!(
                    doc.dereference(value)?.1.as_name()?,
                    b"FileAttachment" | b"RichMedia" | b"Screen" | b"Movie" | b"Sound" | b"3D"
                ) {
                    continue;
                }
            }
            keep.push(entry);
        }
        doc.get_dictionary_mut(page)?.set("Annots", keep);
    }
    disable_actions(&mut doc);
    doc.prune_objects();
    let mut out = Vec::new();
    doc.save_to(&mut out)?;
    verify_actions(&out)?;
    Ok(out)
}

// A PDF can have a separate XMP packet on each page, font, annotation or
// image. Identify metadata by the stream type, so a resource simply named
// /Metadata (for example a Type 3 glyph) is not removed by accident.
pub(crate) fn remove_metadata(d: &mut Document) -> Result<(usize, usize)> {
    let mut packets = BTreeSet::new();
    let mut protected = BTreeSet::new();
    for (&id, object) in &d.objects {
        if let Object::Stream(stream) = object {
            let name = |key| {
                stream
                    .dict
                    .get(key)
                    .ok()
                    .and_then(|v| d.dereference(v).ok()?.1.as_name().ok())
            };
            if name(b"Type") == Some(b"Metadata") {
                protected.insert(id);
                packets.insert(id);
            } else if name(b"Subtype") == Some(b"XML") {
                packets.insert(id);
            }
        }
    }
    fn strip(o: &mut Object, packets: &BTreeSet<ObjectId>) -> usize {
        match o {
            Object::Dictionary(d) => strip_dict(d, packets),
            Object::Stream(s) => strip_dict(&mut s.dict, packets),
            Object::Array(a) => a.iter_mut().map(|o| strip(o, packets)).sum(),
            _ => 0,
        }
    }
    fn strip_dict(d: &mut Dictionary, packets: &BTreeSet<ObjectId>) -> usize {
        let remove = d
            .get(b"Metadata")
            .and_then(Object::as_reference)
            .is_ok_and(|id| packets.contains(&id));
        if remove {
            d.remove(b"Metadata");
        }
        usize::from(remove) + d.iter_mut().map(|(_, o)| strip(o, packets)).sum::<usize>()
    }
    let mut removed = 0;
    for value in [
        d.trailer.remove(b"Info"),
        d.catalog_mut()?.remove(b"Metadata"),
    ]
    .into_iter()
    .flatten()
    {
        removed += 1;
        if let Object::Reference(id) = value {
            protected.insert(id);
        }
    }
    d.trailer.remove(b"Prev");
    d.trailer.remove(b"XRefStm");
    for object in d.objects.values_mut() {
        removed += strip(object, &packets);
    }
    removed += strip_dict(&mut d.trailer, &packets);
    let unused = d.prune_objects().len();
    if protected.iter().any(|id| d.objects.contains_key(id)) {
        return Err(
            "Metadati condivisi con altre strutture del PDF. Nessuna modifica applicata.".into(),
        );
    }
    Ok((removed, unused))
}

fn structural_cleanup(d: &mut Document, remove_comments: bool) -> Result<SanitizationReport> {
    let mut report = SanitizationReport::default();
    d.trailer.remove(b"ID");
    for (_, id) in d.get_pages() {
        let mut keep = Vec::new();
        for item in annotations(d, id)? {
            let a = d.dereference(&item)?.1.as_dict()?;
            let subtype = a
                .get(b"Subtype")
                .and_then(Object::as_name)
                .unwrap_or_default();
            let flags = a.get(b"F").and_then(Object::as_i64).unwrap_or_default();
            let hidden = flags & (1 | 2 | 32) != 0;
            if subtype == b"FileAttachment" {
                report.attachments += 1;
            } else if hidden || (remove_comments && subtype != b"Widget" && subtype != b"Redact") {
                report.comments += 1;
            } else {
                keep.push(item);
            }
        }
        d.get_dictionary_mut(id)?.set("Annots", keep);
    }
    let action_ids: BTreeSet<_> = d
        .objects
        .iter()
        .filter_map(|(&id, object)| {
            object
                .as_dict()
                .ok()
                .filter(|dict| dict.has(b"S"))
                .map(|_| id)
        })
        .collect();
    fn strip(o: &mut Object, report: &mut SanitizationReport, action_ids: &BTreeSet<ObjectId>) {
        match o {
            Object::Dictionary(d) => strip_dict(d, report, action_ids),
            Object::Stream(s) => strip_dict(&mut s.dict, report, action_ids),
            Object::Array(a) => a.iter_mut().for_each(|o| strip(o, report, action_ids)),
            _ => {}
        }
    }
    fn strip_dict(d: &mut Dictionary, r: &mut SanitizationReport, action_ids: &BTreeSet<ObjectId>) {
        if d.remove(b"LastModified").is_some() {
            r.metadata += 1;
        }
        for key in [b"EmbeddedFiles".as_slice(), b"AF", b"EF", b"Collection"] {
            if d.remove(key).is_some() {
                r.attachments += 1;
            }
        }
        // /A può anche essere il nome di un glifo Type 3: elimina soltanto azioni.
        let action = d.get(b"A").ok().is_some_and(|o| match o {
            Object::Dictionary(dict) => dict.has(b"S"),
            Object::Reference(id) => action_ids.contains(id),
            _ => false,
        });
        if action {
            d.remove(b"A");
            r.actions += 1;
        }
        for key in [b"AA".as_slice(), b"OpenAction", b"JavaScript", b"JS"] {
            if d.remove(key).is_some() {
                r.actions += 1;
            }
        }
        if d.remove(b"Thumb").is_some() {
            r.thumbnails += 1;
        }
        // App-side selection indices and reversible marks may refer to a
        // previous revision. Keep their visible drawing instructions only.
        for key in [
            b"PieceInfo".as_slice(),
            b"SpiderInfo",
            b"PresSteps",
            b"StudioObjectGroups",
            b"StudioMark",
            b"StudioOriginal",
        ] {
            if d.remove(key).is_some() {
                r.private_data += 1;
            }
        }
        for (_, child) in d.iter_mut() {
            strip(child, r, action_ids);
        }
    }
    // I riferimenti sono visitati una sola volta dalla mappa degli oggetti.
    for object in d.objects.values_mut() {
        strip(object, &mut report, &action_ids);
    }
    strip_dict(&mut d.trailer, &mut report, &action_ids);
    prune_fields(d, &mut report)?;
    clean_resources(d)?;
    let (metadata, unused) = remove_metadata(d)?;
    report.metadata += metadata;
    report.unused_objects = unused;
    Ok(report)
}

impl Engine {
    fn redaction_page_size(&self, bytes: &[u8], page: i32) -> Result<[f32; 2]> {
        let pdf = self.editable(bytes)?;
        if page < 0 {
            return Err("Pagina non valida.".into());
        }
        let p = pdf.pages().get(page)?;
        let size = [p.width().value, p.height().value];
        let media = p.boundaries().media()?.bounds;
        let crop = p.boundaries().crop().ok().map(|b| b.bounds);
        let simple = |r: PdfRect| {
            r.left().value == 0.
                && r.bottom().value == 0.
                && r.right().value == size[0]
                && r.top().value == size[1]
        };
        if p.rotation()? != PdfPageRenderRotation::None
            || !simple(media)
            || crop.is_some_and(|r| !simple(r))
        {
            return Err("La redazione richiede pagine senza rotazione, ritaglio o origine spostata. Nessuna modifica applicata.".into());
        }
        Ok(size)
    }

    pub fn redactions(&self, bytes: &[u8]) -> Result<Vec<Redaction>> {
        self.editable(bytes)?;
        markers(&crate::pdf_index::exact(bytes)?)
    }

    pub fn mark_redaction(&self, bytes: &[u8], page: i32, rect: [f32; 4]) -> Result<Snapshot> {
        let [w, h] = self.redaction_page_size(bytes, page)?;
        if !crate::operations::inside(rect)
            || rect[0] < 0.
            || rect[1] < 0.
            || rect[2] > w
            || rect[3] > h
        {
            return Err("Traccia la redazione dentro il foglio.".into());
        }
        let mut d = crate::pdf_index::exact(bytes)?;
        let id = page_id(&d, page)?;
        let (rw, rh) = (rect[2] - rect[0], rect[3] - rect[1]);
        let appearance = d.add_object(Stream::new(dictionary! {"Type"=>"XObject", "Subtype"=>"Form", "BBox"=>rect_object([0.,0.,rw,rh]), "Resources"=>Dictionary::new()},
            format!("q 1 0 0 RG 1 w 0.5 0.5 {} {} re S 0 0 m {rw} {rh} l S Q",(rw-1.).max(0.),(rh-1.).max(0.)).into_bytes()));
        let annot = d.add_object(dictionary! {
            "Type"=>"Annot", "Subtype"=>"Redact", "P"=>id, "Rect"=>rect_object(rect),
            "IC"=>vec![0.into(),0.into(),0.into()], "C"=>vec![1.into(),0.into(),0.into()], "F"=>4,
            "Contents"=>Object::string_literal("Marcatura di redazione non applicata"),
            "AP"=>dictionary!{"N"=>appearance}
        });
        let mut annots = annotations(&d, id)?;
        annots.push(Object::Reference(annot));
        d.get_dictionary_mut(id)?.set("Annots", annots);
        let n = d.get_pages().len() as i32;
        self.write_structured(d, n)
    }

    /// Marca tutte le occorrenze trovate; l'applicazione resta un comando distinto.
    pub fn mark_text_redactions(&self, bytes: &[u8], query: &str) -> Result<(Snapshot, usize)> {
        if query.trim().is_empty() || query.contains('\0') {
            return Err("Indica il testo da cercare.".into());
        }
        let pdf = self.editable(bytes)?;
        let mut regions = Vec::new();
        for page in 0..pdf.pages().len() {
            let p = pdf.pages().get(page)?;
            let text = p.text()?;
            let search = text.search(query, &PdfSearchOptions::new())?;
            for found in search.iter(PdfSearchDirection::SearchForward) {
                for segment in found.iter() {
                    let r = segment.bounds();
                    regions.push((
                        page,
                        [
                            r.left().value,
                            r.bottom().value,
                            r.right().value,
                            r.top().value,
                        ],
                    ));
                    if regions.len() > 500 {
                        return Err("Più di 500 marcature: restringi la ricerca.".into());
                    }
                }
            }
        }
        if regions.is_empty() {
            return Err(
                "Testo non trovato. Per le scansioni è necessaria una marcatura manuale.".into(),
            );
        }
        let mut result: Snapshot = Arc::from(bytes);
        for (page, rect) in &regions {
            result = self.mark_redaction(&result, *page, *rect)?;
        }
        Ok((result, regions.len()))
    }

    /// PreserveObjects rimuove oggetti interi. Nessun fallback raster automatico.
    pub fn apply_redactions(&self, bytes: &[u8], mode: RedactionMode) -> Result<Snapshot> {
        let mut d = crate::pdf_index::exact(bytes)?;
        let marked = markers(&d)?;
        if marked.is_empty() {
            return Err("Non ci sono marcature da applicare.".into());
        }
        let mut pages: BTreeMap<i32, Vec<[f32; 4]>> = BTreeMap::new();
        for mark in marked {
            pages.entry(mark.page).or_default().push(mark.rect);
        }
        for (page, rects) in &pages {
            let [w, h] = self.redaction_page_size(bytes, *page)?;
            if rects
                .iter()
                .any(|r| r[0] < 0. || r[1] < 0. || r[2] > w || r[3] > h)
            {
                return Err("Una marcatura di redazione esce dalla pagina. Controlla le aree prima di applicare.".into());
            }
        }
        remove_redact_annotations(&mut d)?;
        if mode == RedactionMode::RasterizePages {
            let mut clean = Vec::new();
            d.save_to(&mut clean)?;
            for (page, rects) in &pages {
                self.flatten_page(&mut d, &clean, *page, rects)?;
            }
            d.catalog_mut()?.remove(b"StructTreeRoot");
            d.catalog_mut()?.remove(b"MarkInfo");
        } else {
            if d.objects.values().any(hidden_structure) {
                return Err("Documento con tag di accessibilità, testo alternativo, livelli o XFA: la rimozione vettoriale non è verificabile. Scegli esplicitamente l’appiattimento delle pagine marcate.".into());
            }
            // Le annotazioni intersecanti possono contenere dati indipendenti dall'aspetto.
            for (page, rects) in &pages {
                let id = page_id(&d, *page)?;
                if crate::pdf_depth::content(&d.get_page_content(id)?)?
                    .operations
                    .iter()
                    .any(|op| matches!(op.operator.as_str(), "BDC" | "DP"))
                {
                    return Err("La pagina contiene testo marcato o proprietà alternative. Scegli esplicitamente l’appiattimento della pagina.".into());
                }
                for a in annotations(&d, page_id(&d, *page)?)? {
                    let a = d.dereference(&a)?.1.as_dict()?;
                    if rectangle(a).is_some_and(|r| rects.iter().any(|area| overlap(r, *area))) {
                        return Err("La redazione interseca un campo, un collegamento o un’annotazione. Scegli esplicitamente l’appiattimento della pagina.".into());
                    }
                }
            }
            let pdf = self.editable(bytes)?;
            for (page, rects) in &pages {
                let mut p = pdf.pages().get(*page)?;
                let mut indices = Vec::new();
                for (i, o) in p.objects().iter().enumerate() {
                    let r = o.bounds()?.to_rect();
                    let bounds = [
                        r.left().value,
                        r.bottom().value,
                        r.right().value,
                        r.top().value,
                    ];
                    if rects.iter().any(|area| overlap(bounds, *area)) {
                        if !matches!(
                            o.object_type(),
                            PdfPageObjectType::Text | PdfPageObjectType::Path
                        ) {
                            return Err("La redazione interseca immagini, gruppi o oggetti complessi. Scegli esplicitamente l’appiattimento della pagina; nessuna modifica applicata.".into());
                        }
                        indices.push(i);
                    }
                }
                for i in indices.into_iter().rev() {
                    p.objects_mut().remove_object_at_index(i)?;
                }
                p.regenerate_content()?;
            }
            d = crate::pdf_index::exact(&crate::font_resources::restore(pdf.save_to_bytes()?)?)?;
            remove_redact_annotations(&mut d)?;
            for (page, rects) in &pages {
                let mut content = String::from("\n");
                for &[l, b, r, t] in rects {
                    content.push_str(&format!("q 0 g {l} {b} {} {} re f Q\n", r - l, t - b));
                }
                let id = page_id(&d, *page)?;
                // PDFium può scrivere /Contents come riferimento a un array.
                // lopdf::add_page_contents altrimenti creerebbe un array annidato,
                // rendendo invisibili i contenuti da conservare.
                let streams = d
                    .get_page_contents(id)
                    .into_iter()
                    .map(Object::Reference)
                    .collect::<Vec<_>>();
                d.get_dictionary_mut(id)?.set("Contents", streams);
                d.add_page_contents(id, content.into_bytes())?;
            }
        }
        // Elimina copie applicative e metadati che possono conservare revisioni precedenti.
        structural_cleanup(&mut d, false)?;
        disable_actions(&mut d);
        d.prune_objects();
        let n = d.get_pages().len() as i32;
        let output = self.write_structured(d, n)?;
        verify_actions(&output)?;
        // Re-open the actual serialized revision. A stale text stream must
        // never be accepted just because a black rectangle conceals it.
        let reopened = self.open(&output)?;
        for (page, rects) in &pages {
            let page = reopened.pages().get(*page)?;
            for item in page.objects().iter() {
                if item.object_type() == PdfPageObjectType::Text {
                    let r = item.bounds()?.to_rect();
                    let bounds = [
                        r.left().value,
                        r.bottom().value,
                        r.right().value,
                        r.top().value,
                    ];
                    if rects.iter().any(|area| overlap(bounds, *area)) {
                        return Err("La redazione lascerebbe testo recuperabile nell’area. Nessuna modifica applicata.".into());
                    }
                }
            }
        }
        drop(reopened);
        Ok(output)
    }

    fn flatten_page(
        &self,
        d: &mut Document,
        source: &[u8],
        page: i32,
        regions: &[[f32; 4]],
    ) -> Result<()> {
        let [w, h] = if regions.is_empty() {
            let source = self.editable(source)?;
            let p = source.pages().get(page)?;
            [p.width().value, p.height().value]
        } else {
            self.redaction_page_size(source, page)?
        };
        if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
            return Err("Dimensioni della pagina non valide.".into());
        }
        let width = (w * 300. / 72.)
            .ceil()
            .clamp(16., crate::pdf_pixels::SIDE as f32) as i32;
        let mut bitmap = self.render_page(source, page, width)?;
        for &[l, b, r, t] in regions {
            let x0 = (l / w * bitmap.width() as f32).floor().max(0.) as u32;
            let x1 = (r / w * bitmap.width() as f32)
                .ceil()
                .min(bitmap.width() as f32) as u32;
            let y0 = ((h - t) / h * bitmap.height() as f32).floor().max(0.) as u32;
            let y1 = ((h - b) / h * bitmap.height() as f32)
                .ceil()
                .min(bitmap.height() as f32) as u32;
            for y in y0.saturating_sub(1)..(y1 + 1).min(bitmap.height()) {
                for x in x0.saturating_sub(1)..(x1 + 1).min(bitmap.width()) {
                    bitmap.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
        let rgb = image::DynamicImage::ImageRgba8(bitmap).to_rgb8();
        let mut stream = Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>rgb.width(),"Height"=>rgb.height(),"ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8},
            rgb.into_raw(),
        );
        stream.compress()?;
        let image = d.add_object(stream);
        let contents = d.add_object(Stream::new(
            Dictionary::new(),
            format!("q {w} 0 0 {h} 0 0 cm /StudioRedactedPage Do Q").into_bytes(),
        ));
        let page = d.get_dictionary_mut(page_id(d, page)?)?;
        page.set("Contents", contents);
        // I pixel sono già nell'orientamento visibile: normalizza il foglio raster.
        page.set("MediaBox", rect_object([0., 0., w, h]));
        page.set("CropBox", rect_object([0., 0., w, h]));
        page.set("Rotate", 0);
        page.set(
            "Resources",
            dictionary! {"XObject"=>dictionary!{"StudioRedactedPage"=>image}},
        );
        page.remove(b"Annots");
        Ok(())
    }

    /// Rimuove categorie note di dati nascosti; livelli/XFA richiedono appiattimento esplicito.
    pub fn sanitize(&self, bytes: &[u8], flatten: bool) -> Result<(Snapshot, SanitizationReport)> {
        self.editable(bytes)?;
        let mut d = crate::pdf_index::exact(bytes)?;
        let n = d.get_pages().len() as i32;
        let mut flattened = 0;
        if flatten {
            if !markers(&d)?.is_empty() {
                return Err("Applica prima le marcature di redazione: la sanificazione non le applica automaticamente.".into());
            }
            for page in 0..n {
                self.flatten_page(&mut d, bytes, page, &[])?;
                flattened += 1;
            }
            d.catalog_mut()?.remove(b"OCProperties");
            d.catalog_mut()?.remove(b"AcroForm");
            d.catalog_mut()?.remove(b"StructTreeRoot");
            d.catalog_mut()?.remove(b"MarkInfo");
        } else if d.objects.values().any(hidden_structure) {
            return Err("Il documento contiene livelli, tag di accessibilità, testo alternativo o moduli XFA. La pulizia completa richiede l’appiattimento esplicitamente selezionato.".into());
        }
        let mut report = structural_cleanup(&mut d, true)?;
        report.flattened_pages = flattened;
        report.actions += disable_actions(&mut d);
        report.unused_objects += d.prune_objects().len();
        let bytes = self.write_structured(d, n)?;
        verify_actions(&bytes)?;
        Ok((bytes, report))
    }
}

#[cfg(test)]
mod action_policy_tests {
    use super::*;
    #[test]
    fn policy_addresses() {
        for s in [
            "https://example.invalid",
            "http://example.invalid/a%20b",
            "mailto:test@example.invalid",
        ] {
            assert!(external_url(s).is_ok(), "{s}");
        }
        for s in [
            "file:///tmp/x",
            "javascript:",
            "https:///x",
            "https://",
            "https://a@b",
            "https://example.invalid/%0d",
            "mailto:a@b?attach=file:///x",
            "https://x\n",
            "https:\\x",
            "data:,",
        ] {
            assert!(external_url(s).is_err(), "{s}");
        }
    }
    #[test]
    fn policy_nested_actions() -> Result<()> {
        let mut doc = Document::new();
        let kind = doc.add_object(Object::Name(b"GoToR".to_vec()));
        let action=doc.add_object(dictionary!{"S"=>kind,"Next"=>vec![Object::Dictionary(dictionary!{"S"=>"SubmitForm"})]});
        let root=doc.add_object(dictionary!{"Type"=>"Catalog","Next"=>3,"Nested"=>vec![Object::Reference(action),Object::Dictionary(dictionary!{"S"=>"Launch"}),Object::Dictionary(dictionary!{"S"=>"JavaScript"})]});
        doc.trailer.set("Root", root);
        assert_eq!(disable_actions(&mut doc), 3);
        assert_eq!(disable_actions(&mut doc), 0);
        assert_eq!(doc.catalog()?.get(b"Next")?.as_i64()?, 3);
        assert!(!doc.get_dictionary(action)?.has(b"Next"));
        Ok(())
    }
}
