//! La costruzione della copia e l'eventuale verifica restano fuori dal
//! thread grafico. Si pubblicano soltanto i byte già passati ai controlli.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{channel, Receiver, TryRecvError},
};
use std::time::Duration;
use studio_pdf::archive::{self, Validation};

const DPI: [u16; 3] = [144, 200, 300];

enum Event {
    Progress(i32, i32),
    Verifying,
    Complete(std::result::Result<(Snapshot, Validation), String>),
}

pub(crate) struct Job {
    input: Snapshot,
    stop: Arc<AtomicBool>,
    events: Receiver<Event>,
    status: String,
    fraction: f32,
    result: Option<std::result::Result<(Snapshot, Validation), String>>,
    check_only: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Job {
    fn start(input: Snapshot, dpi: u16, verify: bool, check_only: bool) -> Result<Self> {
        let library = library()?;
        let (sender, events) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let source = input.clone();
        std::thread::Builder::new()
            .name("studio-pdf-archivio".into())
            .spawn(move || {
                let run = || -> Result<(Snapshot, Validation)> {
                    let bytes = if check_only {
                        source
                    } else {
                        let engine = Engine::load(&library)?;
                        engine.archive_copy(&source, dpi, |at, count| {
                            !flag.load(Ordering::Acquire)
                                && sender.send(Event::Progress(at, count)).is_ok()
                        })?
                    };
                    let validation = if verify || check_only {
                        let _ = sender.send(Event::Verifying);
                        archive::validate(&bytes, || flag.load(Ordering::Acquire))
                    } else {
                        Validation::Unchecked(
                            if archive::validator().is_some() {
                                "Verifica esterna deselezionata."
                            } else {
                                "veraPDF non è installato."
                            }
                            .into(),
                        )
                    };
                    Ok((bytes, validation))
                };
                let _ = sender.send(Event::Complete(run().map_err(|e| e.to_string())));
            })?;
        Ok(Self {
            input,
            stop,
            events,
            status: "Preparazione…".into(),
            fraction: 0.,
            result: None,
            check_only,
        })
    }
    fn poll(&mut self) {
        while self.result.is_none() {
            match self.events.try_recv() {
                Ok(Event::Progress(i, n)) => {
                    self.fraction = i as f32 / n as f32;
                    self.status = if i < n {
                        format!("Pagina {} di {n}", i + 1)
                    } else {
                        "Controllo di pagine, pixel e profilo sRGB…".into()
                    };
                }
                Ok(Event::Verifying) => self.status = "Verifica locale con veraPDF…".into(),
                Ok(Event::Complete(out)) => self.result = Some(out),
                Err(TryRecvError::Disconnected) => {
                    self.result = Some(Err("Preparazione interrotta.".into()))
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    fn drawable(&mut self, ui: &mut Ui) {
        self.poll();
        if let Some(result) = &self.result {
            match result {
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                Ok((_, validation)) => {
                    if !self.check_only {
                        ui.label("Controllo interno superato per pagine, pixel, metadati e profilo sRGB.");
                    }
                    match validation {
                        Validation::Passed => {
                            ui.strong("Conformità PDF/A-2b verificata da veraPDF.");
                        }
                        Validation::Failed => {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                "Il documento non ha superato la verifica PDF/A-2b di veraPDF.",
                            );
                        }
                        Validation::Unchecked(message) => {
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                "Conformità PDF/A-2b non verificata.",
                            );
                            ui.label(message);
                            if !self.check_only {
                                ui.small("Prima di consegnare questa copia come PDF/A, falla controllare con veraPDF.");
                            }
                        }
                    }
                }
            }
        } else {
            ui.label(&self.status);
            ui.add(
                ProgressBar::new(self.fraction).animate(crate::appearance::can_animate(ui.ctx())),
            );
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    fn output(&self) -> Option<(&Snapshot, bool)> {
        match self.result.as_ref()? {
            Ok((data, status)) if !self.check_only && *status != Validation::Failed => {
                Some((data, *status == Validation::Passed))
            }
            _ => None,
        }
    }
}

pub(super) fn draw(ui: &mut Ui, d: &mut Dialog) {
    if let Some(job) = d.extra.archive.as_mut() {
        job.drawable(ui);
        return;
    }
    let available = archive::validator().is_some();
    section_title(ui, "Archiviazione PDF/A-2b");
    crate::preferences::radio(
        ui,
        &mut d.extra.flags[1],
        false,
        "Prepara una copia per l’archivio",
    );
    ui.add_enabled_ui(!d.extra.flags[1],|ui|{
        ui.label("Ogni pagina diventa un’immagine a colori. Testo, collegamenti e moduli non saranno interattivi o ricercabili. Il PDF aperto resta intatto.");
        ui.horizontal(|ui|{
            ui.label("Risoluzione");
            for (i,dpi) in DPI.into_iter().enumerate(){crate::preferences::radio(ui,&mut d.extra.choice,i,format!("{dpi} dpi"));}
        });
        if available{crate::preferences::check(ui,&mut d.extra.flags[0],"Verifica la copia con veraPDF sul Mac");}
    });
    ui.separator();
    ui.add_enabled_ui(available, |ui| {
        crate::preferences::radio(
            ui,
            &mut d.extra.flags[1],
            true,
            "Verifica solo il PDF aperto con veraPDF",
        );
    });
    if !available {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "veraPDF non trovato. La copia avrà conformità non verificata.",
        );
        ui.small("Il controllo interno verifica la leggibilità e le immagini. Per la verifica completa serve veraPDF installato sul Mac.");
    }
}

pub(super) fn footer(ui: &mut Ui, d: &Dialog, action: &mut Option<Action>) -> bool {
    let title = if let Some(job) = &d.extra.archive {
        job.output().map(|(_, verified)| {
            if verified {
                "Salva copia…"
            } else {
                "Salva copia non verificata…"
            }
        })
    } else if d.extra.flags[1] {
        Some("Verifica")
    } else {
        Some("Prepara")
    };
    if let Some(title) = title {
        if ui
            .add(
                Button::new(RichText::new(title).color(WHITE))
                    .fill(BLUE)
                    .min_size(vec2(90., 26.)),
            )
            .clicked()
        {
            *action = Some(Action::Submit);
        }
    }
    let complete = d
        .extra
        .archive
        .as_ref()
        .is_some_and(|job| job.result.is_some());
    ui.add_sized(
        [75., 26.],
        Button::new(if complete { "Chiudi" } else { "Annulla" }),
    )
    .clicked()
}

pub(super) fn submit(studio: &mut Studio) -> Result<()> {
    let input = studio.current().history.current().clone();
    let name = studio.current().name.clone();
    let d = studio.ui.dialog.as_mut().ok_or("Finestra assente.")?;
    if let Some(job) = &d.extra.archive {
        let Some((data, verified)) = job.output() else {
            return Ok(());
        };
        if !Arc::ptr_eq(&input, &job.input) {
            return Err("Il documento è cambiato. Prepara una nuova copia.".into());
        }
        let suffix = if verified {
            "PDF-A-2b"
        } else {
            "archivio - conformità non verificata"
        };
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Salva copia per l’archivio")
            .set_file_name(format!("{name} - {suffix}.pdf"))
            .add_filter("PDF", &["pdf"])
            .save_file()
        {
            saving::write_copy(&path, data)?;
            studio.ui.dialog = None;
            studio.status = if verified {
                "Copia PDF/A-2b verificata e salvata."
            } else {
                "Copia salvata con conformità PDF/A-2b non verificata."
            }
            .into();
        }
    } else {
        let dpi = *DPI.get(d.extra.choice).ok_or("Risoluzione non valida.")?;
        d.extra.archive = Some(Job::start(input, dpi, d.extra.flags[0], d.extra.flags[1])?);
    }
    Ok(())
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "richiede PDFIUM_LIB e profilo sRGB di sistema"]
fn archivio_pannello_firma_conferma_password_e_lavoro_su_copia() -> Result<()> {
    let ctx = Context::default();
    let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
    let sample = studio
        .engine
        .image_document(&image::DynamicImage::new_rgb8(130, 100), [320., 240.])?;
    studio.open_doc(&ctx, "Copia di prova", sample.clone())?;
    studio.action(&ctx, Action::Cmd("digital"))?;
    let dialog = studio.ui.dialog.as_mut().unwrap();
    assert!(dialog.extra.placement.is_some());
    dialog.extra.flags[0] = true;
    let _ = ctx.run(RawInput::default(), |ctx| {
        CentralPanel::default().show(ctx, |ui| {
            digital::draw(ui, dialog, &mut None);
        });
    });
    let [x, y, r, t] = dialog.rect;
    assert!(x >= 0. && y >= 0. && r <= 320. && t <= 240. && r - x >= 80. && t - y >= 30.);
    studio.ui.dialog = None;
    studio.action(&ctx, Action::Cmd("permissions"))?;
    let d = studio.ui.dialog.as_mut().unwrap();
    d.extra.secret = "esempio".into();
    d.extra.opening_confirm = "conferma errata".into();
    assert!(studio
        .action(&ctx, Action::Submit)
        .unwrap_err()
        .to_string()
        .contains("apertura"));
    studio.ui.dialog = None;
    studio.action(&ctx, Action::Cmd("advanced_convert"))?;
    studio.action(&ctx, Action::Cmd("pdfa"))?;
    let d = studio.ui.dialog.as_mut().unwrap();
    d.extra.flags[0] = false;
    studio.action(&ctx, Action::Submit)?;
    let job = studio
        .ui
        .dialog
        .as_mut()
        .unwrap()
        .extra
        .archive
        .as_mut()
        .unwrap();
    let limit = std::time::Instant::now() + Duration::from_secs(12);
    while job.result.is_none() && std::time::Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(10));
        job.poll();
    }
    let (out, verified) = job.output().ok_or("Copia mancante.")?;
    assert!(!verified);
    assert!(!Arc::ptr_eq(out, &sample));
    let out = out.clone();
    job.result = Some(Ok((out, Validation::Failed)));
    assert!(job.output().is_none());
    assert!(Arc::ptr_eq(&sample, studio.current().history.current()));
    Ok(())
}
