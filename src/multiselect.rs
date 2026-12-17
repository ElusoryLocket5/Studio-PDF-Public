//! La selezione temporanea vive nella finestra. Solo Raggruppa scrive
//! l'associazione nel PDF. Le parti di una grafica non sono oggetti separati.
use super::*;

impl View {
    pub(super) fn graphic_index(&self, element: &Element) -> Option<usize> {
        let Element::Graphic { indices, children } = element else {
            return None;
        };
        self.graphics
            .iter()
            .position(|g| g.indices == *indices && g.children == *children)
    }
    pub(super) fn element_rect(&self, element: &Element, canvas: &Canvas) -> Option<Rect> {
        match element {
            Element::Item(i) => self.items.get(*i).map(|o| canvas.screen(o.bounds)),
            _ => self
                .graphic_index(element)
                .map(|i| canvas.screen(self.graphics[i].bounds)),
        }
    }
    pub(super) fn group_of(&self, element: &Element) -> Option<&Vec<Element>> {
        self.groups.iter().find(|group| {
            group.contains(element)
                || matches!(element,
                Element::Graphic { indices, children }
                    if indices.len() == 1 && children.is_empty()
                        && group.contains(&Element::Item(indices[0])))
        })
    }
    pub(super) fn expand_elements(&self, elements: Vec<Element>) -> Vec<Element> {
        let mut out = elements;
        for group in &self.groups {
            if group.iter().any(|e| out.contains(e)) {
                out.extend(group.iter().cloned());
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
    // Per le selezioni intenzionali racchiudere tutto l'oggetto. Un
    // ritaglio di foto o il Form che copre l'intero foglio non va catturato.
    pub(super) fn enclosed(&self, area: Rect, canvas: &Canvas) -> Vec<Element> {
        let mut result = Vec::new();
        let mut part = vec![false; self.items.len()];
        for g in &self.graphics {
            for &i in &g.indices {
                part[i] = true;
            }
            if area.contains_rect(canvas.screen(g.bounds)) {
                result.push(g.element());
            }
        }
        for (i, item) in self.items.iter().enumerate() {
            if part[i]
                || matches!(item.kind, Kind::Other)
                || matches!(&item.kind,Kind::Text(s) if s.trim().is_empty())
            {
                continue;
            }
            let bounds = canvas.screen(item.bounds);
            if bounds.is_positive() && area.contains_rect(bounds) {
                result.push(Element::Item(i));
            }
        }
        // Una forma autonoma resta un normale oggetto PDF quando viene
        // copiata insieme a testo o foto. Non scomporre maschere, loghi o
        // gruppi persistenti. Le selezioni di sole forme conservano invece
        // il loro riquadro visivo, senza includere i punti di controllo.
        if result.len() > 1
            && result.iter().any(|e| matches!(e, Element::Item(_)))
            && result.iter().all(|e| {
                self.group_of(e).is_none()
                    && match e {
                        Element::Item(_) => true,
                        Element::Graphic { indices, children } => {
                            indices.len() == 1
                                && children.is_empty()
                                && self
                                    .graphic_index(e)
                                    .is_some_and(|i| self.graphics[i].kind == GraphicKind::Shape)
                        }
                    }
            })
        {
            for e in &mut result {
                if let Element::Graphic { indices, .. } = e {
                    *e = Element::Item(indices[0]);
                }
            }
        }
        self.expand_elements(result)
    }
}

impl Studio {
    pub(super) fn elements(&self) -> Vec<Element> {
        if !self.ui.mix.is_empty() {
            return self.ui.mix.clone();
        }
        if let Some(s) = &self.selected {
            return s.indices().iter().map(|&i| Element::Item(i)).collect();
        }
        if let Some(panel) = &self.ui.graphic {
            if let Some(g) = self.view.as_ref().and_then(|v| v.graphics.get(panel.index)) {
                return vec![g.element()];
            }
        }
        vec![]
    }
    pub(super) fn group_selected(&self) -> bool {
        if self.ui.mix.is_empty() {
            self.selected.as_ref().is_some_and(Selection::is_group)
        } else {
            self.view
                .as_ref()
                .is_some_and(|v| v.groups.contains(&self.ui.mix))
        }
    }
    pub(super) fn toggle_element(&mut self, ctx: &Context, element: Element) -> Result<()> {
        let v = self.view.as_ref().ok_or("Pagina assente.")?;
        let mut elements = self.elements();
        let adding = v.expand_elements(vec![element]);
        if adding.iter().all(|e| elements.contains(e)) {
            elements.retain(|e| !adding.contains(e));
        } else {
            elements.extend(adding);
        }
        self.select_elements(ctx, elements)
    }
    pub(super) fn select_elements(&mut self, ctx: &Context, elements: Vec<Element>) -> Result<()> {
        let v = self
            .view
            .as_ref()
            .filter(|v| !v.read_only && self.modify)
            .ok_or("Pagina in sola lettura.")?;
        let elements = v.expand_elements(elements);
        if elements.is_empty() {
            return self.action(ctx, Action::Clear);
        }
        if elements.len() == 1 {
            let action = match elements[0] {
                Element::Item(i) => Action::Pick(i, false),
                _ => Action::GraphicPick(
                    v.graphic_index(&elements[0]).ok_or("Grafica assente.")?,
                    false,
                ),
            };
            return self.action(ctx, action);
        }
        let mut items = Vec::new();
        for element in &elements {
            match element {
                Element::Item(i) if *i < v.items.len() => items.push(*i),
                _ if v.graphic_index(element).is_some() => (),
                _ => return Err("La selezione non corrisponde al documento corrente.".into()),
            }
        }
        let count = elements.len();
        let selection = if items.len() == count {
            Some(self.engine.select_items(
                self.current().history.current(),
                self.current().page,
                &items,
            )?)
        } else {
            None
        };
        self.ui.mix = if selection.is_none() {
            elements
        } else {
            vec![]
        };
        self.selected = selection;
        self.ui.graphic = None;
        self.ui.explicit_multi = true;
        self.ui.image_edit = None;
        self.status = if self.group_selected() {
            studio_pdf::localized!("Gruppo di {count} elementi. Trascina per spostare o scegli Separa." => "Group of {count} objects. Drag to move or choose Ungroup.")
        } else {
            studio_pdf::localized!("{count} elementi selezionati. Trascina per spostarli insieme o scegli Raggruppa." => "{count} objects selected. Drag to move them together or choose Group."
            )
        };
        Ok(())
    }
    pub(super) fn set_group(&mut self, ctx: &Context, join: bool) -> Result<()> {
        let elements = self.elements();
        if !self.modify || self.view.as_ref().is_none_or(|v| v.read_only) || elements.len() < 2 {
            return Err("Seleziona almeno due elementi con Maiuscole o ⌘ e un clic.".into());
        }
        let doc = self.current();
        let next = self
            .engine
            .group_elements(doc.history.current(), doc.page, &elements, join)?;
        let editors = self.ui.image_editors.clone();
        self.change(
            ctx,
            next,
            if join {
                crate::language::tr("Elementi raggruppati.")
            } else {
                crate::language::tr("Elementi separati.")
            },
        )?;
        self.ui.image_editors = editors;
        if join {
            self.select_elements(ctx, elements)?;
        }
        Ok(())
    }
    pub(super) fn move_together(
        &mut self,
        ctx: &Context,
        elements: Vec<Element>,
        delta: [f32; 2],
    ) -> Result<()> {
        let doc = self.current();
        let next =
            self.engine
                .translate_elements(doc.history.current(), doc.page, &elements, delta)?;
        let editors = self.ui.image_editors.clone();
        self.change(ctx, next, crate::language::tr("Selezione spostata."))?;
        self.note_placement(&elements);
        self.ui.image_editors = editors;
        self.select_elements(ctx, elements)
    }
    pub(super) fn group_button(&self, ui: &mut Ui, action: &mut Option<Action>) {
        let joined = self.group_selected();
        let (label, cmd, keys) = if joined {
            (crate::language::tr("Separa"), "ungroup-objects", "⇧⌘G")
        } else {
            (crate::language::tr("Raggruppa"), "group-objects", "⌘G")
        };
        let response = ui.button(label).on_hover_text(format!("{label}   {keys}"));
        #[cfg(test)]
        interaction::record(ui, label, response.rect);
        if response.clicked() {
            *action = Some(Action::Cmd(cmd));
        }
    }
}
