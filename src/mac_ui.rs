//! Collegamento fra azioni di sistema e comandi condivisi con le barre originali.
use super::*;
use native_menu::{MenuEntry, State};

impl Studio {
    pub(super) fn native_text_context(&self, ctx: &Context) {
        if cfg!(test) || self.edit.is_some() || !ctx.wants_keyboard_input() {
            return;
        }
        let context_click = ctx.input(|i| {
            i.pointer.secondary_clicked() || (i.modifiers.ctrl && i.pointer.primary_clicked())
        });
        if !context_click {
            return;
        }
        let focused = ctx
            .memory(|m| m.focused())
            .and_then(|id| ctx.read_response(id));
        if focused.is_some_and(|r| {
            ctx.pointer_interact_pos()
                .is_some_and(|p| r.rect.contains(p))
        }) {
            native_menu::popup_text_at_cursor(&[
                MenuEntry::item("Taglia", "cut", true),
                MenuEntry::item("Copia", "copy", true),
                MenuEntry::item("Incolla", "paste", true),
                MenuEntry::Separator,
                MenuEntry::item("Seleziona tutto", "selectall", true),
            ]);
        }
    }

    pub(super) fn native_frame(&mut self, ctx: &Context) -> Option<Action> {
        // I test egui non hanno una NSApplication né girano sul thread principale.
        if cfg!(test) {
            return None;
        }
        apple::prune_references();
        if !self.ui.native_ready {
            if let Err(error) = native_menu::install(ctx) {
                self.status = error.to_string();
                self.error = true;
            }
            self.ui.native_ready = true;
        }
        if let Err(error) = self.sync_acquisition(ctx) {
            self.status = error.to_string();
            self.error = true;
        }
        let has_document = !self.ui.empty && !self.ui.home;
        native_menu::update(State {
            has_document,
            editable: has_document
                && self.modify
                && self.view.as_ref().is_some_and(|v| !v.read_only),
            selected: self.selected.is_some(),
            selected_text: self.ui.draw == "select"
                && self
                    .ui
                    .selected_text
                    .as_ref()
                    .is_some_and(|s| s.has_selection()),
            signature_field: self.ui.signature_widget.is_some(),
            clipboard: self.clip.is_some(),
            can_undo: self.current().history.can_undo(),
            can_redo: self.current().history.can_redo(),
            text_input: ctx.wants_keyboard_input() || self.ui.photo_editor.is_some(),
            modal: self.opening_busy()
                || self.ui.dialog.is_some()
                || self.ui.settings_open
                || self.ui.photo_editor.is_some(),
            sidebar: self.ui.sidebar,
            properties: self.ui.properties,
            grid: self.ui.grid,
            rulers: self.ui.rulers,
            facing: self.ui.facing,
            upright: self.ui.upright,
            can_spread: self.view.as_ref().is_some_and(|v| v.pages > 1),
            can_rotate_page: self.can_rotate_page(),
            continuous: self.ui.continuous.flow,
            fullscreen: ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)),
        });
        let title = if has_document {
            format!("{}.pdf — Studio PDF", self.current().name)
        } else {
            "Studio PDF".into()
        };
        native_menu::sync_window(
            &title,
            self.docs.iter().any(Document::dirty) || self.edit.is_some(),
        );
        if !self.ui.native_reported {
            if let Some(directory) = &self.ui.capture {
                match native_menu::diagnostic_report().and_then(|menu| {
                    continuity::diagnostic_report().and_then(|camera| {
                        open_events::diagnostic_report()
                            .map(|finder| format!("{menu}\n{camera}\n{finder}\n"))
                    })
                }) {
                    Ok(report) => {
                        let _ = fs::write(directory.join("menu-macos.txt"), report);
                        let _ = fs::remove_file(directory.join("menu-errore.txt"));
                        self.ui.native_reported = true;
                    }
                    Err(error) => {
                        let _ = fs::write(directory.join("menu-errore.txt"), error.to_string());
                    }
                }
            }
        }
        let busy = self.opening_busy();
        if self.ui.photo_editor.is_some() || busy {
            self.ui.native_pending.clear();
        }
        for command in native_menu::drain(ctx) {
            if busy && command.id != "quit" {
                continue;
            }
            if self.ui.photo_editor.is_some() && !matches!(command.id, "undo" | "redo") {
                self.status =
                    "Applica o annulla l’editor foto prima di usare i comandi del documento."
                        .into();
                continue;
            }
            if let Some(action) = self.native_action(ctx, command.id) {
                self.ui.native_pending.push_back(action);
            }
        }
        self.ui.native_pending.pop_front()
    }

    fn native_action(&mut self, ctx: &Context, id: &'static str) -> Option<Action> {
        use Action::*;
        // Un evento del menu può arrivare dopo la chiusura dell'ultima scheda.
        if self.ui.empty
            && !matches!(id, "open" | "quit" | "about" | "cancel")
            && !Cmd(id).available_on_empty_home()
        {
            return None;
        }
        Some(match id {
            "open" => Open,
            "save" => Save,
            "saveas" => SaveAs,
            "savecopy" => SaveCopy,
            "close" => Close,
            "undo" => Undo,
            "redo" => Redo,
            "copy" => Copy,
            "paste" => Paste,
            "zoom-in" => Zoom(self.document_zoom() + 0.125),
            "zoom-out" => Zoom((self.document_zoom() - 0.125).max(0.125)),
            "smartzoom" => {
                if self.ui.home || self.ui.empty || self.ui.dialog.is_some() {
                    return None;
                }
                let zoom = if self.zoom == 0. || self.ui.width_fit {
                    1.
                } else {
                    0.
                };
                self.set_document_zoom(zoom, ctx.pointer_hover_pos());
                ctx.request_repaint();
                return None;
            }
            "actual" => Zoom(1.),
            "selectall" if self.ui.draw == "select" => Cmd("select-all-text"),
            "selectall" => {
                let view = self.view.as_ref()?;
                Box([
                    view.origin.x,
                    view.origin.y,
                    view.logical_max().x,
                    view.logical_max().y,
                ])
            }
            "complete-measure" => Paint(self.ui.draw, [0.; 4]),
            "cancel" => Clear,
            "first-page" => Page(0),
            "last-page" => Page(self.view.as_ref()?.pages - 1),
            "next-page" => self.page_step(1)?,
            "previous-page" => self.page_step(-1)?,
            "thumbnail-go" => Page(self.ui.native_thumbnail.take()?),
            "about" => {
                native_menu::about();
                return None;
            }
            "quit" => {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return None;
            }
            "align-left" => Arrange(studio_pdf::Arrangement::Left),
            "align-right" => Arrange(studio_pdf::Arrangement::Right),
            "align-top" => Arrange(studio_pdf::Arrangement::Top),
            "align-bottom" => Arrange(studio_pdf::Arrangement::Bottom),
            "align-hcenter" => Arrange(studio_pdf::Arrangement::Center),
            "align-vcenter" => Arrange(studio_pdf::Arrangement::Middle),
            "object-rotate-right" => RotateSelection(90.),
            "object-rotate-left" => RotateSelection(-90.),
            "object-rotate-half" => RotateSelection(180.),
            "flip-horizontal" => Arrange(studio_pdf::Arrangement::FlipX),
            "flip-vertical" => Arrange(studio_pdf::Arrangement::FlipY),
            "zoom-25" => Zoom(0.25),
            "zoom-50" => Zoom(0.5),
            "zoom-75" => Zoom(0.75),
            "zoom-100" => Zoom(1.),
            "zoom-125" => Zoom(1.25),
            "zoom-150" => Zoom(1.5),
            "zoom-200" => Zoom(2.),
            "zoom-300" => Zoom(3.),
            "zoom-400" => Zoom(4.),
            "zoom-500" => Zoom(5.),
            other => Cmd(other),
        })
    }

    pub(super) fn native_file_menu(&self) {
        if cfg!(test) {
            return;
        }
        sharing::sync(self);
        let has_doc = !self.ui.empty;
        native_menu::popup_at_cursor_with_continuity(&[
            MenuEntry::item("Apri PDF…", "open", true),
            MenuEntry::item("Nuovo documento", "new", true),
            MenuEntry::item("Apri i due esempi", "examples", true),
            MenuEntry::Separator,
            MenuEntry::item("Salva", "save", has_doc),
            MenuEntry::item("Salva con nome…", "saveas", has_doc),
            MenuEntry::item("Salva una copia…", "savecopy", has_doc),
            MenuEntry::item("Stampa…", "print", has_doc),
            MenuEntry::item("Condividi…", "share", has_doc),
            MenuEntry::item("Versioni precedenti…", "versions", has_doc),
            MenuEntry::item("Chiudi documento", "close", has_doc),
            MenuEntry::Separator,
            MenuEntry::item("Guida rapida", "help", true),
        ]);
    }

    pub(super) fn native_object_menu(&self) {
        if cfg!(test) {
            return;
        }
        if self.edit.is_some() {
            native_menu::popup_text_at_cursor(&[
                MenuEntry::item("Taglia", "cut", true),
                MenuEntry::item("Copia", "copy", true),
                MenuEntry::item("Incolla", "paste", true),
                MenuEntry::Separator,
                MenuEntry::item("Carattere…", "character", true),
                MenuEntry::item("Paragrafo…", "paragraph", true),
                MenuEntry::item("Seleziona tutto", "selectall", true),
            ]);
            return;
        }
        let selected = self.selected.is_some();
        let editable = self.modify && self.view.as_ref().is_some_and(|v| !v.read_only);
        let can_rotate = editable && !self.rotation_locked();
        let rotation = [
            MenuEntry::item(
                crate::language::tr("Ruota a sinistra di 90°"),
                "object-rotate-left",
                can_rotate,
            ),
            MenuEntry::item(
                crate::language::tr("Ruota a destra di 90°"),
                "object-rotate-right",
                can_rotate,
            ),
            MenuEntry::item(
                crate::language::tr("Ruota di 180°"),
                "object-rotate-half",
                can_rotate,
            ),
        ];
        let rotate_menu = MenuEntry::Submenu {
            title: crate::language::tr("Ruota selezione"),
            items: &rotation,
        };
        if !self.ui.mix.is_empty() {
            let entry = if self.group_selected() {
                MenuEntry::item("Separa oggetti", "ungroup-objects", editable)
            } else {
                MenuEntry::item("Raggruppa oggetti", "group-objects", editable)
            };
            native_menu::popup_at_cursor(&[entry, rotate_menu]);
            return;
        }
        if self.ui.graphic.is_some() {
            native_menu::popup_at_cursor(&[
                MenuEntry::item("Apri editor foto…", "editgraphic", editable),
                rotate_menu,
                MenuEntry::Separator,
                MenuEntry::item("Elimina", "delete", editable),
            ]);
            return;
        }
        let multi = self.selected.as_ref().is_some_and(|s| s.count() > 1) && editable;
        let text = editable
            && self.selected.as_ref().is_some_and(|selection| {
                selection.count() == 1
                    && self.view.as_ref().is_some_and(|v| {
                        matches!(v.items[selection.indices()[0]].kind, Kind::Text(_))
                    })
            });
        let order = [
            MenuEntry::item("Porta in primo piano", "order-front", selected && editable),
            MenuEntry::item("Porta avanti", "order-forward", selected && editable),
            MenuEntry::Separator,
            MenuEntry::item("Porta indietro", "order-backward", selected && editable),
            MenuEntry::item("Porta in secondo piano", "order-back", selected && editable),
        ];
        let grouped = self.selected.as_ref().is_some_and(|s| s.is_group());
        let align = [
            MenuEntry::item("Allinea a sinistra", "align-left", multi),
            MenuEntry::item("Centra orizzontalmente", "align-hcenter", multi),
            MenuEntry::item("Allinea a destra", "align-right", multi),
            MenuEntry::Separator,
            MenuEntry::item("Allinea in alto", "align-top", multi),
            MenuEntry::item("Centra verticalmente", "align-vcenter", multi),
            MenuEntry::item("Allinea in basso", "align-bottom", multi),
        ];
        let flip = [
            MenuEntry::item("Orizzontale", "flip-horizontal", selected && editable),
            MenuEntry::item("Verticale", "flip-vertical", selected && editable),
        ];
        native_menu::popup_at_cursor_with_continuity(&[
            MenuEntry::item("Taglia", "cut", selected && editable),
            MenuEntry::item("Copia", "copy", selected),
            MenuEntry::item("Incolla", "paste", self.clip.is_some() && editable),
            MenuEntry::item("Stampa selezione", "print-selection", false),
            MenuEntry::item("Elimina", "delete", selected && editable),
            MenuEntry::Separator,
            MenuEntry::item("Carattere…", "character", text),
            MenuEntry::item("Paragrafo…", "paragraph", text),
            MenuEntry::item(
                "Modifica immagine…",
                "imageproperties",
                editable
                    && self.selected.as_ref().is_some_and(|s| {
                        s.count() == 1
                            && self.view.as_ref().is_some_and(|v| {
                                matches!(v.items[s.indices()[0]].kind, Kind::Image)
                            })
                    }),
            ),
            MenuEntry::Separator,
            MenuEntry::Submenu {
                title: "Ordina oggetti",
                items: &order,
            },
            if grouped {
                MenuEntry::item("Separa oggetti", "ungroup-objects", multi)
            } else {
                MenuEntry::item("Raggruppa oggetti", "group-objects", multi)
            },
            MenuEntry::Submenu {
                title: "Allinea oggetti",
                items: &align,
            },
            if selected {
                rotate_menu
            } else {
                MenuEntry::Separator
            },
            MenuEntry::Submenu {
                title: "Capovolgi",
                items: &flip,
            },
            MenuEntry::Separator,
            MenuEntry::Submenu {
                title: "Ruota pagina",
                items: &native_menu::page_rotation_entries(self.can_rotate_page()),
            },
            MenuEntry::item("Stampa…", "print", !self.ui.empty),
            MenuEntry::item("Proprietà", "properties", !self.ui.empty),
        ]);
    }

    pub(super) fn native_zoom_menu(&self, ui: &Ui, field: Rect) {
        if cfg!(test) {
            return;
        }
        let zoom = self.document_zoom();
        let labels = [
            ("25 %", "zoom-25", 0.25),
            ("50 %", "zoom-50", 0.5),
            ("75 %", "zoom-75", 0.75),
            ("100 %", "zoom-100", 1.),
            ("125 %", "zoom-125", 1.25),
            ("150 %", "zoom-150", 1.5),
            ("200 %", "zoom-200", 2.),
            ("300 %", "zoom-300", 3.),
            ("400 %", "zoom-400", 4.),
            ("500 %", "zoom-500", 5.),
        ];
        let mut entries: Vec<_> = labels
            .iter()
            .map(|(title, id, value)| MenuEntry::Item {
                title,
                id,
                enabled: true,
                checked: (zoom - value).abs() < 0.005,
            })
            .collect();
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item("Adatta pagina", "fit", true));
        entries.push(MenuEntry::item("Adatta larghezza", "width", true));
        native_menu::popup_at_field(ui, field, &entries);
    }
}
