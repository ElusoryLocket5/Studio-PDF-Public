//! Il pizzico nativo e Cmd/Ctrl+rotellina arrivano da winit come zoom egui.
//! La pagina riutilizza la texture; lo zoom non rigenera il PDF.
use super::*;

impl Studio {
    pub(super) fn document_zoom(&self) -> f32 {
        self.ui
            .sheet_rect
            .zip(self.view.as_ref())
            .map_or(self.zoom.max(0.125), |(rect, view)| {
                let width = if view.turn(self.ui.upright, self.ui.angle).is_multiple_of(2) {
                    view.points.x
                } else {
                    view.points.y
                };
                rect.width() / (width * view.user_unit) * 0.75
            })
    }

    pub(super) fn set_document_zoom(&mut self, zoom: f32, pointer: Option<Pos2>) {
        if !zoom.is_finite() {
            return;
        }
        self.ui.zoom_anchor =
            self.ui
                .sheet_rect
                .zip(self.ui.canvas_viewport)
                .map(|(rect, viewport)| {
                    let point = pointer.unwrap_or(viewport.center());
                    ((point - rect.min) / rect.size(), point)
                });
        self.ui.width_fit = false;
        self.zoom = if zoom == 0. {
            0.
        } else {
            zoom.clamp(0.125, 5.)
        };
    }

    pub(super) fn gesture_zoom(&mut self, ctx: &Context) {
        if self.ui.home || self.ui.empty || self.ui.dialog.is_some() || Popup::is_any_open(ctx) {
            return;
        }
        let Some((ratio, pointer)) = ctx.input(|i| {
            let pointer = i.pointer.hover_pos()?;
            let ratio = i.zoom_delta();
            (ratio.is_finite() && ratio > 0. && (ratio - 1.).abs() > 0.00001)
                .then_some((ratio, pointer))
        }) else {
            return;
        };
        if self.ui.canvas_viewport.is_some_and(|r| r.contains(pointer)) {
            let zoom = self.document_zoom() * ratio;
            self.set_document_zoom(zoom, Some(pointer));
            // Una rotellina con Cmd/Ctrl ingrandisce senza scorrere contemporaneamente.
            ctx.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
            ctx.request_repaint();
        }
    }
}
