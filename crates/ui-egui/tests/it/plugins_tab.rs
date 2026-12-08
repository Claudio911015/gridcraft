//! The Plug-ins tab: shown where the host offers plug-ins, it adds one and lists the loaded ones.

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Plugins, Services, SheetApp};

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(services: Services) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    let mut app = SheetApp::new(session, services);
    app.ui.ribbon_tab = "Plug-ins".into();
    let mut h = egui_kittest::Harness::builder()
        .with_context_setup(gridcraft_ui_egui::framework::install_headless)
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(
            |ui, app: &mut SheetApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    h.run_steps(4);
    h
}

#[test]
fn adding_a_plugin_lists_it_and_says_what_it_serves() {
    let add = || Some(("demo".to_string(), Ok(vec!["DEMO_CURVE".to_string(), "DEMO_DF".to_string()])));
    let mut h = harness(Services { plugins: Some(Plugins { loaded: Vec::new(), add: Box::new(add) }), ..Default::default() });
    h.get_by_label("Add Plug-in…").click();
    h.run_steps(3);
    assert!(h.state().notice.as_ref().is_some_and(|n| n.text.starts_with("demo: 2")), "{:?}", h.state().notice.as_ref().map(|n| &n.text));
    h.get_by_label("Loaded Plug-ins").click();
    h.run_steps(3);
    assert!(h.query_by_label("DEMO_CURVE, DEMO_DF").is_some(), "the menu names the plug-in's functions");
}

#[test]
fn a_plugin_that_fails_is_reported_and_not_listed() {
    let add = || Some(("bad".to_string(), Err("plugin bad: it stopped".to_string())));
    let mut h = harness(Services { plugins: Some(Plugins { loaded: Vec::new(), add: Box::new(add) }), ..Default::default() });
    h.get_by_label("Add Plug-in…").click();
    h.run_steps(3);
    assert_eq!(h.state().notice.as_ref().map(|n| n.text.as_str()), Some("plugin bad: it stopped"));
    assert!(h.state().services.plugins.as_ref().is_some_and(|p| p.loaded.is_empty()));
}

#[test]
fn without_plugins_from_the_host_there_is_no_tab() {
    let h = harness(Services::default());
    assert!(h.query_by_label("Add Plug-in…").is_none());
}
