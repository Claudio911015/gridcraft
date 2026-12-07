//! The plugin host against the reference plugin (`gridcraft-plugin-demo`).
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::disallowed_methods)] // native-only timing tests: the clock is read off wasm

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gridcraft_core::{Array, CellError, Value};
use gridcraft_functions::ExternalCaller;
use gridcraft_plugin::{PluginError, PluginHost, PluginManifest, load_from_dir};

const DEMO: &str = env!("CARGO_BIN_EXE_gridcraft-plugin-demo");

/// A manifest for the demo plugin. Every test uses its own function prefix: they share one
/// process, and so one function registry.
fn manifest(prefix: &str, extra: &[&str]) -> PluginManifest {
    let mut args = vec!["--prefix".to_string(), prefix.to_string()];
    args.extend(extra.iter().map(|s| s.to_string()));
    PluginManifest { name: prefix.to_lowercase(), command: PathBuf::from(DEMO), args, protocol: 1, timeout_ms: 20_000 }
}

fn start(prefix: &str) -> Arc<PluginHost> {
    PluginHost::start(&manifest(prefix, &[])).unwrap()
}

fn n(v: f64) -> Value {
    Value::Number(v)
}

fn t(s: &str) -> Value {
    Value::text(s)
}

#[test]
fn echoes_scalars_and_arrays() {
    let host = start("ECHO");
    assert_eq!(host.server(), "gridcraft-plugin-demo");
    for v in [n(0.1 + 0.2), n(-1e300), t("text"), t(""), Value::Bool(true), Value::Empty, Value::Error(CellError::Div0)] {
        assert_eq!(host.call("ECHO_ECHO", std::slice::from_ref(&v)), v);
    }
    let range = Value::from(Array::new(2, 2, vec![n(1.0), t("a"), Value::Empty, Value::Error(CellError::NA)]).unwrap());
    assert_eq!(host.call("ECHO_ECHO", std::slice::from_ref(&range)), range);
    let Value::Array(grid) = host.call("ECHO_GRID", &[n(2.0), n(3.0)]) else { panic!("an array") };
    assert_eq!((grid.rows, grid.cols), (2, 3));
    assert_eq!(grid.data, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0].map(n));
    // The plugin's own errors are sheet errors, and it stays up.
    assert_eq!(host.call("ECHO_GRID", &[n(0.0), n(3.0)]), Value::Error(CellError::Num));
    assert_eq!(host.call("ECHO_NOSUCH", &[]), Value::Error(CellError::Name));
    assert_eq!(host.call("ECHO_ECHO", &[n(1.0)]), n(1.0));
}

#[test]
fn objects_live_in_the_plugin_behind_handles() {
    let host = start("OBJ");
    let handle = host.call("OBJ_CURVE", &[t("mxn"), n(0.07)]);
    let text = handle.as_text().expect("a handle").to_string();
    assert!(text.starts_with("mxn#") && text.len() == "mxn#".len() + 8, "{text}");
    assert_eq!(host.call("OBJ_DF", &[handle.clone(), n(2.0)]), n((-0.14f64).exp()));
    assert_eq!(host.call("OBJ_BUILDS", &[]), n(1.0));
    // Same inputs: same handle, and nothing is built again (constructors are volatile).
    assert_eq!(host.call("OBJ_CURVE", &[t("mxn"), n(0.07)]), handle);
    assert_eq!(host.call("OBJ_BUILDS", &[]), n(1.0));
    // New inputs: a new handle; the old one is stale, not silently answered from the new curve.
    let rebuilt = host.call("OBJ_CURVE", &[t("mxn"), n(0.08)]);
    assert_ne!(rebuilt, handle);
    assert_eq!(host.call("OBJ_BUILDS", &[]), n(2.0));
    assert_eq!(host.call("OBJ_DF", &[rebuilt, n(1.0)]), n((-0.08f64).exp()));
    assert_eq!(host.call("OBJ_DF", &[handle, n(1.0)]), Value::Error(CellError::NA));
    assert_eq!(host.call("OBJ_DF", &[t("usd#00000000"), n(1.0)]), Value::Error(CellError::Name));
    assert_eq!(host.call("OBJ_DF", &[n(5.0), n(1.0)]), Value::Error(CellError::Value));
}

#[test]
fn a_call_past_its_time_limit_is_na_and_the_plugin_rests() {
    let host = PluginHost::start(&PluginManifest { timeout_ms: 300, ..manifest("SLOW", &[]) }).unwrap();
    assert_eq!(host.call("SLOW_SLEEP", &[n(10.0)]), n(10.0));
    let began = Instant::now();
    assert_eq!(host.call("SLOW_SLEEP", &[n(60_000.0)]), Value::Error(CellError::NA));
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    // While it rests, calls fail at once instead of each waiting for the limit.
    let began = Instant::now();
    for _ in 0..1000 {
        assert_eq!(host.call("SLOW_ECHO", &[n(1.0)]), Value::Error(CellError::NA));
    }
    assert!(began.elapsed() < Duration::from_millis(250), "{:?}", began.elapsed());
}

#[test]
fn restarts_after_the_plugin_stops() {
    let host = start("STOP");
    let handle = host.call("STOP_CURVE", &[t("c"), n(0.05)]);
    // The plugin answers and exits, as if it had been killed between two calls.
    assert_eq!(host.call("STOP_EXIT", &[]), Value::Bool(true));
    std::thread::sleep(Duration::from_millis(200));
    // The next call finds it gone, starts it again and gets its answer.
    assert_eq!(host.call("STOP_ECHO", &[n(7.0)]), n(7.0));
    // Its objects went with the old process; the constructor, volatile, builds them again.
    assert_eq!(host.call("STOP_DF", &[handle.clone(), n(1.0)]), Value::Error(CellError::Name));
    assert_eq!(host.call("STOP_CURVE", &[t("c"), n(0.05)]), handle);
    assert_eq!(host.call("STOP_DF", &[handle, n(1.0)]), n((-0.05f64).exp()));
}

#[test]
fn a_plugin_that_dies_on_every_call_is_na() {
    let host = start("DIE");
    let began = Instant::now();
    assert_eq!(host.call("DIE_EXIT", &[Value::Bool(false)]), Value::Error(CellError::NA));
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
}

#[test]
fn another_protocol_version_is_refused() {
    let r = PluginHost::start(&manifest("PROTO", &["--protocol", "2"]));
    assert!(matches!(&r, Err(PluginError::Protocol(m)) if m.contains("protocol 2")), "{r:?}");
    assert!(gridcraft_functions::lookup("PROTO_ECHO").is_none(), "a refused plugin registers nothing");
}

#[test]
fn an_answer_that_is_not_json_is_na() {
    let host = PluginHost::start(&manifest("JUNK", &["--garbage"])).unwrap();
    let began = Instant::now();
    assert_eq!(host.call("JUNK_ECHO", &[n(1.0)]), Value::Error(CellError::NA));
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
}

#[test]
fn a_program_that_cannot_start_is_an_error() {
    let m = PluginManifest { command: PathBuf::from("/nonexistent/gridcraft-no-such-plugin"), ..manifest("NONE", &[]) };
    assert!(matches!(PluginHost::start(&m), Err(PluginError::Spawn(_))));
    // A program that isn't a plugin: it exits (or says nothing) instead of greeting.
    let m = PluginManifest { command: PathBuf::from(DEMO), args: vec!["--no-such-option".into()], ..manifest("NONE", &[]) };
    assert!(matches!(PluginHost::start(&m), Err(PluginError::Spawn(_))));
}

#[test]
fn registers_its_functions() {
    use gridcraft_functions::{Arg, Ctx, all_external, call, lookup};
    struct NoCtx;
    impl Ctx for NoCtx {
        fn date_system(&self) -> gridcraft_core::DateSystem {
            gridcraft_core::DateSystem::default()
        }
        fn now_serial(&self) -> f64 {
            0.0
        }
        fn random(&mut self) -> f64 {
            0.0
        }
    }
    let host = start("REG");
    assert!(host.refused().is_empty());
    assert_eq!(host.functions().len(), 7);
    let curve = lookup("reg_curve").expect("registered");
    assert_eq!((curve.min_args, curve.max_args, curve.volatile, curve.signature), (2, 2, true, "REG_CURVE(name, rate)"));
    let exit = lookup("REG_EXIT").expect("registered");
    assert_eq!((exit.min_args, exit.max_args, exit.volatile, exit.signature), (0, 1, false, "REG_EXIT([answer_first])"));
    assert!(lookup("REG_BUILDS").is_some_and(|f| f.volatile));
    let handle = call(curve, &[Arg::val("usd"), Arg::val(0.04)], &mut NoCtx);
    let df = call(lookup("_xludf.REG_DF").expect("registered"), &[Arg::reference(handle), Arg::val(1.0)], &mut NoCtx);
    assert_eq!(df, n((-0.04f64).exp()));
    assert!(all_external().iter().any(|e| e.spec.name == "REG_DF" && &*e.origin == "reg"));
}

#[test]
fn loads_the_manifests_of_a_folder() {
    let dir = std::env::temp_dir().join(format!("gridcraft-plugin-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(load_from_dir(&dir).is_empty(), "a folder that doesn't exist declares no plugins");
    std::fs::create_dir_all(&dir).unwrap();
    // TOML literal strings ('...') keep Windows paths as they are.
    std::fs::write(dir.join("a-good.toml"), format!("name = \"dir\"\ncommand = '{DEMO}'\nargs = [\"--prefix\", \"DIR\"]\nprotocol = 1\n")).unwrap();
    std::fs::write(dir.join("b-bad.toml"), "name = \"bad\"\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "command = \"rm\"").unwrap();
    let loaded = load_from_dir(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(loaded.len(), 2, "{loaded:?}");
    assert!(loaded[0].as_ref().is_ok_and(|h| h.name() == "dir"));
    assert!(matches!(&loaded[1], Err(PluginError::Config(m)) if m.contains("b-bad.toml")), "{:?}", loaded[1]);
    assert!(gridcraft_functions::lookup("DIR_ECHO").is_some());
}
