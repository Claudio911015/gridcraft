use super::{Icon, SheetApp, Ui, big_button, json};
use crate::theme::Tokens;
use crate::{Notice, NoticeKind};

/// The tab's name. It is shown only where the host offers plug-ins (`Services::plugins`).
pub(super) const TAB: &str = "Plug-ins";

/// Plug-ins: add one, and see which are loaded and the functions each serves.
pub(super) fn plugins(app: &mut SheetApp, ui: &mut Ui) {
    // Adding a plug-in starts a program, so only this button and its file picker do it: there
    // is no command for it, which the control channel or an agent could run.
    let tip = "Choose a plug-in's program: its functions are available now and in later sessions";
    if big_button(ui, Icon::Plus, "Add\nPlug-in…", tip, false).clicked()
        && let Some((name, result)) = app.services.plugins.as_ref().and_then(|p| (p.add)())
    {
        match result {
            Ok(functions) => {
                let text = format!("{name}: {} {}", functions.len(), app.ui.language.tr("functions"));
                app.notice = Some(Notice { text, kind: NoticeKind::Info, action: None });
                if let Some(p) = &mut app.services.plugins {
                    p.loaded.push((name, Ok(functions)));
                }
                // Cells that were waiting for the plug-in's functions show their values.
                app.run_or_alert("formulas.calculateNow", json!({}));
            }
            Err(e) => app.notice = Some(Notice { text: e, kind: NoticeKind::Warning, action: None }),
        }
    }
    let loaded = big_button(ui, Icon::Function, "Loaded\nPlug-ins", "The plug-ins in use and the functions each serves", true);
    egui::Popup::menu(&loaded).show(|ui| {
        let t = Tokens::get(ui.ctx());
        ui.set_max_width(420.0);
        let plugins = app.services.plugins.as_ref().map(|p| p.loaded.as_slice()).unwrap_or_default();
        if plugins.is_empty() {
            ui.label(egui::RichText::new(app.ui.language.tr("No plug-ins loaded")).italics().color(t.text_dim));
        }
        for (name, result) in plugins {
            ui.label(egui::RichText::new(name).strong());
            match result {
                Ok(functions) => ui.label(egui::RichText::new(functions.join(", ")).small().color(t.text_dim)),
                Err(e) => ui.label(egui::RichText::new(e).small().color(t.danger)),
            };
        }
    });
}
