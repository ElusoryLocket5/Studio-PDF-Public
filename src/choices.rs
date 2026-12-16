//! The closed field keeps its layout, keyboard focus and accessibility metadata.
//! Only the list that opens from it is handed to AppKit.
use eframe::egui::{ComboBox, Rect, Response, Ui};

type Picker = fn(&Ui, Rect, &[String], usize) -> Option<usize>;

pub(super) fn popup(
    ui: &mut Ui,
    id: &str,
    width: f32,
    selected: &mut usize,
    entries: &[impl AsRef<str>],
) -> Response {
    popup_by(ui, id, width, selected, entries.len(), |i| {
        entries[i].as_ref().to_owned()
    })
}

/// Avoid formatting all of a long comparison report on every frame.
pub(super) fn popup_by(
    ui: &mut Ui,
    id: &str,
    width: f32,
    selected: &mut usize,
    count: usize,
    label: impl Fn(usize) -> String,
) -> Response {
    #[cfg(target_os = "macos")]
    let picker = (!cfg!(test)).then_some(crate::native_menu::pick_index_at as Picker);
    #[cfg(not(target_os = "macos"))]
    let picker = None;
    popup_with(ui, id, width, selected, count, label, picker)
}

fn popup_with(
    ui: &mut Ui,
    id: &str,
    width: f32,
    selected: &mut usize,
    count: usize,
    label: impl Fn(usize) -> String,
    picker: Option<Picker>,
) -> Response {
    let before = *selected;
    let title = if before < count {
        label(before)
    } else {
        String::new()
    };
    let field = ui
        .add_enabled_ui(count > 0, |ui| {
            ComboBox::from_id_salt(id)
                .width(width)
                .selected_text(title)
                .show_ui(ui, |ui| {
                    if picker.is_some() {
                        // Finish the egui popup before entering AppKit's tracking loop.
                        ui.close();
                        return;
                    }
                    for i in 0..count {
                        let name = label(i);
                        let _choice = ui.selectable_value(selected, i, &name);
                        #[cfg(test)]
                        crate::interaction::record(ui, &name, _choice.rect);
                    }
                })
        })
        .inner;
    let mut response = field.response;
    if let Some(pick) = picker {
        if field.inner.is_some() && response.enabled() {
            let entries: Vec<_> = (0..count).map(label).collect();
            if let Some(index) = pick(ui, response.rect, &entries, before).filter(|&i| i < count) {
                *selected = index;
            }
            // Paint the final value immediately, without a frame of empty popup.
            ui.ctx().request_discard("selezione AppKit");
        }
    }
    if *selected != before {
        response.mark_changed();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{CentralPanel, Context, Event, Key, Modifiers, PointerButton, RawInput};

    fn run_picker(key: Option<Key>, pick: Picker) -> (usize, usize) {
        let context = Context::default();
        let mut selected = 0;
        let mut changes = 0;
        let mut rect = Rect::NOTHING;
        let mut frame = |events: Vec<Event>| {
            let _ = context.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let response = popup_with(
                            ui,
                            "scelta",
                            135.,
                            &mut selected,
                            2,
                            |i| ["Italiano", "Inglese"][i].to_owned(),
                            Some(pick),
                        );
                        response.request_focus();
                        rect = response.rect;
                        changes += usize::from(response.changed());
                    });
                },
            );
            assert!(!eframe::egui::Popup::is_any_open(&context));
            rect.center()
        };
        let point = frame(vec![]);
        for pressed in [true, false] {
            frame(if let Some(key) = key {
                vec![Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }]
            } else {
                vec![
                    Event::PointerMoved(point),
                    Event::PointerButton {
                        pos: point,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]
            });
        }
        frame(vec![]);
        (selected, changes)
    }

    #[test]
    fn scelta_da_mouse_e_tastiera_una_sola_volta() {
        for key in [None, Some(Key::Space), Some(Key::Enter)] {
            let outcome = run_picker(key, |_, rect, entries, current| {
                assert!(rect.width() >= 135.);
                assert_eq!(entries, ["Italiano", "Inglese"]);
                assert_eq!(current, 0);
                Some(1)
            });
            assert_eq!(outcome, (1, 1));
        }
    }

    #[test]
    fn annullamento_e_riselezione_lasciano_intatto_il_campo() {
        assert_eq!(run_picker(None, |_, _, _, _| None), (0, 0));
        assert_eq!(run_picker(None, |_, _, _, i| Some(i)), (0, 0));
        assert_eq!(run_picker(None, |_, _, _, _| Some(3)), (0, 0));
    }
}
