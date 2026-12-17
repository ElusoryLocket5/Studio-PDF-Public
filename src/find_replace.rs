//! Trova e sostituisci nelle righe modificabili. La ricerca e l'applicazione
//! lavorano su una copia immutabile. Solo una revisione completa può passare
//! alla cronologia dell'editor.
use super::*;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};
use studio_pdf::text_fragments::FragmentLine;

const MAX_ROWS: usize = 512;
const MAX_CHARS: usize = 8192;

#[derive(Clone, Default, PartialEq)]
struct Query {
    find: String,
    replace: String,
    whole: bool,
    exact_case: bool,
    current: bool,
}

impl Query {
    fn check(&self) -> Result<()> {
        if self.find.is_empty() || (self.exact_case && self.find == self.replace) {
            return Err(crate::language::tr(
                "Indica due valori diversi. Per eliminare lascia vuoto «Sostituisci con».",
            )
            .into());
        }
        if [&self.find, &self.replace]
            .iter()
            .any(|s| s.chars().count() > MAX_CHARS || s.chars().any(char::is_control))
        {
            return Err(
                crate::language::tr("Inserisci una sola riga di massimo 8192 caratteri.").into(),
            );
        }
        Ok(())
    }

    fn transform(&self, before: &str) -> Result<Option<(String, usize)>> {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut after = String::new();
        let mut start = 0;
        let mut count = 0;
        // Il minuscolo Unicode può occupare più byte dell'originale
        // (ad esempio İ). Limita le sostituzioni ai confini originali.
        let mut folded = String::new();
        let mut offsets = Vec::new();
        let needle;
        let (source, find) = if self.exact_case {
            (before, self.find.as_str())
        } else {
            if before.len() > MAX_CHARS * 4 {
                return Err(crate::language::tr("Riga troppo lunga per la sostituzione.").into());
            }
            needle = self
                .find
                .chars()
                .flat_map(char::to_lowercase)
                .collect::<String>();
            for (index, c) in before.char_indices() {
                offsets.push((folded.len(), index));
                folded.extend(c.to_lowercase());
            }
            offsets.push((folded.len(), before.len()));
            (folded.as_str(), needle.as_str())
        };
        let original = |n| {
            if self.exact_case {
                Some(n)
            } else {
                offsets
                    .binary_search_by_key(&n, |p| p.0)
                    .ok()
                    .map(|pos| offsets[pos].1)
            }
        };
        for (at, hit) in source.match_indices(find) {
            let (Some(index), Some(end)) = (original(at), original(at + hit.len())) else {
                continue;
            };
            if before[index..end] == self.replace {
                continue;
            }
            if self.whole
                && (before[..index].chars().next_back().is_some_and(word)
                    || before[end..].chars().next().is_some_and(word))
            {
                continue;
            }
            if before.len() > MAX_CHARS * 4 {
                return Err(crate::language::tr("Riga troppo lunga per la sostituzione.").into());
            }
            after.push_str(&before[start..index]);
            after.push_str(&self.replace);
            if after.len() > MAX_CHARS * 4 {
                return Err(
                    crate::language::tr("La sostituzione supera 8192 caratteri per riga.").into(),
                );
            }
            start = end;
            count += 1;
        }
        if count == 0 {
            return Ok(None);
        }
        after.push_str(&before[start..]);
        if after.chars().count() > MAX_CHARS {
            return Err(
                crate::language::tr("La sostituzione supera 8192 caratteri per riga.").into(),
            );
        }
        Ok(Some((after, count)))
    }
}

#[derive(Clone)]
struct Row {
    page: i32,
    line: FragmentLine,
    after: String,
    count: usize,
    selected: bool,
}

struct Page {
    items: Vec<Item>,
    lines: Vec<FragmentLine>,
    visible: Rect,
}

fn inspect(engine: &Engine, source: &Snapshot, page: i32) -> Result<Page> {
    let preview = engine.preview(source, page)?;
    if preview.read_only {
        return Err(crate::language::tr("Pagina in sola lettura.").into());
    }
    let lines = match preview.inspection {
        Some(inspection) => inspection.lines,
        None => engine.fragment_lines(source, page, &preview.items)?,
    };
    let [x, y] = preview.origin;
    let side = usize::from(preview.rotation % 2);
    let visible = Rect::from_min_size(
        pos2(x, y),
        vec2(preview.points[side], preview.points[1 - side]),
    );
    Ok(Page {
        items: preview.items,
        lines,
        visible,
    })
}

fn scan_page(
    engine: &Engine,
    source: &Snapshot,
    page: i32,
    query: &Query,
    rows: &mut Vec<Row>,
) -> Result<()> {
    let Page { items, lines, .. } = inspect(engine, source, page)?;
    let mut add = |text: &str, indices: &[usize], bounds: [f32; 4]| -> Result<()> {
        if let Some((after, count)) = query.transform(text)? {
            if rows.len() >= MAX_ROWS {
                return Err(crate::language::tr("Oltre 512 righe trovate. Limita la ricerca alla pagina corrente o cerca un testo più specifico.").into());
            }
            rows.push(Row {
                page,
                line: FragmentLine {
                    indices: indices.to_vec(),
                    text: text.into(),
                    bounds,
                },
                after,
                count,
                selected: true,
            });
        }
        Ok(())
    };
    let mut joined = vec![false; items.len()];
    for line in &lines {
        for &idx in &line.indices {
            *joined
                .get_mut(idx)
                .ok_or(crate::language::tr("Frammento non disponibile."))? = true;
        }
        add(&line.text, &line.indices, line.bounds)?;
    }
    for (index, item) in items.iter().enumerate() {
        if let Kind::Text(text) = &item.kind {
            if !joined[index] {
                add(text, &[index], item.bounds)?;
            }
        }
    }
    Ok(())
}

impl Row {
    // Gli indici appartengono alla precisa revisione dell'anteprima.
    // Verifica anche il riquadro per distinguere scritte identiche.
    fn apply(&self, engine: &Engine, source: &Snapshot) -> Result<(Snapshot, bool)> {
        let page = self.page;
        let index = *self
            .line
            .indices
            .first()
            .ok_or(crate::language::tr("Riga assente."))?;
        let Page {
            items,
            lines,
            visible,
        } = inspect(engine, source, page)?;
        let same_box = |bounds: [f32; 4]| {
            bounds
                .iter()
                .zip(self.line.bounds)
                .all(|(a, b)| (a - b).abs() < 0.01)
        };
        let mut geometry = engine.line_geometry(source, page, index)?;
        let fragments = if self.line.indices.len() > 1 {
            let line = lines
                .iter()
                .find(|line| {
                    line.indices == self.line.indices
                        && line.text == self.line.text
                        && same_box(line.bounds)
                })
                .ok_or(crate::language::tr("I frammenti della riga sono cambiati."))?;
            Edit::parts(line, &items, &mut geometry)?
        } else {
            let item = items
                .get(index)
                .ok_or(crate::language::tr("Riga assente."))?;
            if !matches!(&item.kind,Kind::Text(s) if *s==self.line.text) || !same_box(item.bounds) {
                return Err(crate::language::tr("La riga è cambiata.").into());
            }
            vec![]
        };
        let style = engine.style_at(source, page, index)?;
        let mut edit = Edit::start(EditAt::Existing(index), &self.line.text, style, geometry);
        edit.fragments = fragments;
        edit.new = self.after.clone();
        let mut doc = Document::new("", source.clone());
        doc.page = page;
        let (bytes, layout, fallback) = edit.revision_with_font(engine, &doc, style)?;
        if !self.after.trim().is_empty() {
            // Il controllo visivo comune esclude l'oggetto in modifica.
            // Verifica anche che la nuova riga non copra testi vicini.
            let rect = |[l, b, r, t]: [f32; 4]| Rect::from_min_max(pos2(l, b), pos2(r, t));
            let original = rect(self.line.bounds);
            let revised = rect(layout.bounds);
            if !visible.union(original).expand(0.01).contains_rect(revised) {
                return Err(crate::language::tr("Il nuovo testo uscirebbe dalla pagina.").into());
            }
            for (i, item) in items.iter().enumerate() {
                if self.line.indices.contains(&i) || !matches!(item.kind, Kind::Text(_)) {
                    continue;
                }
                let other = rect(item.bounds);
                let overlap = revised.intersect(other);
                if overlap.width() > 0.25
                    && overlap.height() > 0.25
                    && !original.expand(0.25).contains_rect(overlap)
                {
                    return Err(crate::language::tr(
                        "Il nuovo testo coprirebbe un’altra riga. Accorcia la sostituzione.",
                    )
                    .into());
                }
            }
        }
        Ok((bytes, fallback.is_some()))
    }
}

#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    done: AtomicUsize,
}

enum Task {
    Preview(Query, std::ops::Range<i32>),
    Apply(Vec<Row>),
}

enum Output {
    Preview(Vec<Row>),
    Revision(Snapshot, usize, usize),
}

impl Task {
    fn run(self, engine: &Engine, mut source: Snapshot, progress: &Progress) -> Result<Output> {
        let check = || -> Result<()> {
            if progress.cancel.load(Ordering::Relaxed) {
                return Err(crate::language::tr("Operazione interrotta.").into());
            }
            Ok(())
        };
        match self {
            Self::Preview(query, pages) => {
                query.check()?;
                let mut rows = Vec::new();
                for page in pages {
                    check()?;
                    scan_page(engine, &source, page, &query, &mut rows).map_err(|e| {
                        if crate::language::english() {
                            format!(
                                "Page {} · {detail}",
                                page + 1,
                                detail = crate::language::message(&e)
                            )
                        } else {
                            format!("Pagina {} · {e}", page + 1)
                        }
                    })?;
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
                rows.sort_by_key(|r| (r.page, r.line.indices.first().copied()));
                Ok(Output::Preview(rows))
            }
            Self::Apply(mut rows) => {
                rows.retain(|row| row.selected);
                if rows.is_empty() {
                    return Err(crate::language::tr("Seleziona almeno una riga.").into());
                }
                // Se si elimina un oggetto, gli indici precedenti restano validi.
                rows.sort_by_key(|r| {
                    (
                        r.page,
                        std::cmp::Reverse(r.line.indices.iter().min().copied()),
                    )
                });
                let mut substitutions = 0;
                let mut fonts = 0;
                for row in rows {
                    check()?;
                    let (next,fallback)=row.apply(engine,&source).map_err(|e|{
                        let sample=row.line.text.chars().take(32).collect::<String>();
                        let page=row.page+1;
                        if crate::language::english() { format!("Page {page} · “{sample}” · {detail} No changes applied. You can deselect the line and try again.", detail=crate::language::message(&e)) } else { format!("Pagina {page} · «{sample}» · {e} Nessuna modifica applicata. Puoi deselezionare la riga e riprovare.") }
                    })?;
                    source = next;
                    substitutions += row.count;
                    fonts += usize::from(fallback);
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
                check()?;
                Ok(Output::Revision(source, substitutions, fonts))
            }
        }
    }
}

struct Job {
    progress: Arc<Progress>,
    total: usize,
    label: &'static str,
    receiver: Receiver<std::result::Result<Output, String>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct Panel {
    id: u64,
    revision: u64,
    source: Snapshot,
    page: i32,
    pages: i32,
    query: Query,
    focus: bool,
    rows: Option<Vec<Row>>,
    job: Option<Job>,
    notice: String,
    ready: Option<Output>,
}

impl Panel {
    fn start(&mut self, task: Task) -> Result<()> {
        let path = library()?;
        let source = self.source.clone();
        let progress = Arc::new(Progress::default());
        let worker = progress.clone();
        let (sender, receiver) = mpsc::channel();
        let (label, total) = match &task {
            Task::Preview(_, range) => (crate::language::tr("Ricerca nelle pagine"), range.len()),
            Task::Apply(rows) => (
                crate::language::tr("Verifica delle righe"),
                rows.iter().filter(|r| r.selected).count(),
            ),
        };
        std::thread::Builder::new()
            .name("sostituzione".into())
            .spawn(move || {
                let result = Engine::load(&path)
                    .and_then(|engine| task.run(&engine, source, &worker))
                    .map_err(|e| e.to_string());
                let _ = sender.send(result);
            })?;
        self.job = Some(Job {
            progress,
            total,
            label,
            receiver,
        });
        self.notice.clear();
        Ok(())
    }

    fn poll(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        match job.receiver.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.notice =
                    crate::language::tr("Operazione interrotta. Il PDF è invariato.").into()
            }
            Ok(Err(message)) => self.notice = message,
            Ok(Ok(Output::Preview(rows))) => self.rows = Some(rows),
            Ok(Ok(out)) => self.ready = Some(out),
        }
        self.job = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, action: &mut Option<Action>) {
        self.poll();
        if self.ready.is_some() {
            *action = Some(Action::Cmd("find-commit"));
            return;
        }
        if let Some(job) = &self.job {
            let done = job.progress.done.load(Ordering::Relaxed);
            ui.label(if crate::language::english() {
                format!("{} · {} of {}", job.label, done, job.total)
            } else {
                format!("{} · {} di {}", job.label, done, job.total)
            });
            ui.add(ProgressBar::new(done as f32 / job.total.max(1) as f32));
            ui.small(crate::language::tr(
                "Chiudi per interrompere senza modifiche.",
            ));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
            return;
        }
        let previous = self.query.clone();
        let mut enter = false;
        Grid::new("ricerca-sostituzione")
            .spacing([12., 8.])
            .show(ui, |ui| {
                ui.label(crate::language::tr("Trova"));
                let field = ui.add(
                    TextEdit::singleline(&mut self.query.find)
                        .desired_width(330.)
                        .char_limit(MAX_CHARS),
                );
                if std::mem::take(&mut self.focus) {
                    field.request_focus();
                }
                ui.end_row();
                ui.label(crate::language::tr("Sostituisci con"));
                let second = ui.add(
                    TextEdit::singleline(&mut self.query.replace)
                        .desired_width(330.)
                        .char_limit(MAX_CHARS)
                        .hint_text(crate::language::tr("Lascia vuoto per eliminare")),
                );
                enter = (field.lost_focus() || second.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Enter));
                ui.end_row();
            });
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.query.exact_case,
                crate::language::tr("Maiuscole/minuscole"),
            );
            ui.checkbox(&mut self.query.whole, crate::language::tr("Parole intere"));
            ui.checkbox(
                &mut self.query.current,
                if crate::language::english() {
                    format!("Page {} only", self.page + 1)
                } else {
                    format!("Solo pagina {}", self.page + 1)
                },
            );
        });
        ui.small(crate::language::tr(
            "Cerca nelle righe di testo modificabili. Sono escluse le immagini e i campi modulo.",
        ));
        if self.query != previous {
            self.rows = None;
            self.notice.clear();
        }
        let valid = self.query.check().is_ok();
        if ui
            .add_enabled(valid, Button::new(crate::language::tr("Mostra anteprima")))
            .clicked()
            || (valid && enter)
        {
            let pages = if self.query.current {
                self.page..self.page + 1
            } else {
                0..self.pages
            };
            self.rows = None;
            if let Err(e) = self.start(Task::Preview(self.query.clone(), pages)) {
                self.notice = e.to_string();
            }
            ui.ctx().request_repaint();
        }
        if !self.notice.is_empty() {
            ui.colored_label(
                appearance::ui_color(ui.ctx(), RED),
                crate::language::tr(&self.notice),
            );
        }
        let Some(rows) = &mut self.rows else {
            return;
        };
        if rows.is_empty() {
            ui.label(crate::language::tr(
                "Nessuna corrispondenza nel testo modificabile.",
            ));
            return;
        }
        ui.separator();
        let mut all = rows.iter().all(|r| r.selected);
        if ui
            .checkbox(
                &mut all,
                if crate::language::english() {
                    format!("Select all lines ({})", rows.len())
                } else {
                    format!("Seleziona tutte le righe ({})", rows.len())
                },
            )
            .changed()
        {
            for row in &mut *rows {
                row.selected = all;
            }
        }
        let row_height =
            (ui.text_style_height(&TextStyle::Body) * 2. + ui.spacing().item_spacing.y + 6.)
                .max(42.);
        ScrollArea::vertical()
            .id_salt("anteprima-sostituzione")
            .max_height(225.)
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                for i in range {
                    let row = &mut rows[i];
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), row_height),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add_sized(
                                [105., row_height],
                                Checkbox::new(
                                    &mut row.selected,
                                    if crate::language::english() {
                                        format!("Page {} · {}", row.page + 1, row.count)
                                    } else {
                                        format!("Pag. {} · {}", row.page + 1, row.count)
                                    },
                                ),
                            );
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width().min(360.));
                                ui.add(Label::new(&row.line.text).truncate());
                                let next = if row.after.trim().is_empty() {
                                    crate::language::tr("→ Elimina riga").to_owned()
                                } else {
                                    format!("→ {}", row.after)
                                };
                                ui.add(Label::new(RichText::new(next).strong()).truncate());
                            });
                        },
                    );
                }
            });
        let count: usize = rows.iter().filter(|r| r.selected).map(|r| r.count).sum();
        ui.small(crate::language::tr(
            "Le righe selezionate si applicano e si annullano insieme.",
        ));
        if ui
            .add_enabled(
                count > 0,
                Button::new(
                    RichText::new(if crate::language::english() {
                        format!("Replace ({count})")
                    } else {
                        format!("Sostituisci ({count})")
                    })
                    .color(WHITE),
                )
                .fill(appearance::primary(ui.ctx())),
            )
            .clicked()
        {
            let task = Task::Apply(rows.iter().filter(|r| r.selected).cloned().collect());
            if let Err(e) = self.start(task) {
                self.notice = e.to_string();
            }
            ui.ctx().request_repaint();
        }
    }
}

impl Studio {
    fn check_replace(&self) -> Result<()> {
        if self.ui.empty
            || self.ui.home
            || !self.modify
            || self.current().locked
            || self.view.as_ref().is_none_or(|v| v.read_only)
        {
            return Err(crate::language::tr("Attiva Modifica su un PDF modificabile.").into());
        }
        Ok(())
    }
    pub(super) fn start_replace(&mut self) -> Result<()> {
        self.check_replace()?;
        let doc = self.current();
        let mut dialog = Dialog::new(
            "find-replace",
            crate::language::tr("Trova e sostituisci"),
            "",
        );
        dialog.extra.replace = Some(Box::new(Panel {
            id: doc.id,
            revision: doc.revision,
            source: doc.history.current().clone(),
            page: doc.page,
            pages: self
                .view
                .as_ref()
                .ok_or(crate::language::tr("Documento assente."))?
                .pages,
            query: Query {
                find: self.ui.query.clone(),
                ..Default::default()
            },
            focus: true,
            rows: None,
            job: None,
            notice: String::new(),
            ready: None,
        }));
        self.ui.dialog = Some(dialog);
        Ok(())
    }

    pub(super) fn commit_replace(&mut self, ctx: &Context) -> Result<()> {
        self.check_replace()?;
        let panel = self
            .ui
            .dialog
            .as_ref()
            .and_then(|d| d.extra.replace.as_ref())
            .ok_or(crate::language::tr("Anteprima assente."))?;
        let doc = self.current();
        if panel.id != doc.id
            || panel.revision != doc.revision
            || !Arc::ptr_eq(&panel.source, doc.history.current())
        {
            self.ui.dialog = None;
            return Err(crate::language::tr("Il documento è cambiato. Ripeti la ricerca.").into());
        }
        let panel = self
            .ui
            .dialog
            .as_mut()
            .and_then(|d| d.extra.replace.as_mut())
            .ok_or(crate::language::tr("Anteprima assente."))?;
        let Some(Output::Revision(bytes, count, fonts)) = panel.ready.take() else {
            return Err(crate::language::tr("Verifica non completata.").into());
        };
        let mut msg = if crate::language::english() {
            format!("Replacements made: {count}. Undo to restore all lines.")
        } else {
            format!("Sostituzioni effettuate: {count}. Annulla per ripristinare tutte le righe.")
        };
        if fonts > 0 {
            msg.push_str(&if crate::language::english() {
                format!(" Lines with a substitute font: {fonts}.")
            } else {
                format!(" Righe con font sostitutivo: {fonts}.")
            });
        }
        self.change(ctx, bytes, &msg)?;
        self.ui.dialog = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn document() -> Result<(Studio, Context, Snapshot)> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        studio.ui.empty = true;
        let engine = &studio.engine;
        let style = TextStylePdf::default();
        let blank = engine.blank()?;
        let mut source = engine.import_pages(&blank, &blank, 1, false)?;
        for (page, y, text) in [
            (0, 650., "Mare  Mare"),
            (0, 565., "Mare"),
            (1, 650., "Mare"),
            (1, 565., "Intatta"),
        ] {
            source = engine.insert_text(&source, page, [32., y], text, style)?;
        }
        studio.open_doc(&ctx, "Prova", source.clone())?;
        studio.ui.query = "Mare".into();
        studio.action(&ctx, Action::Cmd("find-replace"))?;
        Ok((studio, ctx, source))
    }
    fn panel(studio: &mut Studio) -> &mut Panel {
        studio
            .ui
            .dialog
            .as_mut()
            .unwrap()
            .extra
            .replace
            .as_mut()
            .unwrap()
    }
    fn wait(panel: &mut Panel) {
        let start = Instant::now();
        while panel.job.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(5));
            panel.poll();
        }
    }
    fn preview(s: &mut Studio) -> Result<Vec<Row>> {
        let p = panel(s);
        assert!(p.rows.is_none());
        assert_eq!(p.query.find, "Mare");
        p.query.replace = "Lago".into();
        p.start(Task::Preview(p.query.clone(), 0..p.pages))?;
        wait(p);
        assert!(p.notice.is_empty(), "{}", p.notice);
        Ok(p.rows.clone().unwrap())
    }
    fn text(engine: &Engine, data: &Snapshot, page: i32) -> Result<Vec<String>> {
        Ok(engine
            .preview(data, page)?
            .items
            .into_iter()
            .filter_map(|i| match i.kind {
                Kind::Text(s) => Some(s),
                _ => None,
            })
            .collect())
    }

    #[test]
    fn exact_match_spaces_unicode_and_limits() -> Result<()> {
        let mut query = Query {
            find: "caffè".into(),
            replace: "tè".into(),
            whole: true,
            exact_case: true,
            current: false,
        };
        assert_eq!(
            query.transform("caffè  caffè, caffèina Caffè")?,
            Some(("tè  tè, caffèina Caffè".into(), 2))
        );
        query.exact_case = false;
        assert_eq!(query.transform("CAFFÈ  Caffè")?, Some(("tè  tè".into(), 2)));
        query.find = "I".into();
        assert_eq!(query.transform("İ i I")?, Some(("İ tè tè".into(), 2)));
        query.find = "  ".into();
        query.replace = " ".into();
        query.whole = false;
        assert_eq!(query.transform("13  2")?, Some(("13 2".into(), 1)));
        query.replace = "L".repeat(MAX_CHARS);
        assert!(query.transform("    ").is_err());
        query.find.clear();
        assert!(query.check().is_err());
        Ok(())
    }

    #[test]
    fn multipage_preview_selected_rows_single_undo_redo() -> Result<()> {
        let (mut s, ctx, source) = document()?;
        let mut rows = preview(&mut s)?;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.iter().map(|r| r.count).sum::<usize>(), 4);
        rows[1].selected = false;
        for _ in 0..2 {
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024., 760.))),
                    ..Default::default()
                },
                |ctx| s.draw(ctx),
            );
        }
        panel(&mut s).start(Task::Apply(rows))?;
        wait(panel(&mut s));
        assert!(panel(&mut s).notice.is_empty(), "{}", panel(&mut s).notice);
        assert!(Arc::ptr_eq(&source, s.current().history.current()));
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024., 760.))),
                ..Default::default()
            },
            |ctx| s.draw(ctx),
        );
        assert!(s.ui.dialog.is_none(), "{}", s.status);
        let next = s.current().history.current().clone();
        assert_eq!(text(&s.engine, &next, 0)?, ["Lago  Lago", "Mare"]);
        assert_eq!(text(&s.engine, &next, 1)?, ["Lago", "Intatta"]);
        s.action(&ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(&source, s.current().history.current()));
        s.action(&ctx, Action::Redo)?;
        assert!(Arc::ptr_eq(&next, s.current().history.current()));
        Ok(())
    }

    #[test]
    fn stale_or_failed_replacement_never_commits_partial_edits() -> Result<()> {
        let (mut s, ctx, source) = document()?;
        let mut rows = preview(&mut s)?;
        rows.last_mut().unwrap().line.text = "Altra riga".into();
        panel(&mut s).start(Task::Apply(rows))?;
        wait(panel(&mut s));
        assert!(panel(&mut s).notice.contains("Pagina 2"));
        assert!(s.commit_replace(&ctx).is_err());
        assert!(Arc::ptr_eq(&source, s.current().history.current()));
        let rows = panel(&mut s).rows.clone().unwrap();
        panel(&mut s).start(Task::Apply(rows))?;
        wait(panel(&mut s));
        assert!(panel(&mut s).ready.is_some());
        s.docs[s.active].revision += 1;
        assert!(s.commit_replace(&ctx).is_err());
        assert!(Arc::ptr_eq(&source, s.current().history.current()));
        s.view.as_mut().unwrap().read_only = true;
        assert!(s.start_replace().is_err());
        Ok(())
    }

    #[test]
    fn refuses_new_overlap_and_off_page_text() -> Result<()> {
        let engine = Engine::load(&library()?)?;
        let mut data = engine.blank()?;
        for (x, y, text) in [
            (34., 630., "Vela"),
            (128., 630., "Cella vicina"),
            (516., 510., "Barca"),
        ] {
            data = engine.insert_text(&data, 0, [x, y], text, TextStylePdf::default())?;
        }
        for (find, reason) in [("Vela", "coprirebbe"), ("Barca", "uscirebbe")] {
            let query = Query {
                find: find.into(),
                replace: "Una sostituzione molto lunga".into(),
                ..Default::default()
            };
            let progress = Progress::default();
            let Output::Preview(rows) =
                Task::Preview(query, 0..1).run(&engine, data.clone(), &progress)?
            else {
                panic!()
            };
            assert_eq!(rows.len(), 1);
            let err = Task::Apply(rows)
                .run(&engine, data.clone(), &progress)
                .err()
                .unwrap()
                .to_string();
            assert!(err.contains(reason), "{err}");
        }
        assert_eq!(text(&engine, &data, 0)?, ["Vela", "Cella vicina", "Barca"]);
        Ok(())
    }

    #[test]
    fn word_split_into_letters_is_one_edit() -> Result<()> {
        let engine = Engine::load(&library()?)?;
        let mut data = engine.blank()?;
        let style = TextStylePdf {
            face: Typeface::Courier,
            ..Default::default()
        };
        for (i, c) in ["M", "A", "R", "E"].iter().enumerate() {
            data = engine.insert_text(&data, 0, [42. + 9.6 * i as f32, 620.], c, style)?;
        }
        let query = Query {
            find: "Mare".into(),
            replace: "Lago".into(),
            ..Default::default()
        };
        let progress = Progress::default();
        let Output::Preview(rows) =
            Task::Preview(query, 0..1).run(&engine, data.clone(), &progress)?
        else {
            panic!()
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].line.indices.len(), 4);
        let Output::Revision(data, 1, _) = Task::Apply(rows).run(&engine, data, &progress)? else {
            panic!()
        };
        assert_eq!(text(&engine, &data, 0)?, ["Lago"]);
        Ok(())
    }

    #[test]
    fn paragraph_spacing_preserves_auto_wrap_and_old_drafts() -> Result<()> {
        use studio_pdf::{Paragraph, ParagraphEdit, HIGHLIGHT_RGB};
        let engine = Engine::load(&library()?)?;
        let blank = engine.blank()?;
        let mut legacy = serde_json::to_value(Paragraph::new(54.))?;
        for key in ["space_before", "space_after"] {
            legacy.as_object_mut().unwrap().remove(key);
        }
        let mut options: Paragraph = serde_json::from_value(legacy)?;
        assert_eq!((options.space_before, options.space_after), (0., 0.));
        options.space_before = 3.;
        options.space_after = 7.;
        let render = |options: &Paragraph| {
            engine.edit_paragraph(
                &blank,
                0,
                ParagraphEdit {
                    options,
                    original: None,
                    anchor: [44., 680.],
                    text: "Mare Lago\nVela",
                    style: TextStylePdf::default(),
                    marks: [false; 3],
                    highlight_rgb: HIGHLIGHT_RGB,
                },
            )
        };
        let (saved, _) = render(&options)?;
        assert_eq!(text(&engine, &saved, 0)?, ["Mare", "Lago", "Vela"]);
        for (index, y) in [677., 657., 627.].into_iter().enumerate() {
            assert!((engine.line_geometry(&saved, 0, index)?.anchor[1] - y).abs() < 0.05);
        }
        options.space_after = f32::NAN;
        assert!(render(&options).is_err());
        Ok(())
    }

    #[test]
    fn current_page_delete_and_cancel_keep_other_page() -> Result<()> {
        let (s, _, source) = document()?;
        let query = Query {
            find: "Mare".into(),
            ..Default::default()
        };
        let progress = Progress::default();
        let Output::Preview(rows) =
            Task::Preview(query, 1..2).run(&s.engine, source.clone(), &progress)?
        else {
            panic!()
        };
        assert_eq!(rows.len(), 1);
        let Output::Revision(data, 1, _) =
            Task::Apply(rows.clone()).run(&s.engine, source.clone(), &progress)?
        else {
            panic!()
        };
        assert_eq!(text(&s.engine, &data, 0)?, ["Mare  Mare", "Mare"]);
        assert_eq!(text(&s.engine, &data, 1)?, ["Intatta"]);
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(Task::Apply(rows)
            .run(&s.engine, source.clone(), &progress)
            .is_err());
        assert!(Arc::ptr_eq(&source, s.current().history.current()));
        Ok(())
    }
}
