//! Modifica sul foglio. Il PDF temporaneo è anche quello che verrà confermato.
//! I fotogrammi senza cambiamenti riutilizzano la texture e i dati dei caratteri.
use super::*;
use studio_pdf::LineGeometry;

pub(super) fn editor_id() -> Id {
    Id::new("riga-in-modifica")
}

struct Draft {
    text: String,
    style: TextStylePdf,
    marks: [bool; 3],
    rendered: std::result::Result<Rendered, String>,
}

struct Rendered {
    bytes: Snapshot,
    layout: LineGeometry,
    texture: TextureHandle,
}

pub(super) struct Edit {
    at: EditAt,
    old: String,
    original_style: TextStylePdf,
    original_layout: LineGeometry,
    pub(super) new: String,
    pub(super) marks: [bool; 3],
    focus: bool,
    draft: Option<Draft>,
}

impl Edit {
    pub(super) fn persisted(&self, style: TextStylePdf) -> super::session::SavedEdit {
        super::session::SavedEdit {
            at: match self.at {
                EditAt::Existing(index) => super::session::SavedAt::Existing(index),
                EditAt::New(point) => super::session::SavedAt::New(point),
            },
            old: self.old.clone(),
            new: self.new.clone(),
            original_style: super::session::SavedStyle::capture(self.original_style),
            style: super::session::SavedStyle::capture(style),
            marks: self.marks,
        }
    }

    pub(super) fn resume(
        saved: &super::session::SavedEdit,
        engine: &Engine,
        doc: &Document,
    ) -> Result<Self> {
        let (at, style, layout) = match saved.at {
            super::session::SavedAt::Existing(index) => {
                let preview = engine.preview(doc.history.current(), doc.page)?;
                if !matches!(preview.items.get(index).map(|item| &item.kind), Some(Kind::Text(text)) if text == &saved.old)
                {
                    return Err(
                        "La riga della bozza non corrisponde alla sessione conservata.".into(),
                    );
                }
                (
                    EditAt::Existing(index),
                    engine.style_at(doc.history.current(), doc.page, index)?,
                    engine.line_geometry(doc.history.current(), doc.page, index)?,
                )
            }
            super::session::SavedAt::New(point) => {
                if !point
                    .iter()
                    .all(|value| value.is_finite() && value.abs() < 100_000.)
                {
                    return Err("Posizione della bozza non valida.".into());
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
        edit.new = saved.new.clone();
        edit.marks = saved.marks;
        Ok(edit)
    }

    pub(super) fn start(at: EditAt, text: &str, style: TextStylePdf, layout: LineGeometry) -> Self {
        Self {
            at,
            old: text.to_owned(),
            new: text.to_owned(),
            marks: layout.marks,
            original_style: style,
            original_layout: layout,
            focus: true,
            draft: None,
        }
    }

    fn unchanged(&self, style: TextStylePdf) -> bool {
        (matches!(self.at, EditAt::New(_)) && self.new.trim().is_empty())
            || (self.old == self.new
                && self.original_style == style
                && self.marks == self.original_layout.marks)
    }

    fn matches(&self, d: &Draft, style: TextStylePdf) -> bool {
        d.text == self.new && d.style == style && d.marks == self.marks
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
            .map(|r| &r.texture)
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
                let index = if self.original_style.face == style.face {
                    i
                } else {
                    engine
                        .object_count(&bytes, page)?
                        .checked_sub(1)
                        .ok_or("Riga assente.")?
                };
                (bytes, index)
            }
            EditAt::New(xy) => {
                let bytes = engine.insert_text(source, page, xy, &self.new, style)?;
                let index = engine
                    .object_count(&bytes, page)?
                    .checked_sub(1)
                    .ok_or("Riga assente.")?;
                (bytes, index)
            }
        };
        let layout = engine.line_geometry(&bytes, page, index)?;
        if self.marks != layout.marks {
            bytes = engine.set_line_marks(bytes, page, index, self.marks)?;
        }
        Ok((bytes, layout))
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
        if let Some(draft) = self.draft.as_ref().filter(|d| self.matches(d, style)) {
            return match &draft.rendered {
                Ok(r) => Ok(Some(r.bytes.clone())),
                Err(message) => Err(message.clone().into()),
            };
        }
        Ok(Some(self.revision(engine, doc, style)?.0))
    }

    pub(super) fn update(
        &mut self,
        ctx: &Context,
        engine: &Engine,
        doc: &Document,
        style: TextStylePdf,
    ) {
        if self.unchanged(style) {
            self.draft = None;
            return;
        }
        if self.draft.as_ref().is_some_and(|d| self.matches(d, style)) {
            return;
        }
        let result = self
            .revision(engine, doc, style)
            .and_then(|(bytes, layout)| {
                let (size, rgba) = engine.draft_bitmap(&bytes, doc.page)?;
                let bitmap = ColorImage::from_rgba_unmultiplied(size, &rgba);
                let texture =
                    ctx.load_texture("Pagina in modifica", bitmap, TextureOptions::LINEAR);
                Ok(Rendered {
                    bytes,
                    layout,
                    texture,
                })
            });
        self.draft = Some(Draft {
            text: self.new.clone(),
            style,
            marks: self.marks,
            rendered: result.map_err(|e| e.to_string()),
        });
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
        let mut input_rect = rect.expand2(vec2(0., 2.));
        input_rect.max.x += 14.;
        let id = editor_id();
        if self.focus {
            egui::text_edit::TextEditState::default().store(ui.ctx(), id);
        }
        let font = FontId::proportional((style.size * canvas.scale).clamp(7., 256.));
        let positions: Vec<_> = self
            .layout()
            .stops
            .iter()
            .map(|x| canvas.rect.left() + x * canvas.scale - rect.left())
            .collect();
        let mut layouter = |ui: &Ui, buf: &dyn TextBuffer, _: f32| {
            let mut galley =
                ui.painter()
                    .layout_no_wrap(buf.as_str().to_string(), font.clone(), INK);
            let g = Arc::make_mut(&mut galley);
            if let Some(placed) = g.rows.first_mut() {
                let row = Arc::make_mut(&mut placed.row);
                if row.glyphs.len() + 1 == positions.len() {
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
                    .id(id)
                    .layouter(&mut layouter)
                    .font(font.clone())
                    .desired_width(input_rect.width())
                    .clip_text(false)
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
        } else if out.response.clicked_elsewhere()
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
        if invalid {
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
                if !invalid {
                    if let Some(x) = self.layout().stops.get(i) {
                        return canvas.rect.left() + x * canvas.scale;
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
