//! Strumenti locali per i gruppi grafici riconosciuti nel foglio.
use super::*;

pub(super) struct GraphicPanel {
    pub index: usize,
    colors: Vec<[u8; 3]>,
    original: [u8; 3],
    color: [u8; 3],
}

impl View {
    pub(super) fn background_for(&self, photo: usize) -> Option<Action> {
        let below = photo.checked_sub(1)?;
        if let Some(i) = self
            .graphics
            .iter()
            .position(|g| g.kind == GraphicKind::Background && g.indices.last() == Some(&below))
        {
            return Some(Action::GraphicPick(i, false));
        }
        // Dopo un ritocco il fondino può essere un'immagine sotto la foto.
        let back = self.items.get(below)?;
        if matches!(back.kind, Kind::Image) {
            let [x, y, r, t] = self.items.get(photo)?.bounds;
            let [l, b, u, h] = back.bounds;
            let common = (r.min(u) - x.max(l)).max(0.) * (t.min(h) - y.max(b)).max(0.);
            if common > 0.65 * ((r - x) * (t - y)).max((u - l) * (h - b)) {
                return Some(Action::Pick(below, false));
            }
        }
        None
    }
}

impl Studio {
    pub(super) fn graphic(&self, index: usize) -> Result<&Graphic> {
        self.view
            .as_ref()
            .filter(|v| self.modify && !v.read_only)
            .and_then(|v| v.graphics.get(index))
            .ok_or_else(|| crate::language::tr("Seleziona un elemento modificabile.").into())
    }

    pub(super) fn pick_graphic(&mut self, ctx: &Context, index: usize, open: bool) -> Result<()> {
        let graphic = self.graphic(index)?;
        let colors = match self.view.as_ref().and_then(|v| v.prepared.palette(index)) {
            Some(colors) => colors,
            None => self.engine.graphic_colors(
                self.current().history.current(),
                self.current().page,
                graphic,
            )?,
        };
        let original = colors.first().copied().unwrap_or_default();
        self.selected = None;
        self.ui.mix.clear();
        self.ui.explicit_multi = false;
        self.ui.image_edit = None;
        self.ui.graphic = Some(GraphicPanel {
            index,
            colors,
            original,
            color: original,
        });
        self.status = crate::language::tr(
            "Trascina per spostare o fai doppio clic per aprire l’editor foto.",
        )
        .into();
        if open {
            self.open_photo_editor(ctx)?;
        }
        Ok(())
    }

    pub(super) fn update_graphic(
        &mut self,
        ctx: &Context,
        index: usize,
        edit: GraphicEdit<'_>,
    ) -> Result<()> {
        let g = self.graphic(index)?.clone();
        let data = self.current().history.current();
        let next = self
            .engine
            .edit_graphic(data, self.current().page, &g, edit)?;
        if next.as_ref() == data.as_ref() {
            return Ok(());
        }
        self.change(
            ctx,
            next,
            crate::language::tr("Grafica modificata. Annulla ripristina l’originale."),
        )?;
        if matches!(edit, GraphicEdit::Transform(_)) {
            self.note_placement(&[g.element()]);
        }
        if matches!(edit, GraphicEdit::Photo(_)) {
            // La sostituzione è già stata verificata dal motore. Un eventuale
            // limite nella selezione non deve far ripetere una modifica applicata.
            if let Ok(sel) = self.engine.select_item(
                self.current().history.current(),
                self.current().page,
                g.indices[0],
            ) {
                self.selected = Some(sel);
            }
        } else if !matches!(edit, GraphicEdit::Remove) {
            if let Some(i) = self.view.as_ref().and_then(|v| {
                v.graphics.iter().position(|item| {
                    item.kind == g.kind && item.indices == g.indices && item.children == g.children
                })
            }) {
                let _ = self.pick_graphic(ctx, i, false);
            }
        }
        Ok(())
    }

    pub(super) fn graphic_panel(&mut self, ctx: &Context, act: &mut Option<Action>) {
        let Some(panel) = self.ui.graphic.as_mut() else {
            return;
        };
        let Some(view) = self.view.as_ref().filter(|v| self.modify && !v.read_only) else {
            return;
        };
        let Some(g) = view.graphics.get(panel.index) else {
            return;
        };
        let name = match g.kind {
            GraphicKind::Logo => "logo",
            GraphicKind::Badge if matches!(view.items[g.indices[0]].kind, Kind::Other) => {
                crate::language::tr("bollino")
            }
            GraphicKind::Badge => crate::language::tr("icona"),
            GraphicKind::Background => crate::language::tr("sfondo"),
            GraphicKind::Shape => crate::language::tr("forma"),
        };
        let reveal = appearance::transition(ctx, "photo", view.items.len() + 1 + panel.index);
        let side=SidePanel::right("modifica-immagine")
            .resizable(false).exact_width(300.)
            .frame(Frame::new().fill(appearance::color(ctx,Color32::from_rgb(248,248,250),appearance::palette(ctx).panel))
                .inner_margin(Margin{left:16,right:45,top:16,bottom:16}))
            .show(ctx,|ui|{
                appearance::inspector(ui);
                let _slide=appearance::slide(ui,reveal,vec2(9.,0.));
                ui.multiply_opacity(0.60+0.40*reveal);
                ui.spacing_mut().item_spacing.y=9.;
                ui.horizontal(|ui|{
                    ui.label(RichText::new(if crate::language::english() { format!("Edit {name}") } else { format!("Modifica {name}") }).strong().size(16.));
                    ui.with_layout(Layout::right_to_left(Align::Center),|ui|{
                        if ui.small_button("×").on_hover_text(crate::language::tr("Deseleziona")).clicked(){*act=Some(Action::Clear);}
                    });
                });
                ui.separator();
                ScrollArea::vertical().show(ui,|ui|{
                    rotation_ui::controls(ui, &mut self.ui.rotation_degrees, act);
                    ui.separator();
                    if !panel.colors.is_empty(){
                        if g.kind==GraphicKind::Background{
                            ui.small(crate::language::tr("La foto può coprire lo sfondo o prenderne la tinta. Per togliere lo sfondo dentro la foto, apri l’editor della foto e scegli «Rimuovi sfondo automaticamente»."));
                        }
                        ui.strong(crate::language::tr("Colore della grafica"));
                        if panel.colors.len()>1{
                            ui.label(crate::language::tr("Scegli il colore da sostituire"));
                            ui.horizontal_wrapped(|ui|{
                                for &rgb in &panel.colors {
                                    let [r,g,b]=rgb;
                                    let swatch=ui.add(Button::new("").min_size(vec2(29.,26.)).corner_radius(6)
                                        .fill(Color32::from_rgb(r,g,b)).stroke(if panel.original==rgb{Stroke::new(2_f32,BLUE)}else{ui.visuals().widgets.inactive.bg_stroke}));
                                    if swatch.on_hover_text(format!("#{r:02X}{g:02X}{b:02X}")).clicked(){panel.original=rgb;panel.color=rgb;}
                                }
                            });
                        }
                        ui.horizontal(|ui|{
                            ui.label(crate::language::tr("Nuovo colore"));
                            formatting::color_field(ui, &mut panel.color, crate::language::tr("Colore della grafica"));
                        });
                        let apply=ui.add_enabled(panel.color!=panel.original,Button::new(crate::language::tr("Applica colore")));
                        #[cfg(test)] interaction::record(ui,"Applica colore",apply.rect);
                        if apply.clicked(){*act=Some(Action::GraphicColor(panel.original,panel.color));}
                        ui.add_space(5.);
                        ui.separator();
                    }
                    ui.strong(crate::language::tr("Ritocco"));
                    let photo=ui.button(crate::language::tr("Apri editor foto…"));
                    #[cfg(test)] interaction::record(ui,"Apri editor foto",photo.rect);
                    if photo.clicked(){*act=Some(Action::PhotoOpen);}
                    ui.small(crate::language::tr("Applicare un ritocco converte solo questo elemento in immagine. Il cambio colore conserva i tracciati."));
                    ui.add_space(5.);
                    ui.separator();
                    if g.kind==GraphicKind::Background {
                        if let Some(i)=g.indices.last().map(|n|n+1).filter(|&i|view.items.get(i).is_some_and(|o|matches!(o.kind,Kind::Image))) {
                            if ui.button(crate::language::tr("Torna alla foto")).clicked(){*act=Some(Action::Pick(i,false));}
                        }
                    }
                    if ui.button(if crate::language::english() { format!("Delete {name}") } else { format!("Elimina {name}") }).clicked(){*act=Some(Action::Cmd("delete"));}
                });
            });
        appearance::record_region(ctx, side.response.rect, 0., glass::Role::Sidebar);
        appearance::glass_edge(
            &ctx.layer_painter(side.response.layer_id),
            side.response.rect,
            0.,
        );
    }
}
