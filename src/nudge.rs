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
            let page = self.current().page;
            let last = self.view.as_ref()?.pages - 1;
            return input.events.iter().find_map(|event| {
                let Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } = event
                else {
                    return None;
                };
                if modifiers.shift || modifiers.alt {
                    return None;
                }
                let command = modifiers.command || modifiers.mac_cmd || modifiers.ctrl;
                let target = match (key, command) {
                    (Key::ArrowRight, false) => return self.page_step(1),
                    (Key::ArrowLeft, false) => return self.page_step(-1),
                    (Key::Home, _) | (Key::ArrowUp, true) if self.ui.draw.is_empty() => 0,
                    (Key::End, _) | (Key::ArrowDown, true) if self.ui.draw.is_empty() => last,
                    _ => return None,
                };
                (target != page && (0..=last).contains(&target)).then_some(Action::Page(target))
            });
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

#[cfg(test)]
mod tests {
    use super::*;
    fn shortcut(studio: &Studio, ctx: &Context, key: Key, modifiers: Modifiers) -> Option<Action> {
        let mut action = None;
        let _ = ctx.run(
            RawInput {
                events: vec![Event::Key {
                    key,
                    modifiers,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                }],
                ..Default::default()
            },
            |ctx| {
                action = studio.shortcuts(ctx);
            },
        );
        action
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn prima_e_ultima_pagina_non_interferiscono_con_modifiche_e_pannelli() -> Result<()> {
        let mut studio = Studio::new(Engine::load(&library()?)?, true, None);
        let ctx = Context::default();
        studio.refresh(&ctx, 1, 0)?;
        let command = Modifiers::COMMAND;
        for (key, mods) in [(Key::End, Modifiers::NONE), (Key::ArrowDown, command)] {
            assert!(matches!(
                shortcut(&studio, &ctx, key, mods),
                Some(Action::Page(1))
            ));
        }
        studio.action(&ctx, Action::Page(1))?;
        for (key, mods) in [(Key::Home, Modifiers::NONE), (Key::ArrowUp, command)] {
            assert!(matches!(
                shortcut(&studio, &ctx, key, mods),
                Some(Action::Page(0))
            ));
        }
        studio.ui.search_open = true;
        assert!(shortcut(&studio, &ctx, Key::Home, Modifiers::NONE).is_none());
        studio.ui.search_open = false;
        studio.action(&ctx, Action::Page(0))?;
        studio.action(&ctx, Action::Tab(3))?;
        studio.action(&ctx, Action::Pick(6, false))?;
        assert!(shortcut(&studio, &ctx, Key::ArrowDown, command).is_none());
        assert!(matches!(
            shortcut(&studio, &ctx, Key::ArrowDown, Modifiers::NONE),
            Some(Action::Nudge([0., -1.]))
        ));
        studio.action(&ctx, Action::Pick(6, true))?;
        assert!(shortcut(&studio, &ctx, Key::End, Modifiers::NONE).is_none());
        studio.edit.as_mut().unwrap().new = "Bozza in corso".into();
        assert!(studio.action(&ctx, Action::Switch(usize::MAX)).is_err());
        assert_eq!(studio.edit.as_ref().unwrap().new, "Bozza in corso");
        Ok(())
    }
}
