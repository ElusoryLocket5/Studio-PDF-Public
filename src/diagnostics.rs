//! Una sola bozza volatile, senza testo dell'errore, cronologia o coda su disco.
use super::*;
use std::io::Write;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;
use studio_pdf::Incident;

#[path = "diagnostics_transport.rs"]
mod transport;

const RELEASE: &str = "2.8.2+73";

#[derive(Clone, Copy)]
struct Platform(u8);

impl Platform {
    fn checked(version: &str, build: &str, major: u8) -> Option<Self> {
        (format!("{version}+{build}") == RELEASE && matches!(major, 13..=15 | 26 | 27))
            .then_some(Self(major))
    }

    fn detect() -> Option<Self> {
        if cfg!(test) || !cfg!(target_os = "macos") {
            return None;
        }
        let plist = env::current_exe()
            .ok()?
            .parent()?
            .parent()?
            .join("Info.plist");
        let text = |cmd: &mut std::process::Command| {
            let output = cmd.env_clear().output().ok()?;
            if !output.status.success() {
                return None;
            }
            Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
        };
        let build = text(
            std::process::Command::new("/usr/bin/plutil")
                .args(["-extract", "CFBundleVersion", "raw", "-o", "-"])
                .arg(plist),
        )?;
        let os = text(std::process::Command::new("/usr/bin/sw_vers").arg("-productVersion"))?;
        Self::checked(
            env!("CARGO_PKG_VERSION"),
            &build,
            os.split('.').next()?.parse().ok()?,
        )
    }

    fn body(self, code: Incident) -> String {
        use Incident::*;
        let (op, error) = match code {
            Preview => ("anteprima", "anteprima_fallita"),
            TextBackdrop => ("modifica_testo", "sfondo_modificato"),
            TextGeometry => ("modifica_testo", "geometria_inattesa"),
            GraphicBackdrop => ("modifica_grafica", "sfondo_modificato"),
            GraphicGeometry => ("modifica_grafica", "geometria_inattesa"),
            SaveWrite => ("salvataggio", "scrittura_fallita"),
            SaveReplace => ("salvataggio", "sostituzione_fallita"),
            SaveVerify => ("salvataggio", "verifica_fallita"),
            SignatureCapture => ("firma", "acquisizione_fallita"),
            SignatureInsert => ("firma", "inserimento_fallito"),
        };
        // Il contratto richiede esattamente questo ordine, senza spazi o a capo.
        format!(
            r#"{{"app":"{RELEASE}","macos_major":{},"operazione":"{op}","errore":"{error}"}}"#,
            self.0
        )
    }
}

struct Pending {
    body: String,
    expires: f64,
    preview: bool,
    consent: bool,
    copied: Option<bool>,
}

// Non clonabile. L'unico costruttore consuma l'anteprima accettata.
struct Consent(String);

#[derive(Default)]
pub(super) struct State {
    marker: Option<PathBuf>,
    enabled: bool,
    platform: Option<Platform>,
    pending: Option<Pending>,
    sending: Option<Receiver<bool>>,
    note: Option<&'static str>,
}

impl State {
    pub(super) fn load(isolated: bool) -> Self {
        if isolated || cfg!(test) || !cfg!(target_os = "macos") {
            return Self::default();
        }
        let marker = env::var_os("HOME").map(|home| {
            PathBuf::from(home).join("Library/Application Support/Studio PDF/proponi-rapporti-v1")
        });
        Self::with_marker(marker)
    }

    fn with_marker(marker: Option<PathBuf>) -> Self {
        let enabled = marker.as_ref().is_some_and(|p| {
            fs::symlink_metadata(p).is_ok_and(|m| m.is_file() && m.len() == 2)
                && fs::read(p).is_ok_and(|v| v == b"1\n")
        });
        Self {
            marker,
            enabled,
            platform: enabled.then(Platform::detect).flatten(),
            ..Self::default()
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.discard();
        self.enabled = enabled;
        self.note = None;
        if enabled {
            self.platform = self.platform.or_else(Platform::detect);
        }
        let Some(path) = self.marker.as_ref() else {
            return;
        };
        let update = || -> std::io::Result<()> {
            if !enabled {
                return match fs::remove_file(path) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    result => result,
                };
            }
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            let mut options = fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options
                .create_new(true)
                .write(true)
                .open(path)?
                .write_all(b"1\n")
        };
        if update().is_err() {
            self.note = Some(crate::language::tr(
                "Impossibile salvare la preferenza. La scelta vale per questa sessione.",
            ));
        }
    }

    pub(super) fn discard(&mut self) {
        self.pending = None;
    }

    pub(super) fn offer(&mut self, error: &(dyn std::error::Error + 'static), now: f64) {
        self.discard();
        if !self.enabled || self.sending.is_some() {
            return;
        }
        if let (Some(platform), Some(code)) = (self.platform, Incident::from_error(error)) {
            self.pending = Some(Pending {
                body: platform.body(code),
                expires: now + 30.,
                preview: false,
                consent: false,
                copied: None,
            });
        }
    }

    pub(super) fn can_preview(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| !p.preview)
    }

    pub(super) fn previewing(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| p.preview)
    }

    fn take_consent(&mut self) -> Option<Consent> {
        let pending = self.pending.as_ref()?;
        if !self.enabled || !pending.preview || !pending.consent || self.sending.is_some() {
            return None;
        }
        self.pending.take().map(|p| Consent(p.body))
    }

    pub(super) fn tick(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        if self.pending.as_ref().is_some_and(|p| now >= p.expires)
            || (self.previewing() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)))
        {
            self.discard();
        }
        if let Some(p) = &self.pending {
            ctx.request_repaint_after(Duration::from_secs_f64((p.expires - now).max(0.)));
        }
        if let Some(receiver) = &self.sending {
            match receiver.try_recv() {
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                result => {
                    self.sending = None;
                    self.note = Some(if matches!(result, Ok(true)) {
                        crate::language::tr("Rapporto ricevuto.")
                    } else {
                        crate::language::tr(
                            "Invio non confermato. Nessun nuovo tentativo automatico.",
                        )
                    });
                }
            }
        }
    }

    pub(super) fn link(&mut self, ui: &mut Ui) {
        if let Some(p) = self.pending.as_mut().filter(|p| !p.preview) {
            let button = ui.button(crate::language::tr("Vedi rapporto…"));
            #[cfg(test)]
            interaction::record(ui, "Vedi rapporto…", button.rect);
            if button.clicked() {
                p.preview = true;
                p.expires = ui.input(|i| i.time) + 300.;
            }
        }
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        workflows::section_title(ui, crate::language::tr("Segnalazioni facoltative"));
        let mut enabled = self.enabled;
        let toggle = preferences::check(
            ui,
            &mut enabled,
            crate::language::tr("Proponi un rapporto quando si verifica un errore"),
        );
        #[cfg(test)]
        interaction::record(ui, "Proponi un rapporto", toggle.rect);
        if toggle.changed() {
            self.set_enabled(enabled);
        }
        preferences::hint(ui, crate::language::tr("Per gli errori riconosciuti puoi vedere e copiare quattro valori. Non includono il PDF, percorsi, firme o il messaggio di errore."));
        if transport::disclosure().is_none() {
            ui.strong(crate::language::tr(
                "Solo su questo Mac · Invio disattivato",
            ));
        } else {
            ui.strong(crate::language::tr(
                "Ogni invio richiede una conferma separata.",
            ));
        }
        if self.enabled && self.platform.is_none() {
            preferences::hint(
                ui,
                crate::language::tr(
                    "Rapporti non disponibili per questa versione dell’app o del sistema.",
                ),
            );
        }
        preferences::hint(
            ui,
            crate::language::tr(
                "Disattiva l’opzione per scartare la bozza e interrompere le proposte.",
            ),
        );
        self.link(ui);
        if let Some(note) = self.note {
            ui.label(note);
        }
    }

    pub(super) fn dialog(&mut self, ctx: &Context) {
        let Some(pending) = self.pending.as_mut().filter(|p| p.preview) else {
            return;
        };
        let mut close = false;
        let mut revoke = false;
        let mut send = false;
        let mut sheet = lens::Sheet::new(ctx, preferences::frame(ctx, Frame::popup(&ctx.style())));
        let modal = Modal::new(Id::new("rapporto-errore")).frame(sheet.frame).show(ctx, |ui| {
            sheet.begin(ui);
            ui.set_width((ctx.content_rect().width()-90.).clamp(320., 528.));
            close |= preferences::heading(ui, crate::language::tr("Rapporto di errore"), true);
            preferences::inset(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(notice) = transport::disclosure() {
                    ui.label(notice);
                } else {
                    ui.strong(crate::language::tr("Solo su questo Mac · Invio disattivato"));
                    preferences::hint(ui, crate::language::tr("Puoi copiare questi quattro valori per descrivere l’errore. La bozza resta in memoria fino alla chiusura della finestra."));
                }
                ui.separator();
                ui.add(Label::new(RichText::new(&pending.body).monospace()).wrap().selectable(false));
                ui.separator();
                if let Some(copied) = pending.copied {
                    preferences::hint(ui, if copied { crate::language::tr("Rapporto copiato negli appunti di questo Mac.") } else { crate::language::tr("Copia negli appunti non riuscita.") });
                }
                if transport::disclosure().is_some() {
                    preferences::check(ui, &mut pending.consent, crate::language::tr("Acconsento all’invio di questo solo rapporto"));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(crate::language::tr("Copia rapporto")).clicked() { pending.copied = Some(copy_local(&pending.body)); }
                revoke = ui.button(crate::language::tr("Disattiva proposte")).clicked();
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if transport::disclosure().is_some() {
                        let button = ui.add_enabled(pending.consent, Button::new(crate::language::tr("Invia questo rapporto")));
                        send = button.clicked_by(PointerButton::Primary);
                    }
                    close |= ui.add(preferences::primary_button(ctx, crate::language::tr("Scarta"))).clicked();
                });
            });
        });
        sheet.finish(modal.response.rect);
        if revoke {
            self.set_enabled(false);
        } else if close || modal.should_close() {
            self.discard();
        } else if send {
            if let Some(consent) = self.take_consent() {
                self.sending = transport::dispatch(consent);
                if self.sending.is_none() {
                    self.note = Some(crate::language::tr("Invio non disponibile."));
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn copy_local(text: &str) -> bool {
    use objc2_app_kit::{NSPasteboard, NSPasteboardContentsOptions, NSPasteboardTypeString};
    if cfg!(test) {
        return false;
    }
    let board = NSPasteboard::generalPasteboard();
    board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    // SAFETY: costante NSString pubblica e immutabile di AppKit.
    board.setString_forType(&objc2_foundation::NSString::from_str(text), unsafe {
        NSPasteboardTypeString
    })
}
#[cfg(not(target_os = "macos"))]
fn copy_local(_: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use Incident::*;

    fn synthetic() -> State {
        State {
            platform: Platform::checked("2.8.2", "73", 26),
            ..State::default()
        }
    }

    #[test]
    fn contratto_chiuso_50_combinazioni_e_nessun_testo_libero() {
        let mut bodies = HashSet::new();
        for major in [13, 14, 15, 26, 27] {
            let platform = Platform::checked("2.8.2", "73", major).unwrap();
            for code in [
                Preview,
                TextBackdrop,
                TextGeometry,
                GraphicBackdrop,
                GraphicGeometry,
                SaveWrite,
                SaveReplace,
                SaveVerify,
                SignatureCapture,
                SignatureInsert,
            ] {
                let body = platform.body(code);
                assert!(body.len() <= 512 && !body.contains(['\n', '\r', ' ']));
                let fields: serde_json::Value = serde_json::from_str(&body).unwrap();
                assert_eq!(fields.as_object().unwrap().len(), 4);
                assert_eq!(fields["macos_major"], major);
                assert_eq!(fields["app"], "2.8.2+73");
                assert!(bodies.insert(body));
            }
        }
        assert_eq!(bodies.len(), 50);
        assert!(bodies.contains(r#"{"app":"2.8.2+73","macos_major":26,"operazione":"modifica_testo","errore":"sfondo_modificato"}"#));
        assert!(Platform::checked("0.0.0", "73", 26).is_none());
        assert!(Platform::checked("2.8.2", "069", 26).is_none());
        for major in [0, 12, 16, 25, 28, 255] {
            assert!(Platform::checked("2.8.2", "73", major).is_none());
        }
    }

    #[test]
    fn consenso_solo_dopo_anteprima_nessun_invio_ripetuto_o_implicito() {
        let error =
            SignatureInsert.classify("/cartella-privata/riservato.pdf · nome e dati della firma");
        let mut state = synthetic();
        state.offer(error.as_ref(), 0.);
        assert!(state.pending.is_none());
        state.set_enabled(true);
        let unclassified: Box<dyn std::error::Error> = "inserimento_fallito · password".into();
        state.offer(unclassified.as_ref(), 1.);
        assert!(state.pending.is_none());
        state.offer(error.as_ref(), 2.);
        let expected = r#"{"app":"2.8.2+73","macos_major":26,"operazione":"firma","errore":"inserimento_fallito"}"#;
        assert_eq!(state.pending.as_ref().unwrap().body, expected);
        assert!(state.take_consent().is_none());
        state.pending.as_mut().unwrap().preview = true;
        assert!(state.take_consent().is_none());
        state.pending.as_mut().unwrap().consent = true;
        let consent = state.take_consent().unwrap();
        assert_eq!(consent.0, expected);
        assert!(state.take_consent().is_none());
        assert!(transport::dispatch(consent).is_none());
        state.offer(error.as_ref(), 3.);
        assert!(!state.pending.as_ref().unwrap().consent);
        state.set_enabled(false);
        assert!(state.pending.is_none() && state.take_consent().is_none());
    }

    #[test]
    fn revoca_persistente_e_errore_reale_di_scrittura_senza_dati_su_disco() -> Result<()> {
        let root = env::temp_dir().join(format!(
            "studio-pdf-test-privacy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        fs::create_dir(&root)?;
        let marker = root.join("preferenza");
        let mut state = State::with_marker(Some(marker.clone()));
        assert!(!state.enabled);
        state.platform = synthetic().platform;
        state.set_enabled(true);
        assert!(State::with_marker(Some(marker.clone())).enabled);
        let error =
            saving::write_copy(&root.join("inesistente/privato.pdf"), b"fittizio").unwrap_err();
        state.offer(error.as_ref(), 0.);
        assert!(state
            .pending
            .as_ref()
            .unwrap()
            .body
            .ends_with(r#""operazione":"salvataggio","errore":"scrittura_fallita"}"#));
        assert_eq!(fs::read(&marker)?, b"1\n");
        assert_eq!(fs::read_dir(&root)?.count(), 1);
        let ctx = Context::default();
        let _ = ctx.run(
            RawInput {
                time: Some(31.),
                ..Default::default()
            },
            |ctx| state.tick(ctx),
        );
        assert!(state.pending.is_none());
        state.set_enabled(false);
        assert!(!State::with_marker(Some(marker)).enabled);
        fs::remove_dir(&root)?;
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    #[cfg(target_os = "macos")]
    fn impostazioni_anteprima_ed_escape_non_toccano_il_pdf() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        let original = studio.current().history.current().clone();
        studio.ui.diagnostics = synthetic();
        let mut time = 0.;
        let mut frame = |studio: &mut Studio, events| {
            time += 0.04;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                    events,
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| studio.draw(ctx),
            );
        };
        let mut click = |studio: &mut Studio, label: &str| {
            for _ in 0..5 {
                frame(studio, vec![]);
            }
            let pos = ctx
                .data(|d| d.get_temp::<Pos2>(Id::new(("comando-testo", label))))
                .expect("Controllo assente");
            for pressed in [true, false] {
                frame(
                    studio,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        studio.action(&ctx, Action::Cmd("settings"))?;
        click(&mut studio, "Privacy");
        click(&mut studio, "Proponi un rapporto");
        assert!(studio.ui.diagnostics.enabled);
        studio.ui.settings_open = false;
        let error = GraphicGeometry.classify("Esempio sintetico");
        studio.ui.diagnostics.offer(error.as_ref(), 1.);
        studio.status = error.to_string();
        studio.error = true;
        studio.ui.tip = Some(8.);
        click(&mut studio, "Vedi rapporto…");
        assert!(studio.ui.diagnostics.previewing());
        frame(&mut studio, vec![]);
        frame(
            &mut studio,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: Some(Key::Escape),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(studio.ui.diagnostics.pending.is_none());
        assert_eq!(studio.status, "Esempio sintetico");
        assert!(Arc::ptr_eq(&original, studio.current().history.current()));
        assert!(!studio.current().dirty());
        Ok(())
    }
}
