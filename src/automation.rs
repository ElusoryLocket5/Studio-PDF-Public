//! Percorso senza finestra per Comandi Rapidi. Le destinazioni sono sempre
//! sottocartelle nuove. Gli argomenti restano percorsi, mai codice da eseguire.
use super::*;
use commands::batch;
use std::{ffi::OsString, sync::atomic::AtomicBool};

const CODES: [&str; batch::OPERATIONS.len()] = [
    "comprimi",
    "word",
    "excel",
    "powerpoint",
    "diapositive",
    "testo",
];
const HELP: &str = "Uso: studio-pdf --automazione OPERAZIONE --destinazione CARTELLA -- FILE.pdf [ALTRI.pdf …]
Operazioni: comprimi, word, excel, powerpoint (testo), diapositive (immagini), testo (TXT UTF-8).
Viene creata una nuova sottocartella nella cartella indicata. Il suo percorso è restituito su stdout.
Elabora da 1 a 500 PDF locali, fino a 128 MB ciascuno. I file originali restano invariati.
Se una conversione fallisce il comando restituisce 1 e segnala su stderr le copie eventualmente riuscite.";

fn command_help() -> &'static str {
    if crate::language::english() {
        "Usage: studio-pdf --automazione OPERATION --destinazione FOLDER -- FILE.pdf [MORE.pdf …]
Operations: comprimi, word, excel, powerpoint (text), diapositive (images), testo (UTF-8 TXT).
Creates a new subfolder in the selected folder and writes its path to stdout.
Processes 1 to 500 local PDFs of up to 128 MB each. The originals remain unchanged.
If any operation fails the command returns 1 and reports successful copies on stderr."
    } else {
        HELP
    }
}

#[cfg(target_os = "macos")]
fn template(choice: usize) -> Result<String> {
    let exe = env::current_exe()?;
    let path = exe
        .to_str()
        .filter(|s| !s.chars().any(char::is_control))
        .ok_or(crate::language::tr(
            "Il percorso dell’app non è rappresentabile nello script.",
        ))?;
    let code = CODES
        .get(choice)
        .ok_or(crate::language::tr("Scegli un’operazione."))?;
    // Quote the one literal (the path to our executable). User files arrive
    // exclusively as positional arguments, including spaces, $, quotes and *.
    Ok(format!(
        r#"exec '{}' --automazione {code} --destinazione "$HOME/Downloads" -- "$@""#,
        path.replace('\'', "'\"'\"'")
    ))
}

#[cfg(target_os = "macos")]
pub(super) fn shortcuts(ui: &mut Ui, choice: usize) {
    ui.separator();
    ui.collapsing(crate::language::tr("Finder e Comandi Rapidi"), |ui| {
        ui.label(crate::language::tr("Nel Finder seleziona i PDF e scegli Servizi → Elabora in lotto con Studio PDF…"));
        ui.small(crate::language::tr("Se il servizio non è visibile, abilitalo in Impostazioni di Sistema → Tastiera → Abbreviazioni da tastiera → Servizi."));
        ui.separator();
        ui.label(crate::language::tr("In Comandi Rapidi aggiungi «Esegui script shell», passa i file come argomenti e incolla il modello per l’operazione scelta."));
        ui.small(crate::language::tr("Lo script elabora le copie salvate su disco e crea una nuova cartella in Download. Puoi cambiare la destinazione nello script."));
        match template(choice) {
            Ok(script) => {
                let key = ui.id().with(("modello-copiato", choice));
                if ui.button(crate::language::tr("Copia script per Comandi Rapidi")).clicked() {
                    ui.ctx().copy_text(script.clone());
                    let now = ui.input(|i| i.time);
                    ui.data_mut(|d| d.insert_temp(key, now));
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(3));
                }
                if ui.data(|d| d.get_temp::<f64>(key)).is_some_and(|t| ui.input(|i| i.time) - t < 3.) {
                    ui.strong(crate::language::tr("Script copiato"));
                }
                ui.add(Label::new(RichText::new(script).monospace().small()).wrap().selectable(true));
            }
            Err(error) => {
                ui.label(crate::language::message(error));
            }
        }
    });
}

pub(crate) fn selection(paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() || paths.len() > batch::MAX_FILES {
        return Err(crate::language::tr("Scegli da 1 a 500 PDF.").into());
    }
    for path in paths {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            || !fs::symlink_metadata(path)?.is_file()
        {
            return Err(crate::language::tr(
                "Scegli esclusivamente file PDF locali, senza cartelle o collegamenti.",
            )
            .into());
        }
    }
    Ok(())
}

fn fresh_folder(parent: &Path, code: &str) -> Result<PathBuf> {
    if !fs::symlink_metadata(parent)?.is_dir() {
        return Err(crate::language::tr(
            "Indica una cartella di destinazione esistente, senza collegamenti.",
        )
        .into());
    }
    let base = parent.canonicalize()?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for n in 1..=1000 {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let candidate = base.join(format!("Studio PDF - {code}{suffix}"));
        match builder.create(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(crate::language::tr("Troppi lotti con lo stesso nome nella destinazione.").into())
}

fn execute(mut args: impl Iterator<Item = OsString>) -> Result<PathBuf> {
    let operation = args.next().ok_or_else(command_help)?;
    let choice = CODES
        .iter()
        .position(|code| operation == *code)
        .ok_or_else(command_help)?;
    if args.next().is_none_or(|a| a != "--destinazione") {
        return Err(command_help().into());
    }
    let parent = PathBuf::from(
        args.next()
            .filter(|s| !s.is_empty())
            .ok_or_else(command_help)?,
    );
    if args.next().is_none_or(|a| a != "--") {
        return Err(command_help().into());
    }
    let files = args
        .take(batch::MAX_FILES + 1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    selection(&files)?;
    let engine = Engine::load(&library()?)?;
    let folder = fresh_folder(&parent, CODES[choice])?;
    let mut failures = 0;
    for (i, input) in files.iter().enumerate() {
        if let Err(error) = batch::convert(&engine, input, &folder, choice, &AtomicBool::new(false))
        {
            failures += 1;
            if crate::language::english() {
                eprintln!(
                    "PDF {} of {} · {detail}",
                    i + 1,
                    files.len(),
                    detail = crate::language::message(&error)
                )
            } else {
                eprintln!("PDF {} di {} · {error}", i + 1, files.len())
            };
        }
    }
    if failures == files.len() {
        // Remove only an empty directory we created. Never recurse, even if a
        // different process has placed another file here in the meantime.
        let _ = fs::remove_dir(&folder);
        return Err(crate::language::tr("Nessuna conversione completata.").into());
    }
    if failures > 0 {
        return Err(if crate::language::english() {
            format!(
                "{failures} conversions failed. The remaining copies are in {}",
                folder.display()
            )
        } else {
            format!(
                "{failures} conversioni non riuscite. Le altre copie sono in {}",
                folder.display()
            )
        }
        .into());
    }
    Ok(folder)
}

pub(super) fn run(args: impl Iterator<Item = OsString>) -> Result<()> {
    let mut args = args.peekable();
    if args.peek().is_some_and(|s| s == "--aiuto" || s == "--help") {
        println!("{}", command_help());
        return Ok(());
    }
    let folder = execute(args)?;
    println!("{}", folder.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Sandbox(PathBuf);
    impl Sandbox {
        fn create() -> Result<Self> {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "studio-automation-{}-{}-{}",
                NEXT.fetch_add(1, Ordering::Relaxed),
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_nanos()
            ));
            fs::create_dir(&path)?;
            Ok(Self(path))
        }
        fn args(&self, op: &str, inputs: &[&Path]) -> Vec<OsString> {
            let mut args = vec![
                op.into(),
                "--destinazione".into(),
                self.0.clone().into_os_string(),
                "--".into(),
            ];
            args.extend(inputs.iter().map(|p| p.as_os_str().to_owned()));
            args
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn automation_argument_boundaries_and_symlinks() -> Result<()> {
        let dir = Sandbox::create()?;
        let source = dir.0.join("Una copia.pdf");
        fs::write(&source, b"test")?;
        assert!(execute(dir.args("testo", &[]).into_iter()).is_err());
        assert!(execute(dir.args("elimina", &[&source]).into_iter()).is_err());
        let mut args = dir.args("testo", &[&source]);
        args.remove(3);
        assert!(execute(args.into_iter()).is_err());
        assert!(selection(&vec![source.clone(); 501]).is_err());
        assert!(selection(std::slice::from_ref(&dir.0)).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let shortcut = dir.0.join("collegamento.pdf");
            symlink(&source, &shortcut)?;
            assert!(execute(dir.args("testo", &[&shortcut]).into_iter()).is_err());
            let redirect = dir.0.join("Studio PDF - testo");
            symlink(&dir.0, &redirect)?;
            assert!(fresh_folder(&redirect, "testo").is_err());
            assert_eq!(
                fresh_folder(&dir.0, "testo")?,
                dir.0.canonicalize()?.join("Studio PDF - testo (2)")
            );
        }
        #[cfg(target_os = "macos")]
        for (i, code) in CODES.iter().enumerate() {
            let script = template(i)?;
            assert!(script.contains(&format!("--automazione {code} --destinazione ")));
            assert!(script.ends_with(r#" -- "$@""#));
        }
        assert_eq!(fs::read(source)?, b"test");
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn automation_two_pages_duplicate_names_partial_errors_no_overwrite() -> Result<()> {
        let dir = Sandbox::create()?;
        let engine = Engine::load(&library()?)?;
        let first = engine.insert_text(
            &engine.blank()?,
            0,
            [20., 600.],
            "Pagina uno",
            TextStylePdf::default(),
        )?;
        let last = engine.insert_text(
            &engine.blank()?,
            0,
            [20., 600.],
            "Pagina due",
            TextStylePdf::default(),
        )?;
        let both = engine.import_pages(&first, &last, 1, false)?;
        let name = "Prova 'à' $1.PDF";
        let a = dir.0.join(name);
        let b = dir.0.join("altri").join(name);
        fs::create_dir(dir.0.join("altri"))?;
        fs::write(&a, &both)?;
        fs::write(&b, &both)?;
        let one = execute(dir.args("testo", &[&a, &b]).into_iter())?;
        let files = fs::read_dir(&one)?.collect::<std::io::Result<Vec<_>>>()?;
        assert_eq!(files.len(), 2);
        for f in files {
            let text = fs::read_to_string(f.path())?;
            assert!(
                text.contains("Pagina uno") && text.contains("Pagina due") && text.contains('\x0c')
            );
        }
        let two = execute(dir.args("testo", &[&a]).into_iter())?;
        assert_ne!(one, two);
        let bad = dir.0.join("danneggiato.pdf");
        fs::write(&bad, b"errore")?;
        assert!(execute(dir.args("testo", &[&bad]).into_iter()).is_err());
        assert!(!dir.0.join("Studio PDF - testo (3)").exists());
        assert!(execute(dir.args("testo", &[&a, &bad]).into_iter()).is_err());
        assert_eq!(
            fs::read_dir(dir.0.join("Studio PDF - testo (3)"))?.count(),
            1
        );
        assert_eq!(fs::read(&a)?, both.as_ref());
        assert_eq!(fs::read(&b)?, both.as_ref());
        assert_eq!(fs::read_dir(one)?.count(), 2);
        Ok(())
    }
}
