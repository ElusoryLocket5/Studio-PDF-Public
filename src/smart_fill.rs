//! Revisione esplicita, senza salvataggio del profilo o invii.
use super::*;
use studio_pdf::{esign, SmartField};

struct Draft {
    bytes: Snapshot,
    image: TextureHandle,
    points: [f32; 2],
}

pub(super) struct Plan {
    doc: u64,
    revision: u64,
    page: i32,
    base: Snapshot,
    rows: Vec<SmartField>,
    notice: String,
    draft: Option<Draft>,
}

impl Plan {
    fn suggest(&mut self, profile: &esign::Profile, today: &str) {
        let n = self
            .rows
            .iter_mut()
            .map(|r| usize::from(r.suggest(profile, today)))
            .sum::<usize>();
        self.notice = if n == 0 {
            crate::language::tr("Nessun suggerimento per i campi vuoti. Puoi compilarli a mano.")
                .into()
        } else {
            if crate::language::english() {
                format!("Suggested values: {n}. Review them before applying.")
            } else {
                format!("Valori suggeriti: {n}. Verificali prima di applicare.")
            }
        };
    }
    fn count(&self) -> usize {
        self.rows.iter().filter(|r| r.changed()).count()
    }
}

impl Studio {
    fn smart_plan(&mut self) -> Result<&mut Plan> {
        if self.ui.empty
            || !self.modify
            || self.current().locked
            || self.view.as_ref().is_none_or(|v| v.read_only)
        {
            return Err(crate::language::tr(
                "Per compilare i campi serve una pagina modificabile.",
            )
            .into());
        }
        let doc = &self.docs[self.active];
        self.ui
            .dialog
            .as_mut()
            .filter(|d| d.cmd == "smart-fill")
            .and_then(|d| d.extra.smart.as_deref_mut())
            .filter(|p| {
                p.doc == doc.id
                    && p.revision == doc.revision
                    && p.page == doc.page
                    && Arc::ptr_eq(&p.base, doc.history.current())
            })
            .ok_or_else(|| {
                crate::language::tr("Pagina o documento cambiati. Ripeti il riconoscimento.").into()
            })
    }

    pub(super) fn smart_command(&mut self, cmd: &str) -> Result<()> {
        match cmd {
            "smart-fill" => {
                if self.ui.empty
                    || !self.modify
                    || self.current().locked
                    || self.view.as_ref().is_none_or(|v| v.read_only)
                {
                    return Err(crate::language::tr(
                        "Per compilare i campi serve una pagina modificabile.",
                    )
                    .into());
                }
                let doc = self.current();
                let base = doc.history.current().clone();
                let page = doc.page;
                let rows = self.engine.recognize_fields(&base, page)?;
                let mut d = Dialog::new(
                    "smart-fill",
                    &if crate::language::english() {
                        format!("Detect fields · Page {}", page + 1)
                    } else {
                        format!("Riconosci campi · Pagina {}", page + 1)
                    },
                    "",
                );
                d.extra.smart = Some(Box::new(Plan {
                    doc: doc.id,
                    revision: doc.revision,
                    page,
                    base,
                    rows,
                    notice: String::new(),
                    draft: None,
                }));
                self.ui.dialog = Some(d);
                self.ui.menu = false;
            }
            "smart-suggest" => {
                if self.smart_plan()?.draft.is_some() {
                    return Err(crate::language::tr("Torna alla modifica dei campi.").into());
                }
                let directory = match &self.ui.esign_directory {
                    Some(path) => path.clone(),
                    None => esign::directory()?,
                };
                let profile = esign::Store::load(&directory)?.profile;
                self.smart_plan()?.suggest(&profile, &fill_sign::today());
            }
            "smart-back" => self.smart_plan()?.draft = None,
            _ => return Err(crate::language::tr("Comando sconosciuto.").into()),
        }
        Ok(())
    }

    pub(super) fn submit_smart(&mut self, ctx: &Context) -> Result<()> {
        if let Some(draft) = &self.smart_plan()?.draft {
            let bytes = draft.bytes.clone();
            self.change(
                ctx,
                bytes,
                crate::language::tr("Pagina compilata. Puoi annullare in un solo passaggio."),
            )?;
            self.ui.dialog = None;
            return Ok(());
        }
        let p = self
            .ui
            .dialog
            .as_ref()
            .and_then(|d| d.extra.smart.as_ref())
            .ok_or(crate::language::tr("Proposta assente."))?;
        let bytes = self.engine.fill_recognized(&p.base, p.page, &p.rows)?;
        let v = self.engine.preview(&bytes, p.page)?;
        let image = ctx.load_texture(
            crate::language::tr("Anteprima modulo"),
            ColorImage::from_rgba_unmultiplied(v.size, &v.rgba),
            TextureOptions::LINEAR,
        );
        self.smart_plan()?.draft = Some(Draft {
            bytes,
            image,
            points: v.points,
        });
        Ok(())
    }
}

pub(super) fn draw(ui: &mut Ui, d: &mut Dialog, action: &mut Option<Action>) {
    let Some(p) = d.extra.smart.as_deref_mut() else {
        return;
    };
    if let Some(draft) = &p.draft {
        ui.strong(if crate::language::english() {
            format!("Preview · Fields changed: {}", p.count())
        } else {
            format!("Anteprima · Campi modificati: {}", p.count())
        });
        ui.small(crate::language::tr("Solo i campi indicati verranno aggiornati. I contorni colorati sono visibili solo qui."));
        let size = draft.image.size_vec2();
        let k = (ui.available_width() / size.x)
            .min((ui.ctx().content_rect().height() - 270.).clamp(280., 670.) / size.y);
        ui.vertical_centered(|ui| {
            let area = ui.image((draft.image.id(), size * k)).rect;
            let [w, h] = draft.points;
            for row in p.rows.iter().filter(|r| r.changed()) {
                let [l, b, r, t] = row.rect;
                let rect = Rect::from_min_max(
                    area.min + vec2(l / w, 1. - t / h) * area.size(),
                    area.min + vec2(r / w, 1. - b / h) * area.size(),
                );
                ui.painter().rect_stroke(
                    rect.expand(2.),
                    2.,
                    Stroke::new(1.3_f32, appearance::primary(ui.ctx())),
                    StrokeKind::Outside,
                );
            }
        });
        ui.separator();
        for row in p.rows.iter().filter(|r| r.changed()) {
            let value = match (row.check, row.input.is_empty()) {
                (true, true) => crate::language::tr("Non selezionata"),
                (true, false) => crate::language::tr("Selezionata"),
                (false, true) => crate::language::tr("Campo svuotato"),
                _ => &row.input,
            };
            ui.label(format!("{}  ·  {value}", row.label));
        }
        return;
    }
    if p.rows.is_empty() {
        ui.strong(crate::language::tr(
            "Nessun campo compilabile riconosciuto su questa pagina.",
        ));
        ui.label(crate::language::tr("Per i moduli scansionati o i campi non riconosciuti puoi usare Aggiungi testo o Spunta. I campi protetti e condivisi restano invariati."));
        return;
    }
    ui.strong(if crate::language::english() {
        format!("Available fields · {}", p.rows.len())
    } else {
        format!("Campi disponibili · {}", p.rows.len())
    });
    ui.label(crate::language::tr("Compila solo le voci che ti interessano. Le righe e le caselle statiche compilate diventeranno campi PDF modificabili."));
    if ui
        .button(crate::language::tr(
            "Suggerisci dal profilo e dalla data odierna",
        ))
        .clicked()
    {
        *action = Some(Action::Cmd("smart-suggest"));
    }
    ui.small(crate::language::tr("Solo su questo Mac. Nome, email, iniziali e data vengono proposti nei campi vuoti. Nessun invio."));
    if !p.notice.is_empty() {
        ui.label(&p.notice);
    }
    ui.separator();
    for (i, row) in p.rows.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(163.);
                    ui.add(Label::new(&row.label).truncate())
                        .on_hover_text(&row.label);
                    ui.weak(if row.native() {
                        crate::language::tr("Campo PDF")
                    } else if row.check {
                        crate::language::tr("Casella rilevata")
                    } else {
                        crate::language::tr("Spazio rilevato")
                    });
                });
                ui.allocate_ui(vec2(230., 26.), |ui| {
                    if row.check {
                        let mut checked = !row.input.is_empty();
                        if ui
                            .checkbox(&mut checked, crate::language::tr("Selezionata"))
                            .changed()
                        {
                            row.input = if checked { "Yes".into() } else { String::new() };
                        }
                    } else {
                        ui.add(
                            TextEdit::singleline(&mut row.input)
                                .char_limit(250)
                                .desired_width(218.)
                                .hint_text(crate::language::tr("Inserisci valore")),
                        );
                    }
                });
                if ui
                    .add_enabled(
                        row.changed(),
                        Button::new(crate::language::tr("Ripristina")),
                    )
                    .clicked()
                {
                    row.input.clone_from(&row.initial);
                }
            });
        });
    }
}

pub(super) fn footer(ui: &mut Ui, d: &Dialog, action: &mut Option<Action>) -> bool {
    if let Some(p) = d.extra.smart.as_deref().filter(|p| !p.rows.is_empty()) {
        let preview = p.draft.is_some();
        let label = if preview {
            crate::language::tr("Applica")
        } else {
            crate::language::tr("Anteprima")
        };
        if ui
            .add_enabled(
                p.count() > 0,
                Button::new(RichText::new(label).color(WHITE))
                    .fill(appearance::primary(ui.ctx()))
                    .min_size(vec2(96., 26.)),
            )
            .clicked()
        {
            *action = Some(Action::Submit);
        }
        if preview
            && ui
                .add_sized([82., 26.], Button::new(crate::language::tr("Modifica")))
                .clicked()
        {
            *action = Some(Action::Cmd("smart-back"));
        }
        return ui
            .add_sized([78., 26.], Button::new(crate::language::tr("Annulla")))
            .clicked();
    }
    ui.add_sized([78., 26.], Button::new(crate::language::tr("Chiudi")))
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Document as Pdf};
    fn sample(e: &Engine) -> Result<Snapshot> {
        let blank = e.blank()?;
        let bytes = e.import_pages(&blank, &blank, 1, false)?;
        let bytes = e.annotate(
            &bytes,
            0,
            Mark::TextField,
            [120., 720., 278., 740.],
            "Email",
            &[],
        )?;
        let bytes = e.annotate(
            &bytes,
            0,
            Mark::Check,
            [120., 650., 135., 665.],
            "Conferma",
            &[],
        )?;
        let bytes = e.annotate(
            &bytes,
            1,
            Mark::TextField,
            [40., 50., 180., 78.],
            "Altra pagina",
            &[],
        )?;
        let mut pdf = Pdf::load_mem(&bytes)?;
        let page = pdf.get_pages()[&1];
        let font =
            pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
        pdf.get_dictionary_mut(page)?
            .set("Resources", dictionary! {"Font"=>dictionary!{"F1"=>font}});
        pdf.add_page_contents(
            page,
            br#"
q 0 0.4 0.8 rg 420 300 110 420 re f Q
BT /F1 12 Tf 50 780 Td (Nome:) Tj ET
0.5 w 98 778 m 285 778 l S
BT /F1 12 Tf 50 690 Td (Data:) Tj ET
BT /F1 12 Tf 70 601 Td (Accetto) Tj ET
50 600 12 12 re S
BT /F1 12 Tf 50 546 Td (Iniziali: ____________) Tj ET
BT /F1 12 Tf 50 490 Td (Data di nascita:) Tj ET
BT /F1 12 Tf 50 430 Td (Occupato:) Tj ET
138 428 m 285 428 l S
BT /F1 12 Tf 145 432 Td (Lascia qui) Tj ET
"#
            .to_vec(),
        )?;
        let mut out = vec![];
        pdf.save_to(&mut out)?;
        Ok(out.into())
    }

    #[test]
    fn smart_fill_preview_local_profile_other_pages_and_one_undo() -> Result<()> {
        let ctx = Context::default();
        let mut s = Studio::new(Engine::load(&library()?)?, false, None);
        let base = sample(&s.engine)?;
        s.open_doc(&ctx, "Modulo", base.clone())?;
        s.action(&ctx, Action::Cmd("smart-fill"))?;
        let p = s.smart_plan()?;
        assert!(p.rows.iter().all(|r| r.input.is_empty()));
        for name in [
            "Nome",
            "Email",
            "Data",
            "Iniziali",
            "Accetto",
            "Conferma",
            "Data di nascita",
        ] {
            assert!(
                p.rows.iter().any(|r| r.label == name),
                "manca {name}: {:?}",
                p.rows
            );
        }
        let profile = esign::Profile {
            name: "Lucia Test".into(),
            email: "prova@example.org".into(),
            initials: "LT".into(),
            ..Default::default()
        };
        p.suggest(&profile, "12/05/2026");
        assert_eq!(p.count(), 4);
        for f in &mut p.rows {
            if f.check {
                f.input = "Yes".into();
            }
            if f.label == "Nome" {
                f.input = "Corretto".into();
            }
        }
        p.suggest(&profile, "13/05/2026");
        let regions: Vec<_> = p
            .rows
            .iter()
            .filter(|r| r.changed())
            .map(|r| r.rect)
            .collect();
        s.action(&ctx, Action::Submit)?;
        assert!(Arc::ptr_eq(s.current().history.current(), &base));
        assert!(s.smart_plan()?.draft.is_some());
        s.action(&ctx, Action::Cmd("smart-back"))?;
        assert!(s.smart_plan()?.draft.is_none());
        s.action(&ctx, Action::Submit)?;
        s.action(&ctx, Action::Submit)?;
        let after = s.current().history.current();
        let fs = s.engine.fields(after, 0)?;
        assert_eq!(fs.len(), 6);
        for (name, value) in [
            ("Nome", "Corretto"),
            ("Accetto", "Yes"),
            ("Conferma", "Yes"),
            ("Email", "prova@example.org"),
            ("Data", "12/05/2026"),
            ("Iniziali", "LT"),
        ] {
            assert!(fs
                .iter()
                .any(|f| f.name == name && f.value == value && f.editable));
        }
        assert_eq!(
            s.engine.draft_bitmap(&base, 1)?,
            s.engine.draft_bitmap(after, 1)?
        );
        let prev = s.engine.preview(&base, 0)?;
        let next = s.engine.preview(after, 0)?;
        let mut diff = 0;
        for (i, (a, b)) in prev
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(next.rgba.as_chunks::<4>().0.iter())
            .enumerate()
        {
            if a == b {
                continue;
            }
            let x = (i % prev.size[0]) as f32 * prev.points[0] / prev.size[0] as f32;
            let y = prev.points[1] * (1. - (i / prev.size[0]) as f32 / prev.size[1] as f32);
            assert!(regions
                .iter()
                .any(|r| x >= r[0] - 1.5 && x <= r[2] + 1.5 && y >= r[1] - 1.5 && y <= r[3] + 1.5));
            diff += 1;
        }
        assert!(diff > 60);
        s.action(&ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(s.current().history.current(), &base));
        Ok(())
    }

    #[test]
    fn smart_fill_shared_widgets_and_preview_invalidation() -> Result<()> {
        let ctx = Context::default();
        let mut s = Studio::new(Engine::load(&library()?)?, false, None);
        let base = sample(&s.engine)?;
        let mut doc = Pdf::load_mem(&base)?;
        let second = doc.get_pages()[&2];
        let first = s.engine.fields(&base, 0)?[0].id;
        doc.get_dictionary_mut(second)?
            .get_mut(b"Annots")?
            .as_array_mut()?
            .push(lopdf::Object::Reference(first));
        let mut bytes = vec![];
        doc.save_to(&mut bytes)?;
        assert!(!s
            .engine
            .recognize_fields(&bytes, 0)?
            .iter()
            .any(|r| r.label == "Email"));
        let mut other = s.engine.recognize_fields(&base, 1)?;
        assert_eq!(other.len(), 1);
        other[0].input = "Nuovo valore".into();
        let after = s.engine.fill_recognized(&base, 1, &other)?;
        assert_eq!(
            s.engine.draft_bitmap(&base, 0)?,
            s.engine.draft_bitmap(&after, 0)?
        );
        s.open_doc(&ctx, "Modulo", base.clone())?;
        s.action(&ctx, Action::Cmd("smart-fill"))?;
        s.smart_plan()?.rows[0].input = "Esempio".into();
        s.action(&ctx, Action::Submit)?;
        s.docs[s.active].page = 1;
        assert!(s.action(&ctx, Action::Submit).is_err());
        assert!(Arc::ptr_eq(s.current().history.current(), &base));
        Ok(())
    }

    #[test]
    fn smart_fill_skips_protected_occupied_and_stale_fields() -> Result<()> {
        let ctx = Context::default();
        let mut s = Studio::new(Engine::load(&library()?)?, false, None);
        let base = sample(&s.engine)?;
        let mut pdf = Pdf::load_mem(&base)?;
        let fields = s.engine.fields(&base, 0)?;
        pdf.get_dictionary_mut(fields[0].id)?.set("Ff", 1);
        pdf.get_dictionary_mut(fields[1].id)?.set("F", 2);
        let mut out = vec![];
        pdf.save_to(&mut out)?;
        let rows = s.engine.recognize_fields(&out, 0)?;
        assert!(rows.iter().all(|r| !r.native()));
        assert!(rows.iter().all(|r| r.label != "Occupato"), "{rows:?}");
        assert!(s.engine.recognize_fields(&out, 8).is_err());
        let mut invalid = rows.clone();
        invalid[0].rect[0] = f32::NAN;
        invalid[0].input = "test".into();
        assert!(s.engine.fill_recognized(&out, 0, &invalid).is_err());
        s.open_doc(&ctx, "Modulo", base.clone())?;
        s.modify = false;
        assert!(s.action(&ctx, Action::Cmd("smart-fill")).is_err());
        s.modify = true;
        s.action(&ctx, Action::Cmd("smart-fill"))?;
        s.smart_plan()?.rows[0].input = "test".into();
        s.docs[s.active].revision += 1;
        assert!(s.action(&ctx, Action::Submit).is_err());
        assert!(Arc::ptr_eq(s.current().history.current(), &base));
        Ok(())
    }
}
