//! Frecce sulla pagina in punti PDF, indipendenti dallo zoom e dallo schermo.
use super::*;

impl Studio {
    // Chiamato solo senza editor, finestre modali o campi con il focus.
    pub(super) fn arrow_action(&self, input: &InputState) -> Option<Action> {
        if self.ui.home
            || self.ui.empty
            || self.ui.menu
            || self.ui.zoom_menu
            || self.ui.search_open
            || self.ui.focus_search
            || self.drag_start.is_some()
            || input.pointer.any_down()
        {
            return None;
        }
        if !self.modify
            || (self.selected.is_none()
                && self.ui.graphic.is_none()
                && self.ui.mix.is_empty()
                && self.ui.signature_widget.is_none())
        {
            return if input.key_pressed(Key::ArrowRight) {
                Some(Action::Page(self.current().page + 1))
            } else if input.key_pressed(Key::ArrowLeft) {
                Some(Action::Page(self.current().page - 1))
            } else {
                None
            };
        }
        if self.view.as_ref().is_none_or(|v| v.read_only)
            || !self.ui.draw.is_empty()
            || self.ui.angle != 0
        {
            return None;
        }
        // Durante un rendering lungo possono arrivare più pressioni insieme.
        // Ogni evento ha i propri modificatori anche se ⇧ è già stato rilasciato.
        let mut delta = [0., 0.];
        for event in &input.events {
            let Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = event
            else {
                continue;
            };
            if modifiers.alt || modifiers.ctrl || modifiers.command || modifiers.mac_cmd {
                continue;
            }
            let step = if modifiers.shift { 10. } else { 1. };
            match key {
                Key::ArrowUp => delta[1] += step,
                Key::ArrowDown => delta[1] -= step,
                Key::ArrowLeft => delta[0] -= step,
                Key::ArrowRight => delta[0] += step,
                _ => {}
            }
        }
        (delta != [0., 0.]).then_some(Action::Nudge(Canvas::delta(
            if self.ui.upright {
                0
            } else {
                self.view.as_ref()?.rotation
            },
            delta,
        )))
    }

    pub(super) fn nudge(&mut self, ctx: &Context, delta: [f32; 2]) -> Result<()> {
        if let Some(i) = self.ui.signature_widget {
            let field = self
                .view
                .as_ref()
                .and_then(|v| v.fields.get(i))
                .ok_or("Campo firma assente.")?;
            let [l, b, r, t] = field.rect;
            let [dx, dy] = delta;
            return self.action(
                ctx,
                Action::SignaturePlace(i, [l + dx, b + dy, r + dx, t + dy]),
            );
        }
        let elements = self.elements();
        let [element] = elements.as_slice() else {
            // Come per il trascinamento, non spostare oggetti sfiorati da
            // una selezione rettangolare usata solo per copiare.
            if !self.ui.explicit_multi && self.ui.mix.is_empty() && !self.group_selected() {
                return Err("Racchiudi interamente gli elementi da spostare.".into());
            }
            return self.move_together(ctx, elements, delta);
        };
        let view = self.view.as_ref().ok_or("Pagina assente.")?;
        let [dx, dy] = delta;
        let shifted = |[l, b, r, t]: [f32; 4]| [l + dx, b + dy, r + dx, t + dy];
        match element {
            Element::Graphic { .. } => {
                let i = view.graphic_index(element).ok_or("Grafica assente.")?;
                self.action(
                    ctx,
                    Action::GraphicMove(i, shifted(view.graphics[i].bounds)),
                )
            }
            Element::Item(i) => {
                let item = view.items.get(*i).ok_or("Oggetto assente.")?;
                let restore = matches!(item.kind, Kind::Text(_) | Kind::Path);
                if !restore && !matches!(item.kind, Kind::Image) {
                    return Err(
                        "Seleziona un testo, un’immagine o una grafica modificabile.".into(),
                    );
                }
                let to = shifted(item.bounds);
                if to[0] < view.origin.x - 0.01
                    || to[1] < view.origin.y - 0.01
                    || to[2] > view.logical_max().x + 0.01
                    || to[3] > view.logical_max().y + 0.01
                {
                    return Err("Mantieni la selezione all’interno della pagina.".into());
                }
                self.action(ctx, Action::Transform(item.bounds, to))?;
                // Transform conserva la selezione delle foto. Per testo e tracciati
                // serve un riferimento alla nuova revisione dello stesso indice.
                if restore {
                    let doc = self.current();
                    self.selected = Some(self.engine.select_item(
                        doc.history.current(),
                        doc.page,
                        *i,
                    )?);
                }
                Ok(())
            }
        }
    }
}
