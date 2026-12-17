//! Proposte locali su una sola pagina. Nessuna scrittura sul documento di origine.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
pub struct SmartField {
    id: Option<ObjectId>,
    pub label: String,
    pub rect: [f32; 4],
    pub check: bool,
    pub initial: String,
    pub input: String,
}

impl SmartField {
    pub fn native(&self) -> bool {
        self.id.is_some()
    }
    pub fn changed(&self) -> bool {
        self.input != self.initial
    }
    pub fn suggest(&mut self, profile: &crate::esign::Profile, today: &str) -> bool {
        if self.check || !self.initial.is_empty() || !self.input.is_empty() {
            return false;
        }
        let key = self
            .label
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        let value = match key.as_str() {
            "nome" | "nomeecognome" | "nomecognome" | "nominativo" | "fullname" | "name" => {
                &profile.name
            }
            "email" | "mail" | "indirizzoemail" | "postaelettronica" => &profile.email,
            "iniziali" | "initials" => &profile.initials,
            "data" | "dataodierna" | "date" => today,
            _ => return false,
        };
        self.input = value.trim().to_owned();
        !self.input.is_empty()
    }
}

fn touches(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

fn fits(v: &Preview, r: [f32; 4]) -> bool {
    let [x, y, right, top] = v.visible_bounds();
    inside(r) && r[0] >= x && r[1] >= y && r[2] <= right && r[3] <= top
}

// Coordinate dei pixel con origine nell'angolo superiore sinistro.
fn pixels(v: &Preview, [l, b, r, t]: [f32; 4]) -> [usize; 4] {
    let [w, h] = v.size;
    let [x0, y0, x1, y1] = v.visible_bounds();
    let [l, b, r, t] = match v.rotation {
        1 => [b - y0, x1 - r, t - y0, x1 - l],
        2 => [x1 - r, y1 - t, x1 - l, y1 - b],
        3 => [y1 - t, l - x0, y1 - b, r - x0],
        _ => [l - x0, b - y0, r - x0, t - y0],
    };
    let x = w as f32 / v.points[0];
    let y = h as f32 / v.points[1];
    [
        (l * x) as usize,
        (h as f32 - t * y) as usize,
        ((r * x).ceil() as usize).min(w),
        ((h as f32 - b * y).ceil() as usize).min(h),
    ]
}

fn empty(v: &Preview, r: [f32; 4], check: bool) -> bool {
    let [l, t, right, bottom] = pixels(v, r);
    let margin = if check {
        right.saturating_sub(l) / 5
    } else {
        1
    };
    let (l, t, right, bottom) = (
        l + margin,
        t + margin,
        right.saturating_sub(margin),
        bottom.saturating_sub(margin),
    );
    right > l + 2
        && bottom > t + 2
        && (t..bottom).all(|y| {
            let start = 4 * (y * v.size[0] + l);
            v.rgba[start..start + 4 * (right - l)]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[..3].iter().all(|c| *c > 205))
        })
}

fn label_near(items: &[Item], r: [f32; 4], check: bool) -> Option<String> {
    let [l, b, right, t] = r;
    items
        .iter()
        .filter_map(|i| {
            let Kind::Text(s) = &i.kind else { return None };
            let [a, y, z, top] = i.bounds;
            let s = s.trim().trim_end_matches(':').trim();
            if s.is_empty() || s.chars().count() > 90 || !s.chars().any(char::is_alphabetic) {
                return None;
            }
            let dy = ((top + y - b - t) / 2.).abs();
            let gap = if check { a - right } else { l - z };
            let distance = if (-2.0..=45.).contains(&gap) && dy < 10. {
                dy + gap.max(0.)
            } else if !check && (a - l).abs() < 15. && (0.0..=12.).contains(&(y - t)) {
                20. + y - t
            } else {
                return None;
            };
            Some((distance, s))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, s)| s.to_owned())
}

fn discover_static(v: &Preview, occupied: &mut Vec<[f32; 4]>, rows: &mut Vec<SmartField>) {
    if v.items.len() > 5000 || occupied.len() > 2048 {
        return;
    }
    // Considerare prima i tracciati effettivi, poi gli spazi liberi a destra delle etichette.
    for i in v
        .items
        .iter()
        .filter(|i| matches!(i.kind, Kind::Path))
        .chain(v.items.iter().filter(|i| matches!(i.kind, Kind::Text(_))))
    {
        if rows.len() >= 128 {
            break;
        }
        let [l, b, r, t] = i.bounds;
        let (w, h) = (r - l, t - b);
        let (rect, check, label) = match &i.kind {
            Kind::Path if (35.0..=480.).contains(&w) && (0.0..=4.).contains(&h) => {
                ([l + 1., t + 0.5, r - 1., t + 15.], false, None)
            }
            Kind::Path if (8.0..=28.).contains(&w) && (0.8..=1.2).contains(&(h / w)) => {
                (i.bounds, true, None)
            }
            Kind::Path if (40.0..=420.).contains(&w) && (12.0..=34.).contains(&h) => {
                ([l + 2., b + 2., r - 2., t - 2.], false, None)
            }
            Kind::Text(s) => {
                let s = s.trim_end();
                let stem = s.trim_end_matches(['_', '.']);
                let n = s.len() - stem.len();
                let label = stem.trim().trim_end_matches(':').trim();
                if label.chars().count() > 55 || !(5.0..=24.).contains(&h) {
                    continue;
                }
                if n >= 5 {
                    let x = l + w * (stem.chars().count() as f32 / s.chars().count() as f32);
                    (
                        [x + 1., b + 2., r - 1., b + h.max(12.) + 3.],
                        false,
                        (!label.is_empty()).then(|| label.to_owned()),
                    )
                } else if s.ends_with(':') && label.chars().any(char::is_alphabetic) {
                    let y = b - 1.;
                    let x = r + 5.;
                    let top = t + 2.;
                    let end = v
                        .items
                        .iter()
                        .filter(|o| o.bounds[0] > x && o.bounds[1] < top && o.bounds[3] > y)
                        .map(|o| o.bounds[0] - 3.)
                        .fold((x + 180.).min(v.visible_bounds()[2] - 8.), f32::min);
                    ([x, y, end, top], false, Some(label.to_owned()))
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        if !fits(v, rect)
            || (!check && rect[2] - rect[0] < 30.)
            || occupied.iter().any(|o| touches(*o, rect))
        {
            continue;
        }
        let Some(label) = label.or_else(|| label_near(&v.items, rect, check)) else {
            continue;
        };
        if !empty(v, rect, check) {
            continue;
        }
        occupied.push(rect);
        rows.push(SmartField {
            id: None,
            rect,
            label,
            check,
            initial: String::new(),
            input: String::new(),
        });
    }
}

fn form(d: &Document) -> Result<Dictionary> {
    let cat = d.catalog()?;
    if !cat.has(b"AcroForm") {
        return Ok(Dictionary::new());
    }
    let form = d.dereference(cat.get(b"AcroForm")?)?.1.as_dict()?;
    if form.has(b"XFA") || !read_list(d, form, b"CO")?.is_empty() {
        return Err(
            "Questo modulo contiene calcoli o dati dinamici. Usa la compilazione manuale.".into(),
        );
    }
    Ok(form.clone())
}

fn detect(d: &Document, page: i32, v: &Preview) -> Result<Vec<SmartField>> {
    if v.read_only || d.is_encrypted() {
        return Err("Questa pagina è in sola lettura.".into());
    }
    let acro = form(d)?;
    let mut names = HashMap::new();
    for field in read_list(d, &acro, b"Fields")? {
        let dict = d.dereference(&field)?.1.as_dict()?;
        if let Ok(name) = dict.get(b"T") {
            *names.entry(value(name)).or_insert(0usize) += 1;
        }
    }
    let mut counts = HashMap::new();
    let mut occupied = vec![];
    let current = page_id(d, page)?;
    for p in d.get_pages().values() {
        for a in read_list(d, d.get_dictionary(*p)?, b"Annots")? {
            if let Ok(id) = a.as_reference() {
                *counts.entry(id).or_insert(0usize) += 1;
            }
            if *p == current {
                let dict = d.dereference(&a)?.1.as_dict()?;
                if let Some(rect) = rectangle(dict) {
                    occupied.push(rect);
                }
            }
        }
    }
    let mut rows = vec![];
    for f in fields(d, page)? {
        if !f.editable
            || f.radio.is_some()
            || !f.choices.is_empty()
            || f.multiline
            || !fits(v, f.rect)
            || f.name.trim().is_empty()
            || f.name.chars().any(char::is_control)
            || names.get(&f.name) != Some(&1)
            || counts.get(&f.id) != Some(&1)
            || f.value.len() > 1024
        {
            continue;
        }
        // Anche una seconda annotazione sovrapposta renderebbe ambiguo il bersaglio.
        if occupied
            .iter()
            .filter(|o| touches(f.rect, **o))
            .take(2)
            .count()
            != 1
        {
            continue;
        }
        let widget = d.get_dictionary(f.id)?;
        let owner = d.get_dictionary(f.owner)?;
        if widget
            .get(b"P")
            .is_ok_and(|p| p.as_reference().ok() != Some(current))
            || owner.has(b"Parent")
            || (f.id != f.owner && read_list(d, owner, b"Kids")? != [Object::Reference(f.id)])
            || (f.id == f.owner && (widget.has(b"Kids") || widget.has(b"Parent")))
            || [widget, owner].iter().any(|w| w.has(b"AA") || w.has(b"A"))
            || widget
                .get(b"F")
                .and_then(Object::as_i64)
                .unwrap_or_default()
                & (1 | 2 | 32 | 64 | 128 | 512)
                != 0
        {
            continue;
        }
        let initial = if f.check && !f.value.is_empty() {
            "Yes".to_owned()
        } else {
            f.value
        };
        rows.push(SmartField {
            id: Some(f.id),
            rect: f.rect,
            label: f.name,
            check: f.check,
            input: initial.clone(),
            initial,
        });
    }
    discover_static(v, &mut occupied, &mut rows);
    rows.sort_by(|a, b| {
        b.rect[3]
            .total_cmp(&a.rect[3])
            .then(a.rect[0].total_cmp(&b.rect[0]))
    });
    Ok(rows)
}

fn add_widgets(d: &mut Document, page: i32, new: &[&SmartField]) -> Result<()> {
    if new.is_empty() {
        return Ok(());
    }
    let pid = page_id(d, page)?;
    let mut annots = read_list(d, d.get_dictionary(pid)?, b"Annots")?;
    let mut acro = form(d)?;
    let mut list = read_list(d, &acro, b"Fields")?;
    let mut names = HashSet::new();
    for field in &list {
        if let Ok(name) = d.dereference(field)?.1.as_dict()?.get(b"T") {
            names.insert(value(name));
        }
    }
    let dict = |parent: &Dictionary, key: &[u8]| -> Result<Dictionary> {
        if !parent.has(key) {
            return Ok(Dictionary::new());
        }
        Ok(d.dereference(parent.get(key)?)?.1.as_dict()?.clone())
    };
    let mut resources = dict(&acro, b"DR")?;
    let mut fonts = dict(&resources, b"Font")?;
    let mut font = "StudioHelv".to_owned();
    while fonts.has(font.as_bytes()) {
        font.push('_');
    }
    let font_id = d.add_object(dictionary! {
        "Type"=>"Font", "Subtype"=>"Type1",
        "BaseFont"=>"Helvetica", "Encoding"=>"WinAnsiEncoding"
    });
    fonts.set(font.as_bytes(), font_id);
    resources.set("Font", fonts);
    acro.set("DR", resources);
    for f in new {
        let [l, b, r, t] = f.rect;
        let (w, h) = (r - l, t - b);
        let mut name = f.label.replace('.', " ");
        if names.contains(&name) {
            let mut i = 2;
            while names.contains(&format!("{name} {i}")) {
                i += 1;
            }
            name = format!("{name} {i}");
        }
        let mut widget = dictionary! {"Type"=>"Annot","Subtype"=>"Widget","P"=>pid,"Rect"=>array(f.rect),"T"=>string(&name),"F"=>4,"BS"=>dictionary!{"W"=>0}};
        names.insert(name);
        if f.check {
            let off = appearance(d, w, h, String::new());
            let on = appearance(
                d,
                w,
                h,
                format!(
                    "q 0 G 1.4 w 2 2 m {} {} l S 2 {} m {} 2 l S Q",
                    w - 2.,
                    h - 2.,
                    h - 2.,
                    w - 2.
                ),
            );
            widget.set("FT", "Btn");
            widget.set("AS", "Yes");
            widget.set("V", "Yes");
            widget.set("AP", dictionary! {"N"=>dictionary!{"Off"=>off,"Yes"=>on}});
        } else {
            let hex = form_fields::hex(&f.input)?;
            let size = (h * 0.68)
                .min(13.)
                .min((w - 3.) / (f.input.chars().count().max(1) as f32 * 0.68));
            if size < 5. {
                return Err(crate::localized!("Testo troppo lungo per «{}»." => "Text too long for “{}”.", f.label).into());
            }
            let ap = appearance(
                d,
                w,
                h,
                format!(
                    "q 0 g BT /Helv {size} Tf 1 {} Td <{hex}> Tj ET Q",
                    (h - size) * 0.5 + 0.5
                ),
            );
            widget.set("FT", "Tx");
            widget.set("V", string(&f.input));
            widget.set("DA", string(&format!("/{font} 0 Tf 0 g")));
            widget.set("AP", dictionary! {"N"=>ap});
        }
        let id = d.add_object(widget);
        list.push(Object::Reference(id));
        annots.push(Object::Reference(id));
    }
    d.get_dictionary_mut(pid)?.set("Annots", annots);
    acro.set("Fields", list);
    let id = d.add_object(acro);
    d.catalog_mut()?.set("AcroForm", id);
    Ok(())
}

fn verify(v: &Preview, size: [usize; 2], rgba: &[u8], rows: &[SmartField]) -> Result<()> {
    if v.size != size || v.rgba.len() != rgba.len() {
        return Err("Dimensioni di pagina cambiate.".into());
    }
    let mut allowed = vec![false; rgba.len() / 4];
    for f in rows.iter().filter(|r| r.changed()) {
        let [l, b, r, t] = f.rect;
        let [x, y, right, bottom] = pixels(v, [l - 1., b - 1., r + 1., t + 1.]);
        for line in y..bottom {
            allowed[line * size[0] + x..line * size[0] + right].fill(true);
        }
    }
    if v.rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba.as_chunks::<4>().0.iter())
        .zip(allowed)
        .any(|((a, b), ok)| !ok && a != b)
    {
        return Err(
            "L’anteprima altera un’altra zona della pagina. Il PDF è rimasto invariato.".into(),
        );
    }
    Ok(())
}

impl Engine {
    pub fn recognize_fields(&self, bytes: &[u8], page: i32) -> Result<Vec<SmartField>> {
        let v = self.preview(bytes, page)?;
        detect(&crate::pdf_index::load(bytes)?, page, &v)
    }

    pub fn fill_recognized(
        &self,
        bytes: &[u8],
        page: i32,
        rows: &[SmartField],
    ) -> Result<Snapshot> {
        let v = self.preview(bytes, page)?;
        let mut d = crate::pdf_index::load(bytes)?;
        let expected = detect(&d, page, &v)?;
        if rows.len() != expected.len()
            || rows.iter().zip(&expected).any(|(a, b)| {
                a.id != b.id
                    || a.label != b.label
                    || a.rect != b.rect
                    || a.check != b.check
                    || a.initial != b.initial
            })
        {
            return Err("I campi sono cambiati. Ripeti il riconoscimento.".into());
        }
        let fields = fields(&d, page)?;
        let mut new = vec![];
        if !rows.iter().any(SmartField::changed) {
            return Err("Compila almeno un campo.".into());
        }
        for f in rows.iter().filter(|r| r.changed()) {
            if f.input.len() > 1024
                || f.input.chars().any(char::is_control)
                || (f.check && !matches!(f.input.as_str(), "" | "Yes"))
            {
                return Err("Valore del campo non valido.".into());
            }
            if let Some(id) = f.id {
                let field = fields
                    .iter()
                    .find(|f| f.id == id && f.editable)
                    .ok_or("Campo non disponibile.")?;
                form_fields::set_value(&mut d, field, &f.input)?;
            } else {
                new.push(f);
            }
        }
        add_widgets(&mut d, page, &new)?;
        let next = self.write_structured(d, v.pages)?;
        let (size, rgba) = self.draft_bitmap(&next, page)?;
        verify(&v, size, &rgba, rows)?;
        Ok(next)
    }
}
