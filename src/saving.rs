//! Salvataggio esplicito, distinto dalle copie di recupero private.
use super::*;
use std::io::{Read, Write};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Save,
    As,
    Copy,
}
#[derive(PartialEq, Eq)]
pub(super) enum Decision {
    Save,
    Discard,
    Cancel,
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// Read in chunks so a very large external file cannot exhaust memory.
fn unchanged(path: &Path, baseline: &[u8]) -> Result<fs::Metadata> {
    let conflict =
        "Il PDF sul disco è cambiato. Usa Salva con nome per conservare le tue modifiche.";
    let meta = fs::symlink_metadata(path)
        .map_err(|_| "File spostato o non accessibile. Usa Salva con nome.")?;
    if !meta.is_file() || meta.permissions().readonly() || meta.len() != baseline.len() as u64 {
        return Err(conflict.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err("File collegato ad altri percorsi. Usa Salva con nome.".into());
        }
    }
    let mut input = fs::File::open(path)?;
    let mut buf = vec![0u8; 65536];
    for chunk in baseline.chunks(buf.len()) {
        let slice = &mut buf[..chunk.len()];
        input.read_exact(slice)?;
        if slice != chunk {
            return Err(conflict.into());
        }
    }
    if input.read(&mut buf[..1])? > 0 {
        return Err(conflict.into());
    }
    Ok(meta)
}

#[cfg(target_os = "macos")]
fn preserve_metadata(from: &Path, to: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    unsafe extern "C" {
        fn copyfile(
            from: *const std::ffi::c_char,
            to: *const std::ffi::c_char,
            state: *mut std::ffi::c_void,
            flags: u32,
        ) -> i32;
    }
    let src = CString::new(from.as_os_str().as_bytes())?;
    let dst = CString::new(to.as_os_str().as_bytes())?;
    // Darwin COPYFILE_ACL | COPYFILE_XATTR, without copying old data or timestamps.
    if unsafe { copyfile(src.as_ptr(), dst.as_ptr(), std::ptr::null_mut(), 1 | 4) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn write_pdf(path: &Path, data: &[u8], original: Option<&[u8]>) -> Result<()> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = parent.join(format!(
        ".studio-{}-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos(),
        SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.create_new(true).write(true).open(&tmp)?;
    let guard = Temporary(tmp);
    file.write_all(data)?;
    file.sync_all()?;
    if let Some(baseline) = original {
        let metadata = unchanged(path, baseline)?;
        #[cfg(target_os = "macos")]
        preserve_metadata(path, &guard.0)?;
        file.set_permissions(metadata.permissions())?;
        file.sync_all()?;
        let current = fs::symlink_metadata(path)?;
        if current.modified()? != metadata.modified()? || current.len() != metadata.len() {
            return Err("Il file è cambiato durante il salvataggio.".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if current.ino() != metadata.ino()
                || current.dev() != metadata.dev()
                || current.ctime() != metadata.ctime()
                || current.ctime_nsec() != metadata.ctime_nsec()
            {
                return Err("Il file è stato sostituito durante il salvataggio.".into());
            }
        }
        fs::rename(&guard.0, path)?;
    } else {
        // Publish the completed file without replacing a late-arriving namesake.
        #[cfg(target_os = "macos")]
        {
            use std::{ffi::CString, os::unix::ffi::OsStrExt};
            unsafe extern "C" {
                fn renamex_np(
                    src: *const std::ffi::c_char,
                    dst: *const std::ffi::c_char,
                    flags: u32,
                ) -> i32;
            }
            let src = CString::new(guard.0.as_os_str().as_bytes())?;
            let dst = CString::new(path.as_os_str().as_bytes())?;
            if unsafe { renamex_np(src.as_ptr(), dst.as_ptr(), 4) } != 0 {
                // RENAME_EXCL
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    return Err("Nome già in uso. Scegli un altro nome.".into());
                }
                return Err(error.into());
            }
        }
        #[cfg(not(target_os = "macos"))]
        fs::hard_link(&guard.0, path)?;
    }
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

impl Studio {
    fn save_to(&mut self, index: usize, mode: Mode, path: PathBuf) -> Result<()> {
        let doc = &self.docs[index];
        if doc.pending_edit.is_some() || (index == self.active && self.edit.is_some()) {
            return Err("Completa la modifica del testo prima di salvare.".into());
        }
        let current = doc.history.current().clone();
        let same = doc.path.as_ref() == Some(&path);
        if same && mode == Mode::Copy {
            return Err("Scegli un nome diverso per la copia.".into());
        }
        if same && !doc.dirty() {
            unchanged(&path, &doc.saved)?;
            self.status = "Il documento è già salvato.".into();
            return Ok(());
        }
        if same
            && (doc.locked
                || self
                    .docs
                    .iter()
                    .enumerate()
                    .any(|(i, d)| i != index && d.path.as_ref() == Some(&path) && d.dirty()))
        {
            return Err(
                "Originale bloccato o modificato in un’altra scheda. Usa Salva con nome.".into(),
            );
        }
        if same
            && (!self.engine.allows_replacement(&current)?
                || !self.engine.allows_replacement(&doc.saved)?)
        {
            return Err("Documento firmato o protetto. Salva una copia separata.".into());
        }
        write_pdf(&path, &current, same.then_some(doc.saved.as_ref()))?;
        let archive_warning = if same {
            self.versions.record(&path, &doc.saved, &current).err()
        } else {
            None
        };
        if mode != Mode::Copy {
            let doc = &mut self.docs[index];
            doc.saved = current;
            doc.needs_save = false;
            doc.path = Some(path.clone());
            doc.name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into();
            self.status = "Documento salvato.".into();
        } else {
            self.status = "Copia salvata. Il documento aperto resta invariato.".into();
        }
        if let Some(error) = archive_warning {
            self.error = true;
            self.status = format!("PDF salvato. Versione precedente non archiviata. {error}");
        }
        self.remember(path);
        self.recovery_changed();
        Ok(())
    }

    pub(super) fn save_document(&mut self, index: usize, mode: Mode) -> Result<bool> {
        let doc = &self.docs[index];
        let path = match (&doc.path, mode) {
            (Some(p), Mode::Save) => p.clone(),
            _ => {
                let name = if mode == Mode::Copy {
                    format!("{} - copia.pdf", doc.name)
                } else {
                    format!("{}.pdf", doc.name)
                };
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .set_file_name(name)
                    .set_title(if mode == Mode::Copy {
                        "Salva una copia"
                    } else {
                        "Salva con nome"
                    });
                if let Some(parent) = doc.path.as_deref().and_then(Path::parent) {
                    dialog = dialog.set_directory(parent);
                }
                let Some(mut path) = dialog.save_file() else {
                    return Ok(false);
                };
                if !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
                {
                    path.set_extension("pdf");
                }
                path
            }
        };
        self.save_to(index, mode, path)?;
        Ok(true)
    }

    pub(super) fn allow_close(&mut self, ctx: &Context, all: bool) -> Result<bool> {
        for index in std::iter::once(self.active).chain((0..self.docs.len()).filter({
            let active = self.active;
            move |i| all && *i != active
        })) {
            if !self.docs[index].dirty() && !(index == self.active && self.edit.is_some()) {
                continue;
            }
            let name = &self.docs[index].name;
            #[cfg(target_os = "macos")]
            let decision = native_menu::confirm_close(name)?;
            #[cfg(not(target_os = "macos"))]
            let decision = match rfd::MessageDialog::new()
                .set_title("Modifiche da salvare")
                .set_description(format!("Salvare le modifiche a «{name}»?"))
                .set_buttons(rfd::MessageButtons::YesNoCancel)
                .show()
            {
                rfd::MessageDialogResult::Yes => Decision::Save,
                rfd::MessageDialogResult::No => Decision::Discard,
                _ => Decision::Cancel,
            };
            match decision {
                Decision::Cancel => return Ok(false),
                Decision::Discard => continue,
                Decision::Save => {
                    if index == self.active && self.edit.is_some() {
                        self.action(ctx, Action::Replace)?;
                    }
                    if self.docs[index].dirty() && !self.save_document(index, Mode::Save)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_copy_as_conflict_and_undo() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "studio-save-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let ctx = Context::default();
        let mut s = Studio::new(Engine::load(&library()?)?, false, None);
        let source = dir.join("Prima è.pdf");
        let copy = dir.join("Copia.pdf");
        let dest = dir.join("Seconda.pdf");
        let blank = s.engine.blank()?;
        fs::write(&source, &blank)?;
        s.open_path(&ctx, source.clone())?;
        let i = s.active;
        let edited =
            s.engine
                .insert_text(&blank, 0, [12., 260.], "Prova", TextStylePdf::default())?;
        s.change(&ctx, edited.clone(), "")?;
        s.save_to(i, Mode::Copy, copy.clone())?;
        assert!(s.current().dirty());
        assert_eq!(s.current().path.as_ref(), Some(&source));
        assert_eq!(fs::read(&copy)?, edited.as_ref());
        assert_eq!(fs::read(&source)?, blank.as_ref());
        assert!(s.save_to(i, Mode::Copy, copy.clone()).is_err());
        s.save_to(i, Mode::Save, source.clone())?;
        assert!(!s.current().dirty());
        assert_eq!(fs::read(&source)?, edited.as_ref());
        assert!(s.docs[i].history.undo());
        fs::write(&source, b"cambiato")?;
        assert!(s.save_to(i, Mode::Save, source.clone()).is_err());
        assert_eq!(fs::read(&source)?, b"cambiato");
        assert!(s.current().dirty());
        s.save_to(i, Mode::As, dest.clone())?;
        assert_eq!(fs::read(&dest)?, blank.as_ref());
        assert_eq!(s.current().path, Some(dest));
        assert!(!s.current().dirty());
        assert_eq!(fs::read_dir(&dir)?.count(), 3);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn symlink_is_not_replaced() -> Result<()> {
        let file = std::env::temp_dir().join(format!("studio-link-{}.pdf", std::process::id()));
        let link = file.with_extension("alias");
        fs::write(&file, b"test")?;
        std::os::unix::fs::symlink(&file, &link)?;
        assert!(write_pdf(&link, b"altro", Some(b"test")).is_err());
        assert_eq!(fs::read(&file)?, b"test");
        fs::remove_file(link)?;
        fs::remove_file(file)?;
        Ok(())
    }
}
