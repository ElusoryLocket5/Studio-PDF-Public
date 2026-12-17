//! Compila e Firma. Si sceglie sempre l'elemento e poi la posizione sul PDF.
//! Il profilo resta sul Mac e non viene aggiornato senza un consenso esplicito.
use super::*;
use studio_pdf::esign::{self, Profile};

#[cfg(target_os = "macos")]
pub(super) fn today() -> String {
    use objc2_foundation::{NSDate, NSDateFormatter, NSString};
    let format = NSDateFormatter::new();
    format.setDateFormat(Some(&NSString::from_str("dd/MM/yyyy")));
    format.stringFromDate(&NSDate::new()).to_string()
}

#[cfg(not(target_os = "macos"))]
pub(super) fn today() -> String {
    String::new()
}

fn symbol(check: bool) -> Profile {
    let (name, strokes) = if check {
        (
            crate::language::tr("Spunta"),
            vec![vec![[0.08, 0.46], [0.39, 0.15], [0.93, 0.89]]],
        )
    } else {
        (
            crate::language::tr("Croce"),
            vec![
                vec![[0.10, 0.10], [0.90, 0.90]],
                vec![[0.10, 0.90], [0.90, 0.10]],
            ],
        )
    };
    Profile {
        name: name.into(),
        mode: 1,
        aspect: 1.,
        strokes,
        ..Default::default()
    }
}

pub(super) fn signature_actions(ui: &mut Ui, action: &mut Option<Action>) {
    ui.horizontal_wrapped(|ui| {
        for (label, cmd) in [
            (crate::language::tr("Spunta"), "quick-check"),
            (crate::language::tr("Croce"), "quick-cross"),
            (crate::language::tr("Disegna sulla pagina"), "quick-ink"),
            (crate::language::tr("Salva copia firmata…"), "signed-copy"),
        ] {
            if ui.button(label).clicked() {
                *action = Some(Action::Cmd(cmd));
            }
        }
    });
    ui.small(crate::language::tr(
        "La copia contiene solo ciò che è già sul PDF. La firma grafica non è una firma digitale.",
    ));
    ui.separator();
}

pub(super) fn tab_key(ctx: &Context) -> Option<Action> {
    ctx.input_mut(|input| {
        if input.consume_key(Modifiers::SHIFT, Key::Tab) {
            Some(Action::Cmd("prev-field"))
        } else if input.consume_key(Modifiers::NONE, Key::Tab) {
            Some(Action::Cmd("next-field"))
        } else {
            None
        }
    })
}

pub(super) fn field_ui(ui: &mut Ui, d: &mut Dialog, action: &mut Option<Action>) {
    if let Some(tab) = tab_key(ui.ctx()) {
        *action = Some(tab);
    }
    let Some(f) = &d.field else {
        return;
    };
    if f.check || f.radio.is_some() {
        ui.checkbox(&mut d.extra.flags[0], crate::language::tr("Selezionato"));
    } else if !f.choices.is_empty() {
        workflows::section_title(ui, crate::language::tr("Valore del campo"));
        ui.selectable_value(
            &mut d.text,
            String::new(),
            crate::language::tr("Nessuna scelta"),
        );
        for choice in &f.choices {
            ui.selectable_value(&mut d.text, choice.clone(), choice);
        }
    } else {
        let text = if f.multiline {
            ui.label(crate::language::tr("Testo su più righe"));
            TextEdit::multiline(&mut d.text).desired_rows(5)
        } else {
            ui.label(crate::language::tr("Valore del campo"));
            TextEdit::singleline(&mut d.text)
        };
        let response = ui.add(text.id_salt(("campo-pdf", f.id)).desired_width(452.));
        if d.focus {
            response.request_focus();
            d.focus = false;
        }
        if let Some(max) = f.max_len {
            ui.small(if crate::language::english() {
                format!("{} / {max} characters", d.text.chars().count())
            } else {
                format!("{} / {max} caratteri", d.text.chars().count())
            });
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button(crate::language::tr("Precedente")).clicked() {
            *action = Some(Action::Cmd("prev-field"));
        }
        if ui.button(crate::language::tr("Successivo")).clicked() {
            *action = Some(Action::Cmd("next-field"));
        }
    });
    ui.small(crate::language::tr("Tab e Maiusc ⇧ Tab applicano il valore e passano al campo successivo o precedente della pagina."));
}

pub(super) fn dialog_for(f: &Field) -> Dialog {
    let mut d = Dialog::new(
        "fill",
        if f.name.is_empty() {
            crate::language::tr("Compila campo")
        } else {
            &f.name
        },
        &f.value,
    );
    d.extra.flags[0] = !f.value.is_empty();
    d.field = Some(f.clone());
    d
}

impl Studio {
    pub(super) fn fill_tool(&mut self, ctx: &Context, c: &'static str) -> Result<()> {
        if self.ui.empty || self.view.as_ref().is_none_or(|v| v.read_only) {
            return Err(crate::language::tr(
                "Apri una pagina modificabile per compilare il documento.",
            )
            .into());
        }
        match c {
            "next-field" | "prev-field" => return self.next_field(ctx, c == "prev-field"),
            "signed-copy" => {
                if self.save_signed_copy()? {
                    self.ui.dialog = None;
                }
                return Ok(());
            }
            "quick-check" | "quick-cross" => {
                self.ui.signature_preview = None;
                self.ui.signature = Some(symbol(c == "quick-check"));
                self.ui.dialog = None;
                self.begin("quick-symbol");
                self.status=crate::language::tr("Fai clic sul PDF per inserire il segno o trascina per scegliere la dimensione.").into();
                return Ok(());
            }
            "quick-ink" => {
                self.ui.dialog = None;
                self.begin("signature");
                self.status =
                    crate::language::tr("Disegna direttamente sul foglio. Esc per annullare.")
                        .into();
                return Ok(());
            }
            _ => {}
        }
        let directory = match &self.ui.esign_directory {
            Some(d) => d.clone(),
            None => esign::directory()?,
        };
        let store = if c == "date" {
            esign::Store::default()
        } else {
            esign::Store::load(&directory)?
        };
        let p = &store.profile;
        let mut d = match c {
            "signature" => Dialog::new("quick-signature", crate::language::tr("Firma"), ""),
            "date" => Dialog::new("quick-text", crate::language::tr("Data firma"), &today()),
            "name" => Dialog::new(
                "quick-text",
                crate::language::tr("Nome firmatario"),
                &p.name,
            ),
            "initial" => {
                let initial = if p.initials.is_empty() {
                    p.name
                        .split_whitespace()
                        .filter_map(|s| s.chars().next())
                        .take(10)
                        .collect::<String>()
                        .to_uppercase()
                } else {
                    p.initials.clone()
                };
                Dialog::new("quick-text", crate::language::tr("Iniziali"), &initial)
            }
            _ => return Err(crate::language::tr("Strumento di firma sconosciuto.").into()),
        };
        d.extra.store = store;
        if c == "signature" {
            signature_ui::restore(&mut d, ctx)?;
        }
        self.ui.dialog = Some(d);
        Ok(())
    }

    pub(super) fn prepare_stamp(&mut self, directory: &Path) -> Result<()> {
        let d = self
            .ui
            .dialog
            .as_ref()
            .ok_or(crate::language::tr("Firma assente."))?;
        let mut p = d.extra.store.profile.clone();
        let kind = if d.cmd == "quick-text" {
            if d.text.trim().is_empty() || d.text.chars().any(char::is_control) {
                return Err(crate::language::tr("Inserisci un valore su una sola riga.").into());
            }
            p = Profile {
                name: d.text.trim().into(),
                color: p.color,
                ..Default::default()
            };
            "quick-text-place"
        } else {
            if p.mode != 0 && p.name.trim().is_empty() && !d.extra.flags[0] {
                p.name = crate::language::tr("Firma grafica").into();
            }
            "quick-place"
        };
        p.validate()?;
        if d.cmd == "quick-signature" && d.extra.flags[0] {
            signature_ui::save(d, directory)?;
        }
        self.ui.signature_preview = d.extra.preview.clone().filter(|_| p.mode == 2);
        self.ui.signature = Some(p);
        self.begin(kind);
        self.status = crate::language::tr(
            "Fai clic sul foglio o trascina il riquadro di inserimento. Esc per annullare.",
        )
        .into();
        Ok(())
    }

    pub(super) fn place_quick(&mut self, ctx: &Context, c: &str, mut rect: [f32; 4]) -> Result<()> {
        let p = self
            .ui
            .signature
            .as_ref()
            .ok_or(crate::language::tr("Scegli un elemento da inserire."))?;
        if c == "quick-symbol" {
            let size = (rect[2] - rect[0]).min(rect[3] - rect[1]);
            rect[2] = rect[0] + size;
            rect[1] = rect[3] - size;
        }
        let doc = self.current();
        let ink = p.mode == 1 && c == "quick-place";
        let out = self
            .engine
            .place_signature_profile(doc.history.current(), doc.page, rect, p)?;
        self.change(
            ctx,
            out,
            crate::language::tr("Elemento inserito. Da Firma puoi salvare una copia separata."),
        )?;
        self.ui.signature = None;
        self.ui.draw = "";
        if ink {
            self.select_last_ink();
        }
        Ok(())
    }

    pub(super) fn select_last_ink(&mut self) {
        if let Some(i) = self
            .view
            .as_ref()
            .and_then(|v| v.fields.iter().rposition(|f| f.ink_signature))
        {
            let _ = self.select_signature_field(i);
        }
    }

    pub(super) fn submit_form(&mut self, ctx: &Context) -> Result<()> {
        let d = self
            .ui
            .dialog
            .as_ref()
            .ok_or(crate::language::tr("Campo assente."))?;
        let f = d
            .field
            .as_ref()
            .ok_or(crate::language::tr("Campo assente."))?;
        let input = if f.check || f.radio.is_some() {
            if d.extra.flags[0] == f.value.is_empty() {
                if d.extra.flags[0] {
                    "Yes"
                } else {
                    ""
                }
            } else {
                &f.value
            }
        } else {
            &d.text
        };
        if input != f.value {
            let doc = self.current();
            let out = self
                .engine
                .fill(doc.history.current(), doc.page, f.id, input)?;
            self.change(ctx, out, crate::language::tr("Campo aggiornato."))?;
        }
        self.ui.dialog = None;
        Ok(())
    }

    fn next_field(&mut self, ctx: &Context, backwards: bool) -> Result<()> {
        let current = self
            .ui
            .dialog
            .as_ref()
            .and_then(|d| d.field.as_ref())
            .map(|f| f.id);
        if current.is_some() {
            self.submit_form(ctx)?;
        }
        let view = self
            .view
            .as_ref()
            .ok_or(crate::language::tr("Pagina assente."))?;
        let fields = view
            .fields
            .iter()
            .filter(|f| f.editable)
            .collect::<Vec<_>>();
        let count = fields.len();
        if count == 0 {
            return Err(crate::language::tr("Questa pagina non ha campi compilabili.").into());
        }
        let at = fields.iter().position(|f| Some(f.id) == current);
        let index = match (at, backwards) {
            (Some(i), true) => (i + count - 1) % count,
            (Some(i), false) => (i + 1) % count,
            (None, true) => count - 1,
            (None, false) => 0,
        };
        self.ui.dialog = Some(dialog_for(fields[index]));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn studio() -> Result<(Studio, Context, Fixture)> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "fill-sign-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir(&path)?;
        let mut s = Studio::new(Engine::load(&library()?)?, false, None);
        s.ui.esign_directory = Some(path.clone());
        let ctx = Context::default();
        s.open_doc(&ctx, "Modulo", s.engine.blank()?)?;
        Ok((s, ctx, Fixture(path)))
    }
    #[test]
    fn named_fields_require_explicit_placement_and_do_not_change_profile() -> Result<()> {
        let (mut s, ctx, path) = studio()?;
        let mut store = esign::Store::default();
        store.profile.name = "Mario Rossi".into();
        store.save(&path.0)?;
        let original = s.current().history.current().clone();
        for (c, value) in [("initial", "MR"), ("name", "Mario Rossi")] {
            s.action(&ctx, Action::Cmd(c))?;
            assert_eq!(s.ui.dialog.take().unwrap().text, value);
        }
        s.action(&ctx, Action::Cmd("date"))?;
        let date = s.ui.dialog.as_mut().unwrap();
        #[cfg(target_os = "macos")]
        assert_eq!(date.text.len(), 10);
        date.text = "01/06/2026".into();
        s.action(&ctx, Action::Submit)?;
        assert_eq!(s.ui.draw, "quick-text-place");
        assert_eq!(s.current().history.current(), &original);
        s.action(
            &ctx,
            Action::Paint("quick-text-place", [35., 300., 250., 325.]),
        )?;
        assert_ne!(s.current().history.current(), &original);
        assert!(s.ui.draw.is_empty());
        assert_eq!(esign::Store::load(&path.0)?.profile.name, "Mario Rossi");
        Ok(())
    }
    #[test]
    fn esign_profile_reuse_ink_and_long_address() -> Result<()> {
        let (mut s, ctx, path) = studio()?;
        s.action(&ctx, Action::Tab(8))?;
        let mut store = esign::Store::default();
        let email = "indirizzo.della.persona.che.firma@example.invalid";
        store.profile = Profile {
            name: "Prova".into(),
            mode: 1,
            aspect: 3.,
            email: email.into(),
            strokes: vec![vec![[0.1, 0.2], [0.2, 0.8], [0.9, 0.3]]],
            ..Default::default()
        };
        store.save(&path.0)?;
        s.action(&ctx, Action::Cmd("esignsign"))?;
        s.action(&ctx, Action::Submit)?;
        s.action(&ctx, Action::Paint("esignplace", [100., 300., 250., 350.]))?;
        let i = s.ui.signature_widget.expect("tratto selezionabile");
        assert!(s.view.as_ref().unwrap().fields[i].ink_signature);
        s.action(&ctx, Action::Cmd("ink-shrink"))?;
        s.action(&ctx, Action::Cmd("esignsign"))?;
        s.ui.dialog.as_mut().unwrap().extra.choice = 3;
        s.action(&ctx, Action::Submit)?;
        let p = s.ui.signature.as_ref().unwrap();
        p.validate()?;
        assert_eq!(p.name, email);
        assert!(p.initials.is_empty());
        s.action(&ctx, Action::Paint("esignplace", [40., 420., 540., 450.]))?;
        assert_eq!(esign::Store::load(&path.0)?.profile.mode, 1);
        Ok(())
    }
    #[test]
    fn image_mark_and_graphic_symbols_are_local_and_one_shot() -> Result<()> {
        let (mut s, ctx, path) = studio()?;
        let blank = s.current().history.current().clone();
        let mut jpg = std::io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(80, 40).write_to(&mut jpg, ::image::ImageFormat::Png)?;
        s.action(&ctx, Action::Cmd("signature"))?;
        let profile = &mut s.ui.dialog.as_mut().unwrap().extra.store.profile;
        profile.image = jpg.into_inner();
        profile.mode = 2;
        s.action(&ctx, Action::Submit)?;
        assert_eq!(s.current().history.current(), &blank);
        s.action(&ctx, Action::Paint("quick-place", [30., 420., 210., 470.]))?;
        assert!(!path.0.join("firme.json").exists());
        let bounds = s
            .view
            .as_ref()
            .unwrap()
            .items
            .iter()
            .find(|i| matches!(i.kind, Kind::Image))
            .unwrap()
            .bounds;
        assert!(((bounds[2] - bounds[0]) / (bounds[3] - bounds[1]) - 2.).abs() < 0.01);
        for c in ["quick-check", "quick-cross"] {
            s.action(&ctx, Action::Cmd("signature"))?;
            s.action(&ctx, Action::Cmd(c))?;
            assert!(s.ui.dialog.is_none());
            let before = s.current().history.current().clone();
            s.action(&ctx, Action::Paint("quick-symbol", [55., 320., 75., 340.]))?;
            assert_eq!(s.ui.draw, "quick-symbol");
            assert!(s.ui.signature.is_some());
            s.action(&ctx, Action::Clear)?;
            assert!(s.ui.draw.is_empty() && s.ui.signature.is_none());
            assert_ne!(s.current().history.current(), &before);
            s.action(&ctx, Action::Undo)?;
            assert_eq!(s.current().history.current(), &before);
        }
        Ok(())
    }
    #[test]
    fn tab_preserves_line_breaks_and_never_toggles_a_box_implicitly() -> Result<()> {
        let (mut s, ctx, _dir) = studio()?;
        let mut bytes = s.current().history.current().clone();
        for (kind, name, rect) in [
            (Mark::MultilineField, "Note", [25., 300., 380., 400.]),
            (Mark::Check, "Conferma", [25., 245., 45., 265.]),
            (Mark::TextField, "Codice", [25., 210., 255., 235.]),
        ] {
            bytes = s.engine.annotate(&bytes, 0, kind, rect, name, &[])?;
        }
        s.change(&ctx, bytes, "")?;
        let frame = |s: &mut Studio, key: Option<Modifiers>| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 920.))),
                events: key
                    .map(|modifiers| Event::Key {
                        key: Key::Tab,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers,
                    })
                    .into_iter()
                    .collect(),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| s.draw(ctx));
        };
        frame(&mut s, None);
        frame(&mut s, Some(Modifiers::NONE));
        let d = s.ui.dialog.as_mut().unwrap();
        assert_eq!(d.title, "Note");
        let text = "Città di Roma\nVia dell’Oro, 3";
        d.text = text.into();
        frame(&mut s, Some(Modifiers::NONE));
        assert_eq!(s.ui.dialog.as_ref().unwrap().title, "Conferma");
        let snapshot = s.current().history.current().clone();
        assert_eq!(s.engine.fields(&snapshot, 0)?[0].value, text);
        frame(&mut s, Some(Modifiers::NONE));
        assert_eq!(s.ui.dialog.as_ref().unwrap().title, "Codice");
        assert_eq!(s.current().history.current(), &snapshot);
        frame(&mut s, Some(Modifiers::SHIFT));
        assert_eq!(s.ui.dialog.as_ref().unwrap().title, "Conferma");
        Ok(())
    }
}
