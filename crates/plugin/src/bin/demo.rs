//! The reference GridCraft plugin (`docs/plugins.md`): the whole protocol in one file, and the
//! program the plugin host is tested against.
//!
//! It shows the object-handle pattern. `DEMO_CURVE("mxn", 0.07)` builds a flat discount curve,
//! keeps it in this process and gives the cell the handle `mxn#1a2b3c4d`; `DEMO_DF(B2, 2)` takes
//! the cell holding that handle and asks the curve for a discount factor. The handle's suffix is
//! a hash of the constructor's inputs: the same inputs give the same text (and build nothing
//! again), new inputs give a new text, and a handle whose hash no longer matches the object
//! under its name is refused as stale instead of answering from the wrong object.
//!
//! Options: `--prefix NAME` (function names start with `NAME_` instead of `DEMO_`),
//! `--protocol N` (claim another protocol version) and `--garbage` (answer calls with
//! something that isn't JSON); the last two exist for the host's tests.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    demo::run();
}

#[cfg(not(target_arch = "wasm32"))]
mod demo {
    use std::collections::HashMap;
    use std::io::{BufRead, Write};

    use serde_json::{Value as Json, json};

    /// An error answer: a sheet error code and a message for the log.
    type Failure = (&'static str, String);

    struct Curve {
        hash: u32,
        rate: f64,
    }

    #[derive(Default)]
    struct Server {
        prefix: String,
        curves: HashMap<String, Curve>,
        /// How many objects were actually built (a memoized constructor call builds none).
        builds: u64,
    }

    /// FNV-1a, 32 bits: stable across runs and platforms, so a saved handle still matches.
    fn hash(text: &str) -> u32 {
        text.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
    }

    fn number(args: &[Json], i: usize, what: &str) -> Result<f64, Failure> {
        args.get(i).and_then(Json::as_f64).ok_or_else(|| ("VALUE", format!("{what} must be a number")))
    }

    fn text<'a>(args: &'a [Json], i: usize, what: &str) -> Result<&'a str, Failure> {
        args.get(i).and_then(Json::as_str).ok_or_else(|| ("VALUE", format!("{what} must be text")))
    }

    impl Server {
        fn describe(&self) -> Json {
            let p = &self.prefix;
            let arg = |name: &str| json!({"name": name});
            json!({"functions": [
                {"name": format!("{p}_ECHO"), "summary": "Returns its argument.", "args": [arg("value")]},
                {"name": format!("{p}_CURVE"), "summary": "Builds a flat discount curve and returns its handle.", "constructor": true,
                 "args": [arg("name"), arg("rate")]},
                {"name": format!("{p}_DF"), "summary": "Discount factor of a curve at a time in years.",
                 "args": [arg("curve"), arg("years")]},
                {"name": format!("{p}_GRID"), "summary": "A rows by cols array counting from 1.", "args": [arg("rows"), arg("cols")]},
                {"name": format!("{p}_BUILDS"), "summary": "How many objects this plugin has built.", "volatile": true, "args": []},
                {"name": format!("{p}_SLEEP"), "summary": "Answers after a number of milliseconds.", "args": [arg("milliseconds")]},
                {"name": format!("{p}_EXIT"), "summary": "Stops the plugin, after answering or (FALSE) without an answer.",
                 "args": [{"name": "answer_first", "optional": true}]},
            ]})
        }

        /// The curve a handle names, if the handle is current.
        fn curve(&self, handle: &str) -> Result<&Curve, Failure> {
            let (name, suffix) = handle.rsplit_once('#').ok_or_else(|| ("VALUE", format!("`{handle}` isn't a handle")))?;
            let curve = self.curves.get(name).ok_or_else(|| ("NAME", format!("no object named `{name}`")))?;
            if format!("{:08x}", curve.hash) != suffix {
                return Err(("NA", format!("stale handle `{handle}`: `{name}` was rebuilt with other inputs")));
            }
            Ok(curve)
        }

        fn call(&mut self, function: &str, args: &[Json]) -> Result<Json, Failure> {
            let short = function.strip_prefix(self.prefix.as_str()).and_then(|f| f.strip_prefix('_'));
            match short {
                Some("ECHO") => Ok(args.first().cloned().unwrap_or(Json::Null)),
                Some("CURVE") => {
                    let (name, rate) = (text(args, 0, "name")?, number(args, 1, "rate")?);
                    if name.is_empty() || name.len() > 64 || name.contains('#') {
                        return Err(("VALUE", "name must be 1 to 64 characters without `#`".into()));
                    }
                    // The hash covers every input, bit for bit.
                    let hash = hash(&format!("curve|{name}|{:016x}", rate.to_bits()));
                    if self.curves.get(name).is_none_or(|c| c.hash != hash) {
                        self.curves.insert(name.to_string(), Curve { hash, rate });
                        self.builds += 1;
                    }
                    Ok(json!(format!("{name}#{hash:08x}")))
                }
                Some("DF") => {
                    let curve = self.curve(text(args, 0, "curve")?)?;
                    let years = number(args, 1, "years")?;
                    Ok(json!((-curve.rate * years).exp()))
                }
                Some("GRID") => {
                    let (rows, cols) = (number(args, 0, "rows")?, number(args, 1, "cols")?);
                    if !(1.0..=1000.0).contains(&rows) || !(1.0..=1000.0).contains(&cols) {
                        return Err(("NUM", "rows and cols must be between 1 and 1000".into()));
                    }
                    let (rows, cols) = (rows as u64, cols as u64);
                    Ok(Json::Array((0..rows).map(|r| Json::Array((0..cols).map(|c| json!(r * cols + c + 1)).collect())).collect()))
                }
                Some("BUILDS") => Ok(json!(self.builds)),
                Some("SLEEP") => {
                    let ms = number(args, 0, "milliseconds")?.clamp(0.0, 600_000.0);
                    std::thread::sleep(std::time::Duration::from_millis(ms as u64));
                    Ok(json!(ms))
                }
                _ => Err(("NAME", format!("no function `{function}`"))),
            }
        }
    }

    fn send(answer: &Json) {
        let mut out = std::io::stdout().lock();
        // GridCraft is gone when its end of the pipe is: nothing left to serve.
        if writeln!(out, "{answer}").and_then(|()| out.flush()).is_err() {
            std::process::exit(0);
        }
    }

    pub fn run() {
        let mut server = Server { prefix: "DEMO".into(), ..Server::default() };
        let (mut protocol, mut garbage) = (1, false);
        let mut options = std::env::args().skip(1);
        while let Some(option) = options.next() {
            match option.as_str() {
                "--prefix" => server.prefix = options.next().unwrap_or_default().to_ascii_uppercase(),
                "--protocol" => protocol = options.next().and_then(|v| v.parse().ok()).unwrap_or(1),
                "--garbage" => garbage = true,
                other => {
                    eprintln!("gridcraft-plugin-demo: unknown option `{other}`");
                    std::process::exit(2);
                }
            }
        }
        // One request per line, one answer per line, until the input ends.
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            let Ok(request) = serde_json::from_str::<Json>(&line) else {
                send(&json!({"err": {"code": "VALUE", "msg": "the request isn't JSON"}}));
                continue;
            };
            match request.get("op").and_then(Json::as_str) {
                Some("hello") => {
                    send(&json!({"ok": {"server": "gridcraft-plugin-demo", "version": env!("CARGO_PKG_VERSION"), "protocol": protocol}}))
                }
                Some("describe") => send(&json!({"ok": server.describe()})),
                Some("call") => {
                    let id = request.get("id").cloned().unwrap_or(Json::Null);
                    let function = request.get("fn").and_then(Json::as_str).unwrap_or_default();
                    let args = request.get("args").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
                    if garbage {
                        let mut out = std::io::stdout().lock();
                        let _ = writeln!(out, "this is not JSON").and_then(|()| out.flush());
                    } else if function == format!("{}_EXIT", server.prefix) {
                        if args.first().and_then(Json::as_bool).unwrap_or(true) {
                            send(&json!({"id": id, "ok": true}));
                        }
                        std::process::exit(0);
                    } else {
                        match server.call(function, args) {
                            Ok(value) => send(&json!({"id": id, "ok": value})),
                            Err((code, msg)) => send(&json!({"id": id, "err": {"code": code, "msg": msg}})),
                        }
                    }
                }
                Some("free") => {
                    server.curves.clear();
                    send(&json!({"ok": null}));
                }
                Some("bye") => {
                    send(&json!({"ok": "bye"}));
                    break;
                }
                _ => send(&json!({"err": {"code": "VALUE", "msg": "unknown `op`"}})),
            }
        }
    }
}
