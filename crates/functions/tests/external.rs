//! The run-time registry of external functions (`gridcraft_functions::external`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use gridcraft_core::{CellError, DateSystem, Value};
use gridcraft_functions::{Arg, Ctx, ExternalCaller, ExternalSpec, all_external, call, lookup, register_external, unregister_external};

struct NoCtx;
impl Ctx for NoCtx {
    fn date_system(&self) -> DateSystem {
        DateSystem::default()
    }
    fn now_serial(&self) -> f64 {
        0.0
    }
    fn random(&mut self) -> f64 {
        0.0
    }
}

/// Answers with its first argument and remembers every call.
#[derive(Default)]
struct Echo(Mutex<Vec<String>>);
impl ExternalCaller for Echo {
    fn call(&self, name: &str, args: &[Value]) -> Value {
        self.0.lock().unwrap().push(name.to_string());
        args.first().cloned().unwrap_or(Value::Empty)
    }
}

fn spec(name: &str, min_args: usize, max_args: usize) -> ExternalSpec {
    ExternalSpec { name: name.into(), min_args, max_args, volatile: false, signature: format!("{name}(value)"), description: "Test function.".into() }
}

#[test]
fn registers_and_looks_up() {
    let echo = Arc::new(Echo::default());
    assert!(lookup("EXT_T1_ECHO").is_none());
    assert!(register_external("t1", vec![spec("ext_t1_echo", 1, 2)], echo.clone()).is_empty());

    let f = lookup("ext_t1_Echo").expect("registered");
    assert_eq!((f.name, f.min_args, f.max_args, f.volatile), ("EXT_T1_ECHO", 1, 2, false));
    assert_eq!(call(f, &[Arg::val(3.0)], &mut NoCtx), Value::Number(3.0));
    // Arrays reach the caller whole: an external function is never lifted over them.
    let range = Value::from(gridcraft_core::Array::row(vec![Value::Number(1.0), Value::Number(2.0)]));
    assert_eq!(call(f, &[Arg::reference(range.clone())], &mut NoCtx), range);
    assert_eq!(call(f, &[], &mut NoCtx), Value::Error(CellError::Value), "arity is checked before the caller runs");
    assert_eq!(*echo.0.lock().unwrap(), ["EXT_T1_ECHO", "EXT_T1_ECHO"]);

    let listed = all_external();
    let e = listed.iter().find(|e| e.spec.name == "EXT_T1_ECHO").expect("listed");
    assert_eq!(&*e.origin, "t1");
}

#[test]
fn static_wins_on_collision() {
    let refused = register_external("t2", vec![spec("SUM", 1, 1), spec("EXT_T2_OK", 0, 0)], Arc::new(Echo::default()));
    assert_eq!(refused, ["SUM"]);
    let sum = lookup("SUM").expect("built-in");
    assert_eq!(call(sum, &[Arg::val(1.0), Arg::val(2.0)], &mut NoCtx), Value::Number(3.0));
    assert!(lookup("EXT_T2_OK").is_some());
}

#[test]
fn xludf_prefix_finds_only_external_functions() {
    register_external("t3", vec![spec("EXT_T3_F", 1, 1)], Arc::new(Echo::default()));
    assert!(lookup("_xludf.EXT_T3_F").is_some_and(|f| f.name == "EXT_T3_F"));
    assert!(lookup("_xlfn._xludf.ext_t3_f").is_some());
    assert!(lookup("_xludf.SUM").is_none(), "a user-defined name never reaches the built-in");
}

#[test]
fn refuses_bad_specs() {
    let bad = vec![
        spec("", 0, 0),
        spec("1ABC", 0, 0),
        spec("HAS SPACE", 0, 0),
        spec("A(1)", 0, 0),
        spec(&"X".repeat(65), 0, 0),
        spec("EXT_T4_ARITY", 2, 1),
    ];
    let n = bad.len();
    assert_eq!(register_external("t4", bad, Arc::new(Echo::default())).len(), n);
    assert!(lookup("EXT_T4_ARITY").is_none());
}

#[test]
fn reregistering_replaces_the_caller_and_reuses_the_spec() {
    struct Const(f64);
    impl ExternalCaller for Const {
        fn call(&self, _: &str, _: &[Value]) -> Value {
            Value::Number(self.0)
        }
    }
    register_external("t5", vec![spec("EXT_T5_F", 0, 0)], Arc::new(Const(1.0)));
    let first = lookup("EXT_T5_F").unwrap();
    register_external("t5", vec![spec("EXT_T5_F", 0, 0)], Arc::new(Const(2.0)));
    let second = lookup("EXT_T5_F").unwrap();
    assert!(std::ptr::eq(first, second), "an unchanged function isn't leaked again");
    assert_eq!(call(second, &[], &mut NoCtx), Value::Number(2.0));

    unregister_external("t5");
    assert!(lookup("EXT_T5_F").is_none());
    // A spec handed out earlier stays valid; with its caller gone it is a name error.
    assert_eq!(call(first, &[], &mut NoCtx), Value::Error(CellError::Name));
}
