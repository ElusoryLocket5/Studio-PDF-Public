//! Salvataggio esplicito, distinto dalle copie di recupero private.
use super::*;
use std::io::{Read, Write};
use studio_pdf::Incident;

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

// Compare the opened object as well as the path. On Unix an editor can
// atomically replace a file with one of the same size and timestamp.
fn same_version(before: &fs::Metadata, after: &fs::Metadata) -> Result<()> {
    if !after.is_file() || before.modified()? != after.modified()? || before.len() != after.len() {
        return Err(crate::language::tr(
            "Il file è cambiato durante il salvataggio. Usa Salva con nome.",
        )
        .into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if after.nlink() != 1
            || after.ino() != before.ino()
            || after.dev() != before.dev()
            || after.ctime() != before.ctime()
            || after.ctime_nsec() != before.ctime_nsec()
        {
            return Err(crate::language::tr(
                "Il file è stato sostituito durante il salvataggio. Usa Salva con nome.",
            )
            .into());
        }
    }
    Ok(())
}

// Read in chunks so a very large external file cannot exhaust memory.
fn unchanged(path: &Path, baseline: &[u8]) -> Result<fs::Metadata> {
    let conflict = crate::language::tr(
        "Il PDF sul disco è cambiato. Usa Salva con nome per conservare le tue modifiche.",
    );
    let meta = fs::symlink_metadata(path)
        .map_err(|_| crate::language::tr("File spostato o non accessibile. Usa Salva con nome."))?;
    if !meta.is_file() || meta.permissions().readonly() || meta.len() != baseline.len() as u64 {
        return Err(conflict.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(crate::language::tr(
                "File collegato ad altri percorsi. Usa Salva con nome.",
            )
            .into());
        }
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x100 | 0x4); // Darwin O_NOFOLLOW | O_NONBLOCK.
    }
    let mut input = options.open(path)?;
    same_version(&meta, &input.metadata()?)?;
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
    same_version(&meta, &fs::symlink_metadata(path)?)?;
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

pub(super) fn write_copy(path: &Path, data: &[u8]) -> Result<()> {
    write_pdf(path, data, None)
}

fn write_pdf(path: &Path, data: &[u8], original: Option<&[u8]>) -> Result<()> {
    write_prepared(path, data, original, |_| Ok(()))
}
pub(super) fn write_prepared(
    path: &Path,
    data: &[u8],
    original: Option<&[u8]>,
    prepare: impl FnOnce(&fs::File) -> Result<()>,
) -> Result<()> {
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
    let write_error = |e| Incident::SaveWrite.classify(e);
    let mut file = opts
        .create_new(true)
        .write(true)
        .open(&tmp)
        .map_err(write_error)?;
    let guard = Temporary(tmp);
    prepare(&file)?;
    let mut write = || -> Result<()> {
        file.write_all(data).map_err(write_error)?;
        file.sync_all().map_err(write_error)?;
        Ok(())
    };
    let metadata = if let Some(baseline) = original.filter(|b| b.len() >= 16 << 20) {
        // A complete comparison is still mandatory. Join it before copying
        // attributes and check identity, links and timestamps again at commit.
        std::thread::scope(|scope| -> Result<_> {
            let comparison = std::thread::Builder::new()
                .name("PDF su disco".into())
                .spawn_scoped(scope, || {
                    unchanged(path, baseline).map_err(|e| e.to_string())
                });
            write()?;
            let result = match comparison {
                Ok(task) => task
                    .join()
                    .map_err(|_| Incident::SaveVerify.classify("File non verificato."))?
                    .map_err(|e| Incident::SaveVerify.classify(e)),
                Err(_) => unchanged(path, baseline),
            };
            result.map(Some)
        })?
    } else {
        write()?;
        original.map(|b| unchanged(path, b)).transpose()?
    };
    if let Some(metadata) = metadata {
        #[cfg(target_os = "macos")]
        preserve_metadata(path, &guard.0)?;
        file.set_permissions(metadata.permissions())?;
        file.sync_all()?;
        same_version(&metadata, &fs::symlink_metadata(path)?)?;
        fs::rename(&guard.0, path).map_err(|e| Incident::SaveReplace.classify(e))?;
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
                    return Err(
                        crate::language::tr("Nome già in uso. Scegli un altro nome.").into(),
                    );
                }
                return Err(Incident::SaveReplace.classify(error));
            }
        }
        #[cfg(not(target_os = "macos"))]
        fs::hard_link(&guard.0, path)?;
    }
    #[cfg(unix)]
    fs::File::open(parent).and_then(|dir| dir.sync_all()).map_err(|error| {
        Incident::SaveVerify.classify(if crate::language::english() { format!("File written, but the disk did not confirm the save. Keep a copy with a different name. {detail}", detail=crate::language::message(&error)) } else { format!("File scritto, ma il disco non ha confermato il salvataggio. Conserva una copia con un altro nome. {error}") })
    })?;
    Ok(())
}

impl Studio {
    fn save_to(&mut self, index: usize, mode: Mode, path: PathBuf) -> Result<()> {
        let doc = &self.docs[index];
        if doc.pending_edit.is_some() || (index == self.active && self.edit.is_some()) {
            return Err(
                crate::language::tr("Completa la modifica del testo prima di salvare.").into(),
            );
        }
        let current = doc.history.current().clone();
        let same = doc.path.as_ref() == Some(&path);
        if same && mode == Mode::Copy {
            return Err(crate::language::tr("Scegli un nome diverso per la copia.").into());
        }
        if same && !doc.dirty() {
            unchanged(&path, &doc.saved)?;
            self.status = crate::language::tr("Il documento è già salvato.").into();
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
            return Err(crate::language::tr(
                "Originale bloccato o modificato in un’altra scheda. Usa Salva con nome.",
            )
            .into());
        }
        if same
            && (!self.engine.allows_replacement(&current)?
                || !self.engine.allows_replacement(&doc.saved)?)
        {
            return Err(crate::language::tr(
                "Documento firmato o protetto. Salva una copia separata.",
            )
            .into());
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
            self.status = crate::language::tr("Documento salvato.").into();
        } else {
            self.status =
                crate::language::tr("Copia salvata. Il documento aperto resta invariato.").into();
        }
        if let Some(error) = archive_warning {
            self.error = true;
            self.status = if crate::language::english() {
                format!(
                    "PDF saved. Previous version could not be archived. {detail}",
                    detail = crate::language::message(&error)
                )
            } else {
                format!("PDF salvato. Versione precedente non archiviata. {error}")
            };
        }
        self.remember(path);
        self.recovery_changed();
        Ok(())
    }

    pub(super) fn save_document(&mut self, index: usize, mode: Mode) -> Result<bool> {
        self.save_with_suffix(index, mode, "copia")
    }

    pub(super) fn save_signed_copy(&mut self) -> Result<bool> {
        self.save_with_suffix(self.active, Mode::Copy, "firmato")
    }

    fn save_with_suffix(&mut self, index: usize, mode: Mode, suffix: &str) -> Result<bool> {
        if self.editing_busy() {
            return Err(crate::pending::working().into());
        }
        let Some(path) = self.destination(index, mode, suffix) else {
            return Ok(false);
        };
        self.save_to(index, mode, path)?;
        Ok(true)
    }

    fn destination(&self, index: usize, mode: Mode, suffix: &str) -> Option<PathBuf> {
        let doc = &self.docs[index];
        let path = match (&doc.path, mode) {
            (Some(p), Mode::Save) => p.clone(),
            _ => {
                let name = if mode == Mode::Copy {
                    format!("{} - {suffix}.pdf", doc.name)
                } else {
                    format!("{}.pdf", doc.name)
                };
                let mut dialog = rfd::FileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .set_file_name(name)
                    .set_title(if mode == Mode::Copy {
                        crate::language::tr("Salva una copia")
                    } else {
                        crate::language::tr("Salva con nome")
                    });
                if let Some(parent) = doc.path.as_deref().and_then(Path::parent) {
                    dialog = dialog.set_directory(parent);
                }
                let mut path = dialog.save_file()?;
                if !path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
                {
                    path.set_extension("pdf");
                }
                path
            }
        };
        Some(path)
    }

    pub(super) fn finish_normal_close(&mut self, ctx: &Context) -> Result<bool> {
        if self.editing_busy() {
            return Ok(false);
        }
        if self.ui.photo_editor.is_some() {
            return Err(
                crate::language::tr("Applica o annulla l’editor foto prima di chiudere.").into(),
            );
        }
        if !self.allow_close(ctx, true)? {
            return Ok(false);
        }
        #[cfg(unix)]
        if let Some(owner) = &self.instance {
            owner.mark_closing(false)?;
        }
        #[cfg(target_os = "macos")]
        if !cfg!(test) {
            updates::prepare_to_quit()?;
        }
        // Explicit confirmation for *all* documents also covers quitting
        // immediately after a restart, before the renderer acknowledgement.
        if let Some(store) = &mut self.session {
            store.disarm()?;
            store.consume()?;
            store.retire()?;
        }
        self.clear_recovery()?;
        Ok(true)
    }

    pub(super) fn allow_close(&mut self, ctx: &Context, all: bool) -> Result<bool> {
        self.confirm_documents(ctx, all, |name| {
            #[cfg(target_os = "macos")]
            let decision = native_menu::confirm_close(name)?;
            #[cfg(not(target_os = "macos"))]
            let decision = match rfd::MessageDialog::new()
                .set_title(crate::language::tr("Modifiche da salvare"))
                .set_description(if crate::language::english() {
                    format!("Save changes to “{name}”?")
                } else {
                    format!("Salvare le modifiche a «{name}»?")
                })
                .set_buttons(rfd::MessageButtons::YesNoCancel)
                .show()
            {
                rfd::MessageDialogResult::Yes => Decision::Save,
                rfd::MessageDialogResult::No => Decision::Discard,
                _ => Decision::Cancel,
            };
            Ok(decision)
        })
    }

    fn confirm_documents(
        &mut self,
        ctx: &Context,
        all: bool,
        mut choose: impl FnMut(&str) -> Result<Decision>,
    ) -> Result<bool> {
        for index in std::iter::once(self.active).chain((0..self.docs.len()).filter({
            let active = self.active;
            move |i| all && *i != active
        })) {
            if !self.docs[index].dirty() && !(index == self.active && self.edit.is_some()) {
                continue;
            }
            let name = &self.docs[index].name;
            match choose(name)? {
                Decision::Cancel => return Ok(false),
                Decision::Discard => continue,
                Decision::Save => {
                    if index == self.active && self.edit.is_some() {
                        self.apply_action(ctx, Action::Replace)?;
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

// Keep the source tab and its savepoint distinct from the chosen destination.
// Only a successful Save or Save As may change the document's identity.
type Written = std::result::Result<Option<String>, (String, Option<Incident>)>;
pub(super) struct Writing {
    tab: u64,
    mode: Mode,
    source: Option<PathBuf>,
    path: PathBuf,
    before: Snapshot,
    requested: Snapshot,
    rx: std::sync::mpsc::Receiver<Written>,
    again: bool,
    close: bool,
}

fn saving_now() -> String {
    studio_pdf::localized!("Salvataggio in corso…" => "Saving…")
}

impl Studio {
    pub(super) fn write_action(&mut self, ctx: &Context, action: &Action) -> Result<bool> {
        if let Some(job) = self.writing.as_mut() {
            let same = job.tab == self.docs[self.active].id;
            match action {
                Action::Save if same => job.again = true,
                Action::Close if same => job.close = true,
                Action::Save | Action::SaveAs | Action::SaveCopy | Action::Close => {
                    return Err(saving_now().into())
                }
                _ => return Ok(false),
            }
            ctx.request_repaint();
            return Ok(true);
        }
        let mode = match action {
            Action::Save => Mode::Save,
            Action::SaveAs => Mode::As,
            Action::SaveCopy => Mode::Copy,
            _ => return Ok(false),
        };
        if self.ui.empty {
            return Ok(false);
        }
        let doc = self.current();
        if self.edit.is_some()
            || self.ui.photo_editor.is_some()
            || self.opening_busy()
            || doc.pending_edit.is_some()
            || doc.history.current().len().max(doc.saved.len()) < 16 << 20
        {
            return Ok(false);
        }
        // The native panel stays on the main thread. All file work follows
        // the same background path, including a first save and Save a Copy.
        if let Some(path) = self.destination(self.active, mode, "copia") {
            self.start_write(ctx, mode, path)?;
        }
        Ok(true)
    }

    pub(super) fn start_write(&mut self, ctx: &Context, mode: Mode, path: PathBuf) -> Result<()> {
        if self.editing_busy() {
            return Err(saving_now().into());
        }
        let doc = self.current();
        if doc.pending_edit.is_some() || self.edit.is_some() {
            return Err(
                crate::language::tr("Completa la modifica del testo prima di salvare.").into(),
            );
        }
        let same = doc.path.as_ref() == Some(&path);
        if same && mode == Mode::Copy {
            return Err(crate::language::tr("Scegli un nome diverso per la copia.").into());
        }
        let unchanged_only = same && !doc.dirty();
        if same
            && !unchanged_only
            && (doc.locked
                || self
                    .docs
                    .iter()
                    .any(|d| d.id != doc.id && d.path.as_ref() == Some(&path) && d.dirty()))
        {
            return Err(crate::language::tr(
                "Originale bloccato o modificato in un’altra scheda. Usa Salva con nome.",
            )
            .into());
        }
        let reader = self.ui.page_cache.reader.clone();
        let before = doc.saved.clone();
        let requested = doc.history.current().clone();
        let versions = self.versions.clone();
        let context = ctx.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let job = Writing {
            tab: doc.id,
            mode,
            source: doc.path.clone(),
            path: path.clone(),
            before: before.clone(),
            requested: requested.clone(),
            rx,
            again: false,
            close: false,
        };
        std::thread::Builder::new()
            .name("Salvataggio PDF".into())
            .spawn(move || {
                let write = || -> Result<Option<String>> {
                    if unchanged_only {
                        unchanged(&path, &before)?;
                        return Ok(None);
                    }
                    if !same {
                        write_pdf(&path, &requested, None)?;
                        return Ok(None);
                    }
                    let engine = Engine::load(&library()?)?;
                    if !reader.permits_save(&engine, &requested)?
                        || !reader.permits_save(&engine, &before)?
                    {
                        return Err(crate::language::tr(
                            "Documento firmato o protetto. Salva una copia separata.",
                        )
                        .into());
                    }
                    write_pdf(&path, &requested, Some(before.as_ref()))?;
                    Ok(versions
                        .record(&path, &before, &requested)
                        .err()
                        .map(|e| crate::language::message(&e).to_string()))
                };
                let _ =
                    tx.send(write().map_err(|e| (e.to_string(), Incident::from_error(e.as_ref()))));
                context.request_repaint();
            })?;
        self.writing = Some(job);
        self.pause_update_installation();
        self.error = false;
        self.status = saving_now();
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn poll_write(&mut self, ctx: &Context) -> Result<()> {
        let Some(job) = self.writing.as_ref() else {
            return Ok(());
        };
        let result = job.rx.try_recv();
        if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
            return Ok(());
        }
        let job = self.writing.take().unwrap();
        self.recovery_changed();
        let warning=match result{
            Ok(Ok(w))=>w,
            Ok(Err((message,category)))=>return Err(match category{
                Some(code)=>code.classify(message),
                None=>message.into()
            }),
            Err(_)=>return Err(studio_pdf::localized!("Salvataggio interrotto. Verifica il file prima di riprovare." => "Save interrupted. Check the file before trying again.").into())
        };
        let Some(index) = self.docs.iter().position(|doc| {
            doc.id == job.tab && doc.path == job.source && Arc::ptr_eq(&doc.saved, &job.before)
        }) else {
            return Err(studio_pdf::localized!("File scritto. La scheda è cambiata, verifica la versione su disco." => "File written. The tab changed, check the version on disk.").into());
        };
        let doc = &mut self.docs[index];
        if job.mode != Mode::Copy {
            doc.saved = job.requested;
            doc.needs_save = false;
            if job.source.as_ref() != Some(&job.path) {
                doc.name = job
                    .path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
                doc.path = Some(job.path.clone());
            }
        }
        let dirty = doc.dirty() || (index == self.active && self.edit.is_some());
        self.remember(job.path);
        if let Some(detail) = warning {
            self.error = true;
            self.status = studio_pdf::localized!("PDF salvato. Versione precedente non archiviata. {}" => "PDF saved. Previous version could not be archived. {}",detail);
        } else if job.mode == Mode::Copy {
            self.status =
                crate::language::tr("Copia salvata. Il documento aperto resta invariato.").into();
        } else if dirty {
            self.status = studio_pdf::localized!("Versione salvata. Restano modifiche più recenti." => "Version saved. Newer edits are still unsaved.");
        } else {
            self.status = crate::language::tr("Documento salvato.").into();
        }
        if index == self.active {
            if dirty && job.again {
                self.action(ctx, Action::Save)?;
            }
            if job.close {
                self.action(ctx, Action::Close)?;
            }
        }
        Ok(())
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
    #[test]
    fn cancel_after_discard_keeps_every_document_and_the_live_draft() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let blank = studio.engine.blank()?;
        studio.open_doc(&ctx, "Prima", blank.clone())?;
        let first = studio.active;
        studio.docs[first].needs_save = true;
        studio.open_doc(&ctx, "Seconda", blank.clone())?;
        let second = studio.active;
        studio.action(&ctx, Action::AddText([60., 250.]))?;
        studio.edit.as_mut().unwrap().new = "Ultima parola".into();
        let mut names = Vec::new();
        let accepted = studio.confirm_documents(&ctx, true, |name| {
            names.push(name.to_owned());
            Ok(if name == "Seconda" {
                Decision::Discard
            } else {
                Decision::Cancel
            })
        })?;
        assert!(!accepted);
        assert_eq!(names, ["Seconda", "Prima"]);
        assert_eq!(studio.active, second);
        assert!(studio.docs[first].dirty());
        assert!(Arc::ptr_eq(studio.current().history.current(), &blank));
        assert_eq!(studio.edit.as_ref().unwrap().new, "Ultima parola");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn same_length_change_replacement_and_hard_link_are_conflicts() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "studio-conflict-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&dir)?;
        let file = dir.join("Origine.pdf");
        let replacement = dir.join("Altra.pdf");
        fs::write(&file, b"primo")?;
        let before = fs::metadata(&file)?;
        fs::write(&replacement, b"altro")?;
        fs::File::options()
            .write(true)
            .open(&replacement)?
            .set_modified(before.modified()?)?;
        fs::rename(&replacement, &file)?;
        assert!(same_version(&before, &fs::metadata(&file)?).is_err());
        assert!(write_pdf(&file, b"nuovo", Some(b"primo")).is_err());
        assert_eq!(fs::read(&file)?, b"altro");
        fs::hard_link(&file, &replacement)?;
        assert!(write_pdf(&file, b"nuovo", Some(b"altro")).is_err());
        assert_eq!(fs::read(&replacement)?, b"altro");
        assert_eq!(fs::read_dir(&dir)?.count(), 2);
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
