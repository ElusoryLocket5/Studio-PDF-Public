//! Trasforma una sola occorrenza della foto senza rigenerare colori, tracciati,
//! maschere, testo o campi della pagina con FPDFPage_GenerateContent.
use super::*;
use lopdf::{Document, Object, ObjectId, Stream};
use std::ops::Range;

pub(crate) mod cache;
pub(crate) mod snapshot;

const UNSAFE: &str = "Impossibile isolare questa foto in sicurezza. Documento invariato.";

pub(super) struct Draw {
    pub call: Range<usize>,
    scope: Option<Range<usize>>,
}

// Accept only an isolated graphics state containing one drawing operation.
// Inserting the page matrix immediately after its q moves all clipping paths
// and the photo together, with the original Q restoring the surrounding state.
fn clip_insertion(data: &[u8], draw: &Draw) -> Result<usize> {
    const SHARED: &str =
        "Il ritaglio della foto non è isolato dagli altri elementi. Documento invariato.";
    let block = draw.scope.as_ref().ok_or(SHARED)?;
    let operations = crate::pdf_depth::content(&data[block.clone()])?.operations;
    let mut mask = false;
    let mut painted = false;
    let mut depth = 0;
    for op in &operations {
        match op.operator.as_str() {
            "q" if !painted => depth += 1,
            "Q" if depth > 0 => depth -= 1,
            // Tagged PDFs can switch logical spans before restoring the clip.
            // These operators neither paint nor change the graphics matrix.
            "BMC" | "BDC" | "EMC" | "MP" | "DP" => {}
            "W" | "W*" if !painted => mask = true,
            "Do" if mask && !painted && depth > 0 => painted = true,
            "m" | "l" | "c" | "v" | "y" | "h" | "re" | "n" | "cm" | "gs" | "g" | "G" | "k"
            | "K" | "rg" | "RG" | "w" | "M" | "J" | "j" | "d" | "Tc" | "Tw" | "TL"
                if !painted => {}
            _ => return Err(SHARED.into()),
        }
    }
    if !painted || depth != 0 {
        return Err(SHARED.into());
    }
    Ok(block.start + 1)
}

fn space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn delimiter(b: u8) -> bool {
    space(b) || b"()<>[]{}/%".contains(&b)
}

// Gli oggetti immagine e Form sono disegnati in ordine da /Nome Do. Conserviamo
// gli offset nei byte originali (anche numeri, colori e stringhe rimangono
// identici). Non cercare "Do" nel testo, nei commenti o in dati binari.
pub(super) fn draw_ranges(data: &[u8]) -> Result<Vec<Draw>> {
    let mut depth = 0_i32;
    let mut scope = None;
    let mut page_space = true;
    let mut draws: Vec<Draw> = vec![];
    let mut name = None;
    let mut i = 0;
    while i < data.len() {
        let start = i;
        let token = data[i];
        i += 1;
        match token {
            b if space(b) => continue,
            b'%' => {
                while i < data.len() && !matches!(data[i], b'\r' | b'\n') {
                    i += 1;
                }
                continue;
            }
            b'(' => {
                let mut depth = 1;
                while depth > 0 {
                    match data.get(i).ok_or(UNSAFE)? {
                        b'\\' => i += 1,
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            b'<' if data.get(i) == Some(&b'<') => i += 1,
            b'<' => i += data[i..].iter().position(|&b| b == b'>').ok_or(UNSAFE)? + 1,
            b'/' => {
                while i < data.len() && !delimiter(data[i]) {
                    i += 1;
                }
                name = Some(start);
                continue;
            }
            b if delimiter(b) => {}
            _ => {
                while i < data.len() && !delimiter(data[i]) {
                    i += 1;
                }
                match &data[start..i] {
                    b"q" => {
                        if depth == 0 && page_space {
                            scope = Some((start, draws.len()));
                        }
                        depth += 1;
                    }
                    b"Q" => {
                        depth -= 1;
                        if depth < 0 {
                            page_space = false;
                        }
                        if depth == 0 {
                            if let Some((begin, index)) = scope.take() {
                                if draws.len() == index + 1 {
                                    draws[index].scope = Some(begin..i);
                                }
                            }
                        }
                    }
                    b"cm" | b"W" | b"W*" if depth == 0 => page_space = false,
                    b"Do" => draws.push(Draw {
                        call: name.ok_or(UNSAFE)?..i,
                        scope: None,
                    }),
                    // Never guess the end of binary inline image data.
                    b"BI" | b"ID" | b"EI" => return Err(UNSAFE.into()),
                    _ => {}
                }
            }
        }
        name = None;
    }
    Ok(draws)
}

pub(super) fn draw_index(p: &PdfPage<'_>, index: usize) -> (usize, usize) {
    let mut ordinal = 0;
    let mut count = 0;
    for (i, obj) in p.objects().iter().enumerate() {
        if matches!(
            obj.object_type(),
            PdfPageObjectType::Image | PdfPageObjectType::XObjectForm
        ) {
            if i < index {
                ordinal += 1;
            }
            count += 1;
        }
    }
    (ordinal, count)
}

pub(super) fn content(stream: &Stream) -> Result<Vec<u8>> {
    if stream.dict.has(b"F") {
        return Err(UNSAFE.into());
    }
    let data = if stream.dict.has(b"Filter") {
        stream.decompressed_content().map_err(|_| UNSAFE)?
    } else {
        stream.content.clone()
    };
    if data.len() > 64 * 1024 * 1024 {
        return Err(UNSAFE.into());
    }
    Ok(data)
}

// Il flusso e l'array /Contents possono essere usati anche da un'altra pagina.
// Scriviamo una copia solo per la chiamata individuata, senza rigenerare il resto.
pub(super) struct PageDraw {
    pub data: Vec<u8>,
    pub draw: Draw,
    slot: usize,
    ids: Vec<ObjectId>,
}

impl PageDraw {
    pub fn locate(pdf: &Document, page: ObjectId, ordinal: usize, count: usize) -> Result<Self> {
        Self::read(pdf.get_page_contents(page), ordinal, count, |_, id| {
            content(pdf.get_object(id)?.as_stream()?)
        })
    }

    pub(super) fn read(
        ids: Vec<ObjectId>,
        ordinal: usize,
        count: usize,
        read: impl Fn(usize, ObjectId) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        let mut found = None;
        let mut seen = 0;
        let mut total = 0usize;
        for (slot, &id) in ids.iter().enumerate() {
            let data = read(slot, id)?;
            total = total.saturating_add(data.len());
            if total > 64 * 1024 * 1024 {
                return Err(UNSAFE.into());
            }
            let mut draws = draw_ranges(&data)?;
            let end = seen + draws.len();
            if (seen..end).contains(&ordinal) {
                found = Some((slot, data, draws.remove(ordinal - seen)));
            }
            seen = end;
        }
        if seen != count {
            return Err(UNSAFE.into());
        }
        let (slot, data, draw) = found.ok_or(UNSAFE)?;
        Ok(Self {
            data,
            draw,
            slot,
            ids,
        })
    }

    pub fn commit(self, pdf: &mut Document, page: ObjectId) -> Result<()> {
        commit_stream(pdf, page, self.ids, self.slot, self.data)
    }
}

pub(super) fn commit_stream(
    pdf: &mut Document,
    page: ObjectId,
    ids: Vec<ObjectId>,
    slot: usize,
    data: Vec<u8>,
) -> Result<()> {
    let old_id = ids[slot];
    let source = pdf.get_object(old_id)?.as_stream()?.clone();
    install_stream(pdf, page, ids, slot, data, source)?;
    if !pdf.traverse_objects(|_| {}).contains(&old_id) {
        pdf.objects.remove(&old_id);
    }
    Ok(())
}

fn install_stream(
    pdf: &mut Document,
    page: ObjectId,
    mut ids: Vec<ObjectId>,
    slot: usize,
    data: Vec<u8>,
    mut updated: Stream,
) -> Result<()> {
    updated.set_plain_content(data);
    updated.compress()?;
    ids[slot] = pdf.add_object(updated);
    let contents = if ids.len() == 1 {
        Object::Reference(ids[0])
    } else {
        Object::Array(ids.into_iter().map(Object::Reference).collect())
    };
    pdf.get_dictionary_mut(page)?.set("Contents", contents);
    Ok(())
}

// M maps the image's unit square into the page. Insert L at the call site,
// so M * L = T * M for the requested page transformation T. This also handles
// rotations, shears and flipped images. PDF numbers cannot use exponents.
fn local_matrix(m: PdfMatrix, from: [f32; 4], to: [f32; 4]) -> Result<String> {
    let [a, b, c, d, e, f] = [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()].map(f64::from);
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1e-12 {
        return Err(UNSAFE.into());
    }
    let [x, y, r, t] = from.map(f64::from);
    let [nx, ny, nr, nt] = to.map(f64::from);
    let sx = (nr - nx) / (r - x);
    let sy = (nt - ny) / (t - y);
    let dx = nx + sx * (e - x) - e;
    let dy = ny + sy * (f - y) - f;
    let values = [
        (d * sx * a - c * sy * b) / det,
        a * b * (sy - sx) / det,
        c * d * (sx - sy) / det,
        (a * sy * d - b * sx * c) / det,
        (d * dx - c * dy) / det,
        (a * dy - b * dx) / det,
    ];
    if values.iter().any(|v| !v.is_finite()) {
        return Err(UNSAFE.into());
    }
    Ok(values.map(|v| format!("{v:.12}")).join(" "))
}

impl Engine {
    pub(super) fn transform_image(
        &self,
        bytes: &[u8],
        sel: &Selection,
        from: [f32; 4],
        to: [f32; 4],
        p: &mut PdfPage<'_>,
        (pages, background): (i32, Option<image::RgbaImage>),
    ) -> Result<Snapshot> {
        let &[index] = sel.indices() else {
            return Err(UNSAFE.into());
        };
        let (ordinal, count, matrix, clipped, detach) = {
            let selected = p.objects().get(index)?;
            if selected.as_image_object().is_none() && !photo_form(&selected) {
                return Err(UNSAFE.into());
            }
            let clipped = selected.get_clip_path().is_some_and(|p| !p.is_empty());
            let (ordinal, count) = draw_index(p, index);
            (
                ordinal,
                count,
                local_matrix(
                    if clipped {
                        PdfMatrix::IDENTITY
                    } else {
                        selected.matrix()?
                    },
                    from,
                    to,
                )?,
                clipped,
                visible_box(p)
                    .filter(|r| (0..2).any(|i| to[i] < r[i] || to[i + 2] > r[i + 2]))
                    .map(|r| {
                        let kinds = p
                            .objects()
                            .iter()
                            .map(|o| graphics::kind(&o))
                            .collect::<Vec<_>>();
                        (r, kinds)
                    }),
            )
        };

        let apply = |target: &mut PageDraw| -> Result<()> {
            if clipped {
                let at = clip_insertion(&target.data, &target.draw)?;
                target
                    .data
                    .splice(at..at, format!("\n{matrix} cm\n").bytes());
            } else {
                let call = target.draw.call.clone();
                target
                    .data
                    .splice(call.end..call.end, b"\nQ\n".iter().copied());
                target
                    .data
                    .splice(call.start..call.start, format!("\nq {matrix} cm\n").bytes());
            }
            Ok(())
        };

        // A hit supplies only the input to the same drawing and validation
        // path. Never use a partial index when detaching clips or rewriting.
        let prepared = detach
            .is_none()
            .then(|| pdf_depth::append::page(bytes, sel.page))
            .flatten();
        let cache = (prepared.is_none() && detach.is_none() && bytes.len() >= 16 << 20)
            .then(|| crate::pdf_depth::photo_index(bytes))
            .flatten();
        let next = if let Some((mut delta, page, streams)) = prepared
            .as_ref()
            .map(|(d, p)| (d.clone(), p.id, p.streams.as_slice()))
            .or_else(|| cache.as_ref().and_then(|c| c.page(sel.page)))
        {
            let ids = streams.iter().map(|(id, _)| *id).collect();
            let mut target =
                PageDraw::read(ids, ordinal, count, |slot, _| content(&streams[slot].1))?;
            apply(&mut target)?;
            let source = streams[target.slot].1.clone();
            install_stream(
                &mut delta,
                page,
                target.ids,
                target.slot,
                target.data,
                source,
            )?;
            self.append_checked(bytes, delta, pages)?
        } else {
            // Clone only the affected stream. Other pages can use the very same
            // image, content stream or indirect /Contents array.
            let mut pdf = crate::pdf_index::load(bytes)?;
            let page = structure::page_id(&pdf, sel.page)?;
            let within_page = detach.is_none();
            if let Some((area, kinds)) = detach {
                graphics::edit_streams(&mut pdf, page, |data| {
                    Ok(
                        graphic_stream::isolate_page_clip(data, &kinds, &[index], area)
                            .into_owned(),
                    )
                })?;
            }
            let mut target = PageDraw::locate(&pdf, page, ordinal, count)?;
            apply(&mut target)?;
            // Preserve the original stream and all other pages. Avoid expanding
            // compressed object trees for a single photo in a large document.
            // Detaching a page clip can already have edited several streams.
            if bytes.len() >= 16 << 20 && within_page {
                let source = pdf
                    .get_object(target.ids[target.slot])?
                    .as_stream()?
                    .clone();
                self.write_page_patch(bytes, pdf, page, pages, |output| {
                    install_stream(output, page, target.ids, target.slot, target.data, source)
                })?
            } else {
                target.commit(&mut pdf, page)?;
                self.write_structured(pdf, pages)?
            }
        };
        let next = self.carry_groups(bytes, next, sel.page, None)?;
        self.verify_photo_pages(
            p,
            pages,
            &next,
            sel,
            PhotoChange::Move { from, to },
            background,
        )?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tagged_photo_clip_admits_markers_but_never_a_second_paint() -> Result<()> {
        let data = b"/Figure BMC q 0 0 40 30 re W n q 40 0 0 30 0 0 cm /Im Do Q EMC /Artifact <</MCID 2>> BDC Q EMC";
        let draws = draw_ranges(data)?;
        assert_eq!(clip_insertion(data, &draws[0])?, 13);
        for more in ["0 0 1 1 re f", "/Other Do", "BT (Text) Tj ET"] {
            let raw = format!("q 0 0 1 1 re W n /Im Do /Span BMC {more} EMC Q");
            assert!(clip_insertion(raw.as_bytes(), &draw_ranges(raw.as_bytes())?[0]).is_err());
        }
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn large_photo_move_preserves_shared_stream_and_widget() -> Result<()> {
        use lopdf::dictionary;
        let path = std::env::var_os("PDFIUM_LIB").unwrap();
        let engine = Engine::load(std::path::Path::new(&path))?;
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            32,
            16,
            image::Rgb([25, 100, 150]),
        ));
        let two = engine.page_op(&engine.blank()?, 0, PageOp::Blank)?;
        let bounds = [100., 550., 300., 650.];
        let two = engine.add_image(&two, 0, bounds, &image)?;
        let mut d = crate::pdf_index::load(&two)?;
        let a = structure::page_id(&d, 0)?;
        let b = structure::page_id(&d, 1)?;
        for key in ["Contents", "Resources"] {
            let item = d.get_dictionary(a)?.get(key.as_bytes())?.clone();
            d.get_dictionary_mut(b)?.set(key, item);
        }
        let widget = d.add_object(dictionary! {
            "Type"=>"Annot", "Subtype"=>"Widget", "FT"=>"Tx", "P"=>a,
            "T"=>Object::string_literal("Example"),"V"=>Object::string_literal("Value"),
            "Rect"=>vec![10.into(),10.into(),90.into(),30.into()]
        });
        d.get_dictionary_mut(a)?
            .set("Annots", vec![Object::Reference(widget)]);
        d.catalog_mut()?.set(
            "AcroForm",
            dictionary! {"Fields"=>vec![Object::Reference(widget)]},
        );
        let padding = d.add_object(
            Stream::new(lopdf::Dictionary::new(), vec![0; 16 << 20]).with_compression(false),
        );
        d.catalog_mut()?.set("TestPadding", padding);
        let source = engine.write_structured(d, 2)?;
        let selected = engine.select_item(&source, 0, 0)?;
        let wanted = [80., 560., 240., 640.];
        let reference = engine.transform(&source, &selected, bounds, wanted)?;
        let checks = crate::pdf_depth::Checks::default();
        let bg = checks.clone();
        let input = source.clone();
        std::thread::spawn(move || bg.prepare(&input))
            .join()
            .unwrap();
        let changed = checks.scope(|| {
            crate::with_snapshot(&source, || -> Result<_> {
                assert!(pdf_depth::append::page(&source, 0).is_some());
                let copy: Snapshot = source.as_ref().into();
                assert!(pdf_depth::append::page(&copy, 0).is_none());
                assert!(pdf_depth::append::page(&source[1..], 0).is_none());
                let next = engine.transform(&source, &selected, bounds, wanted)?;
                assert!(pdf_depth::append::page(&next, 0).is_some());
                assert!(pdf_depth::append::page(&source, 0).is_none());
                assert!(pdf_depth::append::extension(&source, &next));
                assert!(!pdf_depth::append::extension(&copy, &next));
                let mut h = History::new(source.clone());
                h.apply_move(next.clone(), &source);
                assert!(h.undo());
                assert_eq!(h.current(), &source);
                assert!(h.redo());
                assert_eq!(h.current(), &next);
                Ok(next)
            })
        })?;
        assert!(changed.as_ref() == reference.as_ref());
        assert!(changed.starts_with(&source));
        assert!(changed.len() - source.len() < 64 * 1024);
        let after = crate::pdf_index::exact(&changed)?;
        let before = crate::pdf_index::exact(&source)?;
        assert_eq!(
            before.get_dictionary(widget)?,
            after.get_dictionary(widget)?
        );
        assert_eq!(before.get_page_content(b)?, after.get_page_content(b)?);
        assert_ne!(before.get_page_content(a)?, after.get_page_content(a)?);
        let preview = engine.preview(&changed, 0)?;
        assert_eq!(
            engine.inspect_page(&changed, 0, &preview).fields[0].value,
            "Value"
        );
        let blank_neighbour = engine.render_page(&source, 1, 400)?;
        assert!(blank_neighbour == engine.render_page(&changed, 1, 400)?);
        Ok(())
    }

    #[test]
    fn only_real_draw_operators_identify_photos() -> Result<()> {
        let raw = br"BT (nested (string) \( /Im Do) Tj ET % /Ignored Do
           /Do /Name BDC /Logo#20A % comment
           Do EMC /Im Do";
        let ranges = draw_ranges(raw)?;
        assert_eq!(ranges.len(), 2);
        assert_eq!(&raw[ranges[1].call.clone()], b"/Im Do");
        assert!(draw_ranges(b"BI /BPC 8 ID /Im Do EI").is_err());
        assert!(draw_ranges(b"(unclosed /Im Do").is_err());
        Ok(())
    }
}
