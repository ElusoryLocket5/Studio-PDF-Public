//! Dialoghi e percorsi dei comandi aggiunti dopo la prima prova Mac.
use super::*;
mod archive;
mod digital;
use studio_pdf::{crypto, esign, security};

#[derive(Default)]
pub(super) struct Extra {
    pub batch: Option<commands::batch::Job>,
    pub batch_files: Vec<PathBuf>,
    pub batch_picker: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    pub flags: [bool; 8],
    #[cfg(target_os = "macos")]
    pub ocr: Option<vision::Job>,
    #[cfg(target_os = "macos")]
    pub recognition: vision::Options,
    pub secret: String,
    pub opening: Option<Snapshot>,
    owner_request: Option<OwnerRequest>,
    pub archive: Option<archive::Job>,
    pub opening_confirm: String,
    pub placement: Option<digital::Placement>,
    pub unavailable: String,
    pub certificate: Option<crypto::IdentityReport>,
    pub reports: Vec<crypto::SignatureVerification>,
    pub restrictions: Option<crypto::Restrictions>,
    pub owner: String,
    pub confirm: String,
    pub location: String,
    pub file: Option<PathBuf>,
    pub choice: usize,
    pub versions: Vec<versions::Entry>,
    pub replace: Option<Box<find_replace::Panel>>,
    pub comparison: Option<Box<review_ui::ComparePanel>>,
    pub comments: Option<Box<review_ui::CommentPanel>>,
    pub store: esign::Store,
    pub signature: signature_ui::State,
    pub smart: Option<Box<smart_fill::Plan>>,
    pub contact_name: String,
    pub contact_email: String,
    pub preview: Option<TextureHandle>,
}
pub(super) fn is_dialog(c: &str) -> bool {
    matches!(
        c,
        "versions"
            | "quick-signature"
            | "smart-fill"
            | "quick-text"
            | "permissions"
            | "digital"
            | "redapply"
            | "redsearch"
            | "sanitize"
            | "my_signature"
            | "signers"
            | "esignrequest"
            | "inbox"
            | "esignsign"
            | "advanced_convert"
            | "pdfa"
            | "advanced_comment"
            | "measure_settings"
            | "openpassword"
            | "owner-copy"
            | "sessionpassword"
            | "verification"
    )
}
pub(super) fn field(ui: &mut Ui, label: &str, value: &mut String, password: bool) {
    let label = crate::language::tr(label);
    ui.push_id(label, |ui| {
        Grid::new("riga-campo")
            .num_columns(2)
            .spacing(vec2(12., 8.))
            .show(ui, |ui| {
                ui.add_sized([144., 28.], Label::new(label).halign(Align::RIGHT).wrap());
                ui.add_sized(
                    [300., 28.],
                    TextEdit::singleline(value)
                        .password(password)
                        .margin(vec2(7., 5.)),
                );
                ui.end_row();
            });
    });
}

fn focus_editor(
    ui: &Ui,
    mut editor: egui::text_edit::TextEditOutput,
    len: usize,
    focus: &mut bool,
) {
    if *focus {
        editor.response.request_focus();
        let range = text::CCursorRange::two(text::CCursor::new(0), text::CCursor::new(len));
        editor.state.cursor.set_char_range(Some(range));
        editor.state.store(ui.ctx(), editor.response.id);
        *focus = false;
    }
}

pub(super) fn focused_field(ui: &mut Ui, label: &str, value: &mut String, focus: &mut bool) {
    ui.push_id(label, |ui| {
        ui.horizontal(|ui| {
            ui.add_sized([144., 28.], Label::new(label).halign(Align::RIGHT).wrap());
            let width = (ui.available_width() - 16.).clamp(110., 300.);
            let editor = TextEdit::singleline(value)
                .desired_width(width)
                .margin(vec2(7., 5.))
                .show(ui);
            focus_editor(ui, editor, value.chars().count(), focus);
        });
    });
}

fn split_count(choice: usize, text: &str, pages: i32) -> Option<usize> {
    if pages < 2 {
        return None;
    }
    match choice {
        0 => Some(
            1 + studio_pdf::pages::page_numbers(text.trim(), pages - 1)
                .ok()?
                .len(),
        ),
        1 => {
            let step = text.trim().parse::<i32>().ok()?;
            (step > 0 && step < pages).then(|| (1 + (pages - 1) / step) as usize)
        }
        _ => None,
    }
}

pub(super) fn split_dialog(ui: &mut Ui, d: &mut Dialog, pages: i32) {
    let left = ui.available_width() * 0.54;
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(left, 122.), Layout::top_down(Align::Min), |ui| {
            section_title(ui, crate::language::tr("Metodo di divisione"));
            for (method, label) in [
                crate::language::tr("Dopo le pagine indicate"),
                crate::language::tr("Parti di lunghezza fissa"),
                crate::language::tr("All’inizio di ogni segnalibro principale"),
            ]
            .iter()
            .enumerate()
            {
                let r = crate::preferences::radio(ui,&mut d.extra.choice, method, *label);
                if r.changed() {
                    d.focus = method != 2;
                }
                #[cfg(test)]
                interaction::record(ui, label, r.rect);
            }
        });
        // The parent scroll area is unbounded vertically. Measure the columns
        // instead of expanding a vertical separator to its entire height.
        let (divider,_) = ui.allocate_exact_size(vec2(12.,118.),Sense::hover());
        ui.painter().vline(divider.center().x,divider.y_range(),ui.visuals().widgets.noninteractive.bg_stroke);
        ui.vertical(|ui| {
            let label = match d.extra.choice {
                0 => crate::language::tr("Dopo pagina"),
                1 => crate::language::tr("Pagine per parte"),
                _ => crate::language::tr("Segnalibri"),
            };
            section_title(ui, label);
            if d.extra.choice != 2 {
                let editor = TextEdit::singleline(&mut d.text)
                    .desired_width(f32::INFINITY)
                    .margin(vec2(7., 5.))
                    .show(ui);
                #[cfg(test)]
                interaction::record(ui, label, editor.response.rect);
                focus_editor(ui, editor, d.text.chars().count(), &mut d.focus);
            }
            preferences::hint(ui,match d.extra.choice{
                0=>crate::language::tr("Separa i numeri con una virgola, ad esempio 2, 5, 9. L’ultima pagina chiude il documento."),
                1=>crate::language::tr("L’ultima parte può contenere meno pagine."),
                _=>crate::language::tr("Ogni segnalibro di primo livello apre una nuova parte."),
            });
        });
    });
    ui.separator();
    ui.horizontal(|ui| {
        let count = split_count(d.extra.choice, &d.text, pages);
        let result = match count {
            Some(n) if (2..=32).contains(&n) => {
                if crate::language::english() {
                    format!("{pages} pages   →   {n} parts")
                } else {
                    format!("{pages} pagine   →   {n} parti")
                }
            }
            Some(n) if n > 32 => crate::language::tr("Massimo 32 parti per volta").to_owned(),
            _ => {
                if crate::language::english() {
                    format!("{pages} pages   ·   Up to 32 parts")
                } else {
                    format!("{pages} pagine   ·   Fino a 32 parti")
                }
            }
        };
        ui.label(
            RichText::new(result)
                .strong()
                .color(appearance::accent(ui.ctx())),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            preferences::hint(
                ui,
                crate::language::tr(
                    "Le parti si aprono in nuove schede. L’originale resta invariato.",
                ),
            );
        });
    });
}

fn password_row(ui: &mut Ui, label: &str, value: &mut String) -> Response {
    ui.add_sized([150., 26.], Label::new(label).halign(Align::RIGHT));
    let response = ui.add_sized(
        [220., 26.],
        TextEdit::singleline(value)
            .password(true)
            .margin(vec2(6., 4.)),
    );
    ui.end_row();
    response
}

pub(super) fn section_title(ui: &mut Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .strong()
            .size(13.5)
            .color(appearance::palette(ui.ctx()).text),
    );
    ui.add_space(1.);
}

fn permissions_dialog(ui: &mut Ui, d: &mut Dialog) {
    if d.extra.flags[7] {
        section_title(ui, crate::language::tr("Permessi attuali"));
        if let Some(info) = &d.extra.restrictions {
            ui.label(if crate::language::english() {
                format!("Standard PDF protection · Revision {}", info.revision)
            } else {
                format!("Protezione PDF standard · Revisione {}", info.revision)
            });
            Grid::new("permessi-in-lettura")
                .spacing(vec2(18., 8.))
                .show(ui, |ui| {
                    for (i, label) in [
                        crate::language::tr("Stampa"),
                        crate::language::tr("Copia testo e immagini"),
                        crate::language::tr("Modifica contenuti"),
                        crate::language::tr("Commenti e annotazioni"),
                        crate::language::tr("Compilazione moduli"),
                        crate::language::tr("Inserimento e riordino pagine"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.label(*label);
                        ui.strong(if i == 0 && info.low_quality_print {
                            crate::language::tr("Solo bassa qualità")
                        } else if info.flags[i] {
                            crate::language::tr("Consentito")
                        } else {
                            crate::language::tr("Limitato")
                        });
                        ui.end_row();
                    }
                });
        }
        ui.small(crate::language::tr("Il PDF è firmato o protetto. Per impostare nuovi permessi usa un originale non firmato e senza protezione."));
        return;
    }
    ui.add_space(8.);
    section_title(ui, crate::language::tr("Sicurezza"));
    ui.indent("sicurezza-password", |ui| {
        ui.label(crate::language::tr(
            "Password per aprire il documento (facoltativa):",
        ));
        Grid::new("password-apertura")
            .spacing(vec2(12., 8.))
            .show(ui, |ui| {
                let opening =
                    password_row(ui, crate::language::tr("Password:"), &mut d.extra.secret);
                password_row(
                    ui,
                    crate::language::tr("Conferma:"),
                    &mut d.extra.opening_confirm,
                );
                if d.focus {
                    opening.request_focus();
                    d.focus = false;
                }
            });
        ui.add_space(8.);
        ui.label(crate::language::tr("Password per modificare i permessi:"));
        Grid::new("password-permessi")
            .spacing(vec2(12., 8.))
            .show(ui, |ui| {
                password_row(ui, crate::language::tr("Password:"), &mut d.extra.owner);
                password_row(ui, crate::language::tr("Conferma:"), &mut d.extra.confirm);
            });
    });
    ui.add_space(10.);
    ui.separator();
    ui.add_space(8.);
    section_title(ui, crate::language::tr("Protezione"));
    ui.indent("protezione-permessi", |ui| {
        ui.label(crate::language::tr("Consenti a chi apre il documento:"));
        Grid::new("permessi-protetti")
            .num_columns(2)
            .min_col_width(212.)
            .spacing(vec2(16., 6.))
            .show(ui, |ui| {
                for [(i, left), (j, right)] in [
                    [
                        (0, crate::language::tr("Stampa")),
                        (1, crate::language::tr("Copia testo e immagini")),
                    ],
                    [
                        (2, crate::language::tr("Modifica contenuti")),
                        (3, crate::language::tr("Commenti e annotazioni")),
                    ],
                    [
                        (4, crate::language::tr("Compilazione moduli")),
                        (5, crate::language::tr("Inserimento e riordino pagine")),
                    ],
                ] {
                    crate::preferences::check(ui, &mut d.extra.flags[i], left);
                    crate::preferences::check(ui, &mut d.extra.flags[j], right);
                    ui.end_row();
                }
            });
        ui.add_space(3.);
        ui.label(
            RichText::new(crate::language::tr(
                "La password dei permessi è obbligatoria.",
            ))
            .small()
            .color(appearance::ui_color(ui.ctx(), SLATE)),
        );
    });
    ui.add_space(8.);
    ui.separator();
    ui.add_space(8.);
    section_title(ui, "Privacy");
    ui.indent("privacy-password", |ui| {
        crate::preferences::check(
            ui,
            &mut d.extra.flags[6],
            crate::language::tr("Rimuovi i metadati del documento nella copia"),
        );
        ui.small(crate::language::tr(
            "Rimuove Info e XMP. Commenti, allegati e contenuto delle pagine restano nella copia.",
        ));
        if d.extra.secret.is_empty() {
            ui.small(crate::language::tr(
                "Senza password di apertura chiunque potrà leggere il PDF.",
            ));
        }
    });
    ui.add_space(8.);
    ui.label(
        RichText::new(crate::language::tr(
            "Verrà salvata una copia protetta con cifratura AES-256.",
        ))
        .small()
        .color(appearance::ui_color(ui.ctx(), SLATE)),
    );
}

/// Footer della finestra Password: Annulla a sinistra di OK, come nei pannelli Mac.
/// La convalida rimane nel percorso di salvataggio comune della protezione PDF.
pub(super) fn dialog_footer(ui: &mut Ui, d: &Dialog, action: &mut Option<Action>) -> bool {
    ui.add_space(5.);
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if matches!(d.cmd, "review_compare" | "review_comments" | "find-replace") {
                let dirty = d.extra.comments.as_ref().is_some_and(|c| c.dirty());
                cancel = ui
                    .add_enabled(
                        !dirty,
                        Button::new(crate::language::tr("Chiudi")).min_size(vec2(70., 26.)),
                    )
                    .clicked();
                if dirty {
                    ui.small(crate::language::tr(
                        "Applica o scarta le modifiche prima di chiudere.",
                    ));
                }
                return;
            }
            if d.cmd == "verification"
                || (matches!(d.cmd, "permissions" | "digital") && d.extra.flags[7])
            {
                cancel = ui
                    .add_sized([75., 26.], Button::new(crate::language::tr("Chiudi")))
                    .clicked()
                    || ui.input(|i| i.key_pressed(Key::Enter));
                return;
            }
            if d.cmd == "smart-fill" {
                cancel = smart_fill::footer(ui, d, action);
                return;
            }
            if d.cmd == "pdfa" {
                cancel = archive::footer(ui, d, action);
                return;
            }
            if d.cmd == "versions" {
                let can_open = !d.extra.versions.is_empty();
                if ui
                    .add_enabled(
                        can_open,
                        Button::new(
                            RichText::new(crate::language::tr("Apri in nuova scheda")).color(WHITE),
                        )
                        .fill(appearance::primary(ui.ctx()))
                        .min_size(vec2(158., 26.)),
                    )
                    .clicked()
                    || (can_open && ui.input(|i| i.key_pressed(Key::Enter)))
                {
                    *action = Some(Action::Submit);
                }
                cancel = ui
                    .add_sized([70., 26.], Button::new(crate::language::tr("Chiudi")))
                    .clicked();
                return;
            }
            if let Some(job) = &d.extra.batch {
                cancel = ui
                    .add_sized(
                        [92., 26.],
                        Button::new(if job.done {
                            crate::language::tr("Chiudi")
                        } else {
                            crate::language::tr("Interrompi")
                        }),
                    )
                    .clicked();
                return;
            }
            let show_ok = d.cmd != "insert";
            #[cfg(target_os = "macos")]
            let show_ok = show_ok
                && d.extra
                    .ocr
                    .as_ref()
                    .is_none_or(|job| job.output.as_ref().is_some_and(|bytes| !bytes.is_empty()));
            let title = match d.cmd {
                "quick-signature" | "quick-text" => crate::language::tr("Posiziona"),
                "my_signature" => crate::language::tr("Salva"),
                #[cfg(target_os = "macos")]
                "ocr" if d.extra.recognition.area => crate::language::tr("Disegna"),
                "ocr" | "ocrimage" | "ocrselected" => crate::language::tr("Avvia"),
                "ocrprogress" | "wordformat" | "pptxformat" => crate::language::tr("Salva…"),
                "batch" => crate::language::tr("Avvia"),
                "digital" => crate::language::tr("Firma"),
                "permissions" => crate::language::tr("Salva…"),
                "owner-copy" => crate::language::tr("Apri copia"),
                "openpassword" | "sessionpassword" => crate::language::tr("Apri"),
                _ => "OK",
            };
            let accepted = show_ok
                && ui
                    .add_sized(
                        [70., 26.],
                        Button::new(RichText::new(title).color(WHITE))
                            .fill(appearance::primary(ui.ctx()))
                            .stroke(Stroke::NONE)
                            .corner_radius(6),
                    )
                    .clicked();
            let allow_enter = !matches!(d.cmd, "quick-signature" | "quick-text" | "my_signature")
                && !d.field.as_ref().is_some_and(|f| f.multiline);
            #[cfg(target_os = "macos")]
            let allow_enter = allow_enter
                && !d
                    .extra
                    .ocr
                    .as_ref()
                    .is_some_and(|job| job.format == crate::vision::Output::Text);
            if show_ok && (accepted || (allow_enter && ui.input(|i| i.key_pressed(Key::Enter)))) {
                *action = Some(Action::Submit);
            }
            cancel = ui
                .add_sized(
                    [70., 26.],
                    Button::new(crate::language::tr("Annulla")).stroke(Stroke::NONE),
                )
                .clicked();
        })
    });
    cancel
}

pub(super) fn draw_dialog(ui: &mut Ui, d: &mut Dialog, action: &mut Option<Action>) {
    ui.spacing_mut().item_spacing.y = 10.;
    match d.cmd {
        "smart-fill" => smart_fill::draw(ui, d, action),
        "versions" => versions::list_ui(ui, d),
        "owner-copy" => {
            section_title(
                ui,
                crate::language::tr("Copia modificabile senza cifratura"),
            );
            ui.label(crate::language::tr(
                "La copia si aprirà in una nuova scheda. L’originale cifrato resterà invariato.",
            ));
            ui.label(RichText::new(crate::language::tr("La copia non sarà cifrata. Il recupero automatico e gli aggiornamenti possono salvare bozze locali non cifrate sul Mac.")).strong());
            ui.label(crate::language::tr("La password del proprietario serve solo per questa operazione. La password di lettura non basta."));
            if let Some(request) = &mut d.extra.owner_request {
                let output = TextEdit::singleline(&mut request.secret)
                    .id_salt(("owner-password", request.id))
                    .password(true)
                    .desired_width(310.)
                    .hint_text(crate::language::tr("Password del proprietario"))
                    .show(ui);
                // Keep secrets out of the editor's undo history, even on cancel.
                let mut state = output.state;
                state.clear_undoer();
                state.store(ui.ctx(), output.response.id);
                if d.focus {
                    output.response.request_focus();
                    d.focus = false;
                }
            }
            ui.small(crate::language::tr(
                "I documenti con firma digitale restano in sola lettura.",
            ));
        }
        "openpassword" | "sessionpassword" => {
            section_title(ui, crate::language::tr("Sicurezza"));
            ui.horizontal(|ui| {
                ui.label(crate::language::tr("Password di apertura"));
                let mut editor = TextEdit::singleline(&mut d.extra.secret)
                    .id_salt(d.cmd)
                    .password(true)
                    .desired_width(300.)
                    .margin(vec2(7., 5.))
                    .show(ui);
                editor.state.clear_undoer();
                editor.state.store(ui.ctx(), editor.response.id);
                if d.focus {
                    editor.response.request_focus();
                    d.focus = false;
                }
            });
            ui.label(crate::language::tr("Il PDF si aprirà in sola lettura. Per modificarne una copia, scegli «Autorizza modifica…» e usa la password del proprietario."));
        }
        "verification" => digital::verification(ui, d),
        "permissions" => permissions_dialog(ui, d),
        "digital" => digital::draw(ui, d, action),
        "redapply" => {
            section_title(ui, crate::language::tr("Applicazione definitiva"));
            ui.label(crate::language::tr("Applicare definitivamente le redazioni marcate? Gli oggetti interessati saranno rimossi interamente."));
            crate::preferences::check(
                ui,
                &mut d.extra.flags[7],
                crate::language::tr(
                    "Appiattisci le pagine interessate (per immagini e contenuti complessi)",
                ),
            );
            if d.extra.flags[7] {
                ui.colored_label(appearance::ui_color(ui.ctx(),RED),crate::language::tr("Il testo e gli oggetti delle pagine coinvolte non saranno più modificabili singolarmente."));
            }
            ui.small(crate::language::tr("I contenuti visibili estranei si conservano; dati nascosti, allegati e azioni sono rimossi dal documento. Salva una copia con nome nuovo."));
        }
        "redsearch" => {
            section_title(ui, crate::language::tr("Ricerca nel documento"));
            field(
                ui,
                crate::language::tr("Cerca testo da marcare in tutte le pagine"),
                &mut d.text,
                false,
            );
            ui.label(crate::language::tr(
                "Il comando prepara le marcature. Controllale, poi usa Applica redazione.",
            ));
        }
        "sanitize" => {
            section_title(ui, crate::language::tr("Dati del documento"));
            ui.label(crate::language::tr(
                "Rimuovi dati nascosti, allegati, azioni, JavaScript e metadati dal documento.",
            ));
            crate::preferences::check(
                ui,
                &mut d.extra.flags[7],
                crate::language::tr("Appiattisci tutte le pagine del documento"),
            );
            if d.extra.flags[7] {
                ui.colored_label(
                    appearance::ui_color(ui.ctx(), RED),
                    crate::language::tr(
                        "Tutto il testo e tutti i moduli diventano immagini, su ogni pagina.",
                    ),
                );
            }
        }
        "quick-text" => {
            focused_field(ui, crate::language::tr("Valore"), &mut d.text, &mut d.focus);
            ui.small(crate::language::tr("Modifica il testo, poi scegli Posiziona e fai clic sulla pagina. Il profilo rimane invariato."));
        }
        "my_signature" | "quick-signature" => signature_ui::draw(ui, d, action),
        "signers" => {
            section_title(ui, crate::language::tr("Nuovo firmatario"));
            field(
                ui,
                crate::language::tr("Nome firmatario"),
                &mut d.extra.contact_name,
                false,
            );
            field(ui, "Email", &mut d.extra.contact_email, false);
            if ui
                .button(crate::language::tr("Aggiungi firmatario"))
                .clicked()
            {
                *action = Some(Action::Cmd("addsigner"));
            }
            ui.separator();
            section_title(ui, crate::language::tr("Firmatari salvati"));
            let mut remove = None;
            ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                for (i, c) in d.extra.store.contacts.iter_mut().enumerate() {
                    ui.separator();
                    ui.add(
                        TextEdit::singleline(&mut c.name).hint_text(crate::language::tr("Nome")),
                    );
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut c.email)
                                .desired_width(270.)
                                .hint_text("Email"),
                        );
                        if ui.small_button(crate::language::tr("Rimuovi")).clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = remove {
                d.extra.store.contacts.remove(i);
            }
        }
        "esignrequest" => {
            section_title(ui, crate::language::tr("Richiesta di firma"));
            field(
                ui,
                crate::language::tr("Titolo del pacchetto"),
                &mut d.text,
                false,
            );
            ui.separator();
            section_title(ui, crate::language::tr("Messaggio ai firmatari"));
            ui.add(
                TextEdit::multiline(&mut d.text2)
                    .desired_width(456.)
                    .desired_rows(3),
            );
            section_title(ui, crate::language::tr("Firmatari"));
            ui.label(crate::language::tr("Uno per riga: Nome <email>"));
            ui.add(
                TextEdit::multiline(&mut d.extra.location)
                    .desired_width(456.)
                    .desired_rows(3),
            );
            crate::preferences::check(
                ui,
                &mut d.extra.flags[0],
                crate::language::tr("Imposta ordine di firma"),
            );
            ui.label(crate::language::tr("Esporta un pacchetto locale da consegnare ai firmatari. Invio email e tracciamento del servizio PDF Architect non sono collegati."));
        }
        "inbox" => {
            section_title(ui, crate::language::tr("Pacchetti locali"));
            if ui
                .button(crate::language::tr("Importa richiesta…"))
                .clicked()
            {
                *action = Some(Action::Cmd("importrequest"));
            }
            ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                for request in d.extra.store.requests.iter().rev() {
                    ui.separator();
                    ui.strong(&request.title);
                    ui.label(&request.state);
                    ui.small(if crate::language::english() {
                        format!("{} signers", request.recipients.len())
                    } else {
                        format!("{} firmatari", request.recipients.len())
                    });
                }
            });
            ui.label(crate::language::tr("La posta e gli stati del servizio remoto PDF Architect richiedono un collegamento autorizzato al servizio."));
        }
        "esignsign" => {
            section_title(ui, crate::language::tr("Campi da aggiungere al documento"));
            for (i, name) in [
                crate::language::tr("Firma"),
                crate::language::tr("Iniziali"),
                crate::language::tr("Nome"),
                "Email",
            ]
            .into_iter()
            .enumerate()
            {
                crate::preferences::radio(ui, &mut d.extra.choice, i, name);
            }
            if d.extra.store.profile.name.is_empty() {
                ui.label(crate::language::tr("Prima configura La mia firma."));
            }
            ui.label(crate::language::tr(
                "Conferma, poi fai clic o trascina il campo sulla pagina.",
            ));
        }
        "pdfa" => archive::draw(ui, d),
        "advanced_convert" => {
            section_title(ui, crate::language::tr("Formato di esportazione"));
            for (name, cmd) in [
                (crate::language::tr("PDF a testo…"), "exporttxt"),
                (crate::language::tr("PDF a HTML…"), "exporthtml"),
            ] {
                if ui.button(name).clicked() {
                    *action = Some(Action::Cmd(cmd));
                }
            }
            if ui.button(crate::language::tr("PDF a PDF/A…")).clicked() {
                *action = Some(Action::Cmd("pdfa"));
            }
        }
        "advanced_comment" => {
            section_title(ui, crate::language::tr("Misurazioni"));
            for (name, cmd) in [
                (crate::language::tr("Distanza"), "measure_distance"),
                (crate::language::tr("Perimetro"), "measure_perimeter"),
                ("Area", "measure_area"),
                (crate::language::tr("Calibrazione…"), "measure_settings"),
            ] {
                if ui.button(name).clicked() {
                    *action = Some(Action::Cmd(cmd));
                }
            }
            ui.separator();
            section_title(ui, crate::language::tr("Revisione"));
            if ui.button(crate::language::tr("Rivedi commenti…")).clicked() {
                *action = Some(Action::Cmd("review_comments"));
            }
            ui.small(crate::language::tr(
                "Consulta le discussioni, rispondi e aggiorna gli stati nel PDF.",
            ));
        }
        "measure_settings" => {
            section_title(ui, crate::language::tr("Unità e scala"));
            field(
                ui,
                crate::language::tr("Unità (mm, cm, in)"),
                &mut d.text,
                false,
            );
            Grid::new("precisione-misure")
                .spacing(vec2(12., 8.))
                .show(ui, |ui| {
                    ui.add_sized(
                        [144., 28.],
                        Label::new(crate::language::tr("Decimali")).halign(Align::RIGHT),
                    );
                    ui.add(DragValue::new(&mut d.extra.choice).range(0..=6));
                    ui.end_row();
                });
            crate::preferences::check(
                ui,
                &mut d.extra.flags[0],
                crate::language::tr("Applica a tutte le pagine"),
            );
            field(
                ui,
                crate::language::tr("Rapporto di scala (es. 100 per 1:100)"),
                &mut d.text2,
                false,
            );
        }
        _ => {}
    }
}
impl Studio {
    pub(super) fn special_command(&mut self, ctx: &Context, c: &'static str) -> Result<bool> {
        if c == "owner-copy" {
            if self.ui.empty || self.ui.home || !self.view.as_ref().is_some_and(|v| v.encrypted) {
                return Err(crate::language::tr("Apri prima il PDF cifrato.").into());
            }
            let mut dialog =
                Dialog::new("owner-copy", crate::language::tr("Autorizza modifica"), "");
            dialog.extra.owner_request = Some(OwnerRequest {
                id: self.current().id,
                source: Arc::downgrade(self.current().history.current()),
                secret: String::new(),
            });
            self.ui.dialog = Some(dialog);
            return Ok(true);
        }
        let allowed_empty = matches!(
            c,
            "my_signature"
                | "signers"
                | "inbox"
                | "importrequest"
                | "scan"
                | "scanocr"
                | "advanced_convert"
        );
        let handled = matches!(
            c,
            "permissions"
                | "digital"
                | "identity"
                | "identity_info"
                | "redact"
                | "redapply"
                | "redsearch"
                | "sanitize"
                | "my_signature"
                | "signature_image"
                | "signature_trackpad"
                | "signature_device"
                | "signature_forget"
                | "signers"
                | "addsigner"
                | "esignrequest"
                | "inbox"
                | "importrequest"
                | "esignsign"
                | "advanced_convert"
                | "pdfa"
                | "advanced_comment"
                | "exporttxt"
                | "exporthtml"
                | "scan"
                | "scanocr"
                | "measure_settings"
                | "measure_distance"
                | "measure_perimeter"
                | "measure_area"
                | "verify_signatures"
        );
        let handled = handled || c == "verify_signatures";
        if !handled {
            return Ok(false);
        }
        if self.ui.empty && !allowed_empty {
            return Err(crate::language::tr("Apri prima un documento PDF.").into());
        }
        let sign_directory = match &self.ui.esign_directory {
            Some(p) => p.clone(),
            None => esign::directory()?,
        };
        self.ui.menu = false;
        let data = self.current().history.current().clone();
        match c {
            "verify_signatures" => {
                let results = crypto::verify_signatures(&data)?;
                let mut d = Dialog::new("verification", crate::language::tr("Verifica firme"), "");
                d.extra.reports = results;
                self.ui.dialog = Some(d);
            }
            "permissions" => {
                let mut d = Dialog::new(c, crate::language::tr("Restringi permessi"), "");
                d.extra.flags[..6].fill(true);
                d.extra.flags[7] = !self.engine.allows_replacement(&data)?;
                if d.extra.flags[7] {
                    d.extra.restrictions = crypto::restrictions(&data)?;
                }
                self.ui.dialog = Some(d);
            }
            "digital" => {
                let mut d = Dialog::new(c, crate::language::tr("Firma digitale"), "");
                d.extra.flags[7] = !self.engine.allows_replacement(&data)?;
                match digital::Placement::create(&self.engine, ctx, data, self.current().page) {
                    Ok(placement) => {
                        d.rect = placement.initial();
                        d.extra.placement = Some(placement);
                    }
                    Err(e) => d.extra.unavailable = e.to_string(),
                }
                self.ui.dialog = Some(d);
            }
            "identity_info" => {
                let d = self
                    .ui
                    .dialog
                    .as_mut()
                    .filter(|d| d.cmd == "digital")
                    .ok_or(crate::language::tr("Apri Firma digitale."))?;
                d.extra.certificate = None;
                d.extra.certificate = Some(crypto::identity_report(&crypto::SigningIdentity {
                    pkcs12: d
                        .extra
                        .file
                        .clone()
                        .ok_or(crate::language::tr("Seleziona un’identità PKCS#12."))?,
                    password: d.extra.secret.clone(),
                })?);
            }
            "identity" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(crate::language::tr("Identità digitale"), &["p12", "pfx"])
                    .pick_file()
                {
                    if let Some(d) = &mut self.ui.dialog {
                        d.extra.certificate = None;
                        d.extra.secret.clear();
                        d.extra.file = Some(path);
                    }
                }
            }
            "redact" => self.begin("redact"),
            "redapply" | "redsearch" | "sanitize" => {
                let title = match c {
                    "redapply" => crate::language::tr("Applica redazione"),
                    "redsearch" => crate::language::tr("Cerca e redigi"),
                    _ => crate::language::tr("Sanifica documento"),
                };
                self.ui.dialog = Some(Dialog::new(c, title, ""));
            }
            "my_signature" | "signers" | "inbox" | "esignrequest" | "esignsign" => {
                let title = match c {
                    "my_signature" => crate::language::tr("La mia firma"),
                    "signers" => crate::language::tr("Gestisci firmatari"),
                    "inbox" => crate::language::tr("Posta in arrivo"),
                    "esignrequest" => crate::language::tr("Richiedi la firma"),
                    _ => crate::language::tr("Firma il documento"),
                };
                let mut d = Dialog::new(
                    c,
                    title,
                    if c == "esignrequest" {
                        &self.current().name
                    } else {
                        ""
                    },
                );
                d.extra.store = esign::Store::load(&sign_directory)?;
                if matches!(c, "my_signature" | "esignsign") {
                    signature_ui::restore(&mut d, ctx)?;
                }
                if c == "esignrequest" {
                    d.extra.location = d
                        .extra
                        .store
                        .contacts
                        .iter()
                        .map(|v| format!("{} <{}>", v.name, v.email))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                self.ui.dialog = Some(d);
            }
            #[cfg(target_os = "macos")]
            "signature_device" => self.acquire_signature(ctx)?,
            "signature_image" | "signature_trackpad" | "signature_forget" => {
                let d = self
                    .ui
                    .dialog
                    .as_mut()
                    .ok_or(crate::language::tr("Apri prima la finestra Firma."))?;
                signature_ui::command(d, ctx, c, &sign_directory)?;
            }
            "addsigner" => {
                let d = self
                    .ui
                    .dialog
                    .as_mut()
                    .ok_or(crate::language::tr("Finestra assente."))?;
                let contact = esign::Contact {
                    name: d.extra.contact_name.trim().into(),
                    email: d.extra.contact_email.trim().into(),
                };
                contact.validate()?;
                if d.extra
                    .store
                    .contacts
                    .iter()
                    .any(|c| c.email.eq_ignore_ascii_case(&contact.email))
                {
                    return Err(crate::language::tr("Firmatario già presente.").into());
                }
                d.extra.store.contacts.push(contact);
                d.extra.contact_name.clear();
                d.extra.contact_email.clear();
            }
            "importrequest" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter(crate::language::tr("Pacchetto Studio PDF"), &["studiopdf"])
                    .pick_file()
                {
                    let (request, pdf) = esign::import_package(&fs::read(path)?)?;
                    self.engine.preview(&pdf, 0)?;
                    let mut store = esign::Store::load(&sign_directory)?;
                    if !store.requests.iter().any(|v| v.id == request.id) {
                        store.requests.push(request.clone());
                        store.save(&sign_directory)?;
                    }
                    self.open_generated(ctx, &request.title, pdf)?;
                    self.ui.dialog = None;
                    self.status=crate::language::tr("Richiesta locale importata. Il mittente non è autenticato dal servizio remoto.").into();
                }
            }
            "pdfa" => {
                let mut dialog = Dialog::new("pdfa", crate::language::tr("PDF a PDF/A"), "");
                dialog.extra.flags[0] = studio_pdf::archive::validator().is_some();
                self.ui.dialog = Some(dialog);
            }
            "advanced_convert" => {
                self.ui.dialog = Some(Dialog::new(
                    c,
                    crate::language::tr("Avanzato · Creazione e Conversione"),
                    "",
                ))
            }
            "advanced_comment" => {
                self.ui.dialog = Some(Dialog::new(
                    c,
                    crate::language::tr("Avanzato · Commenti e misurazioni"),
                    "",
                ))
            }
            "exporttxt" | "exporthtml" => {
                let mut text = String::new();
                for p in 0..self.engine.page_count(&data)? {
                    text.push_str(&self.engine.readable_text(&data, p)?);
                    text.push('\n');
                }
                let ext = if c == "exporthtml" { "html" } else { "txt" };
                if c == "exporthtml" {
                    text = studio_pdf::localized!("<!doctype html><meta charset=\"utf-8\"><title>Documento PDF</title><pre>{}</pre>" => "<!doctype html><meta charset=\"utf-8\"><title>PDF Document</title><pre>{}</pre>",text.replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;"));
                }
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(format!("{}.{}", self.current().name, ext))
                    .save_file()
                {
                    super::commands::store(&path, text.as_bytes())?;
                }
                self.ui.dialog = None;
            }
            "scan" | "scanocr" => {
                #[cfg(target_os = "macos")]
                if let Some(pdf) = scanner::scan()? {
                    self.open_generated(ctx, crate::language::tr("Scansione"), pdf.into())?;
                    if c == "scanocr" {
                        self.command(ctx, "ocr")?;
                    }
                }
                #[cfg(not(target_os = "macos"))]
                return Err(
                    crate::language::tr("Scansione disponibile nella versione macOS.").into(),
                );
            }
            "measure_settings" => {
                let calibration = self
                    .engine
                    .measurement_calibration(&data, self.current().page)?;
                let mut d = Dialog::new(
                    c,
                    crate::language::tr("Calibrazione"),
                    calibration.unit.symbol(),
                );
                d.text2 = calibration.scale.to_string();
                d.extra.choice = calibration.precision as usize;
                self.ui.dialog = Some(d);
            }
            "measure_distance" | "measure_perimeter" | "measure_area" => {
                self.ui.dialog = None;
                let calibration = self
                    .engine
                    .measurement_calibration(&data, self.current().page)?;
                self.ui.measure_unit = calibration.unit.symbol().into();
                self.ui.measure_ratio = calibration.scale as f32;
                self.ui.measure_precision = calibration.precision;
                self.begin(c);
                self.status = crate::language::tr(
                    "Fai clic sui vertici; clic destro per completare, Esc per annullare.",
                )
                .into();
            }
            _ => {}
        }
        Ok(true)
    }
    fn unlock_pdf(&mut self, ctx: &Context) -> Result<()> {
        let d = self
            .ui
            .dialog
            .as_mut()
            .ok_or(crate::language::tr("Finestra assente."))?;
        d.focus = true;
        if d.extra.secret.is_empty() {
            return Err(crate::language::tr("Inserisci la password di apertura.").into());
        }
        if d.cmd == "openpassword" {
            let path = d
                .extra
                .file
                .clone()
                .ok_or(crate::language::tr("File assente."))?;
            let data = d
                .extra
                .opening
                .clone()
                .ok_or(crate::language::tr("Riapri il documento."))?;
            let password = std::mem::take(&mut d.extra.secret);
            self.retry_open(ctx, path, data, password)?;
            self.ui.dialog = None;
            return Ok(());
        }
        // Session restoration uses the original encrypted snapshot.
        let data = self.docs[self.active].history.current().clone();
        let authenticated = self.engine.authenticate(&data, &d.extra.secret);
        clear_secret(&mut d.extra.secret);
        if let Err(error) = authenticated {
            if error.is::<studio_pdf::worker::Locked>() {
                return Err(crate::language::tr("Password rifiutata. Verifica la password di apertura di questa copia del PDF e riprova.").into());
            }
            return Err(error);
        }
        if let Err(error) = self.restore_unlocked(ctx) {
            self.engine.forget_password(&data);
            return Err(error);
        }
        self.ui.dialog = None;
        self.error = false;
        Ok(())
    }

    fn restore_unlocked(&mut self, ctx: &Context) -> Result<()> {
        let view = View::load(ctx, &self.engine, self.current())?;
        let edit = self
            .current()
            .pending_edit
            .as_ref()
            .map(|saved| Edit::resume(saved, &self.engine, self.current()))
            .transpose()?;
        let style = self
            .current()
            .pending_edit
            .as_ref()
            .map(|saved| saved.style.restore())
            .transpose()?;
        self.docs[self.active].locked = false;
        self.docs[self.active].pending_edit = None;
        self.edit = edit;
        if let Some(style) = style {
            self.ui.style = style;
        }
        self.view = Some(view);
        if let Some(layout) = self.docs[self.active].pending_layout.take() {
            layout.restore(self);
        }
        self.status = crate::language::tr("Documento della sessione sbloccato.").into();
        Ok(())
    }

    pub(super) fn special_submit(&mut self, ctx: &Context) -> Result<bool> {
        if self
            .ui
            .dialog
            .as_ref()
            .is_some_and(|d| matches!(d.cmd, "openpassword" | "sessionpassword"))
        {
            self.unlock_pdf(ctx)?;
            return Ok(true);
        }
        if self
            .ui
            .dialog
            .as_ref()
            .is_some_and(|d| d.cmd == "owner-copy")
        {
            self.open_authorized_copy(ctx)?;
            return Ok(true);
        }
        let sign_directory = match &self.ui.esign_directory {
            Some(p) => p.clone(),
            None => esign::directory()?,
        };
        let Some(d) = self.ui.dialog.as_ref() else {
            return Ok(false);
        };
        if d.cmd == "pdfa" {
            archive::submit(self)?;
            return Ok(true);
        }
        if !is_dialog(d.cmd) {
            return Ok(false);
        }
        let bytes = self.current().history.current().clone();
        match d.cmd {
            "versions" => {
                let entry = d
                    .extra
                    .versions
                    .get(d.extra.choice)
                    .cloned()
                    .ok_or(crate::language::tr("Scegli una versione."))?;
                self.open_previous(ctx, &entry)?;
            }
            "permissions" => {
                if d.extra.secret != d.extra.opening_confirm {
                    return Err(
                        crate::language::tr("Le password di apertura non coincidono.").into(),
                    );
                }
                if d.extra.owner != d.extra.confirm {
                    return Err(
                        crate::language::tr("Le password proprietario non coincidono.").into(),
                    );
                }
                let f = d.extra.flags;
                let source = if f[6] {
                    self.engine.page_op(
                        &bytes,
                        self.current().page,
                        studio_pdf::PageOp::Metadata,
                    )?
                } else {
                    bytes.clone()
                };
                let out = crypto::protect(
                    &source,
                    &crypto::Protection {
                        opening_password: d.extra.secret.clone(),
                        owner_password: d.extra.owner.clone(),
                        allow_printing: f[0],
                        allow_copying: f[1],
                        allow_modifying: f[2],
                        allow_annotations: f[3],
                        allow_forms: f[4],
                        allow_assembly: f[5],
                    },
                )?;
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(if crate::language::english() {
                        format!("{} - protected.pdf", self.current().name)
                    } else {
                        format!("{} - protetto.pdf", self.current().name)
                    })
                    .save_file()
                {
                    saving::write_copy(&path, &out)?;
                    self.status = crate::language::tr("Copia protetta salvata.").into();
                } else {
                    return Ok(true);
                }
            }
            "digital" => {
                let identity = crypto::SigningIdentity {
                    pkcs12: d
                        .extra
                        .file
                        .clone()
                        .ok_or(crate::language::tr("Seleziona un’identità PKCS#12."))?,
                    password: d.extra.secret.clone(),
                };
                if d.extra.flags[0]
                    && !d
                        .extra
                        .placement
                        .as_ref()
                        .is_some_and(|p| p.matches(&bytes, self.current().page))
                {
                    return Err(crate::language::tr(
                        "La pagina è cambiata. Riapri Firma digitale.",
                    )
                    .into());
                }
                let options = crypto::SignatureOptions {
                    name: d.text.clone(),
                    reason: d.text2.clone(),
                    location: d.extra.location.clone(),
                    page: self.current().page as usize,
                    rect: d.extra.flags[0].then_some(d.rect),
                };
                let expected = d.extra.certificate.as_ref();
                let out = crypto::sign_pdf_checked(&bytes, &identity, &options, expected)?;
                let results = crypto::verify_signatures(&out)?;
                if expected.is_some_and(|cert| {
                    results
                        .iter()
                        .any(|r| r.certificate_sha256.as_deref() != Some(cert.fingerprint()))
                }) {
                    return Err(crate::language::tr(
                        "Il certificato è cambiato. Controlla nuovamente l’identità.",
                    )
                    .into());
                }
                if !results
                    .iter()
                    .any(|v| v.integrity_valid && v.covers_entire_document)
                {
                    return Err(crate::language::tr(
                        "La firma prodotta non supera la verifica d’integrità.",
                    )
                    .into());
                }
                if d.extra.flags[1] {
                    let Some(path) = rfd::FileDialog::new()
                        .set_title(crate::language::tr("Salva copia firmata"))
                        .set_file_name(if crate::language::english() {
                            format!("{} - signed.pdf", self.current().name)
                        } else {
                            format!("{} - firmato.pdf", self.current().name)
                        })
                        .add_filter("PDF", &["pdf"])
                        .save_file()
                    else {
                        return Ok(true);
                    };
                    saving::write_copy(&path, &out)?;
                    self.status =
                        crate::language::tr("Copia firmata salvata. Integrità verificata.").into();
                } else {
                    self.change(ctx,out,crate::language::tr("Firma digitale applicata. Usa Salva con nome per conservare la copia firmata."))?;
                }
            }
            "redsearch" => {
                let (out, count) = self.engine.mark_text_redactions(&bytes, d.text.trim())?;
                self.change(
                    ctx,
                    out,
                    &if crate::language::english() {
                        format!("{count} areas marked. Review them before applying redactions.")
                    } else {
                        format!(
                            "{count} aree marcate. Controllale prima di applicare la redazione."
                        )
                    },
                )?;
            }
            "redapply" => {
                let mode = if d.extra.flags[7] {
                    security::RedactionMode::RasterizePages
                } else {
                    security::RedactionMode::PreserveObjects
                };
                let out = self.engine.apply_redactions(&bytes, mode)?;
                self.change(
                    ctx,
                    out,
                    crate::language::tr(
                        "Redazioni applicate. Verifica e salva una copia con nome nuovo.",
                    ),
                )?;
            }
            "sanitize" => {
                let (out, report) = self.engine.sanitize(&bytes, d.extra.flags[7])?;
                self.change(ctx, out, &report.summary())?;
            }
            "quick-signature" | "quick-text" => self.prepare_stamp(&sign_directory)?,
            "my_signature" => {
                signature_ui::save(d, &sign_directory)?;
                self.status = crate::language::tr("Profilo della firma salvato.").into();
            }
            "signers" => {
                d.extra.store.save(&sign_directory)?;
                self.status = crate::language::tr("Firmatari salvati.").into();
            }
            "esignsign" => {
                let mut profile = d.extra.store.profile.clone();
                profile.validate()?;
                let choice = d.extra.choice;
                if choice != 0 {
                    let name = match choice {
                        1 => profile.initials,
                        2 => profile.name,
                        3 => profile.email,
                        _ => String::new(),
                    };
                    if name.trim().is_empty() {
                        return Err(crate::language::tr("Completa il profilo della firma.").into());
                    }
                    profile = esign::Profile {
                        name,
                        color: profile.color,
                        ..Default::default()
                    };
                    profile.validate()?;
                }
                self.ui.signature_preview = d.extra.preview.clone().filter(|_| profile.mode == 2);
                self.ui.signature = Some(profile);
                self.begin("esignplace");
            }
            "esignrequest" => {
                let contacts = d
                    .extra
                    .location
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(|line| {
                        let (name, email) = line
                            .rsplit_once('<')
                            .ok_or(crate::language::tr("Usa Nome <email> per ogni firmatario."))?;
                        Ok(esign::Contact {
                            name: name.trim().into(),
                            email: email.trim().trim_end_matches('>').into(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let (data, request) =
                    esign::package(&bytes, &d.text, &d.text2, &contacts, d.extra.flags[0])?;
                let mut store = d.extra.store.clone();
                store.requests.push(request);
                store.validate()?;
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("Richiesta.studiopdf")
                    .save_file()
                {
                    super::commands::store(&path, &data)?;
                    self.status = match store.save(&sign_directory) {
                        Ok(()) => crate::language::tr(
                            "Pacchetto locale esportato. Nessun invito email inviato.",
                        )
                        .into(),
                        Err(e) => {
                            if crate::language::english() {
                                format!(
                                    "Package exported. Could not save local history. {detail}",
                                    detail = crate::language::message(&e)
                                )
                            } else {
                                format!("Pacchetto esportato; cronologia locale non salvata: {e}")
                            }
                        }
                    };
                } else {
                    return Ok(true);
                }
            }
            "measure_settings" => {
                let ratio = d.text2.parse::<f32>()?;
                if !["mm", "cm", "in"].contains(&d.text.as_str())
                    || !ratio.is_finite()
                    || ratio <= 0.
                {
                    return Err(crate::language::tr("Controlla unità e rapporto di scala.").into());
                }
                let unit = match d.text.as_str() {
                    "cm" => studio_pdf::measure::MeasureUnit::Cm,
                    "in" => studio_pdf::measure::MeasureUnit::Inch,
                    _ => studio_pdf::measure::MeasureUnit::Mm,
                };
                let calibration = studio_pdf::measure::Calibration {
                    unit,
                    scale: ratio as f64,
                    precision: d.extra.choice as u8,
                };
                let page = if d.extra.flags[0] {
                    None
                } else {
                    Some(self.current().page)
                };
                let result = self
                    .engine
                    .set_measurement_calibration(&bytes, page, calibration)?;
                self.ui.measure_unit = d.text.clone();
                self.ui.measure_ratio = ratio;
                self.ui.measure_precision = calibration.precision;
                self.change(
                    ctx,
                    result,
                    crate::language::tr("Calibrazione salvata nel documento."),
                )?;
            }
            _ => {}
        }
        self.ui.dialog = None;
        Ok(true)
    }
    pub(super) fn special_paint(
        &mut self,
        ctx: &Context,
        c: &'static str,
        rect: [f32; 4],
    ) -> Result<bool> {
        let bytes = self.current().history.current().clone();
        let page = self.current().page;
        if c == "redact" {
            let out = self.engine.mark_redaction(&bytes, page, rect)?;
            self.change(ctx,out,crate::language::tr("Area marcata per la redazione. Il contenuto sarà rimosso solo con Applica redazione."))?;
            return Ok(true);
        }
        if c.starts_with("measure_") {
            use studio_pdf::measure::{Calibration, MeasureKind, MeasureUnit};
            let kind = match c {
                "measure_distance" => MeasureKind::Distance,
                "measure_perimeter" => MeasureKind::Perimeter,
                _ => MeasureKind::Area,
            };
            let unit = match self.ui.measure_unit.as_str() {
                "cm" => MeasureUnit::Cm,
                "in" => MeasureUnit::Inch,
                _ => MeasureUnit::Mm,
            };
            let calibration = Calibration {
                unit,
                scale: if self.ui.measure_ratio > 0. {
                    self.ui.measure_ratio as f64
                } else {
                    1.
                },
                precision: self.ui.measure_precision,
            };
            let unit = self.view.as_ref().map_or(1., |v| v.user_unit);
            let label = studio_pdf::measure::label(
                kind,
                &self.ui.points,
                Calibration {
                    scale: calibration.scale * f64::from(unit),
                    ..calibration
                },
            )?;
            let out =
                self.engine
                    .measure_annotation(&bytes, page, kind, &self.ui.points, calibration)?;
            self.change(ctx, out, &label)?;
            self.ui.draw = c;
            return Ok(true);
        }
        if c != "esignplace" {
            return Ok(false);
        }
        let profile = self
            .ui
            .signature
            .as_ref()
            .ok_or(crate::language::tr("Configura La mia firma."))?;
        let ink = profile.mode == 1;
        let out = self
            .engine
            .place_signature_profile(&bytes, page, rect, profile)?;
        self.change(
            ctx,
            out,
            crate::language::tr("Firma grafica inserita. Salva una copia per terminare."),
        )?;
        if ink {
            self.select_last_ink();
        }
        Ok(true)
    }
}

pub(super) fn signature_texture(ctx: &Context, bytes: &[u8]) -> Result<TextureHandle> {
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(crate::language::tr("Immagine oltre 4 MB.").into());
    }
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()?
        .into_dimensions()?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return Err(crate::language::tr(
            "La firma deve avere dimensioni fino a 4096 pixel per lato.",
        )
        .into());
    }
    let image = image::load_from_memory(bytes)?.to_rgba8();
    Ok(ctx.load_texture(
        crate::language::tr("Firma"),
        ColorImage::from_rgba_unmultiplied([w as usize, h as usize], image.as_raw()),
        TextureOptions::LINEAR,
    ))
}

#[cfg(test)]
mod split_preview_tests {
    use super::*;
    #[test]
    fn count_respects_internal_page_boundaries_and_whole_parts() {
        assert_eq!(split_count(0, "1", 2), Some(2));
        assert_eq!(split_count(0, "1, 3-5, 9", 10), Some(6));
        assert_eq!(split_count(0, "10", 10), None);
        assert_eq!(split_count(0, "1,1", 2), None);
        assert_eq!(split_count(1, "3", 9), Some(3));
        assert_eq!(split_count(1, "3", 10), Some(4));
        assert_eq!(split_count(1, "0", 10), None);
        assert_eq!(split_count(1, "1", 1), None);
        assert_eq!(split_count(2, "1", 10), None);
    }
}

pub(super) fn encrypted_banner(ctx: &Context, act: &mut Option<Action>) {
    TopBottomPanel::top("pdf-cifrato")
        .frame(
            Frame::new()
                .fill(appearance::palette(ctx).sidebar)
                .inner_margin(Margin::symmetric(50, 5)),
        )
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(crate::language::tr("PDF cifrato · Sola lettura"));
                ui.separator();
                ui.label(crate::language::tr(
                    "Per modificare una copia serve la password del proprietario.",
                ));
                if ui
                    .button(crate::language::tr("Autorizza modifica…"))
                    .clicked()
                {
                    *act = Some(Action::Cmd("owner-copy"));
                }
            });
        });
}

/// Bound to one immutable source, never serialized or passed to the read cache.
struct OwnerRequest {
    id: u64,
    source: std::sync::Weak<[u8]>,
    secret: String,
}

pub(super) fn clear_secret(secret: &mut String) {
    let mut bytes = std::mem::take(secret).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

impl OwnerRequest {
    fn clear(&mut self) {
        clear_secret(&mut self.secret);
    }
}
impl Drop for OwnerRequest {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Studio {
    fn open_authorized_copy(&mut self, ctx: &Context) -> Result<()> {
        let source = self.current().history.current().clone();
        let id = self.current().id;
        let page = self.current().page;
        let dialog = self.ui.dialog.as_mut().ok_or("Finestra assente.")?;
        let request = dialog
            .extra
            .owner_request
            .as_mut()
            .ok_or("Richiesta scaduta.")?;
        if request.id != id || !request.source.ptr_eq(&Arc::downgrade(&source)) {
            request.clear();
            return Err("Documento cambiato. Riapri Autorizza modifica.".into());
        }
        // Do not call Engine::authenticate here: owner credentials must not be cached.
        let result = self.engine.authorized_edit_copy(&source, &request.secret);
        request.clear();
        dialog.focus = true;
        let data = result?;
        let base = studio_pdf::localized!("{} - copia modificabile" => "{} - editable copy", self.current().name);
        let mut name = base.clone();
        let mut n = 2;
        while self.docs.iter().any(|d| d.name == name) {
            name = format!("{base} {n}");
            n += 1;
        }
        self.open_generated(ctx, &name, data)?;
        self.ui.dialog = None;
        self.action(ctx, Action::Tab(3))?;
        if page > 0 {
            self.refresh(ctx, self.active, page)?;
        }
        self.status = crate::language::tr(
            "Copia modificabile non cifrata. Usa Salva con nome per conservarla separatamente.",
        )
        .into();
        Ok(())
    }
}

#[cfg(test)]
mod owner_copy_tests {
    use super::*;
    use lopdf::{
        dictionary, Document as Pdf, EncryptionState, EncryptionVersion, Object, Permissions,
    };
    const OWNER: &str = "Proprietario-di-prova-123";
    const READER: &str = "Lettura-di-prova";

    fn legacy(plain: &[u8], signed: bool) -> Result<Snapshot> {
        let mut pdf = Pdf::load_mem(plain)?;
        if signed {
            let signature=pdf.add_object(dictionary!{"Type"=>"Sig","ByteRange"=>vec![0.into(),10.into(),40.into(),30.into()]});
            pdf.catalog_mut()?
                .set("Perms", dictionary! {"DocMDP"=>signature});
        }
        let id = Object::string_literal("0123456789ABCDEF");
        pdf.trailer.set("ID", vec![id.clone(), id]);
        let state = EncryptionState::try_from(EncryptionVersion::V2 {
            document: &pdf,
            owner_password: OWNER,
            user_password: "",
            key_length: 128,
            permissions: Permissions::PRINTABLE,
        })?;
        pdf.encrypt(&state)?;
        let mut out = Vec::new();
        pdf.save_to(&mut out)?;
        Ok(out.into())
    }

    fn set_password(app: &mut Studio, password: &str) {
        app.ui
            .dialog
            .as_mut()
            .unwrap()
            .extra
            .owner_request
            .as_mut()
            .unwrap()
            .secret = password.into();
    }

    #[test]
    fn owner_copy_preserves_protected_source_and_never_uses_read_password() -> Result<()> {
        let ctx = Context::default();
        let engine = Engine::load(&library()?)?;
        let blank = engine.blank()?;
        let plain = engine.insert_text(
            &blank,
            0,
            [55., 630.],
            "Verifica autorizzazione",
            TextStylePdf::default(),
        )?;
        let plain = engine.page_op(&plain, 0, studio_pdf::PageOp::Blank)?;
        let mut app = Studio::new(engine, false, None);
        for password in ["", READER] {
            let original = crypto::protect(
                &plain,
                &crypto::Protection {
                    owner_password: OWNER.into(),
                    opening_password: password.into(),
                    allow_printing: true,
                    ..Default::default()
                },
            )?;
            if !password.is_empty() {
                app.engine.authenticate(&original, password)?;
            }
            app.open_doc(&ctx, "Protetto", original.clone())?;
            app.action(&ctx, Action::Page(1))?;
            let first = app.active;
            let count = app.docs.len();
            assert!(app
                .view
                .as_ref()
                .is_some_and(|v| v.encrypted && v.read_only));
            app.action(&ctx, Action::Cmd("owner-copy"))?;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1024., 760.))),
                    ..Default::default()
                },
                |ctx| app.draw(ctx),
            );
            for bad in ["", READER, "Valore errato"] {
                set_password(&mut app, bad);
                assert!(app.action(&ctx, Action::Submit).is_err());
                assert_eq!(app.docs.len(), count);
                assert!(app
                    .ui
                    .dialog
                    .as_ref()
                    .unwrap()
                    .extra
                    .owner_request
                    .as_ref()
                    .unwrap()
                    .secret
                    .is_empty());
            }
            set_password(&mut app, OWNER);
            app.action(&ctx, Action::Submit)?;
            assert_eq!(app.docs.len(), count + 1);
            assert!(app.ui.dialog.is_none());
            assert!(app.current().path.is_none() && app.current().dirty());
            assert_eq!(app.current().page, 1);
            assert!(app.modify);
            assert!(app
                .view
                .as_ref()
                .is_some_and(|v| !v.encrypted && !v.read_only));
            assert_ne!(app.current().name, app.docs[first].name);
            assert!(Arc::ptr_eq(app.docs[first].history.current(), &original));
            assert!(!app.docs[first].dirty());
            let out = app.current().history.current();
            assert!(!Pdf::load_mem(out)?.is_encrypted());
            assert!(!out.windows(OWNER.len()).any(|s| s == OWNER.as_bytes()));
            assert!(app.engine.allows_replacement(out)?);
            assert!(!app.engine.allows_replacement(&original)?);
            for p in 0..2 {
                assert!(
                    app.engine.render_page(out, p, 510)?
                        == app.engine.render_page(&plain, p, 510)?
                );
            }
            app.engine.forget_password(&original);
            if !password.is_empty() {
                assert!(app.engine.page_count(&original).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn owner_copy_refuses_digital_signatures_and_supports_legacy_permissions() -> Result<()> {
        let engine = Engine::load(&library()?)?;
        let blank = engine.blank()?;
        let original = engine.insert_text(
            &blank,
            0,
            [55., 640.],
            "Protezione di prova",
            TextStylePdf::default(),
        )?;
        let signed = legacy(&original, true)?;
        assert!(engine.authorized_edit_copy(&signed, OWNER).is_err());
        let protected = legacy(&original, false)?;
        assert!(engine.authorized_edit_copy(&protected, "").is_err());
        assert!(engine.authorized_edit_copy(&protected, READER).is_err());
        let plain = engine.authorized_edit_copy(&protected, OWNER)?;
        assert!(
            engine.render_page(&original, 0, 600)? == engine.render_page(&protected, 0, 600)?,
            "original vs encrypted"
        );
        assert!(
            engine.render_page(&plain, 0, 600)? == engine.render_page(&original, 0, 600)?,
            "plain vs original"
        );
        Ok(())
    }
}
