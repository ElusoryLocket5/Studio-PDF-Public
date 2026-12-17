//! Confronto delle schede in memoria e revisione locale dei commenti.
//! L'analisi non modifica i documenti. Soltanto Applica genera una revisione.
use super::*;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use studio_pdf::review::{self, Comparison, PageChange, ReviewState, Thread};

struct DocumentRef {
    id: u64,
    revision: u64,
    page: i32,
    bytes: Snapshot,
    label: String,
}
impl DocumentRef {
    fn new(index: usize, doc: &Document) -> Self {
        Self {
            id: doc.id,
            revision: doc.revision,
            page: doc.page,
            bytes: doc.history.current().clone(),
            label: format!(
                "{} · {}{}",
                index + 1,
                short(&doc.name, 46),
                if doc.dirty() { " *" } else { "" }
            ),
        }
    }
    fn locate(&self, studio: &Studio) -> Result<usize> {
        studio
            .docs
            .iter()
            .position(|doc| {
                doc.id == self.id
                    && doc.revision == self.revision
                    && Arc::ptr_eq(doc.history.current(), &self.bytes)
                    && !doc.locked
                    && doc.pending_edit.is_none()
            })
            .ok_or_else(|| {
                crate::language::tr("Una delle schede è cambiata. Riapri il confronto.").into()
            })
    }
}

fn short(text: &str, max: usize) -> String {
    let mut s: String = text.chars().take(max).collect();
    if s.len() < text.len() {
        s.push('…');
    }
    s.replace(['\n', '\r', '\t'], " ")
}

struct Job {
    receiver: mpsc::Receiver<std::result::Result<Comparison, String>>,
    percent: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Job {
    fn start(ctx: &Context, left: Snapshot, right: Snapshot) -> Result<Self> {
        let path = library()?;
        let percent = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel();
        let state = Self {
            receiver,
            percent: percent.clone(),
            cancel: cancel.clone(),
        };
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("Confronto PDF".into())
            .spawn(move || {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                // The desktop build uses the thread-safe PDFium bindings. No
                // page handle, cached password or UI reference crosses threads.
                let result = Engine::load(&path)
                    .and_then(|engine| {
                        engine.compare_documents(&left, &right, |at, total| {
                            percent.store(at.saturating_mul(100) / total.max(1), Ordering::Relaxed);
                            !cancel.load(Ordering::Acquire)
                        })
                    })
                    .map_err(|e| e.to_string());
                if !cancel.load(Ordering::Acquire) {
                    let _ = sender.send(result);
                    repaint.request_repaint();
                }
            })?;
        Ok(state)
    }
}

struct Previews {
    pair: [Option<TextureHandle>; 2],
    note: String,
}

impl Previews {
    fn load(
        ctx: &Context,
        engine: &Engine,
        left: &DocumentRef,
        right: &DocumentRef,
        change: &PageChange,
        highlight: bool,
    ) -> Result<Self> {
        let mut a = change
            .left
            .map(|n| engine.comparison_image(&left.bytes, n))
            .transpose()?;
        let mut b = change
            .right
            .map(|n| engine.comparison_image(&right.bytes, n))
            .transpose()?;
        let mut note = String::new();
        if let (Some(a), Some(b)) = (&mut a, &mut b) {
            if highlight && change.visual {
                note = match review::highlight_changes(a, b) {
                    Some(percent) if percent < 0.01 => crate::language::tr(
                        "Aree evidenziate in rosso · meno dello 0,01% dei pixel diversi",
                    )
                    .into(),
                    Some(percent) => {
                        if crate::language::english() {
                            format!("Red areas · {:.2}% of pixels differ", percent)
                        } else {
                            format!(
                                "Aree evidenziate in rosso · {:.2}% dei pixel diversi",
                                percent
                            )
                        }
                    }
                    None => crate::language::tr(
                        "Proporzioni diverse. Confronta le anteprime affiancate.",
                    )
                    .into(),
                };
            } else if change.resized {
                note = crate::language::tr("Il formato delle pagine è cambiato.").into();
            }
        }
        let pair = [a, b].map(|image| {
            image.map(|v| {
                let size = [v.width() as usize, v.height() as usize];
                ctx.load_texture(
                    "Anteprima confronto",
                    ColorImage::from_rgba_unmultiplied(size, v.as_raw()),
                    TextureOptions::LINEAR,
                )
            })
        });
        Ok(Self { pair, note })
    }

    fn show(&self, ui: &mut Ui, change: &PageChange) {
        ui.columns(2, |columns| {
            for (i, column) in columns.iter_mut().enumerate() {
                let page = [change.left, change.right][i];
                let side = [crate::language::tr("Prima"), crate::language::tr("Dopo")][i];
                column.vertical_centered(|ui| {
                    if let (Some(page), Some(image)) = (page, &self.pair[i]) {
                        ui.label(
                            RichText::new(if crate::language::english() {
                                format!("{side} · page {}", page + 1)
                            } else {
                                format!("{side} · pagina {}", page + 1)
                            })
                            .strong(),
                        );
                        let size = image.size_vec2();
                        let scale = (ui.available_width() / size.x).min(228. / size.y);
                        ui.image((image.id(), size * scale));
                    } else {
                        ui.label(if crate::language::english() {
                            format!("{side} · missing page")
                        } else {
                            format!("{side} · pagina assente")
                        });
                    }
                });
            }
        });
        if !self.note.is_empty() {
            ui.small(&self.note);
        }
    }
}

// Scheda, pagina e facoltativa seconda scheda con scarto tra i numeri di pagina.
/// Mantiene l'allineamento anche oltre un'aggiunta o rimozione. Il cambio di
/// revisione o della scheda di origine invalida la corrispondenza.
#[derive(Clone, Debug)]
pub(super) struct Partner {
    pub left: (u64, u64),
    pub right: (u64, u64),
    pub pages: Vec<Option<i32>>,
}
type ViewTarget = (usize, i32, Option<Partner>);
pub(super) struct ComparePanel {
    first: DocumentRef,
    others: Vec<DocumentRef>,
    selected: usize,
    job: Option<Job>,
    report: Option<Comparison>,
    error: Option<String>,
    index: usize,
    highlight: bool,
    preview: Option<std::result::Result<Previews, String>>,
}

impl ComparePanel {
    fn new(ctx: &Context, studio: &Studio) -> Result<Self> {
        let first = DocumentRef::new(studio.active, studio.current());
        let others: Vec<_> = (1..studio.docs.len())
            .map(|delta| (studio.active + delta) % studio.docs.len())
            .filter(|&i| !studio.docs[i].locked && studio.docs[i].pending_edit.is_none())
            .map(|i| DocumentRef::new(i, &studio.docs[i]))
            .collect();
        if others.is_empty() {
            return Err(crate::language::tr(
                "Apri una seconda scheda e completa eventuali modifiche di testo sospese.",
            )
            .into());
        }
        let mut state = Self {
            first,
            others,
            selected: 0,
            job: None,
            report: None,
            error: None,
            index: 0,
            highlight: true,
            preview: None,
        };
        state.restart(ctx)?;
        Ok(state)
    }
    fn restart(&mut self, ctx: &Context) -> Result<()> {
        self.job = None;
        self.report = None;
        self.error = None;
        self.index = 0;
        self.preview = None;
        self.job = Some(Job::start(
            ctx,
            self.first.bytes.clone(),
            self.others[self.selected].bytes.clone(),
        )?);
        Ok(())
    }
    fn poll(&mut self, ctx: &Context) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        match job.receiver.try_recv() {
            Ok(Ok(report)) => self.report = Some(report),
            Ok(Err(error)) => self.error = Some(error),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error = Some(crate::language::tr("Confronto interrotto.").into())
            }
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(90));
                return;
            }
        }
        self.job = None;
    }
    fn target(&self, studio: &Studio) -> Result<ViewTarget> {
        let left = self.first.locate(studio)?;
        let other = &self.others[self.selected];
        let right = other.locate(studio)?;
        let pair = self.report.as_ref().and_then(|r| r.changes.get(self.index));
        let (a, b) = pair
            .map(|c| (c.left, c.right))
            .unwrap_or((Some(self.first.page), Some(other.page)));
        match (a, b) {
            (Some(l), Some(r)) => {
                let pages = if let Some(report) = &self.report {
                    report.aligned_pages.clone()
                } else {
                    // L'affiancamento manuale rimane disponibile durante l'analisi.
                    let count = studio.engine.page_count(&other.bytes)?;
                    (0..studio.engine.page_count(&self.first.bytes)?)
                        .map(|p| {
                            let n = p + (r - l);
                            (0..count).contains(&n).then_some(n)
                        })
                        .collect()
                };
                Ok((
                    left,
                    l,
                    Some(Partner {
                        left: (self.first.id, self.first.revision),
                        right: (other.id, other.revision),
                        pages,
                    }),
                ))
            }
            (Some(l), None) => Ok((left, l, None)),
            (None, Some(r)) => Ok((right, r, None)),
            _ => Err(crate::language::tr("Nessuna pagina disponibile.").into()),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, engine: &Engine, action: &mut Option<Action>) {
        self.poll(ui.ctx());
        ui.label(if crate::language::english() {
            format!("Before     {}", self.first.label)
        } else {
            format!("Prima     {}", self.first.label)
        });
        let old = self.selected;
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::language::tr("Dopo"));
            crate::choices::popup_by(
                ui,
                "confronto-scheda",
                254.,
                &mut self.selected,
                self.others.len(),
                |i| self.others[i].label.clone(),
            );
            if ui.button(crate::language::tr("Scambia")).clicked() {
                std::mem::swap(&mut self.first, &mut self.others[self.selected]);
                if let Err(e) = self.restart(ui.ctx()) {
                    self.error = Some(e.to_string());
                }
            }
        });
        if self.selected != old {
            if let Err(e) = self.restart(ui.ctx()) {
                self.error = Some(e.to_string());
            }
        }
        ui.small(crate::language::tr("Include le modifiche già applicate anche se non salvate. Verifica testo estraibile, dimensioni e resa visiva a risoluzione ridotta. Metadati e allegati sono esclusi."));
        ui.separator();
        if let Some(job) = &self.job {
            ui.label(crate::language::tr("Confronto delle pagine in corso…"));
            ui.add(
                ProgressBar::new(job.percent.load(Ordering::Relaxed) as f32 / 100.)
                    .show_percentage(),
            );
        }
        if let Some(error) = &self.error {
            ui.colored_label(
                appearance::ui_color(ui.ctx(), RED),
                if crate::language::english() {
                    format!(
                        "Comparison unavailable. {detail}",
                        detail = crate::language::message(error)
                    )
                } else {
                    format!("Confronto non disponibile. {error}")
                },
            );
        }
        if let Some(report) = &self.report {
            ui.label(RichText::new(report.summary()).strong());
            if report.approximate {
                ui.small(crate::language::tr(
                    "Documento esteso. L’allineamento delle pagine può essere approssimativo.",
                ));
            }
            if report.changes.is_empty() {
                ui.label(crate::language::tr(
                    "Non sono emerse differenze nel testo o nelle anteprime analizzate.",
                ));
            } else {
                let previous = self.index;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            self.index > 0,
                            Button::new(crate::language::tr("‹ Precedente")),
                        )
                        .clicked()
                    {
                        self.index -= 1;
                    }
                    crate::choices::popup_by(
                        ui,
                        "differenza-pagina",
                        240.,
                        &mut self.index,
                        report.changes.len(),
                        |i| report.changes[i].label(),
                    );
                    if ui
                        .add_enabled(
                            self.index + 1 < report.changes.len(),
                            Button::new(crate::language::tr("Successiva ›")),
                        )
                        .clicked()
                    {
                        self.index += 1;
                    }
                    ui.small(format!("{} / {}", self.index + 1, report.changes.len()));
                });
                let change = &report.changes[self.index];
                let changed = ui
                    .add_enabled(
                        change.visual && change.left.is_some() && change.right.is_some(),
                        Checkbox::new(
                            &mut self.highlight,
                            crate::language::tr("Evidenzia le differenze visive"),
                        ),
                    )
                    .changed();
                if previous != self.index || changed {
                    self.preview = None;
                }
                let preview = self.preview.get_or_insert_with(|| {
                    Previews::load(
                        ui.ctx(),
                        engine,
                        &self.first,
                        &self.others[self.selected],
                        change,
                        self.highlight,
                    )
                    .map_err(|e| e.to_string())
                });
                match preview {
                    Ok(images) => images.show(ui, change),
                    Err(message) => {
                        ui.label(if crate::language::english() {
                            format!(
                                "Preview unavailable. {detail}",
                                detail = crate::language::message(&message)
                            )
                        } else {
                            format!("Anteprima non disponibile. {message}")
                        });
                    }
                }
                if !change.lines.is_empty() {
                    ui.separator();
                    ScrollArea::vertical()
                        .id_salt(("righe-modificate", self.index))
                        .max_height(122.)
                        .show(ui, |ui| {
                            for line in &change.lines {
                                if let Some((n, text)) = &line.left {
                                    ui.label(if crate::language::english() {
                                        format!("−   Before, line {n}     {text}")
                                    } else {
                                        format!("−   Prima, riga {n}     {text}")
                                    });
                                }
                                if let Some((n, text)) = &line.right {
                                    ui.label(if crate::language::english() {
                                        format!("+   After, line {n}     {text}")
                                    } else {
                                        format!("+   Dopo, riga {n}     {text}")
                                    });
                                }
                            }
                        });
                } else if !change.text_changed {
                    ui.small(crate::language::tr("Testo estratto invariato."));
                }
                if change.abbreviated {
                    ui.small(crate::language::tr(
                        "Estratto ridotto. Apri le pagine per controllare tutto il contenuto.",
                    ));
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            let single = self
                .report
                .as_ref()
                .and_then(|r| r.changes.get(self.index))
                .is_some_and(|c| c.left.is_none() || c.right.is_none());
            if ui
                .button(if single {
                    crate::language::tr("Vai alla pagina")
                } else {
                    crate::language::tr("Affianca pagine")
                })
                .clicked()
            {
                *action = Some(Action::Cmd("review_open"));
            }
            if ui
                .add_enabled(
                    self.report.as_ref().is_some_and(|r| !r.changes.is_empty()),
                    Button::new(crate::language::tr("Esporta confronto…")),
                )
                .clicked()
            {
                *action = Some(Action::Cmd("review_export_diff"));
            }
        });
    }
}

struct AnnotationDraft {
    text: String,
    placement: [f32; 4],
}
impl AnnotationDraft {
    fn new(t: &Thread) -> Option<Self> {
        let [l, b, r, top] = t.bounds?;
        Some(Self {
            text: t.text.clone(),
            placement: [l, b, r - l, top - b],
        })
    }

    fn rect(&self) -> [f32; 4] {
        let [x, y, w, h] = self.placement;
        [x, y, x + w, y + h]
    }

    fn changed(&self, t: &Thread) -> bool {
        t.text != self.text
            || t.bounds.is_some_and(|r| {
                r.iter()
                    .zip(self.rect())
                    .any(|(a, b)| (*a - b).abs() > 0.001)
            })
    }

    fn show(&mut self, ui: &mut Ui, t: &Thread, action: &mut Option<Action>) -> bool {
        ui.separator();
        ui.label(RichText::new(crate::language::tr("Modifica annotazione")).strong());
        ui.add(
            TextEdit::multiline(&mut self.text)
                .id_salt(("modifica-annotazione", t.id))
                .hint_text(crate::language::tr("Testo dell’annotazione"))
                .char_limit(4000)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.small(crate::language::tr("Coordinate PDF in punti, dalla sinistra e dal basso della pagina prima della rotazione."));
        Grid::new(("posizione-annotazione", t.id))
            .num_columns(4)
            .spacing(vec2(12., 8.))
            .show(ui, |ui| {
                for (i, (value, label)) in self
                    .placement
                    .iter_mut()
                    .zip([
                        "X",
                        "Y",
                        crate::language::tr("Larghezza"),
                        crate::language::tr("Altezza"),
                    ])
                    .enumerate()
                {
                    ui.label(label);
                    ui.add(
                        DragValue::new(value)
                            .speed(0.5)
                            .max_decimals(2)
                            .suffix(" pt"),
                    );
                    if i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.changed(t),
                    Button::new(crate::language::tr("Applica al PDF")),
                )
                .clicked()
            {
                *action = Some(Action::Cmd("review_apply"));
            }
            cancel = ui.button(crate::language::tr("Scarta modifiche")).clicked();
        });
        cancel
    }
}

pub(super) struct CommentPanel {
    source: DocumentRef,
    threads: Vec<Thread>,
    selected: usize,
    state: ReviewState,
    filter: Option<ReviewState>,
    search: String,
    author: String,
    reply: String,
    annotation: Option<AnnotationDraft>,
}
impl CommentPanel {
    fn new(studio: &Studio) -> Result<Self> {
        let source = DocumentRef::new(studio.active, studio.current());
        let threads = studio.engine.review_threads(&source.bytes)?;
        let selected = threads
            .iter()
            .position(|t| t.page == source.page)
            .unwrap_or(0);
        let state = threads.get(selected).map(|t| t.state).unwrap_or_default();
        Ok(Self {
            source,
            threads,
            selected,
            state,
            filter: None,
            search: String::new(),
            author: String::new(),
            reply: String::new(),
            annotation: None,
        })
    }
    pub(super) fn dirty(&self) -> bool {
        self.annotation
            .as_ref()
            .zip(self.threads.get(self.selected))
            .is_some_and(|(draft, t)| draft.changed(t))
            || self
                .threads
                .get(self.selected)
                .is_some_and(|t| t.state != self.state || !self.reply.trim().is_empty())
    }
    fn matches(&self, t: &Thread, search: &str) -> bool {
        if self.filter.is_some_and(|state| t.state != state) {
            return false;
        }
        search.is_empty()
            || t.text.to_lowercase().contains(search)
            || t.author.to_lowercase().contains(search)
            || t.events.iter().any(|e| {
                e.message.to_lowercase().contains(search)
                    || e.author.to_lowercase().contains(search)
            })
    }
    fn select(&mut self, n: usize) {
        self.selected = n;
        self.state = self.threads[n].state;
        self.annotation = None;
        self.reply.clear();
    }
    pub(super) fn show(&mut self, ui: &mut Ui, action: &mut Option<Action>) {
        if self.threads.is_empty() {
            ui.label(crate::language::tr(
                "Nessun commento visibile da rivedere in questo PDF.",
            ));
            ui.small(crate::language::tr(
                "Aggiungi una nota o un’evidenziazione dalla scheda Commento.",
            ));
            return;
        }
        let count = self.threads.len();
        let todo = self
            .threads
            .iter()
            .filter(|t| t.state == ReviewState::Open)
            .count();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(if crate::language::english() {
                    format!("{count} threads · {todo} to review")
                } else {
                    format!("{count} discussioni · {todo} da rivedere")
                })
                .strong(),
            );
            if ui
                .add_enabled(
                    !self.dirty(),
                    Button::new(crate::language::tr("Esporta riepilogo…")),
                )
                .clicked()
            {
                *action = Some(Action::Cmd("review_export_comments"));
            }
        });
        let dirty = self.dirty();
        ui.add_enabled_ui(!dirty, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(crate::language::tr("Cerca autore, testo o risposta"))
                        .desired_width(270.)
                        .char_limit(90),
                );
                let mut filter = ReviewState::ALL
                    .iter()
                    .position(|&s| Some(s) == self.filter)
                    .map_or(0, |i| i + 1);
                if crate::choices::popup_by(
                    ui,
                    "filtro-commenti",
                    ui.spacing().combo_width,
                    &mut filter,
                    ReviewState::ALL.len() + 1,
                    |i| {
                        if i == 0 {
                            crate::language::tr("Tutti gli stati")
                        } else {
                            crate::language::tr(ReviewState::ALL[i - 1].label())
                        }
                        .to_owned()
                    },
                )
                .changed()
                {
                    self.filter = filter.checked_sub(1).map(|i| ReviewState::ALL[i]);
                }
            });
        });
        let search = self.search.trim().to_lowercase();
        let shown: Vec<_> = self
            .threads
            .iter()
            .enumerate()
            .filter(|(_, t)| self.matches(t, &search))
            .map(|(i, _)| i)
            .collect();
        if shown.is_empty() {
            ui.label(crate::language::tr(
                "Nessun commento corrisponde alla ricerca.",
            ));
            return;
        }
        if !shown.contains(&self.selected) {
            self.select(shown[0]);
        }
        ScrollArea::vertical()
            .id_salt("elenco-commenti")
            .max_height(122.)
            .show_rows(ui, 23., shown.len(), |ui, range| {
                for n in range {
                    let i = shown[n];
                    let t = &self.threads[i];
                    let label = if crate::language::english() {
                        format!(
                            "Page {}    {}    ·    {}     {}",
                            t.page + 1,
                            t.kind,
                            crate::language::tr(t.state.label()),
                            short(&t.text, 58)
                        )
                    } else {
                        format!(
                            "Pag. {}    {}    ·    {}     {}",
                            t.page + 1,
                            t.kind,
                            crate::language::tr(t.state.label()),
                            short(&t.text, 58)
                        )
                    };
                    let button = Button::selectable(i == self.selected, label)
                        .truncate()
                        .min_size(vec2(ui.available_width(), 23.));
                    if ui.add_enabled(!dirty, button).clicked() {
                        self.select(i);
                    }
                }
            });
        ui.separator();
        let t = &self.threads[self.selected];
        ui.horizontal_wrapped(|ui| {
            let author = if t.author.is_empty() {
                crate::language::tr("Autore non indicato")
            } else {
                t.author.as_str()
            };
            ui.label(
                RichText::new(if crate::language::english() {
                    format!("{} · Page {} · {}", t.kind, t.page + 1, short(author, 72))
                } else {
                    format!("{} · Pagina {} · {}", t.kind, t.page + 1, short(author, 72))
                })
                .strong(),
            );
            if ui
                .add_enabled(!dirty, Button::new(crate::language::tr("Vai alla pagina")))
                .clicked()
            {
                *action = Some(Action::Cmd("review_goto"));
            }
            if t.bounds.is_some()
                && self.annotation.is_none()
                && ui
                    .add_enabled(
                        !dirty,
                        Button::new(crate::language::tr("Modifica annotazione…")),
                    )
                    .clicked()
            {
                self.annotation = AnnotationDraft::new(t);
            }
        });
        if let Some(draft) = &mut self.annotation {
            if draft.show(ui, t, action) {
                self.annotation = None;
            }
            return;
        }
        ScrollArea::vertical()
            .id_salt(("conversazione", t.id, t.events.len()))
            .max_height(130.)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.label(if t.text.is_empty() {
                    crate::language::tr("Annotazione senza testo")
                } else {
                    t.text.as_str()
                });
                for event in &t.events {
                    ui.separator();
                    ui.label(
                        RichText::new(if event.author.is_empty() {
                            crate::language::tr("Revisore").to_owned()
                        } else {
                            short(&event.author, 72)
                        })
                        .strong(),
                    );
                    if !event.message.is_empty() {
                        ui.label(&event.message);
                    }
                    if let Some(state) = event.state {
                        ui.small(if crate::language::english() {
                            format!("Status updated · {}", crate::language::tr(state.label()))
                        } else {
                            format!("Stato aggiornato · {}", crate::language::tr(state.label()))
                        });
                    }
                }
            });
        if !t.editable {
            ui.small(crate::language::tr(
                "Commento bloccato o documento in sola lettura.",
            ));
            return;
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::language::tr("Stato"));
            let mut state = ReviewState::ALL
                .iter()
                .position(|&s| s == self.state)
                .unwrap_or(0);
            if crate::choices::popup(
                ui,
                "stato-commento",
                ui.spacing().combo_width,
                &mut state,
                &ReviewState::ALL.map(ReviewState::label),
            )
            .changed()
            {
                self.state = ReviewState::ALL[state];
            }
            ui.label(crate::language::tr("Nome"));
            ui.add(
                TextEdit::singleline(&mut self.author)
                    .hint_text(crate::language::tr("Revisore"))
                    .char_limit(80)
                    .desired_width(158.),
            );
        });
        ui.add(
            TextEdit::multiline(&mut self.reply)
                .id_salt(("risposta", t.id))
                .hint_text(crate::language::tr("Scrivi una risposta…"))
                .char_limit(4000)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        let current = t.state;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.dirty(),
                    Button::new(crate::language::tr("Applica al PDF")),
                )
                .clicked()
            {
                *action = Some(Action::Cmd("review_apply"));
            }
            if self.dirty() && ui.button(crate::language::tr("Scarta modifiche")).clicked() {
                self.state = current;
                self.reply.clear();
            }
        });
        ui.small(crate::language::tr(
            "Nome, risposta e stato vengono aggiunti al PDF. Salva il documento per conservarli.",
        ));
    }
}

fn save_report(name: &str, content: String) -> Result<()> {
    let Some(mut path) = rfd::FileDialog::new()
        .set_title(crate::language::tr("Esporta riepilogo"))
        .set_file_name(name)
        .add_filter(crate::language::tr("Tabella TSV"), &["tsv"])
        .save_file()
    else {
        return Ok(());
    };
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tsv"))
    {
        path.set_extension("tsv");
    }
    commands::store(&path, content.as_bytes())
}

impl Studio {
    pub(super) fn review_action(&mut self, ctx: &Context, c: &str) -> Result<()> {
        if self.ui.empty || self.current().locked || self.current().pending_edit.is_some() {
            return Err(crate::language::tr(
                "Apri un PDF e completa le modifiche di testo per avviare la revisione.",
            )
            .into());
        }
        self.ui.menu = false;
        match c {
            "compare" => {
                let mut dialog = Dialog::new(
                    "review_compare",
                    crate::language::tr("Confronta documenti"),
                    "",
                );
                dialog.extra.comparison = Some(Box::new(ComparePanel::new(ctx, self)?));
                self.ui.dialog = Some(dialog);
            }
            "review_comments" => {
                let mut dialog = Dialog::new(
                    "review_comments",
                    crate::language::tr("Rivedi commenti"),
                    "",
                );
                dialog.extra.comments = Some(Box::new(CommentPanel::new(self)?));
                self.ui.dialog = Some(dialog);
            }
            "review_open" | "review_export_diff" => {
                let compare = self
                    .ui
                    .dialog
                    .as_ref()
                    .and_then(|d| d.extra.comparison.as_ref())
                    .ok_or(crate::language::tr("Confronto assente."))?;
                let (index, page, pair) = compare.target(self)?;
                if c == "review_export_diff" {
                    let report = compare.report.as_ref().ok_or(crate::language::tr(
                        "Attendi il completamento del confronto.",
                    ))?;
                    return save_report("Confronto.tsv", report.to_tsv());
                }
                self.refresh(ctx, index, page)?;
                self.ui.dialog = None;
                self.ui.facing = false;
                self.ui.compare = pair.is_some();
                self.ui.compare_with = pair;
                self.ui.partner = None;
                self.ui.width_fit = false;
                self.zoom = 0.;
            }
            "review_goto" | "review_apply" | "review_export_comments" => {
                let panel = self
                    .ui
                    .dialog
                    .as_ref()
                    .and_then(|d| d.extra.comments.as_ref())
                    .ok_or(crate::language::tr("Revisione assente."))?;
                let index = panel.source.locate(self)?;
                if index != self.active {
                    return Err(crate::language::tr("Riapri la scheda da rivedere.").into());
                }
                if c == "review_export_comments" {
                    return save_report(
                        crate::language::tr("Revisione commenti.tsv"),
                        review::review_tsv(&panel.threads),
                    );
                }
                let t = panel
                    .threads
                    .get(panel.selected)
                    .ok_or(crate::language::tr("Seleziona un commento."))?;
                if c == "review_goto" {
                    self.refresh(ctx, index, t.page)?;
                    self.ui.dialog = None;
                    self.ui.compare = false;
                    self.ui.facing = false;
                    return Ok(());
                }
                let id = t.id;
                let out = if let Some(draft) = &panel.annotation {
                    self.engine.edit_annotation(
                        &panel.source.bytes,
                        id,
                        &draft.text,
                        draft.rect(),
                    )?
                } else {
                    self.engine.review_comment(
                        &panel.source.bytes,
                        id,
                        &panel.author,
                        &panel.reply,
                        panel.state,
                    )?
                };
                let threads = self.engine.review_threads(&out)?;
                self.change(
                    ctx,
                    out,
                    crate::language::tr(
                        "Commento aggiornato. Salva il PDF per conservare la revisione.",
                    ),
                )?;
                let source = DocumentRef::new(index, self.current());
                if let Some(panel) = self
                    .ui
                    .dialog
                    .as_mut()
                    .and_then(|d| d.extra.comments.as_mut())
                {
                    panel.source = source;
                    panel.threads = threads;
                    panel.filter = None;
                    panel.search.clear();
                    let selected = panel.threads.iter().position(|t| t.id == id).unwrap_or(0);
                    panel.select(selected);
                }
            }
            _ => return Err(crate::language::tr("Comando di revisione non riconosciuto.").into()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(studio: &mut Studio, ctx: &Context) {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(870., 670.))),
                ..Default::default()
            },
            |ctx| studio.draw(ctx),
        );
    }
    fn create() -> Result<(Studio, Context)> {
        let ctx = Context::default();
        let mut s = Studio::new(Engine::load(&library()?)?, false, None);
        s.ui.empty = true;
        let blank = s.engine.blank()?;
        s.open_doc(&ctx, "Originale", blank)?;
        Ok((s, ctx))
    }

    #[test]
    fn compares_an_explicit_pair_of_unsaved_tabs_and_preserves_every_revision() -> Result<()> {
        let (mut s, ctx) = create()?;
        let original = s.current().history.current().clone();
        let text =
            s.engine
                .insert_text(&original, 0, [34., 640.], "Prima", TextStylePdf::default())?;
        s.change(&ctx, text.clone(), "")?;
        s.open_doc(&ctx, "Scheda intermedia", original.clone())?;
        s.open_doc(&ctx, "Seconda", original.clone())?;
        let revised =
            s.engine
                .insert_text(&original, 0, [34., 640.], "Dopo", TextStylePdf::default())?;
        s.change(&ctx, revised.clone(), "")?;
        let right_id = s.current().id;
        s.refresh(&ctx, 0, 0)?;
        s.action(&ctx, Action::Cmd("compare"))?;
        let panel =
            s.ui.dialog
                .as_mut()
                .unwrap()
                .extra
                .comparison
                .as_mut()
                .unwrap();
        assert_eq!(panel.others.len(), 2);
        panel.selected = 1;
        panel.restart(&ctx)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while panel.job.is_some() {
            assert!(std::time::Instant::now() < deadline, "Confronto bloccato");
            std::thread::sleep(std::time::Duration::from_millis(5));
            panel.poll(&ctx);
        }
        assert!(panel.error.is_none(), "{:?}", panel.error);
        assert!(panel.report.as_ref().unwrap().to_tsv().contains("Dopo"));
        for _ in 0..3 {
            frame(&mut s, &ctx);
        }
        let panel =
            s.ui.dialog
                .as_ref()
                .unwrap()
                .extra
                .comparison
                .as_ref()
                .unwrap();
        assert!(matches!(panel.preview, Some(Ok(_))));
        s.action(&ctx, Action::Cmd("review_open"))?;
        assert!(s.ui.compare);
        let pair = s.ui.compare_with.as_ref().unwrap();
        assert_eq!(pair.right.0, right_id);
        assert_eq!(pair.pages, [Some(0)]);
        s.partner(&ctx);
        assert!(s.ui.partner.is_some());
        assert_eq!(s.active, 0);
        assert_eq!(s.docs.len(), 3);
        assert!(Arc::ptr_eq(s.docs[0].history.current(), &text));
        assert!(Arc::ptr_eq(s.docs[1].history.current(), &original));
        assert!(Arc::ptr_eq(s.docs[2].history.current(), &revised));
        assert!(s.docs[0].dirty() && s.docs[2].dirty());
        Ok(())
    }

    #[test]
    fn stale_comparison_cannot_target_another_revision() -> Result<()> {
        let (mut s, ctx) = create()?;
        assert!(s.review_action(&ctx, "compare").is_err());
        let original = s.current().history.current().clone();
        s.open_doc(&ctx, "Seconda", original.clone())?;
        s.action(&ctx, Action::Cmd("compare"))?;
        let text = s.engine.insert_text(
            &original,
            0,
            [34., 640.],
            "Modifica",
            TextStylePdf::default(),
        )?;
        s.change(&ctx, text, "")?;
        assert!(s.review_action(&ctx, "review_open").is_err());
        s.ui.dialog = None;
        assert!(s.current().dirty());
        Ok(())
    }

    #[test]
    fn edit_annotation_in_place_is_isolated_and_undoable() -> Result<()> {
        let (mut app, ctx) = create()?;
        let original = app.current().history.current().clone();
        let note = app.engine.annotate(
            &original,
            0,
            Mark::Note,
            [22., 72., 42., 92.],
            "Nota iniziale",
            &[],
        )?;
        let two = app.engine.annotate(
            &note,
            0,
            Mark::FreeText,
            [30., 200., 300., 258.],
            "Commento iniziale",
            &[],
        )?;
        app.change(&ctx, two.clone(), "")?;
        for index in 0..2 {
            app.action(&ctx, Action::Cmd("review_comments"))?;
            let panel = app
                .ui
                .dialog
                .as_mut()
                .unwrap()
                .extra
                .comments
                .as_mut()
                .unwrap();
            panel.select(index);
            panel.annotation = AnnotationDraft::new(&panel.threads[index]);
            assert!(!panel.dirty());
            let draft = panel.annotation.as_mut().unwrap();
            draft.text = "Modifica  più righe\nRiga successiva".into();
            draft.placement[0] += 10.;
            draft.placement[2] += 20.;
            let rect = draft.rect();
            let text = draft.text.clone();
            assert!(panel.dirty());
            for _ in 0..3 {
                frame(&mut app, &ctx);
            }
            assert!(Arc::ptr_eq(&two, app.current().history.current()));
            app.action(&ctx, Action::Cmd("review_apply"))?;
            let panel = app
                .ui
                .dialog
                .as_ref()
                .unwrap()
                .extra
                .comments
                .as_ref()
                .unwrap();
            assert!(!panel.dirty());
            let edited = &panel.threads[index];
            assert_eq!(edited.text, text);
            assert_eq!(edited.bounds, Some(rect));
            assert!(edited.events.is_empty());
            let others = app.engine.review_threads(&two)?;
            assert_eq!(others[1 - index].text, panel.threads[1 - index].text);
            assert_eq!(others[1 - index].bounds, panel.threads[1 - index].bounds);
            app.action(&ctx, Action::Cmd("review_goto"))?;
            app.action(&ctx, Action::Undo)?;
            assert!(Arc::ptr_eq(&two, app.current().history.current()));
        }
        Ok(())
    }

    #[test]
    fn review_apply_is_one_undoable_change_and_keeps_measurement_menu() -> Result<()> {
        let (mut s, ctx) = create()?;
        let original = s.current().history.current().clone();
        let note = s.engine.annotate(
            &original,
            0,
            Mark::Note,
            [22., 72., 42., 92.],
            "Prima bozza",
            &[],
        )?;
        s.change(&ctx, note.clone(), "")?;
        s.action(&ctx, Action::Cmd("advanced_comment"))?;
        assert_eq!(s.ui.dialog.as_ref().unwrap().cmd, "advanced_comment");
        s.action(&ctx, Action::Cmd("review_comments"))?;
        let panel =
            s.ui.dialog
                .as_mut()
                .unwrap()
                .extra
                .comments
                .as_mut()
                .unwrap();
        assert_eq!(panel.threads.len(), 1);
        assert!(!panel.dirty());
        panel.author = "Giulia".into();
        panel.reply = "Corretto il riferimento.".into();
        panel.state = ReviewState::Completed;
        assert!(panel.dirty());
        for _ in 0..3 {
            frame(&mut s, &ctx);
        }
        assert!(Arc::ptr_eq(&note, s.current().history.current()));
        s.action(&ctx, Action::Cmd("review_apply"))?;
        let panel =
            s.ui.dialog
                .as_ref()
                .unwrap()
                .extra
                .comments
                .as_ref()
                .unwrap();
        assert!(!panel.dirty());
        assert_eq!(panel.threads[0].events.len(), 2);
        assert_eq!(panel.threads[0].events[0].author, "Giulia");
        assert_eq!(panel.threads[0].state, ReviewState::Completed);
        s.action(&ctx, Action::Cmd("review_goto"))?;
        s.action(&ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(&note, s.current().history.current()));
        Ok(())
    }
}
