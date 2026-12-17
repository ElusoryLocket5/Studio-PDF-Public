//! Destinazione stabile per le acquisizioni asincrone di Continuity Camera.
use super::*;
use continuity::{Delivery, Payload, Target};
use studio_pdf::image_layout::{placement_center, ImageInfo};

fn signature_image(engine: &Engine, payload: Payload) -> Result<DynamicImage> {
    match payload {
        Payload::Image(image) => Ok(image),
        Payload::Pdf(bytes) => {
            if engine.page_count(&bytes)? != 1 {
                return Err("Per acquisire una firma scansiona una sola pagina.".into());
            }
            // I disegni e le scansioni possono arrivare come PDF. Renderizza
            // una sola pagina in memoria, senza trasferire allegati o azioni.
            Ok(DynamicImage::ImageRgba8(
                engine.render_page(&bytes, 0, 1800)?,
            ))
        }
    }
}

impl Studio {
    fn signature_destination(&self) -> Option<(u64, Target)> {
        let d = self.ui.dialog.as_ref()?;
        if !matches!(d.cmd, "quick-signature" | "my_signature") {
            return None;
        }
        let doc = self.docs.get(self.active)?;
        Some((
            d.extra.signature.session,
            Target {
                document: doc.id,
                page: doc.page,
                revision: doc.revision,
            },
        ))
    }

    pub(super) fn acquire_signature(&mut self, ctx: &Context) -> Result<()> {
        let (session, target) = self
            .signature_destination()
            .ok_or("Apri prima il pannello Firma.")?;
        let menu = continuity::signature_popup(ctx, session, target);
        if let Some(d) = self.ui.dialog.as_mut() {
            d.extra.signature.notice = match menu {
                Ok(()) => crate::language::tr("Dispositivo assente? Verifica Wi-Fi, Bluetooth e lo stesso account Apple su entrambi i dispositivi.").into(),
                Err(e) => e.to_string(),
            };
        }
        Ok(())
    }

    fn receive_signature(&mut self, ctx: &Context, delivery: Delivery) {
        let Some((_, target)) = self.signature_destination() else {
            return;
        };
        if delivery.target != target {
            return;
        }
        if let Some(d) = self.ui.dialog.as_mut() {
            let result = delivery
                .result
                .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
                .and_then(|payload| signature_image(&self.engine, payload))
                .and_then(|image| crate::signature_ui::received(d, ctx, image));
            self.ui.diagnostics.discard();
            if let Err(e) = result {
                d.extra.signature.notice = e.to_string();
                // Annullamento e dispositivo assente restano fuori dalle proposte.
                if studio_pdf::Incident::from_error(e.as_ref())
                    == Some(studio_pdf::Incident::SignatureCapture)
                {
                    self.ui.diagnostics.offer(e.as_ref(), ctx.input(|i| i.time));
                }
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn sync_acquisition(&self, ctx: &Context) -> Result<()> {
        let new_document = self.ui.home || self.ui.empty;
        let writable = self.modify && self.view.as_ref().is_some_and(|v| !v.read_only);
        let document_focus =
            !ctx.wants_keyboard_input() || ctx.memory(|m| m.focused() == Some(live::editor_id()));
        let enabled = self.ui.dialog.is_none()
            && self.ui.photo_editor.is_none()
            && (new_document || writable)
            && document_focus;
        let target = enabled.then(|| {
            if new_document {
                Target {
                    document: 0,
                    page: 0,
                    revision: 0,
                }
            } else {
                Target {
                    document: self.current().id,
                    page: self.current().page,
                    revision: self.current().revision,
                }
            }
        });
        continuity::sync(ctx, enabled, target)
    }

    pub(super) fn receive_acquisitions(&mut self, ctx: &Context, allow_apply: bool) {
        // La firma resta nel pannello anche durante la finestra modale. Non
        // passa mai dalla coda foto che può aprire nuovi documenti PDF.
        if let Some(delivery) = continuity::take_signature(self.signature_destination()) {
            self.receive_signature(ctx, delivery);
        }
        let incoming = continuity::drain();
        if !incoming.is_empty() && (self.edit.is_some() || self.ui.dialog.is_some()) {
            self.status = crate::language::tr(
                "Acquisizione ricevuta: termina la modifica aperta per inserirla.",
            )
            .into();
            self.ui.tip = Some(ctx.input(|i| i.time) + 6.);
        }
        self.ui.acquisitions.extend(incoming);
        if !allow_apply || self.edit.is_some() || self.ui.dialog.is_some() {
            return;
        }
        let Some(delivery) = self.ui.acquisitions.pop_front() else {
            return;
        };
        if let Err(error) = self.apply_acquisition(ctx, delivery) {
            self.error = true;
            self.status = error.to_string();
        }
        self.ui.tip = Some(ctx.input(|i| i.time) + 7.);
        ctx.request_repaint();
    }

    pub(super) fn apply_acquisition(&mut self, ctx: &Context, delivery: Delivery) -> Result<()> {
        let payload = delivery
            .result
            .map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
        let target = delivery.target;
        let destination = self
            .docs
            .iter()
            .position(|doc| doc.id == target.document && doc.revision == target.revision)
            .filter(|&index| {
                target.page >= 0
                    && self
                        .engine
                        .preview(self.docs[index].history.current(), target.page)
                        .is_ok_and(|p| !p.read_only)
            });
        if let Some(index) = destination {
            self.refresh(ctx, index, target.page)?;
            self.ui.home = false;
            self.modify = true;
            match payload {
                Payload::Image(image) => {
                    let points = self.view.as_ref().ok_or("Pagina non disponibile.")?.points;
                    let info = ImageInfo::from_image(&image);
                    let bounds = placement_center(info, [points.x, points.y])
                        .ok_or("Dimensioni immagine non valide.")?;
                    let fitted = bounds[2] - bounds[0] + 0.01 < info.natural_points()[0];
                    let next = self.engine.add_image(
                        self.current().history.current(),
                        target.page,
                        bounds,
                        &image,
                    )?;
                    self.change(ctx, next, if fitted {
                        crate::language::tr("Foto inserita da iPhone o iPad e adattata alla pagina mantenendo le proporzioni. I pixel originali sono conservati.")
                    } else {
                        crate::language::tr("Foto inserita da iPhone o iPad nelle dimensioni originali. Le maniglie mantengono le proporzioni; le misure sono nel pannello Modifica immagine.")
                    })?;
                    let index = self
                        .engine
                        .object_count(self.current().history.current(), target.page)?
                        .checked_sub(1)
                        .ok_or("Immagine non inserita.")?;
                    self.selected = Some(self.engine.select_item(
                        self.current().history.current(),
                        target.page,
                        index,
                    )?);
                    self.ui.image_edit = Some(image_edit::ImageEdit::new(
                        index,
                        bounds,
                        info.pixels,
                        info.dpi,
                    ));
                    self.ui.tab = 3;
                }
                Payload::Pdf(bytes) => {
                    let pages = self.engine.page_count(&bytes)?;
                    if !(1..=500).contains(&pages) {
                        return Err("L’acquisizione deve contenere da 1 a 500 pagine.".into());
                    }
                    let next = self.engine.import_pages(
                        self.current().history.current(),
                        &bytes,
                        target.page + 1,
                        false,
                    )?;
                    self.change(
                        ctx,
                        next,
                        crate::language::tr("Scansione inserita dopo la pagina corrente."),
                    )?;
                    self.refresh(ctx, self.active, target.page + 1)?;
                }
            }
            self.error = false;
            return Ok(());
        }
        let mut inserted_image = None;
        let mut image_fitted = false;
        let bytes = match payload {
            Payload::Pdf(bytes) => {
                if !(1..=500).contains(&self.engine.page_count(&bytes)?) {
                    return Err("L’acquisizione deve contenere da 1 a 500 pagine.".into());
                }
                bytes.into()
            }
            Payload::Image(image) => {
                let blank = self.engine.blank()?;
                let (pw, ph) = (210. / 25.4 * 72., 297. / 25.4 * 72.);
                let info = ImageInfo::from_image(&image);
                let bounds =
                    placement_center(info, [pw, ph]).ok_or("Dimensioni immagine non valide.")?;
                image_fitted = bounds[2] - bounds[0] + 0.01 < info.natural_points()[0];
                inserted_image = Some((bounds, info));
                self.engine.add_image(&blank, 0, bounds, &image)?
            }
        };
        self.open_doc(
            ctx,
            crate::language::tr("Acquisizione da iPhone o iPad"),
            bytes,
        )?;
        self.docs[self.active].needs_save = true;
        if let Some((bounds, info)) = inserted_image {
            let index = self
                .engine
                .object_count(self.current().history.current(), 0)?
                .checked_sub(1)
                .ok_or("Immagine non inserita.")?;
            self.selected = Some(self.engine.select_item(
                self.current().history.current(),
                0,
                index,
            )?);
            self.ui.image_edit = Some(image_edit::ImageEdit::new(
                index,
                bounds,
                info.pixels,
                info.dpi,
            ));
            self.ui.tab = 3;
            self.modify = true;
        }
        self.error = false;
        self.status = if target.document == 0 {
            crate::language::tr("Acquisizione aperta in un nuovo PDF. Salva una copia per conservarla.")
        } else {
            crate::language::tr("La destinazione è cambiata o è stata chiusa. Acquisizione conservata in un nuovo PDF da salvare.")
        }.into();
        if image_fitted {
            self.status.push_str(crate::language::tr(
                " Immagine adattata alla pagina mantenendo le proporzioni e i pixel originali.",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::image::{Rgba, RgbaImage};

    fn sample() -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_fn(160, 80, |x, y| {
            if (20..140).contains(&x) && (x / 4 + 8..x / 4 + 16).contains(&y) {
                Rgba([0, 0, 0, 255])
            } else {
                Rgba([255; 4])
            }
        }))
    }

    #[test]
    fn disegno_continuity_solo_nella_finestra_firma() -> Result<()> {
        let ctx = Context::default();
        let mut s = Studio::new(Engine::load(&library()?)?, true, None);
        let original = s.current().history.current().clone();
        for cmd in ["quick-signature", "my_signature"] {
            s.ui.dialog = Some(Dialog::new(cmd, "Firma", ""));
            let (session, target) = s.signature_destination().unwrap();
            let deliver = |s: &mut Studio, target| {
                s.receive_signature(
                    &ctx,
                    Delivery {
                        target,
                        result: Ok(Payload::Image(sample())),
                    },
                );
            };
            for other in [
                Target {
                    page: target.page + 1,
                    ..target
                },
                Target {
                    document: target.document + 1,
                    ..target
                },
                Target {
                    revision: target.revision + 1,
                    ..target
                },
            ] {
                deliver(&mut s, other);
                assert!(s.ui.dialog.as_ref().unwrap().extra.preview.is_none());
            }
            deliver(&mut s, target);
            let d = s.ui.dialog.as_ref().unwrap();
            assert!(d.extra.preview.is_some());
            assert_eq!(d.extra.store.profile.mode, 2);
            let processed = ::image::load_from_memory(&d.extra.store.profile.image)?.to_rgba8();
            assert!(processed.pixels().any(|p| p[3] == 0));
            assert!(processed.pixels().any(|p| p[3] > 200));
            assert_ne!(s.signature_destination().unwrap().0, session);
            s.ui.dialog = None;
            deliver(&mut s, target);
            assert!(s.signature_destination().is_none());
            assert!(s.ui.signature.is_none());
            assert!(s.ui.acquisitions.is_empty());
            assert_eq!(s.docs.len(), 2);
            assert!(Arc::ptr_eq(&original, s.current().history.current()));
        }
        Ok(())
    }

    #[test]
    fn firma_da_scansione_singola_e_rifiuto_di_piu_pagine() -> Result<()> {
        let engine = Engine::load(&library()?)?;
        let blank = engine.blank()?;
        let scan = engine.add_image(&blank, 0, [100., 100., 260., 180.], &sample())?;
        let image = signature_image(&engine, Payload::Pdf(scan.to_vec()))?;
        assert!(image.to_rgba8().pixels().any(|p| p[0] < 20));
        let multi = engine.import_pages(&scan, &blank, 1, false)?;
        assert!(signature_image(&engine, Payload::Pdf(multi.to_vec())).is_err());
        assert!(signature_image(&engine, Payload::Pdf(b"%PDF-".to_vec())).is_err());
        Ok(())
    }
}
