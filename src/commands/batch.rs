//! Il lotto legge solo i file scelti su disco. Le bozze aperte e il motore
//! della finestra principale rimangono separati dalla conversione.
use super::*;
use std::io::Read;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{channel, Receiver, TryRecvError},
};
use std::time::Duration;
use studio_pdf::Office;

pub(crate) const OPERATIONS: [(&str, &str, Option<Office>); 6] = [
    ("Comprimi PDF", "pdf", None),
    ("PDF a Word", "docx", Some(Office::WordTables)),
    ("PDF a Excel", "xlsx", Some(Office::Excel)),
    (
        "PDF a PowerPoint · Testo modificabile",
        "pptx",
        Some(Office::Slides),
    ),
    (
        "PDF a PowerPoint · Pagine come immagini",
        "pptx",
        Some(Office::SlideImages),
    ),
    ("Estrai testo", "txt", None),
];

const MAX_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_FILES: usize = 500;

enum Event {
    Start(String),
    Report(bool, String),
    End,
}

pub(crate) struct Job {
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    total: usize,
    saved: usize,
    current: String,
    report: Vec<(bool, String)>,
    pub(crate) done: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn display(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn destination(input: &Path, folder: &Path, extension: &str) -> Result<PathBuf> {
    let stem = input
        .file_stem()
        .ok_or(crate::language::tr("Nome del documento non valido."))?
        .to_string_lossy();
    if !OPERATIONS.iter().any(|op| op.1 == extension) || !fs::symlink_metadata(folder)?.is_dir() {
        return Err(crate::language::tr("Destinazione del lotto non valida.").into());
    }
    let stem = clean_stem(&stem);
    let suffix = if extension == "pdf" {
        crate::language::tr(" - compresso")
    } else {
        ""
    };
    for n in 1..=1000 {
        let copy = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let candidate = folder.join(format!("{stem}{suffix}{copy}.{extension}"));
        if candidate.parent() != Some(folder) {
            return Err(crate::language::tr("Nome di destinazione non valido.").into());
        }
        // Un collegamento interrotto occupa comunque il nome.
        match fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Err(e) => return Err(e.into()),
            Ok(_) => continue,
        }
    }
    Err(crate::language::tr("Troppi file con lo stesso nome.").into())
}

pub(crate) fn convert(
    engine: &Engine,
    input: &Path,
    folder: &Path,
    choice: usize,
    stop: &AtomicBool,
) -> Result<String> {
    let (_, ext, format) = *OPERATIONS
        .get(choice)
        .ok_or(crate::language::tr("Operazione non valida."))?;
    let metadata = fs::symlink_metadata(input)?;
    if !metadata.is_file()
        || !input
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
    {
        return Err(crate::language::tr("Scegli un file PDF locale.").into());
    }
    if metadata.len() > MAX_BYTES {
        return Err(crate::language::tr("File oltre 128 MB. Aprilo singolarmente.").into());
    }
    let mut bytes = Vec::new();
    let mut file = fs::File::open(input)?;
    let opened = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (opened.dev(), opened.ino()) != (metadata.dev(), metadata.ino()) {
            return Err(crate::language::tr("File sostituito prima della lettura.").into());
        }
    }
    (&mut file).take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() || file.metadata()?.modified()? != opened.modified()? {
        return Err(crate::language::tr("File modificato durante la lettura.").into());
    }
    if stop.load(Ordering::Acquire) {
        return Err(crate::language::tr("Interrotto.").into());
    }
    let out = destination(input, folder, ext)?;
    let data: Snapshot = if let Some(result) =
        studio_pdf::worker::batch(engine, &bytes, choice, stop)?
    {
        result
    } else if let Some(mode) = format {
        engine.office(&bytes, mode)?.into()
    } else if ext == "txt" {
        engine.export_text(&bytes, stop)?.into_bytes().into()
    } else {
        let smaller = engine.page_op(&bytes, 0, Op::Compress)?;
        if smaller.len() >= bytes.len() {
            return Err(
                crate::language::tr("Nessuna riduzione possibile. Nessuna copia creata.").into(),
            );
        }
        smaller
    };
    if stop.load(Ordering::Acquire) {
        return Err(crate::language::tr("Interrotto.").into());
    }
    saving::write_copy(&out, &data)?;
    Ok(display(&out))
}

impl Job {
    fn start(files: Vec<PathBuf>, folder: PathBuf, choice: usize) -> Result<Self> {
        if files.is_empty() || files.len() > MAX_FILES {
            return Err(crate::language::tr("Scegli da 1 a 500 PDF.").into());
        }
        if choice >= OPERATIONS.len() {
            return Err(crate::language::tr("Scegli il tipo di esportazione.").into());
        }
        let folder = folder.canonicalize()?;
        if !folder.is_dir() {
            return Err(crate::language::tr("Scegli una cartella di destinazione.").into());
        }
        let total = files.len();
        let library = library()?;
        let (sender, events) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("studio-pdf-lotto".into())
            .spawn(move || {
                let engine = match Engine::load(&library) {
                    Ok(engine) => engine,
                    Err(error) => {
                        let _ = sender.send(Event::Report(false, crate::language::message(error)));
                        let _ = sender.send(Event::End);
                        return;
                    }
                };
                for input in files {
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    let name = display(&input);
                    if sender.send(Event::Start(name.clone())).is_err() {
                        return;
                    }
                    let message = match convert(&engine, &input, &folder, choice, &flag) {
                        Ok(output) => Event::Report(true, format!("{name} → {output}")),
                        Err(error) => Event::Report(
                            false,
                            format!("{name} · {}", crate::language::message(error)),
                        ),
                    };
                    if sender.send(message).is_err() {
                        return;
                    }
                }
                let _ = sender.send(Event::End);
            })?;
        Ok(Self {
            events,
            stop,
            total,
            saved: 0,
            current: String::new(),
            report: vec![],
            done: false,
        })
    }

    fn poll(&mut self) {
        while !self.done {
            match self.events.try_recv() {
                Ok(Event::Start(name)) => self.current = name,
                Ok(Event::Report(ok, line)) => {
                    self.saved += usize::from(ok);
                    self.report.push((ok, line));
                }
                Ok(Event::End) => self.done = true,
                Err(TryRecvError::Disconnected) => {
                    self.report.push((
                        false,
                        crate::language::tr(
                            "Operazione interrotta. Le copie già create sono disponibili.",
                        )
                        .into(),
                    ));
                    self.done = true;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        self.poll();
        if self.done {
            ui.strong(if crate::language::english() {
                format!("Created copies for {} of {} files.", self.saved, self.total)
            } else {
                format!("Copie create per {} file su {}.", self.saved, self.total)
            });
        } else {
            ui.strong(if crate::language::english() {
                format!(
                    "File {} of {}",
                    (self.report.len() + 1).min(self.total),
                    self.total
                )
            } else {
                format!(
                    "File {} di {}",
                    (self.report.len() + 1).min(self.total),
                    self.total
                )
            });
            ui.label(&self.current);
            ui.add(
                ProgressBar::new(self.report.len() as f32 / self.total as f32)
                    .animate(crate::appearance::can_animate(ui.ctx())),
            );
            ui.small(crate::language::tr(
                "Se interrompi, le copie già create restano nella cartella.",
            ));
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        ScrollArea::vertical()
            .id_salt("lotto-risultati")
            .max_height(240.)
            .show(ui, |ui| {
                for (ok, line) in self.report.iter().rev() {
                    if *ok {
                        ui.label(line);
                    } else {
                        ui.colored_label(ui.visuals().warn_fg_color, line);
                    }
                }
            });
    }
}

pub(crate) fn draw(ui: &mut Ui, d: &mut Dialog) {
    if let Some(job) = d.extra.batch.as_mut() {
        job.draw(ui);
        return;
    }
    if let Some(picker) = &d.extra.batch_picker {
        match picker.try_recv() {
            Ok(paths) => {
                d.extra.batch_files = paths;
                d.extra.batch_picker = None;
            }
            Err(TryRecvError::Disconnected) => d.extra.batch_picker = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    workflows::section_title(ui, crate::language::tr("Documenti di origine"));
    ui.horizontal(|ui| {
        if ui.button(crate::language::tr("Scegli PDF…")).clicked() {
            let (sender, receiver) = channel();
            match open_events::select_pdf(open_events::Picker::Batch(sender)) {
                Ok(()) => {
                    d.extra.batch_picker = Some(receiver);
                    ui.ctx().request_repaint();
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, crate::language::message(error));
                }
            }
        }
        ui.label(if crate::language::english() {
            format!("{} files selected", d.extra.batch_files.len())
        } else {
            format!("{} file selezionati", d.extra.batch_files.len())
        });
    });
    if !d.extra.batch_files.is_empty() {
        ScrollArea::vertical()
            .id_salt("lotto-origine")
            .max_height(82.)
            .show(ui, |ui| {
                for path in &d.extra.batch_files {
                    ui.small(display(path))
                        .on_hover_text(path.display().to_string());
                }
            });
    }
    ui.small(crate::language::tr(
        "Usa le versioni salvate su disco. Fino a 500 PDF di 128 MB ciascuno.",
    ));
    ui.separator();
    workflows::section_title(ui, crate::language::tr("Operazione"));
    for (i, (label, _, _)) in OPERATIONS.iter().enumerate() {
        crate::preferences::radio(ui, &mut d.extra.choice, i, crate::language::tr(label));
    }
    ui.small(match d.extra.choice {
        0=>crate::language::tr("Crea una copia solo se il PDF diventa più piccolo. Le immagini mantengono la risoluzione."),
        1=>crate::language::tr("Le tabelle riconosciute sono modificabili in Word."),
        2=>crate::language::tr("Il foglio Dati contiene le tabelle riconosciute con numeri, importi e percentuali."),
        3=>crate::language::tr("Le scritte compatibili diventano caselle di testo. La disposizione può variare."),
        4=>crate::language::tr("Ogni pagina diventa una diapositiva con le proporzioni originali."),
        _=>crate::language::tr("Crea un TXT UTF-8 per ogni documento con testo selezionabile. Per le scansioni esegui prima l’OCR."),
    });
    ui.separator();
    workflows::section_title(ui, crate::language::tr("Destinazione"));
    if ui.button(crate::language::tr("Scegli cartella…")).clicked() {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            d.extra.file = Some(path);
        }
    }
    if let Some(path) = &d.extra.file {
        ui.label(path.display().to_string());
    }
    ui.small(crate::language::tr(
        "Gli originali restano intatti. Le copie con lo stesso nome vengono numerate.",
    ));
    #[cfg(target_os = "macos")]
    crate::automation::shortcuts(ui, d.extra.choice);
}

pub(crate) fn submit(d: &mut Dialog) -> Result<()> {
    if d.extra.batch.is_none() {
        let folder = d
            .extra
            .file
            .clone()
            .ok_or(crate::language::tr("Scegli la cartella di destinazione."))?;
        d.extra.batch = Some(Job::start(
            d.extra.batch_files.clone(),
            folder,
            d.extra.choice,
        )?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn policy_batch_destination() -> Result<()> {
        let root = std::env::temp_dir().canonicalize()?;
        let p = destination(Path::new("../../.dati\u{202e}.app.pdf"), &root, "xlsx")?;
        assert_eq!(p.parent(), Some(root.as_path()));
        assert!(p
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("dati__app"));
        assert!(destination(Path::new("x.pdf"), &root, "../xx").is_err());
        Ok(())
    }
    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn lotto_dalla_home_resiste_a_errori_omonimi_e_annullamento() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "studio-lotto-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&root)?;
        let other = root.join("Altri");
        fs::create_dir(&other)?;
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let source = studio.engine.insert_text(
            &studio.engine.blank()?,
            0,
            [20., 600.],
            "Fattura",
            TextStylePdf::default(),
        )?;
        let first = root.join("Prova.pdf");
        let second = other.join("Prova.pdf");
        let bad = root.join("Guasto.pdf");
        let occupied = root.join("Prova.xlsx");
        fs::write(&first, &source)?;
        fs::write(&second, &source)?;
        fs::write(&bad, b"errore")?;
        fs::write(&occupied, b"preesistente")?;
        studio.action(&ctx, Action::Cmd("batch"))?;
        let dialog = studio.ui.dialog.as_mut().unwrap();
        assert_eq!(dialog.cmd, "batch");
        assert!(super::submit(dialog).is_err());
        dialog.extra.file = Some(root.clone());
        dialog.extra.choice = 2;
        dialog.extra.batch_files = vec![first.clone(), bad, second.clone()];
        studio.action(&ctx, Action::Submit)?;
        let job = studio
            .ui
            .dialog
            .as_mut()
            .unwrap()
            .extra
            .batch
            .as_mut()
            .unwrap();
        let limit = std::time::Instant::now() + Duration::from_secs(10);
        while !job.done && std::time::Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(10));
            job.poll();
        }
        assert!(job.done);
        assert_eq!(job.saved, 2, "{:?}", job.report);
        assert_eq!(job.report.len(), 3);
        assert!(!job.report[1].0);
        for n in 2..=3 {
            let path = root.join(format!("Prova ({n}).xlsx"));
            let data = fs::read(path)?;
            let mut archive = zip::ZipArchive::new(Cursor::new(&data))?;
            assert!(archive.by_name("xl/workbook.xml").is_ok());
        }
        assert_eq!(fs::read(&first)?, source.as_ref());
        assert_eq!(fs::read(second)?, source.as_ref());
        assert_eq!(fs::read(occupied)?, b"preesistente");
        assert!(convert(&studio.engine, &first, &root, 1, &AtomicBool::new(true)).is_err());
        assert!(!root.join("Prova.docx").exists());
        assert!(!root.join("Guasto.xlsx").exists());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
