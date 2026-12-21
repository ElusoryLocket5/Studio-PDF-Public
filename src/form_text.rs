//! Caselle di testo disegnate come Form XObject. L'indice rimane quello
//! dell'invocazione sulla pagina, anche se la risorsa è usata più volte.
use super::*;
use crate::image_move::{draw_index, PageDraw};
use lopdf::{dictionary, Document, Stream};

const BLOCKED: &str = "Impossibile isolare questo blocco di testo. Documento invariato.";

struct Row {
    x: f32,
    y: f32,
    stops: Vec<f32>,
    text: String,
}

pub(super) struct Block {
    pub text: String,
    pub size: f32,
    rgb: [u8; 3],
    pub name: String,
    rows: Vec<Row>,
    matrix: PdfMatrix,
    bounds: [f32; 4],
}

fn horizontal(m: PdfMatrix) -> bool {
    m.a() > 0.
        && m.d() > 0.
        && m.b().abs() < 0.00001
        && m.c().abs() < 0.00001
        && [m.a(), m.d(), m.e(), m.f()]
            .iter()
            .all(|v| v.is_finite() && v.abs() < 100_000.)
}

// Non promuovere a testo un logo, una scansione con OCR invisibile o un
// gruppo con più oggetti grafici. La sola presenza di BT/ET non basta.
pub(super) fn read(o: &PdfPageObject<'_>, text: &PdfPageText<'_>) -> Option<Block> {
    let form = o.as_x_object_form_object()?;
    let matrix = o.matrix().ok()?;
    if !(1..=4096).contains(&form.len())
        || !horizontal(matrix)
        || !o.is_active().ok()?
        || o.get_clip_path().is_some_and(|p| !p.is_empty())
    {
        return None;
    }
    let rect = o.bounds().ok()?.to_rect();
    let bounds = [
        rect.left().value,
        rect.bottom().value,
        rect.right().value,
        rect.top().value,
    ];
    if !operations::inside(bounds) {
        return None;
    }
    let mut rows: Vec<Row> = vec![];
    let mut first = None;
    let mut total = 0usize;
    for i in 0..form.len() {
        let c = form.get(i).ok()?;
        let t = c.as_text_object()?;
        let m = t.matrix().ok()?;
        let color = c.fill_color().ok()?;
        let size = operations::effective_font_size(t) * matrix.d();
        if !t.is_visible()
            || !c.is_active().ok()?
            || !horizontal(m)
            || color.alpha() != 255
            || !(0.5..=1000.).contains(&size)
            || c.get_clip_path().is_some_and(|p| !p.is_empty())
        {
            return None;
        }
        let rgb = [color.red(), color.green(), color.blue()];
        let name = t.font().name();
        let base = first.get_or_insert((name.clone(), size, rgb));
        if name != base.0 || (size - base.1).abs() > 0.05 || rgb != base.2 {
            return None;
        }
        let x = m.e() * matrix.a() + matrix.e();
        let y = m.f() * matrix.d() + matrix.f();
        if rows.last().is_none_or(|r| (r.y - y).abs() > size * 0.25) {
            if rows.len() >= 64
                || rows
                    .last()
                    .is_some_and(|r| r.y - y < size * 0.55 || r.y - y > size * 4.)
            {
                return None;
            }
            rows.push(Row {
                x,
                y,
                stops: vec![],
                text: String::new(),
            });
        }
        let row = rows.last_mut()?;
        if row.stops.last().is_some_and(|&prev| x + 0.01 < prev) {
            return None;
        }
        let r = c.bounds().ok()?.to_rect();
        let s = text.for_object(t);
        // PDFium attribuisce al glifo precedente spazi sintetici e talvolta
        // non restituisce nulla per l'oggetto che rappresenta lo spazio.
        let s = s.trim_end_matches(['\r', '\n']);
        let s = if s.trim().is_empty() {
            if r.width().value.abs() > 0.01 {
                return None;
            }
            " "
        } else {
            s.trim_end()
        };
        if s.contains(['\n', '\r', '\0', '\u{fffd}']) {
            return None;
        }
        total = total.checked_add(s.len())?;
        if total > 32768 {
            return None;
        }
        let end = matrix.e() + matrix.a() * r.right().value;
        let n = s.chars().count();
        for j in 0..n {
            row.stops.push(x + (end - x).max(0.) * j as f32 / n as f32);
        }
        row.text.push_str(s);
    }
    let (name, size, rgb) = first?;
    let text = rows
        .iter()
        .map(|r| r.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        return None;
    }
    Some(Block {
        text,
        size,
        rgb,
        name,
        rows,
        matrix,
        bounds,
    })
}

pub(super) fn block(p: &PdfPage<'_>, o: &PdfPageObject<'_>) -> Option<Block> {
    o.as_x_object_form_object()?;
    read(o, &p.text().ok()?)
}

impl Block {
    // Previews need only the PDF font name and size. Resolve a local face
    // on demand when editing, never while indexing or prefetching a page.
    pub(super) fn style(&self) -> Style {
        Style {
            face: Typeface::from_name(&self.name),
            size: self.size,
            rgb: self.rgb,
        }
    }

    pub fn layout(self) -> LineGeometry {
        let first = &self.rows[0];
        let anchor = [first.x, first.y];
        let mut stops = first.stops.clone();
        stops.push(self.bounds[2].max(*stops.last().unwrap_or(&first.x)));
        LineGeometry {
            bounds: self.bounds,
            anchor,
            stops,
            marks: [false; 3],
            highlight_rgb: HIGHLIGHT_RGB,
        }
    }
    // Rispetta le singole caselle di numeri, date e codici intervallati
    // da sequenze di spazi anche quando si incolla il nuovo valore compatto.
    fn runs(&self, value: &str, style: Style) -> Result<Vec<(f32, f32, String)>> {
        let mut runs = Vec::new();
        let mut y = self.rows[0].y;
        let same_style = std::cell::OnceCell::new();
        for (i, s) in value.split('\n').enumerate() {
            if i >= 64 {
                return Err(BLOCKED.into());
            }
            let row = self.rows.get(i);
            let mut x = self.rows[0].x;
            if let Some(row) = row {
                x = row.x;
                y = row.y;
                if row.text.contains("  ")
                    && *same_style.get_or_init(|| style == self.style())
                    && !s.contains(char::is_whitespace)
                {
                    let cells: Vec<_> = row
                        .text
                        .chars()
                        .zip(&row.stops)
                        .filter(|(ch, _)| !ch.is_whitespace())
                        .collect();
                    let chars: Vec<_> = s.chars().filter(|ch| !ch.is_whitespace()).collect();
                    if !chars.is_empty() && chars.len() == cells.len() {
                        for (ch, (_, pos)) in chars.into_iter().zip(cells) {
                            runs.push((*pos, y, ch.to_string()));
                        }
                        continue;
                    }
                }
            } else {
                y -= style.size * 1.25;
            }
            if !s.trim().is_empty() {
                runs.push((x, y, s.to_string()));
            }
        }
        if runs.is_empty() || runs.len() > 4096 {
            return Err(BLOCKED.into());
        }
        Ok(runs)
    }
}

// Il comando Do è l'unità di modifica. Anche quando due pagine condividono
// risorse e Contents, soltanto l'invocazione selezionata deve cambiare.
fn call_name(call: &[u8]) -> Result<Vec<u8>> {
    let c = crate::pdf_depth::content(call)?;
    let [op] = c.operations.as_slice() else {
        return Err(BLOCKED.into());
    };
    if op.operator != "Do" || op.operands.len() != 1 {
        return Err(BLOCKED.into());
    }
    Ok(op.operands[0].as_name()?.to_vec())
}

// Rimuove una vecchia risorsa locale solo se non è più richiamata.
// Evita di accumulare copie obsolete dei dati nei PDF corretti più volte.
pub(super) fn drop_unused(pdf: &mut Document, id: lopdf::ObjectId, old_name: &[u8]) -> Result<()> {
    for s in overlays::streams(pdf, id)? {
        let data = image_move::content(pdf.dereference(&s)?.1.as_stream()?)?;
        for draw in image_move::draw_ranges(&data)? {
            if call_name(&data[draw.call])? == old_name {
                return Ok(());
            }
        }
    }
    let mut res = overlays::resources(pdf, id)?;
    let mut table = res.get_deref(b"XObject", pdf)?.as_dict()?.clone();
    // Un Form privo di risorse proprie può usare le risorse della pagina.
    for (name, item) in table.iter() {
        let obj = pdf.dereference(item)?.1.as_stream()?;
        if name != old_name
            && obj.dict.get(b"Subtype")?.as_name()? == b"Form"
            && !obj.dict.has(b"Resources")
        {
            return Ok(());
        }
    }
    table.remove(old_name);
    res.set("XObject", table);
    pdf.get_dictionary_mut(id)?.set("Resources", res);
    pdf.prune_objects();
    Ok(())
}

pub(super) fn resource_name(target: &PageDraw) -> Result<Vec<u8>> {
    call_name(&target.data[target.draw.call.clone()])
}

fn replace_cells(
    pdf: &mut Document,
    source: &Stream,
    block: &Block,
    value: &str,
    style: Style,
) -> Option<lopdf::ObjectId> {
    if block.style() != style
        || !matches!(
            style.face,
            Typeface::Regular | Typeface::Bold | Typeface::Italic | Typeface::BoldItalic
        )
        || block.text.chars().count() != value.chars().count()
    {
        return None;
    }
    let mut changes = Vec::new();
    for (old, new) in block.text.chars().zip(value.chars()) {
        if old == '\n' && new == '\n' {
            continue;
        }
        if old.is_whitespace() != new.is_whitespace() || old == '\n' || new == '\n' {
            return None;
        }
        changes.push(if old == new {
            None
        } else if new.is_ascii_graphic() {
            Some(new as u8)
        } else {
            return None;
        });
    }
    let mut res = source
        .dict
        .get_deref(b"Resources", pdf)
        .ok()?
        .as_dict()
        .ok()?
        .clone();
    let mut fonts = res.get_deref(b"Font", pdf).ok()?.as_dict().ok()?.clone();
    let mut name = "StudioCell".to_owned();
    while fonts.has(name.as_bytes()) {
        name.push('x');
    }
    let data =
        graphic_stream::replace_glyphs(&image_move::content(source).ok()?, &changes, &name).ok()?;
    let base = match style.face {
        Typeface::Regular => "Helvetica",
        Typeface::Bold => "Helvetica-Bold",
        Typeface::Italic => "Helvetica-Oblique",
        Typeface::BoldItalic => "Helvetica-BoldOblique",
        _ => return None,
    };
    let font=pdf.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>base,"Encoding"=>"WinAnsiEncoding"});
    fonts.set(name.as_bytes(), font);
    res.set("Font", fonts);
    let mut updated = source.clone();
    updated.dict.set("Resources", res);
    updated.set_plain_content(data);
    updated.compress().ok()?;
    Some(pdf.add_object(updated))
}

impl Engine {
    pub fn is_text_form(&self, bytes: &[u8], page: i32, index: usize) -> Result<bool> {
        let d = self.open(bytes)?;
        let p = d.pages().get(page)?;
        let obj = p.objects().get(index)?;
        Ok(block(&p, &obj).is_some())
    }

    // Solo una pagina temporanea viene rigenerata da PDFium. Il nuovo Form
    // porta con sé le proprie risorse font, senza sovrascrivere quelle altrui.
    fn new_text_form(
        &self,
        pdf: &mut Document,
        block: &Block,
        value: &str,
        style: Style,
    ) -> Result<lopdf::ObjectId> {
        let mut scratch = self.0.create_new_pdf()?;
        scratch
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())?;
        let font = style.font(&mut scratch, &value.replace('\n', ""))?;
        let m = block.matrix;
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        {
            let mut p = scratch.pages().get(0)?;
            p.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            for (x, y, s) in block.runs(value, style)? {
                let mut t = p.objects_mut().create_text_object(
                    PdfPoints::new((x - m.e()) / m.a()),
                    PdfPoints::new((y - m.f()) / m.d()),
                    &s,
                    font,
                    PdfPoints::new(style.size / m.d()),
                )?;
                let [r, g, b] = style.rgb;
                t.set_fill_color(PdfColor::new(r, g, b, 255))?;
                let rect = t.bounds()?.to_rect();
                bounds[0] = bounds[0].min(rect.left().value - 1.);
                bounds[1] = bounds[1].min(rect.bottom().value - 1.);
                bounds[2] = bounds[2].max(rect.right().value + 1.);
                bounds[3] = bounds[3].max(rect.top().value + 1.);
            }
            p.regenerate_content()?;
        }
        if !operations::inside(bounds) {
            return Err(BLOCKED.into());
        }
        let mut temp = crate::pdf_index::exact(&scratch.save_to_bytes()?)?;
        let start = pdf.max_id.checked_add(1).ok_or(BLOCKED)?;
        start.checked_add(temp.max_id).ok_or(BLOCKED)?;
        temp.renumber_objects_with(start);
        let id = structure::page_id(&temp, 0)?;
        let resources = overlays::resources(&temp, id)?;
        let data = temp.get_page_content(id)?;
        // Importa soltanto gli oggetti raggiungibili dal dizionario risorse.
        temp.trailer = lopdf::Dictionary::new();
        temp.trailer.set("Resources", resources.clone());
        temp.prune_objects();
        pdf.max_id = temp.max_id.max(pdf.max_id);
        for (id, o) in temp.objects {
            if id.0 < start || pdf.objects.insert(id, o).is_some() {
                return Err(BLOCKED.into());
            }
        }
        let mut stream = Stream::new(
            dictionary! {
                "Type"=>"XObject","Subtype"=>"Form","FormType"=>1,
                "BBox"=>lopdf::Object::Array(bounds.map(lopdf::Object::Real).into()),
                "Resources"=>resources,
            },
            data,
        );
        stream.compress()?;
        Ok(pdf.add_object(stream))
    }

    pub(super) fn edit_text_form(
        &self,
        bytes: &[u8],
        page: i32,
        index: usize,
        value: &str,
        style: Style,
    ) -> Result<Snapshot> {
        if !self.allows_replacement(bytes)?
            || value.len() > 32768
            || value.trim().is_empty()
            || !(4.0..=180.).contains(&style.size)
            || value.chars().any(|c| c.is_control() && c != '\n')
        {
            return Err(BLOCKED.into());
        }
        let d = self.open(bytes)?;
        let mut p = d.pages().get(page)?;
        let block = block(&p, &p.objects().get(index)?).ok_or(BLOCKED)?;
        if value == block.text && style == block.style() {
            return Ok(bytes.into());
        }
        let lines = Lines::capture(&p, &[index])?;
        let mut pdf = crate::pdf_index::load(bytes)?;
        let id = structure::page_id(&pdf, page)?;
        let (ordinal, count) = draw_index(&p, index);
        let mut target = PageDraw::locate(&pdf, id, ordinal, count)?;
        let mut resources = overlays::resources(&pdf, id)?;
        let old_name = resource_name(&target)?;
        let source = resources
            .get_deref(b"XObject", &pdf)?
            .as_dict()?
            .get_deref(&old_name, &pdf)?
            .as_stream()?
            .clone();
        if source.dict.get(b"Subtype")?.as_name()? != b"Form"
            || source.dict.has(b"OC")
            || source.dict.has(b"Ref")
        {
            return Err(BLOCKED.into());
        }
        let replacement = match replace_cells(&mut pdf, &source, &block, value, style) {
            Some(id) => id,
            None => self.new_text_form(&mut pdf, &block, value, style)?,
        };
        let name = overlays::resource(&pdf, &mut resources, "XObject", replacement)?;
        pdf.get_dictionary_mut(id)?.set("Resources", resources);
        target
            .data
            .splice(target.draw.call.clone(), format!("/{name} Do").bytes());
        target.commit(&mut pdf, id)?;
        drop_unused(&mut pdf, id, &old_name)?;
        let saved = self.write_structured(pdf, d.pages().len())?;
        {
            let check = self.open(&saved)?;
            let q = check.pages().get(page)?;
            let new = self::block(&q, &q.objects().get(index)?).ok_or(BLOCKED)?;
            let same = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            if same(&new.text) != same(value)
                || (new.size - style.size).abs() > 0.05
                || (block.rows[0].x - new.rows[0].x).abs() > 0.1
                || (block.rows[0].y - new.rows[0].y).abs() > 0.1
            {
                return Err("Il testo salvato è diverso. Verifica il carattere scelto.".into());
            }
        }
        let sel = Selection {
            snapshot: bytes.into(),
            page,
            indices: vec![index],
            grouped: false,
            original_pixels: None,
        };
        self.verify_selection_backdrop(&mut p, &saved, &sel, false)?;
        let saved = lines.follow(self, saved, page)?;
        self.carry_groups(bytes, saved, page, None)
    }
}

#[cfg(test)]
#[test]
fn prefetch_does_not_resolve_form_fonts_until_edit() -> Result<()> {
    use crate::fonts::FONT_LOOKUPS;
    let engine = Engine::load(std::path::Path::new(&std::env::var("PDFIUM_LIB")?))?;
    let mut pdf = Document::load_mem(&engine.blank()?)?;
    let id = structure::page_id(&pdf, 0)?;
    let font = pdf.add_object(dictionary! {
        "Type"=>"Font", "Subtype"=>"Type1", "BaseFont"=>"Helvetica-Bold"
    });
    let form = pdf.add_object(Stream::new(
        dictionary! {
            "Type"=>"XObject", "Subtype"=>"Form",
            "BBox"=>vec![0.into(),0.into(),100.into(),60.into()],
            "Resources"=>dictionary!{"Font"=>dictionary!{"F"=>font}}
        },
        b"BT /F 11 Tf 8 20 Td (Catalog) Tj ET".to_vec(),
    ));
    let contents = pdf.add_object(Stream::new(dictionary! {}, b"q /Label Do Q".to_vec()));
    let page = pdf.get_dictionary_mut(id)?;
    page.set("Contents", contents);
    page.set(
        "Resources",
        dictionary! {"XObject"=>dictionary!{"Label"=>form}},
    );
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes)?;
    let before = FONT_LOOKUPS.get();
    let preview = engine.preview(&bytes, 0)?;
    assert_eq!(FONT_LOOKUPS.get(), before);
    assert!(matches!(&preview.items[0].kind,Kind::Text(s) if s=="Catalog"));
    let (name, size) = preview.items[0].font.as_ref().unwrap();
    assert!(!name.is_empty());
    let resolved = engine.style_at(&bytes, 0, 0)?;
    assert!(FONT_LOOKUPS.get() > before);
    assert_eq!(resolved.face, Typeface::from_name(name));
    assert!((*size - resolved.size).abs() < 0.01);
    Ok(())
}
