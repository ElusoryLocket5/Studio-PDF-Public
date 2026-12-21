//! Cronologia facoltativa, separata dal recupero di modifiche non salvate.
//! I nomi sul disco contengono hash e orario, senza nomi o percorsi originali.
use super::*;
use session::{
    create_private_directory, private_exists, private_metadata, read_private, secure_existing,
    write_private,
};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

const MIB: u64 = 1024 * 1024;
const MAX_FILE: u64 = 64 * MIB;
const MAX_ARCHIVE: u64 = 256 * MIB;
const PER_FILE: usize = 10;
const TOTAL: usize = 50;
const DAY: u128 = 86_400_000_000_000;
const SWITCH: &str = "enabled";
const CONSENT: &[u8] = b"Studio PDF history v1\n";

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone)]
pub(super) struct Entry {
    path: PathBuf,
    key: String,
    time: u128,
    before: String,
    after: String,
    size: u64,
    label: std::sync::OnceLock<String>,
}

impl Entry {
    fn from_name(path: PathBuf) -> Option<Self> {
        let name = path.file_name()?.to_str()?.strip_suffix(".pdf")?;
        let mut parts = name.split('-');
        let key = parts.next()?;
        let stamp = parts.next()?;
        let before = parts.next()?;
        let after = parts.next()?;
        if parts.next().is_some()
            || stamp.len() != 20
            || !stamp.bytes().all(|b| b.is_ascii_digit())
            || [key, before, after]
                .iter()
                .any(|d| d.len() != 64 || !d.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return None;
        }
        Some(Self {
            key: key.to_owned(),
            time: stamp.parse().ok()?,
            before: before.to_owned(),
            after: after.to_owned(),
            size: 0,
            label: std::sync::OnceLock::new(),
            path,
        })
    }

    #[cfg(target_os = "macos")]
    fn stamp(&self) -> String {
        use objc2_foundation::{NSDate, NSDateFormatter, NSDateFormatterStyle};
        let date = NSDate::dateWithTimeIntervalSince1970(self.time as f64 / 1e9);
        NSDateFormatter::localizedStringFromDate_dateStyle_timeStyle(
            &date,
            NSDateFormatterStyle::ShortStyle,
            NSDateFormatterStyle::MediumStyle,
        )
        .to_string()
    }

    #[cfg(not(target_os = "macos"))]
    fn stamp(&self) -> String {
        let mins = now().saturating_sub(self.time) / 60_000_000_000;
        match mins {
            0 => crate::language::tr("Meno di un minuto fa").to_owned(),
            1..=59 => {
                if crate::language::english() {
                    format!("{mins} min ago")
                } else {
                    format!("{mins} min fa")
                }
            }
            60..=1439 => {
                if crate::language::english() {
                    format!("{} hr {} min ago", mins / 60, mins % 60)
                } else {
                    format!("{} h {} min fa", mins / 60, mins % 60)
                }
            }
            _ => {
                if crate::language::english() {
                    format!("{} hr ago", mins / 60)
                } else {
                    format!("{} h fa", mins / 60)
                }
            }
        }
    }

    fn label(&self) -> &str {
        self.label
            .get_or_init(|| format!("{}    ·    {} KB", self.stamp(), self.size.div_ceil(1024)))
    }
}

#[derive(Default, Clone)]
pub(super) struct Archive {
    root: Option<PathBuf>,
    enabled: bool,
    confirm: bool,
    message: String,
}

impl Archive {
    pub(super) fn load(isolated: bool) -> Self {
        if isolated {
            return Self::default();
        }
        match session::directory() {
            Ok(session) => Self::at(session.join("Saved Versions")),
            Err(error) => Self {
                message: error.to_string(),
                ..Self::default()
            },
        }
    }

    fn at(root: PathBuf) -> Self {
        let mut archive = Self {
            root: Some(root),
            ..Self::default()
        };
        if let Err(error) = archive.initialize() {
            archive.message = if crate::language::english() {
                format!(
                    "Version history is unavailable. {detail}",
                    detail = crate::language::message(&error)
                )
            } else {
                format!("Cronologia non disponibile. {error}")
            };
        }
        archive
    }

    fn initialize(&mut self) -> Result<()> {
        let root = self.root()?;
        if !private_exists(root)? {
            return Ok(());
        }
        secure_existing(
            root.parent()
                .ok_or(crate::language::tr("Percorso non valido."))?,
            true,
        )?;
        secure_existing(root, true)?;
        self.check()?;
        secure_existing(&root.join(SWITCH), false)?;
        for file in fs::read_dir(root)? {
            if let Some(record) = Entry::from_name(file?.path()) {
                secure_existing(&record.path, false)?;
            }
        }
        self.enabled = self.has_consent()?;
        self.prune()
    }

    fn root(&self) -> Result<&Path> {
        self.root
            .as_deref()
            .ok_or_else(|| crate::language::tr("Cronologia non disponibile.").into())
    }

    fn check(&self) -> Result<()> {
        let root = self.root()?;
        private_metadata(
            root.parent()
                .ok_or(crate::language::tr("Percorso non valido."))?,
            true,
        )?;
        private_metadata(root, true)?;
        Ok(())
    }

    fn has_consent(&self) -> Result<bool> {
        let flag = self.root()?.join(SWITCH);
        Ok(private_exists(&flag)? && read_private(&flag, 64)? == CONSENT)
    }

    fn enable(&mut self, value: bool) -> Result<()> {
        let root = self.root()?;
        if value {
            create_private_directory(
                root.parent()
                    .ok_or(crate::language::tr("Percorso non valido."))?,
            )?;
            create_private_directory(root)?;
        }
        self.check()?;
        let flag = root.join(SWITCH);
        if value && !self.has_consent()? {
            write_private(&flag, CONSENT)?;
        } else if !value && private_exists(&flag)? {
            private_metadata(&flag, false)?;
            fs::remove_file(flag)?;
        }
        self.enabled = value;
        Ok(())
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        let root = self.root()?;
        if !private_exists(root)? {
            return Ok(Vec::new());
        }
        self.check()?;
        let mut records = Vec::new();
        for file in fs::read_dir(root)? {
            if let Some(mut record) = Entry::from_name(file?.path()) {
                if let Ok(metadata) = private_metadata(&record.path, false) {
                    record.size = metadata.len();
                    records.push(record);
                }
            }
        }
        records.sort_by_key(|e| std::cmp::Reverse(e.time));
        Ok(records)
    }

    fn prune(&self) -> Result<()> {
        let mut counts = std::collections::BTreeMap::new();
        let mut remaining = MAX_ARCHIVE;
        let mut kept = 0;
        let current = now();
        for record in self.entries()? {
            let count = counts.entry(record.key).or_insert(0);
            if *count >= PER_FILE
                || kept >= TOTAL
                || record.size > MAX_FILE
                || record.size > remaining
                || current.saturating_sub(record.time) > 30 * DAY
                || record.size == 0
            {
                fs::remove_file(record.path)?;
            } else {
                *count += 1;
                kept += 1;
                remaining -= record.size;
            }
        }
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        let root = self.root()?;
        if !private_exists(root)? {
            return Ok(());
        }
        self.check()?;
        let mut skipped = false;
        for file in fs::read_dir(root)? {
            let Some(entry) = Entry::from_name(file?.path()) else {
                continue;
            };
            if private_metadata(&entry.path, false).is_err() {
                skipped = true;
                continue;
            }
            fs::remove_file(entry.path)?;
        }
        if skipped {
            return Err(crate::language::tr(
                "Alcuni elementi non hanno permessi sicuri e sono stati ignorati.",
            )
            .into());
        }
        Ok(())
    }

    /// Solo dopo una sostituzione riuscita. Non cambiare l'esito del salvataggio.
    pub(super) fn record(&self, path: &Path, old: &[u8], new: &[u8]) -> Result<()> {
        if !self.enabled || old == new {
            return Ok(());
        }
        self.check()?;
        if !self.has_consent()? {
            return Err(crate::language::tr("Cronologia disattivata.").into());
        }
        if old.len() as u64 > MAX_FILE {
            return Err(crate::language::tr("La versione precedente supera 64 MiB.").into());
        }
        let key = digest(path.as_os_str().as_encoded_bytes());
        let filename = format!("{key}-{:020}-{}-{}.pdf", now(), digest(old), digest(new));
        let target = self.root()?.join(filename);
        use std::io::Write;
        let mut file = session::open_private(&target, true)?;
        if let Err(error) = file.write_all(old).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&target);
            return Err(error.into());
        }
        self.prune()
    }

    // Se il percorso è stato riutilizzato da un altro documento non offrire le sue copie.
    fn list(&self, path: &Path, saved: &[u8]) -> Result<Vec<Entry>> {
        if self.root.is_none() {
            return Ok(Vec::new());
        }
        let key = digest(path.as_os_str().as_encoded_bytes());
        let mut records = Vec::new();
        let entries = self.entries()?;
        if entries.is_empty() {
            return Ok(records);
        }
        let mut expected = digest(saved);
        for entry in entries {
            if entry.key == key
                && entry.after == expected
                && now().saturating_sub(entry.time) <= 30 * DAY
            {
                expected = entry.before.clone();
                records.push(entry);
                if records.len() == PER_FILE {
                    break;
                }
            }
        }
        Ok(records)
    }

    fn read(&self, entry: &Entry) -> Result<Snapshot> {
        self.check()?;
        if entry.path.parent() != Some(self.root()?) {
            return Err(crate::language::tr("Versione non valida.").into());
        }
        let bytes = read_private(&entry.path, MAX_FILE)?;
        if digest(&bytes) != entry.before {
            return Err(
                crate::language::tr("Questa versione è incompleta o è stata alterata.").into(),
            );
        }
        Ok(bytes.into())
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        workflows::section_title(ui, crate::language::tr("Cronologia locale"));
        let mut enabled = self.enabled;
        if ui
            .add_enabled_ui(self.root.is_some(), |ui| {
                preferences::check(
                    ui,
                    &mut enabled,
                    crate::language::tr("Conserva le versioni salvate su questo Mac"),
                )
            })
            .inner
            .changed()
        {
            self.message = match self.enable(enabled) {
                Ok(()) if enabled => crate::language::tr(
                    "La cronologia inizierà al prossimo salvataggio sullo stesso file.",
                )
                .into(),
                Ok(()) => crate::language::tr(
                    "Registrazione disattivata. Puoi eliminare le copie esistenti qui sotto.",
                )
                .into(),
                Err(error) => error.to_string(),
            };
        }
        preferences::hint(ui,crate::language::tr("Le copie restano sul Mac senza cifratura aggiuntiva. Studio PDF conserva fino a 10 versioni per PDF e 50 in totale (64 MiB per copia, 256 MiB complessivi)."));
        preferences::hint(
            ui,
            crate::language::tr(
                "Le copie più vecchie di 30 giorni vengono eliminate all’avvio o al salvataggio.",
            ),
        );
        ui.separator();
        if self.confirm {
            ui.label(crate::language::tr(
                "Eliminare tutte le versioni conservate? I PDF originali resteranno invariati.",
            ));
            ui.horizontal(|ui| {
                if ui.button(crate::language::tr("Annulla")).clicked() {
                    self.confirm = false;
                }
                if ui
                    .button(
                        RichText::new(crate::language::tr("Elimina versioni"))
                            .color(appearance::ui_color(ui.ctx(), RED)),
                    )
                    .clicked()
                {
                    self.confirm = false;
                    self.message = match self.clear() {
                        Ok(()) => crate::language::tr("Cronologia eliminata.").into(),
                        Err(error) => {
                            if crate::language::english() {
                                format!(
                                    "Some versions could not be deleted. {detail}",
                                    detail = crate::language::message(&error)
                                )
                            } else {
                                format!("Eliminazione incompleta. {error}")
                            }
                        }
                    };
                }
            });
        } else if ui
            .add_enabled(
                self.root.is_some(),
                Button::new(crate::language::tr("Elimina cronologia…")),
            )
            .clicked()
        {
            self.confirm = true;
        }
        if !self.message.is_empty() {
            ui.small(&self.message);
        }
    }
}

pub(super) fn list_ui(ui: &mut Ui, d: &mut Dialog) {
    ui.label(&d.text);
    for (i, entry) in d.extra.versions.iter().enumerate() {
        let label = format!("{}    ·    {}", i + 1, entry.label());
        ui.selectable_value(&mut d.extra.choice, i, label);
    }
}

impl Studio {
    pub(super) fn show_versions(&mut self) -> Result<()> {
        let doc = self.current();
        let mut dialog = Dialog::new("versions", crate::language::tr("Versioni precedenti"), "");
        if let Some(path) = doc.path.as_deref().filter(|_| !doc.locked) {
            dialog.extra.versions = self.versions.list(path, &doc.saved)?;
        }
        dialog.text = if !dialog.extra.versions.is_empty() {
            if crate::language::english() {
                format!("{}\nNewest first. The selected version will open in a new tab and leave the current document unchanged.",doc.name)
            } else {
                format!("{}\nDalla più recente. La versione scelta si aprirà in una nuova scheda, senza cambiare il documento corrente.",doc.name)
            }
        } else if doc.locked {
            crate::language::tr("La cronologia non è disponibile per documenti protetti.").into()
        } else if !self.versions.enabled {
            crate::language::tr("Nessuna versione disponibile. Attiva la cronologia in Impostazioni per i prossimi salvataggi.").into()
        } else {
            crate::language::tr("Nessuna versione disponibile. La cronologia conserva il PDF precedente quando salvi le modifiche sullo stesso file.").into()
        };
        self.ui.dialog = Some(dialog);
        Ok(())
    }

    pub(super) fn open_previous(&mut self, ctx: &Context, entry: &Entry) -> Result<()> {
        let doc = self.current();
        let path = doc
            .path
            .as_deref()
            .ok_or(crate::language::tr("Documento non disponibile."))?;
        if doc.locked
            || !self
                .versions
                .list(path, &doc.saved)?
                .iter()
                .any(|e| e.path == entry.path)
        {
            return Err(
                crate::language::tr("Documento cambiato. Riapri Versioni precedenti.").into(),
            );
        }
        let name = if crate::language::english() {
            format!("{} - previous version", doc.name)
        } else {
            format!("{} - versione precedente", doc.name)
        };
        let bytes = self.versions.read(entry)?;
        self.open_generated(ctx, &name, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Result<Self> {
            use std::sync::atomic::{AtomicU64, Ordering};
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "versions-{}-{}-{}",
                    std::process::id(),
                    now(),
                    SERIAL.fetch_add(1, Ordering::Relaxed)
                ));
            create_private_directory(&path)?;
            Ok(Self(path))
        }
        fn archive(&self) -> Archive {
            Archive::at(self.0.join("Saved Versions"))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn private_legacy_history_repairs_owned_files_and_refuses_untrusted_consent() -> Result<()> {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = Fixture::new()?;
        let mut archive = dir.archive();
        archive.enable(true)?;
        archive.record(Path::new("sample.pdf"), b"one", b"two")?;
        let entry = archive.entries()?.remove(0);
        let root = archive.root()?.to_owned();
        let flag = root.join(SWITCH);
        for path in [&dir.0, &root] {
            private_metadata(path, true)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
        }
        for path in [&entry.path, &flag] {
            private_metadata(path, false)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o644))?;
        }
        let reopened = dir.archive();
        assert!(reopened.enabled);
        assert_eq!(&*reopened.read(&entry)?, b"one");
        for path in [&dir.0, &root] {
            private_metadata(path, true)?;
        }
        for path in [&entry.path, &flag] {
            private_metadata(path, false)?;
        }
        fs::set_permissions(&flag, fs::Permissions::from_mode(0o666))?;
        assert!(!dir.archive().enabled);
        fs::remove_file(&flag)?;
        let external = dir.0.join("external");
        fs::write(&external, CONSENT)?;
        fs::set_permissions(&external, fs::Permissions::from_mode(0o644))?;
        symlink(&external, &flag)?;
        assert!(!dir.archive().enabled);
        assert!(archive.enable(true).is_err());
        assert_eq!(fs::metadata(&external)?.permissions().mode() & 0o777, 0o644);
        assert_eq!(fs::read(&external)?, CONSENT);
        Ok(())
    }

    #[test]
    fn private_opt_in_reopen_chain_integrity_and_erasure() -> Result<()> {
        let dir = Fixture::new()?;
        let sensitive = dir.0.join("Nome personale.pdf");
        let mut archive = dir.archive();
        assert!(!archive.enabled);
        archive.record(&sensitive, b"one", b"two")?;
        assert!(!archive.root()?.exists());
        archive.enable(true)?;
        assert!(dir.archive().enabled);
        archive.record(&sensitive, b"one", b"two")?;
        archive.record(&sensitive, b"two", b"three")?;
        let entries = dir.archive().list(&sensitive, b"three")?;
        assert_eq!(entries.len(), 2);
        assert!(entries[0].label().contains("KB"));
        assert_eq!(&*archive.read(&entries[1])?, b"one");
        assert!(archive.list(&sensitive, b"unrelated file")?.is_empty());
        assert!(archive
            .list(Path::new("/another.pdf"), b"three")?
            .is_empty());
        for entry in &entries {
            assert!(!entry
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("personale"));
            private_metadata(&entry.path, false)?;
        }
        fs::write(&entries[1].path, b"altered")?;
        assert!(archive.read(&entries[1]).is_err());
        let unrelated = archive.root()?.join("unrelated.pdf");
        fs::write(&unrelated, b"unchanged")?;
        archive.enable(false)?;
        assert!(!dir.archive().enabled);
        archive.record(&sensitive, b"three", b"four")?;
        assert_eq!(archive.entries()?.len(), 2);
        archive.clear()?;
        assert!(archive.entries()?.is_empty());
        assert_eq!(fs::read(unrelated)?, b"unchanged");
        Ok(())
    }

    #[test]
    fn limits_expiry_and_noop_saves() -> Result<()> {
        let dir = Fixture::new()?;
        let path = dir.0.join("test.pdf");
        let mut archive = dir.archive();
        archive.enable(true)?;
        archive.record(&path, b"a", b"a")?;
        assert!(archive.entries()?.is_empty());
        for n in 0..15 {
            archive.record(&path, &[n], &[n + 1])?;
        }
        let entries = archive.list(&path, &[15])?;
        assert_eq!(entries.len(), PER_FILE);
        assert_eq!(&*archive.read(&entries[0])?, &[14]);
        let expired = archive.root()?.join(format!(
            "{}-{:020}-{}-{}.pdf",
            digest(b"test"),
            now() - 31 * DAY,
            digest(b"a"),
            digest(b"b")
        ));
        write_private(&expired, b"a")?;
        assert!(dir.archive().enabled);
        assert!(!expired.exists());
        Ok(())
    }

    #[test]
    fn archive_limits_are_shared_by_all_documents() -> Result<()> {
        let dir = Fixture::new()?;
        let mut archive = dir.archive();
        archive.enable(true)?;
        for n in 0..TOTAL + 3 {
            let key = digest(n.to_string().as_bytes());
            let file = archive.root()?.join(format!(
                "{key}-{:020}-{}-{}.pdf",
                now(),
                digest(b"a"),
                digest(b"b")
            ));
            write_private(&file, b"a")?;
        }
        archive.prune()?;
        let entries = archive.entries()?;
        assert_eq!(entries.len(), TOTAL);
        // Model the cap with sparse fixtures without allocating PDF-sized buffers.
        for record in entries.iter().take(6) {
            fs::OpenOptions::new()
                .write(true)
                .open(&record.path)?
                .set_len(MAX_FILE)?;
        }
        archive.prune()?;
        let retained = archive.entries()?;
        assert_eq!(retained.iter().map(|r| r.size).sum::<u64>(), MAX_ARCHIVE);
        assert_eq!(retained.len(), 4);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_archive_files_and_insecure_permissions() -> Result<()> {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = Fixture::new()?;
        let mut archive = dir.archive();
        archive.enable(true)?;
        archive.record(Path::new("example.pdf"), b"old", b"new")?;
        let record = archive.entries()?.remove(0);
        let other = dir.0.join("outside.pdf");
        write_private(&other, b"old")?;
        fs::remove_file(&record.path)?;
        symlink(&other, &record.path)?;
        assert!(archive.read(&record).is_err());
        assert!(archive.clear().is_err());
        assert_eq!(fs::read(&other)?, b"old");
        fs::set_permissions(archive.root()?, fs::Permissions::from_mode(0o755))?;
        assert!(archive
            .record(Path::new("example.pdf"), b"old", b"new")
            .is_err());
        assert!(!dir.archive().enabled);
        Ok(())
    }

    #[test]
    fn version_opens_unsaved_in_new_tab_without_touching_source_or_draft() -> Result<()> {
        let dir = Fixture::new()?;
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let ctx = Context::default();
        let path = dir.0.join("Prova.pdf");
        let original = studio.engine.blank()?;
        fs::write(&path, &original)?;
        studio.open_path(&ctx, path.clone())?;
        // Isolated and first-run profiles can open the explanatory dialog
        // without creating a directory or silently enabling the archive.
        studio.action(&ctx, Action::Cmd("versions"))?;
        let empty = studio.ui.dialog.take().unwrap();
        assert!(empty.extra.versions.is_empty());
        assert!(empty.text.contains("Impostazioni"));
        studio.versions = dir.archive();
        studio.versions.enable(true)?;
        let active = studio.active;
        let saved = studio.engine.insert_text(
            &original,
            0,
            [12., 260.],
            "Prova",
            TextStylePdf::default(),
        )?;
        studio.change(&ctx, saved.clone(), "")?;
        fs::write(&path, b"other content")?;
        assert!(studio.save_document(active, saving::Mode::Save).is_err());
        assert!(studio.versions.entries()?.is_empty());
        fs::write(&path, &original)?;
        studio.save_document(active, saving::Mode::Save)?;
        let draft =
            studio
                .engine
                .insert_text(&saved, 0, [12., 210.], "Bozza", TextStylePdf::default())?;
        studio.change(&ctx, draft.clone(), "")?;
        let tabs = studio.docs.len();
        studio.action(&ctx, Action::Cmd("versions"))?;
        assert_eq!(studio.ui.dialog.as_ref().unwrap().extra.versions.len(), 1);
        studio.action(&ctx, Action::Submit)?;
        assert_eq!(studio.docs.len(), tabs + 1);
        assert!(studio.ui.dialog.is_none());
        assert_eq!(studio.current().history.current(), &original);
        assert!(studio.current().path.is_none() && studio.current().dirty());
        assert_eq!(studio.docs[active].history.current(), &draft);
        assert!(studio.docs[active].dirty());
        assert_eq!(fs::read(&path)?, &*saved);
        // A missing archive must never turn a completed PDF write into a failed save.
        fs::remove_file(studio.versions.root()?.join(SWITCH))?;
        studio.save_document(active, saving::Mode::Save)?;
        assert_eq!(fs::read(path)?, &*draft);
        assert!(studio.status.contains("PDF salvato"));
        assert!(!studio.docs[active].dirty());
        Ok(())
    }
}
