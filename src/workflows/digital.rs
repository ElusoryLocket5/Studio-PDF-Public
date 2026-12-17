//! Collocazione del campo nella pagina visibile e lettura dei dati CMS.
use super::*;

pub(crate) struct Placement {
    source: Snapshot,
    page: i32,
    bounds: [f32; 4],
    image: TextureHandle,
}

impl Placement {
    pub(super) fn create(
        engine: &Engine,
        ctx: &Context,
        source: Snapshot,
        page: i32,
    ) -> Result<Self> {
        let bounds = crypto::signing_area(&source, page as usize)?;
        let bitmap = engine.render_page(&source, page, 600)?;
        let size = [bitmap.width() as usize, bitmap.height() as usize];
        let image = ctx.load_texture(
            crate::language::tr("Pagina firma digitale"),
            ColorImage::from_rgba_unmultiplied(size, bitmap.as_raw()),
            TextureOptions::LINEAR,
        );
        Ok(Self {
            source,
            page,
            bounds,
            image,
        })
    }

    pub(super) fn initial(&self) -> [f32; 4] {
        let [l, b, r, t] = self.bounds;
        let w = (r - l).min(210.);
        let h = (t - b).min(54.);
        let x = (r - w - 24.).max(l);
        let y = (b + 24.).min(t - h);
        [x, y, x + w, y + h]
    }

    pub(super) fn matches(&self, source: &Snapshot, page: i32) -> bool {
        Arc::ptr_eq(&self.source, source) && self.page == page
    }

    fn draw(&self, ui: &mut Ui, area: &mut [f32; 4]) {
        let [l, b, r, t] = self.bounds;
        let (w, h) = (r - l, t - b);
        let [x, y, right, top] = *area;
        let (mut width, mut height) = ((right - x).clamp(80., w), (top - y).clamp(30., h));
        let (mut left, mut bottom) = (x - l, y - b);
        ui.small(if crate::language::english() {
            format!(
                "Page {} · Click or drag in the preview to place the signature.",
                self.page + 1
            )
        } else {
            format!(
                "Pagina {} · Fai clic o trascina nell’anteprima per posizionare la firma.",
                self.page + 1
            )
        });
        ui.horizontal(|ui| {
            let scale = (220.0 / w).min(216.0 / h);
            let (page, response) =
                ui.allocate_exact_size(vec2(w * scale, h * scale), Sense::click_and_drag());
            ui.painter().image(
                self.image.id(),
                page,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
            ui.painter().rect_stroke(
                page,
                0,
                Stroke::new(1_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
                StrokeKind::Outside,
            );
            if response.clicked() || response.dragged() {
                if let Some(point) = response.interact_pointer_pos() {
                    left = (point.x - page.left()) / scale - width / 2.;
                    bottom = (page.bottom() - point.y) / scale - height / 2.;
                }
            }
            ui.vertical(|ui| {
                Grid::new("misure-firma")
                    .spacing(vec2(8., 7.))
                    .show(ui, |ui| {
                        for (label, value, min, max) in [
                            (crate::language::tr("Larghezza"), &mut width, 80., w),
                            (crate::language::tr("Altezza"), &mut height, 30., h),
                        ] {
                            ui.label(label);
                            ui.add(
                                DragValue::new(value)
                                    .speed(1.)
                                    .range(min..=max)
                                    .max_decimals(1)
                                    .suffix(" pt"),
                            );
                            ui.end_row();
                        }
                        left = left.clamp(0., w - width);
                        bottom = bottom.clamp(0., h - height);
                        for (label, value, max) in [
                            (crate::language::tr("Da sinistra"), &mut left, w - width),
                            (crate::language::tr("Dal basso"), &mut bottom, h - height),
                        ] {
                            ui.label(label);
                            ui.add(
                                DragValue::new(value)
                                    .speed(1.)
                                    .range(0.0..=max)
                                    .max_decimals(1)
                                    .suffix(" pt"),
                            );
                            ui.end_row();
                        }
                    });
            });
            let screen = Rect::from_min_size(
                pos2(
                    page.left() + left * scale,
                    page.bottom() - (bottom + height) * scale,
                ),
                vec2(width * scale, height * scale),
            );
            ui.painter()
                .rect_filled(screen, 2, Color32::from_rgba_unmultiplied(35, 128, 255, 60));
            ui.painter()
                .rect_stroke(screen, 2, Stroke::new(1.5_f32, BLUE), StrokeKind::Inside);
            if screen.width() > 52. && screen.height() > 14. {
                ui.painter().text(
                    screen.center(),
                    Align2::CENTER_CENTER,
                    crate::language::tr("Firma"),
                    FontId::proportional(11.),
                    Color32::from_rgb(12, 65, 136),
                );
            }
        });
        *area = [
            l + left,
            b + bottom,
            (l + left + width).min(r),
            (b + bottom + height).min(t),
        ];
    }
}

pub(super) fn draw(ui: &mut Ui, d: &mut Dialog, action: &mut Option<Action>) {
    section_title(ui, crate::language::tr("Firme del documento"));
    if ui
        .button(crate::language::tr("Verifica firme esistenti"))
        .clicked()
    {
        *action = Some(Action::Cmd("verify_signatures"));
    }
    if d.extra.flags[7] {
        ui.small(crate::language::tr("Il PDF è firmato o protetto. Puoi controllare le firme presenti. Per firmare usa un originale non firmato, senza protezione."));
        return;
    }
    ui.separator();
    section_title(ui, crate::language::tr("Identità digitale"));
    if ui
        .button(crate::language::tr("Seleziona identità digitale…"))
        .clicked()
    {
        *action = Some(Action::Cmd("identity"));
    }
    if let Some(path) = &d.extra.file {
        ui.label(path.file_name().unwrap_or_default().to_string_lossy());
    }
    field(
        ui,
        crate::language::tr("Password PKCS#12"),
        &mut d.extra.secret,
        true,
    );
    if ui
        .add_enabled(
            d.extra.file.is_some(),
            Button::new(crate::language::tr("Controlla certificato")),
        )
        .clicked()
    {
        *action = Some(Action::Cmd("identity_info"));
    }
    if let Some(report) = &d.extra.certificate {
        ui.add(Label::new(&report.description).wrap().selectable(true));
        ui.small(crate::language::tr(crypto::CERTIFICATE_LIMITS));
        if ui
            .button(crate::language::tr("Copia rapporto del certificato"))
            .on_hover_text(crate::language::tr(
                "Copia i dati pubblici del certificato negli appunti",
            ))
            .clicked()
        {
            ui.ctx().copy_text(format!(
                "{}\n{}",
                report.description,
                crate::language::tr(crypto::CERTIFICATE_LIMITS)
            ));
        }
    }
    ui.separator();
    section_title(ui, crate::language::tr("Dati della firma"));
    field(
        ui,
        crate::language::tr("Nome firmatario"),
        &mut d.text,
        false,
    );
    field(ui, crate::language::tr("Motivo"), &mut d.text2, false);
    field(
        ui,
        crate::language::tr("Luogo"),
        &mut d.extra.location,
        false,
    );
    if let Some(placement) = &d.extra.placement {
        crate::preferences::check(
            ui,
            &mut d.extra.flags[0],
            crate::language::tr("Mostra il riquadro di firma sulla pagina"),
        );
        if d.extra.flags[0] {
            placement.draw(ui, &mut d.rect);
        } else {
            ui.small(crate::language::tr(
                "La firma sarà inserita come campo invisibile.",
            ));
        }
    } else {
        ui.small(&d.extra.unavailable);
    }
    crate::preferences::check(
        ui,
        &mut d.extra.flags[1],
        crate::language::tr("Salva una copia firmata e lascia aperto l’originale"),
    );
    ui.small(crate::language::tr("Prima della firma controlliamo le date del certificato e la catena locale. Un certificato scaduto o non ancora valido blocca la firma. Puoi usare un’identità autofirmata."));
    if d.extra.certificate.is_none() {
        ui.small(crate::language::tr(crypto::CERTIFICATE_LIMITS));
    }
}

pub(super) fn verification(ui: &mut Ui, d: &Dialog) {
    section_title(ui, crate::language::tr("Risultati della verifica"));
    if d.extra.reports.is_empty() {
        ui.label(crate::language::tr("Nessuna firma digitale presente."));
    }
    for (i, report) in d.extra.reports.iter().enumerate() {
        if i > 0 {
            ui.separator();
        }
        ui.strong(if crate::language::english() {
            format!("Signature {} · {}", i + 1, report.status())
        } else {
            format!("Firma {} · {}", i + 1, report.status())
        });
        ui.label(&report.detail);
        if report.integrity_valid {
            ui.small(if crate::language::english() {
                format!("Signed revision of {} bytes", report.signed_bytes)
            } else {
                format!("Revisione firmata di {} byte", report.signed_bytes)
            });
            if !report.signer.is_empty() {
                ui.strong(crate::language::tr("Certificato del firmatario"));
                ui.add(Label::new(&report.signer).wrap().selectable(true));
            }
        }
        ui.small(crate::language::tr(crypto::CERTIFICATE_LIMITS));
        if ui
            .button(crate::language::tr("Copia rapporto di verifica"))
            .on_hover_text(crate::language::tr(
                "Copia gli esiti e i dati pubblici del certificato negli appunti",
            ))
            .clicked()
        {
            ui.ctx().copy_text(if crate::language::english() {
                format!("Signature {}\n{}", i + 1, report.summary())
            } else {
                format!("Firma {}\n{}", i + 1, report.summary())
            });
        }
        let fields = [
            (crate::language::tr("Nome dichiarato"), &report.name),
            (crate::language::tr("Motivo"), &report.reason),
            (crate::language::tr("Luogo"), &report.location),
        ];
        for (label, text) in fields {
            if !text.is_empty() {
                ui.label(format!("{label} · {text}"));
            }
        }
    }
}
