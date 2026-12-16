//! Destinazione stabile per le acquisizioni asincrone di Continuity Camera.
use super::*;
use continuity::{Delivery, Payload, Target};
use studio_pdf::image_layout::{placement_center, ImageInfo};

impl Studio {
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
        let incoming = continuity::drain();
        if !incoming.is_empty() && (self.edit.is_some() || self.ui.dialog.is_some()) {
            self.status = "Acquisizione ricevuta: termina la modifica aperta per inserirla.".into();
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
                        "Foto inserita da iPhone o iPad e adattata alla pagina mantenendo le proporzioni. I pixel originali sono conservati."
                    } else {
                        "Foto inserita da iPhone o iPad nelle dimensioni originali. Le maniglie mantengono le proporzioni; le misure sono nel pannello Modifica immagine."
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
                    self.change(ctx, next, "Scansione inserita dopo la pagina corrente.")?;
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
        self.open_doc(ctx, "Acquisizione da iPhone o iPad", bytes)?;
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
            "Acquisizione aperta in un nuovo PDF. Salva una copia per conservarla."
        } else {
            "La destinazione è cambiata o è stata chiusa. Acquisizione conservata in un nuovo PDF da salvare."
        }.into();
        if image_fitted {
            self.status.push_str(
                " Immagine adattata alla pagina mantenendo le proporzioni e i pixel originali.",
            );
        }
        Ok(())
    }
}
