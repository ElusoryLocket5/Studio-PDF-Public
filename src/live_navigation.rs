//! Tab si limita al testo singolo della pagina. I moduli e i paragrafi hanno
//! già una loro gestione della tastiera.
use super::*;

pub(crate) fn tab_key(ctx: &Context) -> Option<Action> {
    ctx.input_mut(|input| {
        if input.consume_key(Modifiers::SHIFT, Key::Tab) {
            Some(Action::Cmd("text-prev"))
        } else if input.consume_key(Modifiers::NONE, Key::Tab) {
            Some(Action::Cmd("text-next"))
        } else {
            None
        }
    })
}

impl Edit {
    pub(crate) fn tab_allowed(&self) -> bool {
        matches!(self.at, EditAt::Existing(_)) && !self.is_paragraph()
    }
}

struct Target {
    index: usize,
    bounds: [f32; 4],
    text: String,
}

impl Target {
    fn center(&self) -> f32 {
        (self.bounds[1] + self.bounds[3]) / 2.
    }

    fn height(&self) -> f32 {
        self.bounds[3] - self.bounds[1]
    }

    // Con un cambio di font gli indici possono cambiare. Non basta il nome,
    // due campi della stessa pagina possono contenere il medesimo testo.
    fn locate(&self, view: &View) -> Option<usize> {
        let matches = |item: &Item| {
            matches!(&item.kind, Kind::Text(t) if *t == self.text)
                && item
                    .bounds
                    .iter()
                    .zip(self.bounds)
                    .all(|(a, b)| (a - b).abs() < 0.05)
        };
        let mut indices = view
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| matches(item));
        let (index, _) = indices.next()?;
        (indices.next().is_none() && independent(view, index)).then_some(index)
    }
}

fn independent(view: &View, index: usize) -> bool {
    view.group_of(&Element::Item(index)).is_none()
        && !view.graphics.iter().any(|g| g.indices.contains(&index))
}

fn reading_order(view: &View, current: usize) -> Vec<Target> {
    let mut rows: Vec<_> = view
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let Kind::Text(text) = &item.kind else {
                return None;
            };
            let [l, b, r, t] = item.bounds;
            if index != current
                && (view
                    .fragment(index)
                    .is_some_and(|line| line.indices[0] != index)
                    || text.trim().is_empty()
                    || text.contains(['\r', '\n'])
                    || !item.bounds.iter().all(|n| n.is_finite())
                    || r <= l
                    || t <= b
                    || r <= view.origin.x
                    || t <= view.origin.y
                    || l >= view.logical_max().x
                    || b >= view.logical_max().y
                    || !independent(view, index))
            {
                return None;
            }
            Some(Target {
                index,
                bounds: item.bounds,
                text: text.clone(),
            })
        })
        .collect();
    rows.sort_by(|a, b| b.center().total_cmp(&a.center()));
    // Separare le righe prima dell'ordinamento orizzontale evita comparatori
    // non transitivi quando due oggetti hanno altezze diverse.
    let mut start = 0;
    while start < rows.len() {
        let anchor = &rows[start];
        let mut end = start + 1;
        while end < rows.len()
            && anchor.center() - rows[end].center() <= 0.4 * anchor.height().min(rows[end].height())
        {
            end += 1;
        }
        rows[start..end].sort_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]));
        start = end;
    }
    rows
}

impl Studio {
    pub(crate) fn step_text(&mut self, ctx: &Context, reverse: bool) -> Result<()> {
        let Some(edit) = self.edit.as_ref().filter(|e| e.tab_allowed()) else {
            return Ok(());
        };
        let EditAt::Existing(current) = edit.at else {
            return Ok(());
        };
        let Some(view) = self.view.as_ref().filter(|v| !v.read_only && self.modify) else {
            return Ok(());
        };
        let mut rows = reading_order(view, current);
        if reverse {
            rows.reverse();
        }
        let pos = rows
            .iter()
            .position(|row| row.index == current)
            .ok_or("Riga non disponibile.")?;
        rows.rotate_left(pos);
        // Il normale comando conserva la bozza se i controlli falliscono.
        self.apply_action(ctx, Action::Replace)?;
        for target in rows.iter().skip(1) {
            if let Some(index) = self.view.as_ref().and_then(|v| target.locate(v)) {
                if self.action(ctx, Action::Pick(index, true)).is_ok() && self.edit.is_some() {
                    return Ok(());
                }
            }
        }
        self.selected = None;
        self.status =
            crate::language::tr("Nessun altro testo modificabile su questa pagina.").into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Result<(Studio, Context)> {
        let engine = Engine::load(&library()?)?;
        let mut input = engine.blank()?;
        for (text, xy) in [
            ("Ripetuto", [40., 420.]),
            ("Ripetuto", [240., 640.]),
            ("Prima", [40., 720.]),
        ] {
            input = engine
                .insert_text(&input, 0, xy, text, TextStylePdf::default())
                .map_err(|e| format!("{xy:?} {e}"))?;
        }
        let ctx = Context::default();
        let mut studio = Studio::new(engine, true, None);
        studio.open_doc(&ctx, "Sintetico", input)?;
        studio.action(&ctx, Action::Tab(3))?;
        studio.action(&ctx, Action::Pick(2, true))?;
        Ok((studio, ctx))
    }

    fn frame(studio: &mut Studio, ctx: &Context, events: Vec<Event>) {
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440., 930.))),
                events,
                ..Default::default()
            },
            |ctx| studio.draw(ctx),
        );
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn eliminazione_rimappa_la_destinazione_e_annulla_una_volta() -> Result<()> {
        let (mut studio, ctx) = setup()?;
        let initial = studio.current().history.current().clone();
        studio.action(&ctx, Action::Pick(0, true))?;
        studio.edit.as_mut().unwrap().new.clear();
        studio.action(&ctx, Action::Cmd("text-next"))?;
        let edit = studio.edit.as_ref().unwrap();
        assert_eq!(edit.new, "Prima");
        assert!(matches!(edit.at, EditAt::Existing(1)));
        assert_eq!(studio.view.as_ref().unwrap().items.len(), 2);
        studio.action(&ctx, Action::Clear)?;
        studio.action(&ctx, Action::Undo)?;
        assert_eq!(studio.current().history.current(), &initial);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn stessa_riga_da_sinistra_a_destra_e_gruppi_esclusi() -> Result<()> {
        let (mut studio, _) = setup()?;
        let view = studio.view.as_mut().unwrap();
        view.items[2].bounds = [40., 639., 120., 649.];
        view.items[1].bounds = [240., 640., 320., 650.];
        let indices = |v: &View| {
            reading_order(v, 2)
                .iter()
                .map(|t| t.index)
                .collect::<Vec<_>>()
        };
        assert_eq!(indices(view), vec![2, 1, 0]);
        view.groups.push(vec![Element::Item(0), Element::Item(1)]);
        assert_eq!(indices(view), vec![2]);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn tab_conferma_una_riga_e_segue_l_ordine_visivo() -> Result<()> {
        let (mut studio, ctx) = setup()?;
        frame(&mut studio, &ctx, vec![]);
        frame(&mut studio, &ctx, vec![]);
        frame(&mut studio, &ctx, vec![Event::Text("Corretta".into())]);
        for (mods, want) in [
            (Modifiers::NONE, 1),
            (Modifiers::NONE, 0),
            (Modifiers::NONE, 2),
            (Modifiers::SHIFT, 0),
        ] {
            for pressed in [true, false] {
                frame(
                    &mut studio,
                    &ctx,
                    vec![Event::Key {
                        key: Key::Tab,
                        physical_key: Some(Key::Tab),
                        pressed,
                        repeat: false,
                        modifiers: mods,
                    }],
                );
            }
            let edit = studio.edit.as_ref().expect("conserva il cursore");
            assert!(
                matches!(edit.at,EditAt::Existing(i) if i==want),
                "{}",
                studio.status
            );
            assert!(!edit.new.contains('\t'));
        }
        let contents = studio
            .engine
            .readable_text(studio.current().history.current(), 0)?;
        assert!(contents.contains("Corretta"), "{contents}");
        assert_eq!(contents.matches("Ripetuto").count(), 2);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn riga_non_valida_non_sposta_il_cursore_ne_perde_la_bozza() -> Result<()> {
        let (mut studio, ctx) = setup()?;
        let before = studio.current().history.current().clone();
        studio.edit.as_mut().unwrap().new = "Bozza\0".into();
        assert!(studio.action(&ctx, Action::Cmd("text-next")).is_err());
        let edit = studio.edit.as_ref().unwrap();
        assert_eq!(edit.new, "Bozza\0");
        assert!(matches!(edit.at, EditAt::Existing(2)));
        assert_eq!(studio.current().history.current(), &before);
        Ok(())
    }
}
