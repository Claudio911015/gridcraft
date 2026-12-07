//! Plugins end to end: the CLI starts the reference plugin (`gridcraft-cli plugin-demo`) from a
//! manifest and formulas call its functions.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CLI: &str = env!("CARGO_BIN_EXE_gridcraft-cli");

/// A folder with a manifest that runs the reference plugin.
fn manifest(test: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("gridcraft-cli-plugin-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("demo.toml");
    // A TOML literal string ('...') keeps a Windows path as it is.
    std::fs::write(&file, format!("name = \"demo\"\ncommand = '{CLI}'\nargs = [\"plugin-demo\"]\nprotocol = 1\n")).unwrap();
    (dir, file)
}

fn run(args: &[&str], plugin: Option<&Path>) -> Output {
    let mut c = Command::new(CLI);
    // Only the plugin named here: none from the settings folder of whoever runs the tests.
    c.env("GRIDCRAFT_NO_PREFS", "1").args(args);
    if let Some(p) = plugin {
        c.arg("--plugin").arg(p);
    }
    c.output().expect("run gridcraft-cli")
}

fn ok(args: &[&str], plugin: Option<&Path>) -> String {
    let o = run(args, plugin);
    assert!(o.status.success(), "gridcraft-cli {args:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

/// `eval` prints every digit; a printed range shows what the cell shows (General format).
fn close(text: &str, expected: f64) -> bool {
    text.parse::<f64>().is_ok_and(|v| (v - expected).abs() < 1e-8)
}

#[test]
fn formulas_call_plugin_functions() {
    let (dir, m) = manifest("eval");
    assert_eq!(ok(&["eval", "=DEMO_ECHO(3)"], Some(&m)), "3");
    assert_eq!(ok(&["eval", "=demo_echo(\"a\")&\"b\""], Some(&m)), "ab");
    // LibreOffice writes an add-in call with the user-defined prefix.
    assert_eq!(ok(&["eval", "=_xludf.DEMO_ECHO(4)+1"], Some(&m)), "5");
    // A constructor's handle feeds a consumer.
    let df = ok(&["eval", "=DEMO_DF(DEMO_CURVE(\"mxn\",0.07),2)"], Some(&m));
    assert_eq!(df.parse::<f64>().ok(), Some((-0.14f64).exp()), "the number arrives bit for bit");
    assert!(ok(&["eval", "=DEMO_CURVE(\"mxn\",0.07)"], Some(&m)).starts_with("mxn#"));
    // An array answer is a dynamic array.
    assert_eq!(ok(&["eval", "=DEMO_GRID(2,3)"], Some(&m)), "1\t2\t3\n4\t5\t6");
    assert_eq!(ok(&["eval", "=SUM(DEMO_GRID(2,3))"], Some(&m)), "21");
    // The plugin's errors are sheet errors.
    assert_eq!(ok(&["eval", "=DEMO_DF(\"nothing#00000000\",1)"], Some(&m)), "#NAME?");
    // The declared arguments are checked when the formula is entered, as for a built-in.
    let o = run(&["eval", "=DEMO_ECHO()"], Some(&m));
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("Use DEMO_ECHO(value)"), "{}", String::from_utf8_lossy(&o.stderr));
    // Without the plugin its functions don't exist.
    assert_eq!(ok(&["eval", "=DEMO_ECHO(3)"], None), "#NAME?");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn functions_lists_plugin_functions_with_their_origin() {
    let (dir, m) = manifest("functions");
    let listed = ok(&["functions", "--search", "DEMO_"], Some(&m));
    assert!(listed.contains("DEMO_CURVE(name, rate)\n    AddIn (plugin demo): Builds a flat discount curve"), "{listed}");
    assert!(listed.contains("DEMO_EXIT([answer_first])"), "{listed}");
    let json: serde_json::Value = serde_json::from_str(&ok(&["functions", "--search", "DEMO_DF", "--json"], Some(&m))).unwrap();
    assert_eq!(json[0]["name"], "DEMO_DF");
    assert_eq!(json[0]["plugin"], "demo");
    assert_eq!(ok(&["functions", "--search", "DEMO_"], None), "");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_workbook_recalculates_through_handles_and_after_reopening() {
    let (dir, m) = manifest("workbook");
    let book = dir.join("curves.xlsx");
    let book_arg = book.to_str().unwrap();
    let set = |cell: &str, input: &str| format!("cell.set={}", serde_json::json!({"cell": cell, "input": input}));
    let (rate, curve, df, grid) =
        (set("A1", "0.07"), set("B1", "=DEMO_CURVE(\"mxn\",A1)"), set("C1", "=DEMO_DF(B1,2)"), set("A3", "=DEMO_GRID(2,2)"));
    // Changing the rate afterwards rebuilds the curve and the cell that takes its handle follows.
    let new_rate = set("A1", "0.08");
    let cmds = [rate.as_str(), curve.as_str(), df.as_str(), grid.as_str(), new_rate.as_str()];
    let mut args = vec!["run", "--quiet", "--out", book_arg, "--print", "A1:C4", "--csv"];
    for c in &cmds {
        args.extend(["--cmd", c]);
    }
    let printed = ok(&args, Some(&m));
    let rows: Vec<Vec<&str>> = printed.lines().map(|l| l.split(',').collect()).collect();
    assert!(rows[0][1].starts_with("mxn#"), "{printed}");
    assert!(close(rows[0][2], (-0.16f64).exp()), "{printed}");
    assert_eq!((rows[2][0], rows[2][1], rows[3][0], rows[3][1]), ("1", "2", "3", "4"), "the array spills: {printed}");

    // A new process has a new plugin with no objects: opening the saved workbook runs the
    // (volatile) constructor again, so the handle in B1 names a live curve.
    let reopened = ok(&["run", "--quiet", "--in", book_arg, "--cmd", &set("D1", "=DEMO_DF(B1,1)"), "--print", "A1:D1", "--csv"], Some(&m));
    let cells: Vec<&str> = reopened.split(',').collect();
    assert_eq!(cells[1], rows[0][1], "the same inputs give the same handle: {reopened}");
    assert!(close(cells[2], (-0.16f64).exp()) && close(cells[3], (-0.08f64).exp()), "{reopened}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_plugin_that_fails_to_load_is_reported_and_skipped() {
    let (dir, _) = manifest("bad");
    let missing = dir.join("missing.toml");
    let o = run(&["eval", "=1+1"], Some(&missing));
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "2");
    assert!(String::from_utf8_lossy(&o.stderr).contains("missing.toml"), "{}", String::from_utf8_lossy(&o.stderr));
    let o = Command::new(CLI).args(["eval", "=1", "--plugin"]).output().unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("--plugin needs a manifest file"));
    std::fs::remove_dir_all(dir).unwrap();
}
