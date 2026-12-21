//! Modifica sul foglio. Il PDF temporaneo è anche quello che verrà confermato.
//! I fotogrammi senza cambiamenti riutilizzano la texture e i dati dei caratteri.
use super::*;
use studio_pdf::{Alignment, InlineStyle, LineGeometry, ListKind, Paragraph, ParagraphEdit};

#[path = "live_navigation.rs"]
pub(super) mod navigation;

pub(super) fn editor_id() -> Id {
    Id::new("riga-in-modifica")
}

// A queued draft only belongs to this editor and this immutable revision.
#[derive(Clone, PartialEq)]
struct DraftKey {
    text: String,
    style: TextStylePdf,
    marks: [bool; 3],
    highlight_rgb: [u8; 3],
    paragraph: Option<Paragraph>,
}
#[derive(Clone)]
struct Draft {
    key: DraftKey,
    rendered: std::result::Result<Rendered, String>,
    failure: Option<studio_pdf::Incident>,
    alternative: Option<Typeface>,
}

#[derive(Clone)]
struct Rendered {
    substitute: Option<Typeface>,
    bytes: Snapshot,
    layout: LineGeometry,
    texture: Option<TextureHandle>,
}

struct Checking {
    key: DraftKey,
    page: i32,
    data: std::sync::Weak<[u8]>,
    rx: std::sync::mpsc::Receiver<(Draft, Option<ColorImage>)>,
}

impl Checking {
    fn same(&self, doc: &Document) -> bool {
        self.page == doc.page && self.data.ptr_eq(&Arc::downgrade(doc.history.current()))
    }
}

struct CheckingGuard(Arc<std::sync::atomic::AtomicBool>);
impl Drop for CheckingGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release)
    }
}

impl Draft {
    fn verified(&self) -> Result<Option<Snapshot>> {
        match &self.rendered {
            Ok(r) => Ok(Some(r.bytes.clone())),
            Err(message) => Err(match self.failure {
                Some(code) => code.classify(message.clone()),
                None => message.clone().into(),
            }),
        }
    }
}

pub(super) struct Edit {
    at: EditAt,
    pub(super) fragments: Vec<(usize, String)>,
    old: String,
    original_style: TextStylePdf,
    original_layout: LineGeometry,
    pub(super) new: String,
    pub(super) marks: [bool; 3],
    pub(super) highlight_rgb: [u8; 3],
    focus: bool,
    selection: Option<std::ops::Range<usize>>,
    draft: Option<Draft>,
    quiet: Option<(DraftKey, f64)>,
    checking: Option<Checking>,
    paragraph: Option<Paragraph>,
}

impl Edit {
    pub(super) fn persisted(&self, style: TextStylePdf) -> super::session::SavedEdit {
        super::session::SavedEdit {
            at: match self.at {
                EditAt::Existing(index) => super::session::SavedAt::Existing(index),
                EditAt::New(point) => super::session::SavedAt::New(point),
            },
            fragments: self.fragments.iter().map(|(i, _)| *i).collect(),
            old: self.old.clone(),
            new: self.new.clone(),
            original_style: super::session::SavedStyle::capture(self.original_style),
            style: super::session::SavedStyle::capture(style),
            marks: self.marks,
            highlight_rgb: (self.highlight_rgb != studio_pdf::HIGHLIGHT_RGB)
                .then_some(self.highlight_rgb),
            paragraph: self.paragraph.clone(),
        }
    }

    pub(super) fn resume(
        saved: &super::session::SavedEdit,
        engine: &Engine,
        doc: &Document,
    ) -> Result<Self> {
        let mut fragments = vec![];
        let (at, style, layout) = match saved.at {
            super::session::SavedAt::Existing(index) => {
                let preview = engine.preview(doc.history.current(), doc.page)?;
                let mut geometry = engine.line_geometry(doc.history.current(), doc.page, index)?;
                if !saved.fragments.is_empty() {
                    let line = engine
                        .fragment_lines(doc.history.current(), doc.page, &preview.items)?
                        .into_iter()
                        .find(|line| {
                            line.indices == saved.fragments
                                && line.indices[0] == index
                                && line.text == saved.old
                        })
                        .ok_or(crate::language::tr(
                            "I frammenti della riga non corrispondono alla bozza.",
                        ))?;
                    fragments = Self::parts(&line, &preview.items, &mut geometry)?;
                } else if !matches!(preview.items.get(index).map(|item| &item.kind), Some(Kind::Text(text)) if text == &saved.old)
                {
                    return Err(crate::language::tr(
                        "La riga della bozza non corrisponde alla sessione conservata.",
                    )
                    .into());
                }
                (
                    EditAt::Existing(index),
                    engine.style_at(doc.history.current(), doc.page, index)?,
                    geometry,
                )
            }
            super::session::SavedAt::New(point) => {
                if !point
                    .iter()
                    .all(|value| value.is_finite() && value.abs() < 100_000.)
                {
                    return Err(crate::language::tr("Posizione della bozza non valida.").into());
                }
                let style = saved.original_style.restore()?;
                (
                    EditAt::New(point),
                    style,
                    studio_pdf::LineGeometry::blank(point, style.size),
                )
            }
        };
        let mut edit = Self::start(at, &saved.old, style, layout);
        edit.fragments = fragments;
        edit.new = saved.new.clone();
        edit.marks = saved.marks;
        edit.highlight_rgb = saved.highlight_rgb.unwrap_or(studio_pdf::HIGHLIGHT_RGB);
        if let Some(options) = &saved.paragraph {
            if !options.width.is_finite()
                || !(4.0..=100_000.).contains(&options.width)
                || !options.valid_spacing()
                || !options.valid_runs(saved.new.chars().count())
                || options.following.len() > 127
            {
                return Err(crate::language::tr(
                    "Dimensioni del paragrafo non valide nella bozza.",
                )
                .into());
            }
            if !options.following.is_empty() {
                let preview = engine.preview(doc.history.current(), doc.page)?;
                if !matches!(at,EditAt::Existing(_)) || options.following.iter().any(|(i,s)|
                   !matches!(preview.items.get(*i).map(|o|&o.kind), Some(Kind::Text(t)) if t==s)) {
                    return Err(crate::language::tr("Le righe del paragrafo non corrispondono alla bozza.").into());
                }
            }
            edit.paragraph = Some(options.clone());
        }
        Ok(edit)
    }

    pub(super) fn start(at: EditAt, text: &str, style: TextStylePdf, layout: LineGeometry) -> Self {
        Self {
            at,
            fragments: vec![],
            old: text.to_owned(),
            new: text.to_owned(),
            marks: layout.marks,
            highlight_rgb: layout.highlight_rgb,
            original_style: style,
            original_layout: layout,
            focus: true,
            selection: None,
            draft: None,
            quiet: None,
            checking: None,
            paragraph: None,
        }
    }

    pub(super) fn parts(
        line: &studio_pdf::text_fragments::FragmentLine,
        items: &[Item],
        geometry: &mut LineGeometry,
    ) -> Result<Vec<(usize, String)>> {
        let mut parts = vec![];
        geometry.bounds = line.bounds;
        let mut stops = Vec::new();
        let mut remaining = line.text.as_str();
        for (pos, &i) in line.indices.iter().enumerate() {
            let item = &items[i];
            let Kind::Text(s) = &item.kind else {
                return Err(crate::language::tr("Riga non disponibile.").into());
            };
            parts.push((i, s.clone()));
            let x = item.bounds[0];
            if pos > 0 && !remaining.starts_with(s) && remaining.starts_with(' ') {
                stops.push((x + items[line.indices[pos - 1]].bounds[2]) * 0.5);
                remaining = &remaining[1..];
            }
            if let Some(tail) = remaining.strip_prefix(s) {
                remaining = tail;
                let count = s.chars().count();
                for k in 0..count {
                    stops.push(x + (item.bounds[2] - x) * k as f32 / count as f32);
                }
            }
        }
        stops.push(line.bounds[2]);
        let length = line.text.chars().count();
        if stops.len() != length + 1 || !stops.windows(2).all(|s| s[1] >= s[0]) {
            stops = (0..=length)
                .map(|n| {
                    line.bounds[0]
                        + (line.bounds[2] - line.bounds[0]) * n as f32 / length.max(1) as f32
                })
                .collect();
        }
        geometry.stops = stops;
        Ok(parts)
    }

    fn unchanged(&self, style: TextStylePdf) -> bool {
        (matches!(self.at, EditAt::New(_)) && self.new.trim().is_empty())
            || (self.old == self.new
                && self.original_style == style
                && self.marks == self.original_layout.marks
                && (!self.marks[0] || self.highlight_rgb == self.original_layout.highlight_rgb)
                && self.paragraph.as_ref().is_none_or(|o| {
                    o.following.is_empty()
                        && o.alignment == Alignment::Left
                        && o.spans.is_empty()
                        && o.list == ListKind::None
                        && o.indent == 0.
                        && o.first_indent == 0.
                        && o.right_indent == 0.
                        && o.width
                            >= self.original_layout.bounds[2]
                                - self.original_layout.anchor[0]
                                - 0.01
                }))
    }

    fn key(&self, style: TextStylePdf) -> DraftKey {
        DraftKey {
            text: self.new.clone(),
            style,
            marks: self.marks,
            highlight_rgb: self.highlight_rgb,
            paragraph: self.paragraph.clone(),
        }
    }

    fn matches(&self, d: &DraftKey, style: TextStylePdf) -> bool {
        d.text == self.new
            && d.style == style
            && d.marks == self.marks
            && d.highlight_rgb == self.highlight_rgb
            && d.paragraph == self.paragraph
    }

    fn layout(&self) -> &LineGeometry {
        self.draft
            .as_ref()
            .and_then(|d| d.rendered.as_ref().ok())
            .map_or(&self.original_layout, |r| &r.layout)
    }

    pub(super) fn texture(&self) -> Option<&TextureHandle> {
        self.draft
            .as_ref()?
            .rendered
            .as_ref()
            .ok()
            .and_then(|r| r.texture.as_ref())
    }

    pub(super) fn problem(&self) -> Option<&str> {
        self.draft
            .as_ref()?
            .rendered
            .as_ref()
            .err()
            .map(String::as_str)
    }

    /// Si parte sempre dal documento originale, anche cambiando più volte lo stile.
    fn revision(
        &self,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
    ) -> Result<(Snapshot, LineGeometry)> {
        let source = doc.history.current();
        let page = doc.page;
        if let Some((first, rest)) = self.fragments.split_first() {
            if self.new.trim().is_empty() && self.paragraph.is_none() {
                let mut indices: Vec<_> = self.fragments.iter().map(|(i, _)| *i).collect();
                indices.sort_unstable();
                let selection = engine.select_items(source, page, &indices)?;
                return Ok((
                    engine.remove(source, &selection)?,
                    LineGeometry::blank(self.original_layout.anchor, style.size),
                ));
            }
            let mut options = self.paragraph.clone().unwrap_or_else(|| Paragraph::new(4.));
            options.following.extend_from_slice(rest);
            let edit = ParagraphEdit {
                options: &options,
                original: Some((first.0, &first.1)),
                anchor: self.original_layout.anchor,
                text: &self.new,
                style,
                marks: self.marks,
                highlight_rgb: self.highlight_rgb,
            };
            return if self.paragraph.is_some() {
                engine.edit_paragraph(source, page, edit)
            } else {
                engine.edit_fragment_line(source, page, edit)
            };
        }
        if let Some(options) = &self.paragraph {
            let original = match self.at {
                EditAt::New(_) => None,
                EditAt::Existing(i) => Some((i, self.old.as_str())),
            };
            return engine.edit_paragraph(
                source,
                page,
                ParagraphEdit {
                    options,
                    original,
                    anchor: self.original_layout.anchor,
                    text: &self.new,
                    style,
                    marks: self.marks,
                    highlight_rgb: self.highlight_rgb,
                },
            );
        }
        let (mut bytes, index) = match self.at {
            EditAt::Existing(i) if self.new.trim().is_empty() => {
                let selection = engine.select_item(source, page, i)?;
                let blank = engine.remove(source, &selection)?;
                return Ok((
                    blank,
                    LineGeometry::blank(self.original_layout.anchor, style.size),
                ));
            }
            EditAt::Existing(i) => {
                let bytes = if self.old == self.new && style == self.original_style {
                    source.clone()
                } else {
                    engine.edit_line(source, page, i, &self.new, style)?
                };
                let index = if self.original_style.face == style.face
                    || engine.is_text_form(source, page, i)?
                {
                    i
                } else {
                    engine
                        .object_count(&bytes, page)?
                        .checked_sub(1)
                        .ok_or(crate::language::tr("Riga assente."))?
                };
                (bytes, index)
            }
            EditAt::New(xy) => {
                let bytes = engine.insert_text(source, page, xy, &self.new, style)?;
                let index = engine
                    .object_count(&bytes, page)?
                    .checked_sub(1)
                    .ok_or(crate::language::tr("Riga assente."))?;
                (bytes, index)
            }
        };
        let layout = engine.line_geometry(&bytes, page, index)?;
        if self.marks != layout.marks
            || (self.marks[0] && layout.highlight_rgb != self.highlight_rgb)
        {
            bytes = engine.set_colored_line_marks(
                bytes,
                page,
                index,
                self.marks,
                self.highlight_rgb,
            )?;
        }
        Ok((bytes, layout))
    }

    /// L'anteprima e Invio, anche nello stesso fotogramma, provano gli
    /// stessi byte. La selezione e lo stile salvato nella bozza restano
    /// quelli del PDF finché l'utente non conferma la modifica.
    pub(super) fn revision_with_font(
        &self,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
    ) -> Result<(Snapshot, LineGeometry, Option<Typeface>)> {
        let original = || {
            self.revision(engine, doc, style)
                .map(|(bytes, layout)| (bytes, layout, None))
        };
        if (self.new == self.old && self.fragments.is_empty())
            || self.new.trim().is_empty()
            || self.new.chars().count() > 8192
            || style.face != self.original_style.face
            || (!matches!(style.face, Typeface::Original(_) | Typeface::Document(_))
                && (matches!(style.face, Typeface::System(_))
                    || !self.old.chars().any(|c| c as u32 > 255)
                    || !self.new.chars().any(|c| c as u32 > 255)))
            || [&self.old, &self.new].iter().any(|text| {
                text.contains('\u{fffd}') || studio_pdf::fonts::has_private_symbols(text)
            })
        {
            return original();
        }
        // Un font riconosciuto può essere incorporato solo in parte. Se
        // il PDF può scrivere il nuovo testo col suo font, lo conserviamo.
        let mut failure = None;
        if let Typeface::Document(id) = style.face {
            match original() {
                Ok(revision) => return Ok(revision),
                Err(err) => {
                    let message = err.to_string();
                    let unavailable = studio_pdf::fonts::installed()
                        .get(id as usize)
                        .and_then(|f| f.unavailable);
                    if !message.starts_with(crate::language::tr("Font incorporato incompleto."))
                        && unavailable != Some(message.as_str())
                    {
                        return Err(err);
                    }
                    failure = Some(err);
                }
            }
        }
        // Non basta che il nome sia nel catalogo. La revisione verifica i
        // glifi e l'incorporabilità, rilegge il PDF e controlla lo sfondo.
        for face in Self::font_candidates(style.face, true) {
            if face == style.face {
                continue;
            }
            if let Ok((bytes, layout)) = self.revision(engine, doc, TextStylePdf { face, ..style })
            {
                return Ok((bytes, layout, Some(face)));
            }
        }
        match failure {
            Some(err) => Err(err),
            None => original(),
        }
    }

    pub(super) fn substitute(&self) -> Option<Typeface> {
        self.draft.as_ref()?.rendered.as_ref().ok()?.substitute
    }

    pub(super) fn finish(
        &self,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
    ) -> Result<Option<Snapshot>> {
        if self.unchanged(style) {
            return Ok(None);
        }
        if let Some(draft) = self.draft.as_ref().filter(|d| self.matches(&d.key, style)) {
            return draft.verified();
        }
        // Return during verification must not race a second rewrite. The
        // background thread sends the bytes before touching the GUI.
        if let Some(job) = self
            .checking
            .as_ref()
            .filter(|job| job.same(doc) && self.matches(&job.key, style))
        {
            if let Ok((draft, _)) = job.rx.recv() {
                return draft.verified();
            }
        }
        Ok(Some(self.revision_with_font(engine, doc, style)?.0))
    }

    pub(super) fn update(
        &mut self,
        ctx: &Context,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
        reader: &studio_pdf::worker::PageReader,
    ) {
        let large = doc.history.current().len() >= 8 << 20;
        if let Some(job) = self.checking.take() {
            match job.rx.try_recv() {
                Ok((draft, bitmap)) if job.same(doc) && self.matches(&draft.key, style) => {
                    self.install(ctx, draft, bitmap);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => self.checking = Some(job),
                _ => {}
            }
        }
        if self.unchanged(style) {
            self.quiet = None;
            self.draft = None;
            return;
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|d| self.matches(&d.key, style))
        {
            return;
        }
        self.draft = None;
        if large {
            let now = ctx.input(|i| i.time);
            if self
                .quiet
                .as_ref()
                .is_none_or(|(key, _)| !self.matches(key, style))
            {
                self.quiet = Some((self.key(style), now + 0.28));
            }
            if self.checking.is_some() {
                return;
            }
            let until = self.quiet.as_ref().unwrap().1;
            if now < until {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(until - now));
                return;
            }
            let busy = ctx.data_mut(|d| {
                d.get_temp_mut_or_default::<Arc<std::sync::atomic::AtomicBool>>(Id::new(
                    "verifica-bozza-testo",
                ))
                .clone()
            });
            if busy.swap(true, std::sync::atomic::Ordering::AcqRel) {
                ctx.request_repaint_after(std::time::Duration::from_millis(80));
                return;
            }
            let guard = CheckingGuard(busy);
            let work = self.frozen();
            let data = doc.history.current().clone();
            let page = doc.page;
            let access = engine.read_access(&data);
            let context = ctx.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let reader = reader.clone();
            let job = Checking {
                key: self.key(style),
                page,
                data: Arc::downgrade(&data),
                rx,
            };
            if std::thread::Builder::new()
                .name("Verifica testo".into())
                .spawn(move || {
                    if let Ok(engine) = library().and_then(|path| Engine::load(&path)) {
                        if let Some(access) = access {
                            access.attach(&engine)
                        }
                        let mut source = Document::new("", data);
                        source.page = page;
                        let result = reader.draft_scope(source.history.current(), || {
                            work.render(&engine, &source, style)
                        });
                        let _ = tx.send(result);
                    }
                    drop(tx);
                    drop(guard);
                    context.request_repaint();
                })
                .is_ok()
            {
                self.checking = Some(job);
                return;
            }
        }
        let (draft, bitmap) = self.render(engine, doc, style);
        self.install(ctx, draft, bitmap);
    }

    fn install(&mut self, ctx: &Context, mut draft: Draft, bitmap: Option<ColorImage>) {
        if let (Ok(r), Some(bitmap)) = (&mut draft.rendered, bitmap) {
            r.texture =
                Some(ctx.load_texture("Pagina in modifica", bitmap, TextureOptions::LINEAR));
        }
        self.quiet = None;
        self.draft = Some(draft);
        if self.paragraph.is_some() {
            ctx.request_repaint();
        }
    }

    fn render(
        &self,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
    ) -> (Draft, Option<ColorImage>) {
        let mut bitmap = None;
        let result =
            self.revision_with_font(engine, doc, style)
                .and_then(|(bytes, layout, substitute)| {
                    let (size, rgba) = engine.draft_bitmap(&bytes, doc.page)?;
                    bitmap = Some(ColorImage::from_rgba_unmultiplied(size, &rgba));
                    Ok(Rendered {
                        substitute,
                        bytes,
                        layout,
                        texture: None,
                    })
                });
        let alternative = result.as_ref().err().and_then(|error| {
            let message = error.to_string().to_lowercase();
            [
                "font",
                "caratter",
                "non si rilegge",
                "riga salvata",
                "character",
                "read back",
                "saved line",
            ]
            .iter()
            .any(|token| message.contains(token))
            .then(|| self.compatible_face(engine, doc, style))
            .flatten()
        });
        (
            Draft {
                key: self.key(style),
                alternative,
                // L'anteprima non propone rapporti. Solo una conferma fallita può farlo.
                failure: result
                    .as_ref()
                    .err()
                    .and_then(|e| studio_pdf::Incident::from_error(e.as_ref())),
                rendered: result.map_err(|e| e.to_string()),
            },
            bitmap,
        )
    }

    fn line_rect(&self, canvas: &Canvas, style: TextStylePdf) -> Rect {
        let layout = self.layout();
        let [x, y] = layout.anchor;
        let left = layout.stops.first().copied().unwrap_or(x);
        let right = layout.stops.last().copied().unwrap_or(x);
        let mut r = canvas.screen([left, y - style.size * 0.24, right, y + style.size * 0.87]);
        r = r.union(canvas.screen(layout.bounds));
        r.max.x = r.max.x.max(r.min.x + 14.);
        r
    }

    /// egui gestisce tastiera, mouse, composizione e appunti. I glifi visibili
    /// vengono disegnati una volta sola da PDFium, anche su sfondi colorati.
    pub(super) fn input(
        &mut self,
        ui: &mut Ui,
        canvas: &Canvas,
        style: TextStylePdf,
        action: &mut Option<Action>,
    ) -> egui::text_edit::TextEditOutput {
        let rect = self.line_rect(canvas, style);
        // Il PDF ruotato rimane nella sua posizione. Un editor orizzontale
        // sopra o sotto il riquadro rende leggibili cursore e selezione.
        let sideways = canvas.rotation != 0;
        let mut input_rect = rect.expand2(vec2(0., 2.));
        if sideways {
            let frame = canvas.rect.intersect(ui.clip_rect());
            let w = (frame.width() - 34.).clamp(65., 520.);
            let l = rect.center().x.clamp(
                frame.left() + w * 0.5 + 9.,
                (frame.right() - w * 0.5 - 18.).max(frame.left() + w * 0.5 + 9.),
            ) - w * 0.5;
            let y = if rect.bottom() + 50. <= frame.bottom() {
                rect.bottom() + 9.
            } else {
                (rect.top() - 41.).max(frame.top() + 9.)
            };
            input_rect = Rect::from_min_size(pos2(l, y), vec2(w, 27.));
        }
        input_rect.max.x += 14.;
        let id = editor_id();
        let navigate = self.tab_allowed();
        if self.focus {
            if navigate {
                ui.scroll_to_rect(rect.expand2(vec2(12., 56.)), None);
            }
            egui::text_edit::TextEditState::default().store(ui.ctx(), id);
        }
        let font = FontId::proportional(if sideways {
            15.
        } else {
            (style.size * canvas.scale).clamp(7., 256.)
        });
        let positions: Vec<_> = self
            .layout()
            .stops
            .iter()
            .map(|x| canvas.rect.left() + (x - canvas.origin.x) * canvas.scale - rect.left())
            .collect();
        let precise = self.quiet.is_none();
        let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, _: f32| {
            let mut galley =
                ui.painter()
                    .layout_no_wrap(buf.as_str().to_string(), font.clone(), INK);
            let g = Arc::make_mut(&mut galley);
            if let Some(placed) = g.rows.first_mut() {
                let row = Arc::make_mut(&mut placed.row);
                if !sideways && precise && row.glyphs.len() + 1 == positions.len() {
                    for (glyph, x) in row.glyphs.iter_mut().zip(positions.windows(2)) {
                        glyph.pos.x = x[0];
                        glyph.advance_width = x[1] - x[0];
                    }
                    row.size.x = *positions.last().unwrap();
                    g.rect.max.x = g.rect.min.x + row.size.x;
                }
            }
            galley
        };
        let mut out = ui
            .scope_builder(UiBuilder::new().max_rect(input_rect), |ui| {
                ui.set_opacity(0.);
                TextEdit::singleline(&mut self.new)
                    .lock_focus(navigate)
                    .id(id)
                    .layouter(&mut layouter)
                    .font(font.clone())
                    .desired_width(input_rect.width())
                    .clip_text(sideways)
                    .margin(Vec2::ZERO)
                    .frame(false)
                    .show(ui)
            })
            .inner;
        if self.focus {
            out.response.request_focus();
            let end = text::CCursor::new(self.new.chars().count());
            let selection = if self.old == self.new {
                text::CCursorRange::two(text::CCursor::new(0), end)
            } else {
                text::CCursorRange::one(end)
            };
            out.cursor_range = Some(selection);
            out.state.cursor.set_char_range(Some(selection));
            out.state.clone().store(ui.ctx(), id);
            self.focus = false;
        } else if action.is_none()
            && out.response.clicked_elsewhere()
            && ui.rect_contains_pointer(ui.clip_rect())
            && ui.input(|i| i.pointer.primary_clicked())
            && !Popup::is_any_open(ui.ctx())
        {
            *action = Some(Action::Replace);
        } else if !ui.ctx().wants_keyboard_input()
            && !Popup::is_any_open(ui.ctx())
            && !ui.input(|i| i.pointer.any_down())
        {
            out.response.request_focus();
        }
        out
    }

    pub(super) fn paint(
        &self,
        p: &Painter,
        canvas: &Canvas,
        style: TextStylePdf,
        out: &egui::text_edit::TextEditOutput,
    ) {
        let p = p.with_clip_rect(p.clip_rect().intersect(canvas.rect));
        let mut rect = self.line_rect(canvas, style);
        let invalid = self.problem().is_some();
        if canvas.rotation != 0 {
            let color = if invalid { RED } else { BLUE };
            p.rect_stroke(
                rect.expand(3.),
                2,
                Stroke::new(1_f32, color),
                StrokeKind::Outside,
            );
            let area = out.response.rect.expand(5.);
            p.rect_filled(area, 6, WHITE);
            p.rect_stroke(area, 6, Stroke::new(1_f32, color), StrokeKind::Inside);
            let p = p.with_clip_rect(p.clip_rect().intersect(area.shrink(2.)));
            p.galley(out.galley_pos, out.galley.clone(), INK);
            if let Some(range) = out.cursor_range {
                let x =
                    |i| out.galley_pos.x + out.galley.pos_from_cursor(text::CCursor::new(i)).left();
                let (a, b) = (x(range.primary.index), x(range.secondary.index));
                if range.is_empty() {
                    p.vline(a, out.response.rect.y_range(), Stroke::new(1.5_f32, BLUE));
                } else {
                    p.rect_filled(
                        Rect::from_two_pos(
                            pos2(a, out.response.rect.top()),
                            pos2(b, out.response.rect.bottom()),
                        ),
                        0,
                        Color32::from_rgba_unmultiplied(44, 119, 215, 56),
                    );
                }
            }
            return;
        }
        let provisional = self.quiet.is_some();
        if invalid || provisional {
            // Una stringa non rappresentabile rimane correggibile, senza entrare nel PDF.
            rect = rect.union(out.galley.rect.translate(out.galley_pos.to_vec2()));
            p.rect_filled(rect.expand(2.), 1, WHITE);
            p.galley(out.galley_pos, out.galley.clone(), INK);
        }
        p.rect_stroke(
            rect.expand(3.),
            2,
            Stroke::new(1_f32, if invalid { RED } else { BLUE }),
            StrokeKind::Outside,
        );
        if let Some(range) = out.cursor_range {
            let x = |i: usize| {
                if !invalid && !provisional {
                    if let Some(x) = self.layout().stops.get(i) {
                        return canvas.rect.left() + (x - canvas.origin.x) * canvas.scale;
                    }
                }
                out.galley_pos.x + out.galley.pos_from_cursor(text::CCursor::new(i)).left()
            };
            let (a, b) = (x(range.primary.index), x(range.secondary.index));
            if range.is_empty() {
                p.vline(a, rect.y_range(), Stroke::new(1.6_f32, BLUE));
            } else {
                let selection =
                    Rect::from_min_max(pos2(a.min(b), rect.top()), pos2(a.max(b), rect.bottom()));
                p.rect_filled(
                    selection,
                    0,
                    Color32::from_rgba_unmultiplied(44, 119, 215, 56),
                );
            }
        }
    }
}

impl Edit {
    pub(super) fn is_paragraph(&self) -> bool {
        self.paragraph.is_some() || self.old.contains('\n')
    }

    pub(super) fn alternative(&self) -> Option<Typeface> {
        self.draft.as_ref()?.alternative
    }

    /// Prima di suggerire un carattere riproviamo l'intera scrittura su una
    /// copia, inclusi i controlli di rilettura. La scelta resta all'utente.
    fn compatible_face(
        &self,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
    ) -> Option<Typeface> {
        if self.new.chars().count() > 8192 || studio_pdf::fonts::has_private_symbols(&self.new) {
            return None;
        }
        Self::font_candidates(style.face, false)
            .into_iter()
            .find(|&face| {
                face != style.face
                    && self
                        .revision(engine, doc, TextStylePdf { face, ..style })
                        .is_ok()
            })
    }

    fn font_candidates(current: Typeface, automatic: bool) -> Vec<Typeface> {
        let mut choices = Vec::new();
        let name = current.label().to_ascii_lowercase();
        let bold = current.bold() || name.contains("bold");
        let italic = current.italic() || name.contains("italic") || name.contains("oblique");
        if let Typeface::Document(id) = current {
            choices.push(Typeface::System(id));
        }
        let base = if current.label().contains("Times") {
            Typeface::Times
        } else if current.label().contains("Courier") {
            Typeface::Courier
        } else {
            Typeface::Regular
        };
        if !automatic {
            choices.push(base.with_traits(bold, italic));
        }
        for family in [
            "Arial",
            "Times New Roman",
            "Verdana",
            "Arial Unicode MS",
            "Noto Sans",
            "DejaVu Sans",
        ] {
            if let Some(font) = studio_pdf::fonts::installed()
                .iter()
                .filter(|f| f.family == family && f.unavailable.is_none())
                .min_by_key(|f| (f.bold != bold, f.italic != italic))
            {
                let face = Typeface::System(font.id);
                if !choices.contains(&face) {
                    choices.push(face);
                }
            }
            if automatic && family == "Arial" {
                choices.push(Typeface::Regular.with_traits(bold, italic));
            }
        }
        choices
    }

    pub(super) fn enable_paragraph(&mut self, page_width: f32) {
        let x = self.original_layout.anchor[0];
        let room = (page_width - x).max(4.);
        let original = self.original_layout.bounds[2] - x;
        let width = (room - 24.).max(original).clamp(4., room);
        self.paragraph.get_or_insert_with(|| Paragraph::new(width));
        self.focus = true;
    }

    fn next_row<'a>(&self, view: &'a View) -> Option<(usize, &'a str)> {
        let EditAt::Existing(first) = self.at else {
            return None;
        };
        let following = &self.paragraph.as_ref()?.following;
        if !self.fragments.is_empty() || following.len() >= 127 {
            return None;
        }
        let last = following.last().map_or(first, |(i, _)| *i);
        let reference = view.items.get(last)?;
        let size = reference.font.as_ref()?.1;
        view.items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let Kind::Text(s) = &item.kind else {
                    return None;
                };
                let delta = reference.bounds[3] - item.bounds[3];
                if i == first
                    || following.iter().any(|(index, _)| *index == i)
                    || s.trim().is_empty()
                    || delta < size * 0.55
                    || delta > size * 3.5
                    || (item.bounds[0] - reference.bounds[0]).abs() > size * 2.
                    || (item.font.as_ref()?.1 - size).abs() > size * 0.3
                {
                    return None;
                }
                Some((i, s.as_str(), delta))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(i, s, _)| (i, s))
    }

    // Preavviso non distruttivo. Nessuna riga esterna alla selezione verrà
    // spostata per fare spazio, anche se la colonna attraversa una seconda riga.
    fn column_meets_text(&self, view: &View) -> bool {
        let Some(options) = self.paragraph.as_ref() else {
            return false;
        };
        if self.texture().is_none() {
            return false;
        }
        let [left, bottom, right, top] = self.layout().bounds;
        view.items.iter().enumerate().any(|(index, item)| {
            let [l, b, r, t] = item.bounds;
            matches!(item.kind, Kind::Text(_))
                && !matches!(self.at,EditAt::Existing(i) if i==index)
                && !self.fragments.iter().any(|(i, _)| *i == index)
                && !options.following.iter().any(|(i, _)| *i == index)
                && l < right
                && r > left
                && b < top
                && t > bottom
        })
    }

    pub(super) fn selected_format(&self, base: InlineStyle) -> InlineStyle {
        match (&self.paragraph, &self.selection) {
            (Some(p), Some(range)) if range.len() < self.new.chars().count() => {
                p.style_at(range.start, base)
            }
            _ => base,
        }
    }

    pub(super) fn apply_format(
        &mut self,
        base: InlineStyle,
        before: InlineStyle,
        after: InlineStyle,
    ) -> bool {
        let Some(options) = self.paragraph.as_mut() else {
            return false;
        };
        let len = self.new.chars().count();
        let range = self
            .selection
            .clone()
            .filter(|r| r.end <= len && !r.is_empty())
            .unwrap_or(0..len);
        let partial = range.len() < len;
        if !partial && options.spans.is_empty() {
            return false;
        }
        let mut paints = options.styles(len, base);
        for target in &mut paints[range] {
            if before.style.face != after.style.face {
                target.style.face = after.style.face;
            }
            if before.style.size != after.style.size {
                target.style.size = after.style.size;
            }
            if before.style.rgb != after.style.rgb {
                target.style.rgb = after.style.rgb;
            }
            if before.highlight_rgb != after.highlight_rgb || (!before.marks[0] && after.marks[0]) {
                target.highlight_rgb = after.highlight_rgb;
            }
            for i in 0..3 {
                if before.marks[i] != after.marks[i] {
                    target.marks[i] = after.marks[i];
                }
            }
        }
        options.set_styles(&paints, if partial { base } else { after });
        partial
    }

    // Un blocco già composto conserva le sue righe e le rispettive origini.
    // Nessuna cattura automatica dei testi stampati nelle celle vicine.
    fn form_window(&mut self, ctx: &Context, action: &mut Option<Action>) {
        let bounds = ctx.content_rect();
        let width = (bounds.width() - 36.).clamp(240., 380.);
        let frame = preferences::frame(ctx, Frame::window(&ctx.style()));
        let mut sheet = lens::Sheet::new(ctx, frame);
        let window = Window::new(crate::language::tr("Modifica testo"))
            .id(Id::new("editor-blocco"))
            .title_bar(false)
            .frame(sheet.frame)
            .resizable(false)
            .collapsible(false)
            .default_pos(pos2((bounds.right() - width - 58.).max(8.), 180.))
            .show(ctx, |ui| {
                sheet.begin(ui);
                ui.set_width(width);
                preferences::heading(ui, crate::language::tr("Modifica testo"), false);
                preferences::hint(
                    ui,
                    crate::language::tr("Invio aggiunge una riga. Esc annulla le modifiche."),
                );
                let response = ScrollArea::vertical()
                    .id_salt("blocco-testo")
                    .max_height(210.)
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut self.new)
                                .id(editor_id())
                                .desired_width(f32::INFINITY)
                                .desired_rows(6)
                                .font(FontId::proportional(15.)),
                        )
                    })
                    .inner;
                if self.focus {
                    response.request_focus();
                    self.focus = false;
                }
                if response.changed() {
                    self.new = self
                        .new
                        .replace("\r\n", "\n")
                        .replace('\r', "\n")
                        .replace('\t', "    ");
                    ctx.request_repaint();
                }
                if let Some(message) = self.problem() {
                    ui.colored_label(RED, message);
                }
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            self.problem().is_none() && !self.new.trim().is_empty(),
                            Button::new(RichText::new(crate::language::tr("Applica")).color(WHITE))
                                .fill(appearance::primary(ctx)),
                        )
                        .clicked()
                    {
                        *action = Some(Action::Replace);
                    }
                    if ui.button(crate::language::tr("Annulla")).clicked() {
                        *action = Some(Action::Clear);
                    }
                });
            });
        if let Some(shown) = window {
            sheet.finish(shown.response.rect);
        }
    }

    pub(super) fn paragraph_window(
        &mut self,
        ctx: &Context,
        view: &View,
        style: TextStylePdf,
        action: &mut Option<Action>,
    ) {
        if self.old.contains('\n') && self.paragraph.is_none() {
            self.form_window(ctx, action);
            return;
        }
        let next = self.next_row(view);
        let overlap = self.column_meets_text(view);
        let bounds = ctx.content_rect();
        let width = (bounds.width() - 36.).clamp(250., 320.);
        let initial = pos2((bounds.right() - width - 58.).max(8.), 228.);
        let mut open = true;
        let Some(options) = self.paragraph.as_mut() else {
            return;
        };
        let limit = (view.logical_max().x - self.original_layout.anchor[0]).max(4.);
        let original_width = options.width;
        let frame = preferences::frame(ctx, Frame::window(&ctx.style()));
        let mut sheet = lens::Sheet::new(ctx, frame);
        let window = Window::new(crate::language::tr("Paragrafo"))
            .title_bar(false)
            .id(Id::new("editor-paragrafo"))
            .frame(sheet.frame)
            .collapsible(false)
            .resizable(false)
            .default_pos(initial)
            .max_height((bounds.height() - 90.).max(240.))
            .vscroll(true)
            .show(ctx, |ui| {
                sheet.begin(ui);
                ui.set_width(width);
                preferences::heading(ui, crate::language::tr("Paragrafo"), false);
                preferences::hint(
                    ui,
                    crate::language::tr("Seleziona le parole e usa la barra Carattere."),
                );
                let previous = (!options.spans.is_empty()).then(|| self.new.clone());
                let output = ScrollArea::vertical()
                    .id_salt("testo-paragrafo-scroll")
                    .max_height(154.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        TextEdit::multiline(&mut self.new)
                            .id(editor_id())
                            .desired_width(f32::INFINITY)
                            .desired_rows(5)
                            .font(FontId::proportional(15.))
                            .hint_text(crate::language::tr("Invio inserisce una nuova riga"))
                            .show(ui)
                    })
                    .inner;
                let response = output.response;
                if self.focus {
                    self.selection = None;
                } else if response.has_focus() {
                    self.selection = output
                        .cursor_range
                        .map(|r| r.as_sorted_char_range())
                        .filter(|r| !r.is_empty());
                }
                #[cfg(test)]
                interaction::record(ui, "testo-paragrafo", response.rect);
                if self.focus {
                    let mut state = egui::text_edit::TextEditState::default();
                    let end = text::CCursor::new(self.new.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(text::CCursorRange::one(end)));
                    state.store(ctx, editor_id());
                    response.request_focus();
                    self.focus = false;
                }
                if response.changed() {
                    if self.new.contains(['\r', '\t']) {
                        self.new = self
                            .new
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                            .replace('\t', "    ");
                    }
                    if let Some(old) = previous {
                        options.rebase(
                            &old,
                            &self.new,
                            InlineStyle {
                                style,
                                marks: self.marks,
                                highlight_rgb: self.highlight_rgb,
                            },
                        );
                    }
                    ctx.request_repaint();
                }
                #[cfg(target_os = "macos")]
                if !cfg!(test) && context_click(&response) {
                    use native_menu::MenuEntry;
                    native_menu::popup_text_at_cursor(&[
                        MenuEntry::item(crate::language::tr("Taglia"), "cut", true),
                        MenuEntry::item(crate::language::tr("Copia"), "copy", true),
                        MenuEntry::item(crate::language::tr("Incolla"), "paste", true),
                        MenuEntry::Separator,
                        MenuEntry::item(crate::language::tr("Seleziona tutto"), "selectall", true),
                    ]);
                }
                if let Some((index, text)) = next {
                    let add = ui
                        .button(crate::language::tr("Includi la riga seguente"))
                        .on_hover_text(text);
                    #[cfg(test)]
                    interaction::record(ui, "paragrafo-unisci", add.rect);
                    if add.clicked() {
                        if !self.new.is_empty() && !self.new.ends_with(char::is_whitespace) {
                            self.new.push(' ');
                        }
                        self.new.push_str(text);
                        options.following.push((index, text.to_owned()));
                        self.focus = true;
                        ctx.request_repaint();
                    }
                }
                if !options.following.is_empty() {
                    let count = 1 + options.following.len();
                    ui.small(if crate::language::english() {
                        format!("{count} lines included in the paragraph.")
                    } else {
                        format!("{count} righe incluse nel paragrafo.")
                    });
                }
                ui.separator();
                paragraph_controls(ui, options, limit);
                if overlap {
                    let hint = crate::language::tr(
                        "Nella colonna c’è altro testo. Verifica le sovrapposizioni.",
                    );
                    ui.colored_label(
                        if ui.visuals().dark_mode {
                            ui.visuals().warn_fg_color
                        } else {
                            Color32::from_rgb(157, 69, 0)
                        },
                        hint,
                    );
                } else {
                    if let Some(range) = &self.selection {
                        ui.small(if crate::language::english() {
                            format!("Style applied to {} selected characters.", range.len())
                        } else {
                            format!("Stile su {} caratteri selezionati.", range.len())
                        });
                    } else {
                        ui.small(crate::language::tr(
                            "Senza selezione lo stile si applica al paragrafo.",
                        ));
                    }
                }
                ui.separator();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let valid = self.draft.as_ref().is_none_or(|d| d.rendered.is_ok());
                    let confirm =
                        Button::new(RichText::new(crate::language::tr("Applica")).color(WHITE))
                            .fill(appearance::primary(ui.ctx()));
                    let apply = ui.add_enabled(valid && !self.new.trim().is_empty(), confirm);
                    #[cfg(test)]
                    interaction::record(ui, "paragrafo-applica", apply.rect);
                    if apply.clicked() {
                        *action = Some(Action::Replace);
                    }
                    if ui.button(crate::language::tr("Annulla")).clicked() {
                        *action = Some(Action::Clear);
                    }
                    let single = options.spans.is_empty()
                        && options.list == ListKind::None
                        && options.indent + options.first_indent + options.right_indent == 0.
                        && options.following.is_empty()
                        && !self.new.contains('\n');
                    if single && ui.button(crate::language::tr("Riga singola")).clicked() {
                        open = false;
                    }
                });
            });
        if let Some(shown) = window {
            sheet.finish(shown.response.rect);
        }
        if options.width != original_width {
            ctx.request_repaint();
        }
        if !open {
            self.paragraph = None;
            self.focus = true;
            ctx.request_repaint();
        }
    }

    pub(super) fn paint_paragraph(&self, p: &Painter, canvas: &Canvas) {
        let mut bounds = self.layout().bounds;
        if let Some(options) = &self.paragraph {
            bounds[0] = self.original_layout.anchor[0];
            bounds[2] = bounds[0] + options.width;
        }
        let p = p.with_clip_rect(p.clip_rect().intersect(canvas.rect));
        p.rect_stroke(
            canvas.screen(bounds).expand(3.),
            3,
            Stroke::new(1_f32, if self.problem().is_some() { RED } else { BLUE }),
            StrokeKind::Outside,
        );
    }
}

fn paragraph_controls(ui: &mut Ui, options: &mut Paragraph, limit: f32) {
    Grid::new("misure-paragrafo")
        .spacing(vec2(14., 8.))
        .show(ui, |ui| {
            ui.label(crate::language::tr("Larghezza"));
            ui.horizontal(|ui| {
                ui.add(
                    DragValue::new(&mut options.width)
                        .speed(1.)
                        .max_decimals(1)
                        .range(4.0..=limit)
                        .suffix(" pt"),
                );
                if ui.button(crate::language::tr("Fino al bordo")).clicked() {
                    options.width = limit;
                }
            });
            ui.end_row();
            ui.label(crate::language::tr("Interlinea"));
            ui.add(
                DragValue::new(&mut options.spacing)
                    .speed(0.01)
                    .fixed_decimals(2)
                    .range(1.0..=3.0)
                    .suffix(" ×"),
            );
            ui.end_row();
        });
    ui.horizontal_wrapped(|ui| {
        for (value, label) in [
            (Alignment::Left, crate::language::tr("Sinistra")),
            (Alignment::Center, crate::language::tr("Centro")),
            (Alignment::Right, crate::language::tr("Destra")),
            (Alignment::Justify, crate::language::tr("Giustificato")),
        ] {
            ui.selectable_value(&mut options.alignment, value, label);
        }
    });

    ui.collapsing(crate::language::tr("Rientri ed elenchi"), |ui| {
        Grid::new("rientri-paragrafo").show(ui, |ui| {
            for (name, value) in [
                (crate::language::tr("Sinistro"), &mut options.indent),
                (crate::language::tr("Destro"), &mut options.right_indent),
                (crate::language::tr("Prima riga"), &mut options.first_indent),
            ] {
                ui.label(name);
                ui.add(
                    DragValue::new(value)
                        .speed(1.)
                        .range(0.0..=limit)
                        .max_decimals(1)
                        .suffix(" pt"),
                );
                ui.end_row();
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (value, name) in [
                (ListKind::None, crate::language::tr("Nessuno")),
                (ListKind::Bullet, crate::language::tr("Punti")),
                (ListKind::Number, crate::language::tr("Numeri")),
            ] {
                ui.selectable_value(&mut options.list, value, name);
            }
        });
        ui.small(crate::language::tr(
            "Invio inizia una voce. Il testo va a capo automaticamente.",
        ));
    });
    ui.collapsing(crate::language::tr("Spaziatura tra paragrafi"), |ui| {
        ui.horizontal_wrapped(|ui| {
            for (name, value) in [
                (crate::language::tr("Prima"), &mut options.space_before),
                (crate::language::tr("Dopo"), &mut options.space_after),
            ] {
                ui.label(name);
                ui.add(
                    DragValue::new(value)
                        .speed(0.5)
                        .max_decimals(1)
                        .range(0.0..=144.)
                        .suffix(" pt"),
                );
            }
        });
        ui.small(crate::language::tr(
            "Invio separa i paragrafi. Le righe a capo automatico conservano l’interlinea.",
        ));
    });
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn large_text_coalesces_input_and_discards_late_preview() -> Result<()> {
    let engine = Engine::load(&library()?)?;
    let doc = Document::new("Prova", engine.blank()?);
    let style = TextStylePdf::default();
    let xy = [30., 200.];
    let mut edit = Edit::start(
        EditAt::New(xy),
        "",
        style,
        LineGeometry::blank(xy, style.size),
    );
    let ctx = Context::default();
    let large = Document::new("Grande", vec![0; 8 << 20].into());
    for (n, word) in ["a", "ab", "abc"].iter().enumerate() {
        edit.new = word.to_string();
        let _ = ctx.run(
            RawInput {
                time: Some(n as f64 / 10.),
                ..Default::default()
            },
            |ctx| edit.update(ctx, &engine, &large, style, &Default::default()),
        );
        assert!(edit.quiet.is_some() && edit.checking.is_none() && edit.draft.is_none());
    }
    let old = edit.render(&engine, &doc, style);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    edit.checking = Some(Checking {
        key: edit.key(style),
        page: 0,
        data: Arc::downgrade(large.history.current()),
        rx,
    });
    assert!(tx.send(old).is_ok());
    edit.new = "def".into();
    edit.update(&ctx, &engine, &large, style, &Default::default());
    assert!(edit.checking.is_none() && edit.draft.is_none());
    edit.update(&ctx, &engine, &doc, style, &Default::default());
    let confirmed = edit.finish(&engine, &doc, style)?.unwrap();
    assert!(matches!(&engine.preview(&confirmed,0)?.items[0].kind,Kind::Text(s) if s=="def"));
    assert!(!doc.dirty());
    Ok(())
}

// Keep the editor on screen while the reader validates the submitted snapshot.
// The worker never borrows the live document or writes a file.
type CheckedText = (Snapshot, View, studio_pdf::worker::PageReader);
type TextReply = std::result::Result<CheckedText, (String, Option<studio_pdf::Incident>)>;

pub(super) struct Submission {
    tab: u64,
    page: i32,
    rev: u64,
    source: std::sync::Weak<[u8]>,
    key: DraftKey,
    rx: std::sync::mpsc::Receiver<TextReply>,
    pub(super) then: Option<Action>,
    repeat: bool,
}

impl Edit {
    fn frozen(&self) -> Self {
        let mut work = Self::start(
            self.at,
            &self.old,
            self.original_style,
            self.original_layout.clone(),
        );
        work.fragments = self.fragments.clone();
        work.new = self.new.clone();
        work.marks = self.marks;
        work.highlight_rgb = self.highlight_rgb;
        work.paragraph = self.paragraph.clone();
        work
    }
}

impl Studio {
    pub(super) fn submit_text(&mut self, ctx: &Context) -> Result<bool> {
        let doc = &self.docs[self.active];
        let style = self.ui.style;
        let Some(edit) = self.edit.as_mut() else {
            return Ok(false);
        };
        if !self.modify
            || self.ui.photo_editor.is_some()
            || self.ui.empty
            || self.ui.home
            || self
                .view
                .as_ref()
                .is_none_or(|v| v.read_only || v.encrypted)
            || doc.history.current().len() < 8 << 20
            || edit.unchanged(style)
        {
            return Ok(false);
        }
        let mut work = edit.frozen();
        work.draft = edit.draft.clone();
        if edit
            .checking
            .as_ref()
            .is_some_and(|job| job.same(doc) && edit.matches(&job.key, style))
        {
            work.checking = edit.checking.take();
        }
        let data = doc.history.current().clone();
        let page = doc.page;
        let reader = self.ui.page_cache.reader.clone();
        let ctx = ctx.clone();
        let context = ctx.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let job = Submission {
            tab: doc.id,
            rev: doc.revision,
            page,
            source: Arc::downgrade(&data),
            key: edit.key(style),
            rx,
            then: None,
            repeat: self.ui.draw == "text",
        };
        std::thread::Builder::new()
            .name("Conferma testo".into())
            .spawn(move || {
                let run = || -> Result<CheckedText> {
                    let engine = Engine::load(&library()?)?;
                    let mut source = Document::new("", data.clone());
                    source.page = page;
                    reader.edit_scope(&data, Some(page), || {
                        let next = work
                            .finish(&engine, &source, style)?
                            .ok_or("Seleziona un testo.")?;
                        let (reader, preview, actual) =
                            reader.after_edit(&engine, &data, &next, page)?;
                        if actual != page || preview.read_only {
                            return Err(text_interrupted().into());
                        }
                        let view = View::from_preview(&context, &engine, &next, page, preview);
                        Ok((next, view, reader))
                    })
                };
                let _ = tx
                    .send(run().map_err(|e| {
                        (e.to_string(), studio_pdf::Incident::from_error(e.as_ref()))
                    }));
                context.request_repaint();
            })?;
        self.submission = Some(job);
        self.pause_update_installation();
        self.error = false;
        self.status.clear();
        ctx.request_repaint();
        Ok(true)
    }

    pub(super) fn during_text(&mut self, ctx: &Context, action: Action) -> Result<()> {
        match action {
            Action::Clear | Action::Undo => {
                self.submission = None;
                return self.apply_action(ctx, Action::Clear);
            }
            Action::Replace => {}
            Action::Save | Action::SaveCopy | Action::SaveAs => {
                self.submission.as_mut().unwrap().then = Some(action);
            }
            Action::Zoom(_) | Action::Format(..) => return self.apply_action(ctx, action),
            Action::AddText(_)
            | Action::Page(_)
            | Action::Tab(_)
            | Action::Switch(_)
            | Action::Close
            | Action::Home
            | Action::Pick(..) => {
                self.submission.as_mut().unwrap().then.get_or_insert(action);
            }
            _ => {
                self.status =
                    studio_pdf::localized!("Conferma del testo in corso…" => "Applying text…")
            }
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn poll_text(&mut self, ctx: &Context) -> Result<()> {
        let Some(job) = self.submission.as_ref() else {
            return Ok(());
        };
        let doc = self.current();
        if doc.id != job.tab
            || doc.revision != job.rev
            || doc.page != job.page
            || !job.source.ptr_eq(&Arc::downgrade(doc.history.current()))
        {
            self.submission = None;
            return Err(text_interrupted().into());
        }
        let result = job.rx.try_recv();
        if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(32));
            return Ok(());
        }
        let job = self.submission.take().unwrap();
        if self
            .edit
            .as_ref()
            .is_none_or(|e| !e.matches(&job.key, self.ui.style))
        {
            // The user resumed typing. Keep the newer draft editable.
            if let Some(action) = job.then {
                return self.action(ctx, action);
            }
            return Ok(());
        }
        let (next, view, reader) = match result {
            Ok(Ok(ok)) => ok,
            Ok(Err((message, category))) => {
                return Err(match category {
                    Some(code) => code.classify(message),
                    None => message.into(),
                })
            }
            Err(_) => return Err(text_interrupted().into()),
        };
        let partner = self.ui.partner.take();
        self.ui.continuous.keep_neighbours(
            self.docs[self.active].history.current(),
            &next,
            [job.page; 2],
            &self.ui.page_cache,
        );
        self.install_text(ctx, next, Some((view, reader)))?;
        self.ui.partner = partner;
        if job.repeat && self.ui.draw.is_empty() {
            self.ui.draw = "text";
        }
        if let Some(action) = job.then {
            self.action(ctx, action)?;
        }
        Ok(())
    }
}
fn text_interrupted() -> String {
    studio_pdf::localized!("La pagina è cambiata. Operazione annullata." => "The page changed. Operation cancelled.")
}
