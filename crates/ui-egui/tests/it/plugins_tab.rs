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
    let mut h =
        harness(Services { plugins: Some(Plugins { loaded: Vec::new(), add: Box::new(add), remove: Box::new(|_| Ok(())) }), ..Default::default() });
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
    let mut h =
        harness(Services { plugins: Some(Plugins { loaded: Vec::new(), add: Box::new(add), remove: Box::new(|_| Ok(())) }), ..Default::default() });
    h.get_by_label("Add Plug-in…").click();
    h.run_steps(3);
    assert_eq!(h.state().notice.as_ref().map(|n| n.text.as_str()), Some("plugin bad: it stopped"));
    assert!(h.state().services.plugins.as_ref().is_some_and(|p| p.loaded.is_empty()));
}

#[test]
fn removing_a_plugin_takes_it_off_the_list() {
    let loaded = vec![("demo".to_string(), Ok(vec!["DEMO_DF".to_string()])), ("other".to_string(), Ok(vec!["OTHER_FN".to_string()]))];
    let removed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = removed.clone();
    let remove = move |p: &gridcraft_ui_egui::Plugin| {
        seen.borrow_mut().push(p.0.clone());
        Ok(())
    };
    let mut h = harness(Services { plugins: Some(Plugins { loaded, add: Box::new(|| None), remove: Box::new(remove) }), ..Default::default() });
    h.get_by_label("Loaded Plug-ins").click();
    h.run_steps(3);
    h.get_all_by_label("Remove").next().unwrap().click();
    h.run_steps(3);
    assert_eq!(*removed.borrow(), ["demo"]);
    let left: Vec<String> = h.state().services.plugins.as_ref().unwrap().loaded.iter().map(|p| p.0.clone()).collect();
    assert_eq!(left, ["other"]);
}

#[test]
fn functions_registered_while_the_app_runs_reach_the_formula_help() {
    use gridcraft_engine::core::Value;
    use gridcraft_engine::functions::{ExternalCaller, ExternalSpec, register_external, unregister_external};
    struct Zero;
    impl ExternalCaller for Zero {
        fn call(&self, _: &str, _: &[Value]) -> Value {
            Value::Number(0.0)
        }
    }
    let signature = || gridcraft_ui_egui::formula_bar::function_signature("HOT_PLUGIN_FN");
    assert_eq!(signature(), None);
    let spec = ExternalSpec {
        name: "HOT_PLUGIN_FN".into(),
        min_args: 0,
        max_args: 1,
        volatile: false,
        signature: "HOT_PLUGIN_FN([x])".into(),
        description: String::new(),
    };
    assert!(register_external(vec![spec], std::sync::Arc::new(Zero)).is_empty());
    assert_eq!(signature().as_deref(), Some("HOT_PLUGIN_FN([x])"));
    assert!(gridcraft_ui_egui::function_library::find("HOT_PLUGIN_FN").is_some());
    unregister_external(&["HOT_PLUGIN_FN".to_string()]);
    assert_eq!(signature(), None);
    assert!(gridcraft_ui_egui::function_library::find("HOT_PLUGIN_FN").is_none());
}

#[test]
fn without_plugins_from_the_host_there_is_no_tab() {
    let h = harness(Services::default());
    assert!(h.query_by_label("Add Plug-in…").is_none());
}
