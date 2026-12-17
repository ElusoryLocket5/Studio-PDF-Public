//! Only interface strings pass through this catalogue. PDF content, form
//! choices, filenames and identifiers must remain byte-for-byte unchanged.
use super::*;
#[cfg(test)]
use studio_pdf::localization::translate;
use studio_pdf::localization::use_english;
pub(crate) use studio_pdf::localization::{english, message, tr};

fn preference() -> Option<PathBuf> {
    Some(appearance::preference_path()?.with_file_name("language.txt"))
}

pub(super) fn load() {
    if let Some(path) = preference() {
        let en = fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == 2)
            && fs::read(path).is_ok_and(|b| b == b"en");
        use_english(en);
    }
}

fn save(path: &std::path::Path, en: bool) -> Result<()> {
    use std::io::Write;
    let folder = path.parent().ok_or("Language preferences unavailable")?;
    fs::create_dir_all(folder)?;
    let temp = folder.join(format!(
        ".language-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.write(true).create_new(true).open(&temp)?;
    let result = (|| {
        file.write_all(if en { b"en" } else { b"it" })?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    Ok(result?)
}

pub(super) fn controls(ui: &mut Ui) {
    let old = english();
    let mut en = old;
    ui.horizontal_wrapped(|ui| {
        ui.strong(if old { "Language" } else { "Lingua" });
        ui.selectable_value(&mut en, false, tr("Italiano"));
        ui.selectable_value(&mut en, true, "English");
    });
    let key = Id::new("language-save-error");
    if old != en {
        let ok = preference().is_some_and(|p| save(&p, en).is_ok());
        ui.data_mut(|d| d.insert_temp(key, !ok));
        use_english(en);
        #[cfg(target_os = "macos")]
        if !cfg!(test) {
            crate::native_menu::rebuild(ui.ctx());
        }
        ui.ctx().request_repaint();
    }
    if ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false) {
        ui.small(if en {
            "Language changed for this session only."
        } else {
            "Lingua cambiata solo per questa sessione."
        });
    }
    ui.add_space(6.);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_categories_and_ribbon_actions_have_catalog_entries() {
        for text in MODULES.iter().copied().chain(
            catalog::BARS
                .iter()
                .flat_map(|bar| bar.iter().map(|e| e.label)),
        ) {
            if !matches!(text, "E-Sign" | "OCR" | "Reset") {
                assert_ne!(translate(text), text, "{text}");
            }
        }
        assert_eq!(translate("user label 123"), "user label 123");
        assert_eq!(translate("Pagina"), "Page");
    }
    #[test]
    fn writes_only_the_language_code_and_replaces_it() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("studio-pdf-language-{}.txt", std::process::id()));
        save(&path, true)?;
        assert_eq!(fs::read(&path)?, b"en");
        save(&path, false)?;
        assert_eq!(fs::read(&path)?, b"it");
        fs::remove_file(path)?;
        Ok(())
    }
}
