//! One running plugin: its process, the protocol, the time limit and the restart.
//!
//! Two threads own the child's pipes, so neither a plugin that stops reading nor one that stops
//! writing can block a call past its time limit: the caller only ever waits on a channel.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use gridcraft_core::{CellError, Value};
use gridcraft_functions::{ExternalCaller, ExternalSpec, register_external};
use serde_json::{Value as Json, json};

use crate::PluginError;
use crate::codec::{error_from_code, from_json, to_json};
use crate::manifest::{PROTOCOL, PluginManifest, default_dir};

/// The longest line a plugin may answer with (a full column of numbers fits several times).
const MAX_LINE: usize = 64 << 20;
/// After a failure the plugin is left alone this long, and its functions are `#N/A` meanwhile:
/// a recalculation of ten thousand cells must not wait ten thousand time limits.
const COOLDOWN: Duration = Duration::from_secs(5);
/// Starting up and describing itself shouldn't take a plugin as long as a calibration.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);
const MAX_FUNCTIONS: usize = 4096;
const MAX_PARAMS: usize = 255;
const MAX_PLUGINS: usize = 32;

/// How one request failed.
enum Fail {
    /// The process is gone (it closed its pipes).
    Dead,
    Timeout,
    Protocol(String),
}

/// Kills and reaps the child when dropped, so no path leaves a stray or zombie process.
struct Reaper(Child);

impl Drop for Reaper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Proc {
    requests: Sender<String>,
    answers: Receiver<String>,
    _child: Reaper,
}

/// Reads one `\n`-terminated line of at most `MAX_LINE` bytes; `None` at end of input, on a
/// longer line or on bytes that aren't UTF-8 (the stream can't be trusted after either).
fn read_line(r: &mut impl BufRead) -> Option<String> {
    let mut buf = Vec::new();
    let n = r.take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf).ok()?;
    if n == 0 || buf.last() != Some(&b'\n') {
        return None;
    }
    String::from_utf8(buf).ok()
}

impl Proc {
    fn spawn(m: &PluginManifest) -> Result<Proc, PluginError> {
        let failed = |what: &str, e: &dyn std::fmt::Display| PluginError::Spawn(format!("`{}`: can't {what} `{}`: {e}", m.name, m.command.display()));
        let child = Command::new(&m.command).args(&m.args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| failed("start", &e))?;
        let mut child = Reaper(child);
        let (Some(mut stdin), Some(stdout)) = (child.0.stdin.take(), child.0.stdout.take()) else {
            return Err(failed("talk to", &"no pipes"));
        };
        let (requests, outgoing) = mpsc::channel::<String>();
        let (incoming, answers) = mpsc::channel::<String>();
        // Each thread ends when its pipe breaks or the `Proc` (the other end of its channel) is dropped.
        std::thread::Builder::new()
            .name("gridcraft-plugin-writer".into())
            .spawn(move || {
                for line in outgoing {
                    if stdin.write_all(line.as_bytes()).and_then(|()| stdin.write_all(b"\n")).and_then(|()| stdin.flush()).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| failed("serve", &e))?;
        std::thread::Builder::new()
            .name("gridcraft-plugin-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                while let Some(line) = read_line(&mut reader) {
                    if incoming.send(line).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| failed("serve", &e))?;
        Ok(Proc { requests, answers, _child: child })
    }

    fn request(&mut self, request: &Json, limit: Duration) -> Result<Json, Fail> {
        self.requests.send(request.to_string()).map_err(|_| Fail::Dead)?;
        match self.answers.recv_timeout(limit) {
            Ok(line) => serde_json::from_str(&line).map_err(|e| Fail::Protocol(format!("answer isn't JSON: {e}"))),
            Err(RecvTimeoutError::Timeout) => Err(Fail::Timeout),
            Err(RecvTimeoutError::Disconnected) => Err(Fail::Dead),
        }
    }
}

fn limit(m: &PluginManifest) -> Duration {
    Duration::from_millis(m.timeout_ms)
}

fn error(m: &PluginManifest, fail: Fail) -> PluginError {
    match fail {
        Fail::Dead => PluginError::Spawn(format!("`{}` stopped", m.name)),
        Fail::Timeout => PluginError::Timeout(m.timeout_ms),
        Fail::Protocol(why) => PluginError::Protocol(format!("`{}`: {why}", m.name)),
    }
}

/// The `ok` of an answer to `hello` or `describe`.
fn ok_of(m: &PluginManifest, op: &str, answer: &Json) -> Result<Json, PluginError> {
    match answer.get("ok") {
        Some(ok) => Ok(ok.clone()),
        None => {
            let why = answer.pointer("/err/msg").and_then(Json::as_str).unwrap_or("no `ok` in the answer");
            Err(PluginError::Protocol(format!("`{}`: {op}: {}", m.name, clip(why))))
        }
    }
}

fn clip(s: &str) -> &str {
    match s.char_indices().nth(300) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Starts the plugin and greets it; returns the process and what it calls itself.
fn connect(m: &PluginManifest) -> Result<(Proc, String), PluginError> {
    let mut proc = Proc::spawn(m)?;
    let answer =
        proc.request(&json!({"op": "hello", "protocol": PROTOCOL, "ns": "gridcraft"}), limit(m).min(HANDSHAKE_LIMIT)).map_err(|f| error(m, f))?;
    let ok = ok_of(m, "hello", &answer)?;
    match ok.get("protocol").and_then(Json::as_u64) {
        Some(p) if p == u64::from(PROTOCOL) => {}
        other => {
            let theirs = other.map_or_else(|| "no protocol".to_string(), |p| format!("protocol {p}"));
            return Err(PluginError::Protocol(format!("`{}` speaks {theirs}; this GridCraft speaks protocol {PROTOCOL}", m.name)));
        }
    }
    let server = ok.get("server").and_then(Json::as_str).map_or_else(|| m.name.clone(), |s| clip(s).to_string());
    Ok((proc, server))
}

/// One function of a `describe` answer: `{"name", "summary", "args": [{"name", "optional"}], "constructor"}`.
fn spec_from_json(f: &Json) -> Option<ExternalSpec> {
    let name = f.get("name")?.as_str()?.trim().to_ascii_uppercase();
    let params = f.get("args").and_then(Json::as_array).map(Vec::as_slice).unwrap_or_default();
    if name.is_empty() || params.len() > MAX_PARAMS {
        return None;
    }
    let mut min_args = 0;
    let mut shown = Vec::with_capacity(params.len());
    for (i, p) in params.iter().enumerate() {
        let label = p.get("name").and_then(Json::as_str).map(clip).filter(|s| !s.is_empty()).unwrap_or("value");
        if p.get("optional").and_then(Json::as_bool).unwrap_or(false) {
            shown.push(format!("[{label}]"));
        } else {
            min_args = i + 1;
            shown.push(label.to_string());
        }
    }
    let flag = |key: &str| f.get(key).and_then(Json::as_bool).unwrap_or(false);
    let summary = f.get("summary").and_then(Json::as_str).map(str::trim).filter(|s| !s.is_empty());
    Some(ExternalSpec {
        signature: format!("{name}({})", shown.join(", ")),
        description: summary.map_or_else(|| "A plugin function.".to_string(), str::to_string),
        // A constructor keeps an object in the plugin: it is re-evaluated on every pass so the
        // object exists again after the workbook is reopened or the plugin restarted.
        volatile: flag("constructor") || flag("volatile"),
        min_args,
        max_args: params.len(),
        name,
    })
}

fn describe(m: &PluginManifest, proc: &mut Proc) -> Result<Vec<ExternalSpec>, PluginError> {
    let answer = proc.request(&json!({"op": "describe"}), limit(m).min(HANDSHAKE_LIMIT)).map_err(|f| error(m, f))?;
    let ok = ok_of(m, "describe", &answer)?;
    let bad = |why: String| PluginError::Protocol(format!("`{}`: describe: {why}", m.name));
    let list = ok.get("functions").and_then(Json::as_array).ok_or_else(|| bad("no `functions` list".into()))?;
    if list.len() > MAX_FUNCTIONS {
        return Err(bad(format!("more than {MAX_FUNCTIONS} functions")));
    }
    list.iter().enumerate().map(|(i, f)| spec_from_json(f).ok_or_else(|| bad(format!("function {} is malformed", i + 1)))).collect()
}

struct State {
    proc: Option<Proc>,
    next_id: u64,
    /// Set by a failure: until then every call is `#N/A` without touching the plugin.
    resting_until: Option<Instant>,
}

/// A loaded plugin. Its functions are registered with `gridcraft_functions` and stay served for
/// the life of the process; the plugin's program is restarted when it stops.
pub struct PluginHost {
    manifest: PluginManifest,
    server: String,
    functions: Vec<ExternalSpec>,
    refused: OnceLock<Vec<String>>,
    state: Mutex<State>,
}

impl std::fmt::Debug for PluginHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginHost").field("name", &self.manifest.name).field("functions", &self.functions.len()).finish()
    }
}

impl PluginHost {
    /// Starts the plugin's program, checks that it speaks this protocol, asks for its functions
    /// and registers them.
    pub fn start(manifest: &PluginManifest) -> Result<Arc<PluginHost>, PluginError> {
        let (mut proc, server) = connect(manifest)?;
        let functions = describe(manifest, &mut proc)?;
        let host = Arc::new(PluginHost {
            manifest: manifest.clone(),
            server,
            functions,
            refused: OnceLock::new(),
            state: Mutex::new(State { proc: Some(proc), next_id: 0, resting_until: None }),
        });
        let refused = register_external(&manifest.name, host.functions.clone(), host.clone());
        if !refused.is_empty() {
            log::warn!("plugin `{}`: not registered (a built-in has the name, or the name isn't valid): {}", manifest.name, refused.join(", "));
        }
        let _ = host.refused.set(refused);
        Ok(host)
    }

    /// The manifest's name.
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// What the plugin's program calls itself.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// The functions the plugin declared.
    pub fn functions(&self) -> &[ExternalSpec] {
        &self.functions
    }

    /// Declared functions that weren't registered (a built-in has the name, or it isn't valid).
    pub fn refused(&self) -> &[String] {
        self.refused.get().map(Vec::as_slice).unwrap_or_default()
    }

    // A panic can't leave `State` half-updated in a way that matters: at worst the process is
    // dropped (killed) and started again.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[allow(clippy::disallowed_methods)] // this module isn't built for wasm: the clock is read only off it
    fn try_call(&self, name: &str, args: &[Value]) -> Result<Value, PluginError> {
        let m = &self.manifest;
        let mut state = self.state();
        if let Some(until) = state.resting_until {
            if Instant::now() < until {
                return Ok(Value::Error(CellError::NA));
            }
            state.resting_until = None;
        }
        state.next_id = state.next_id.wrapping_add(1);
        let id = state.next_id;
        let request = json!({"op": "call", "id": id, "fn": name, "args": args.iter().map(to_json).collect::<Vec<Json>>()});
        let mut outcome = Err(PluginError::Spawn(format!("`{}` stopped twice in a row", m.name)));
        // A plugin found dead is started again and asked once more; any other failure isn't retried.
        for _attempt in 0..2 {
            let proc = match &mut state.proc {
                Some(proc) => proc,
                empty => match connect(m) {
                    Ok((proc, _)) => empty.insert(proc),
                    Err(e) => {
                        outcome = Err(e);
                        break;
                    }
                },
            };
            match proc.request(&request, limit(m)) {
                Ok(answer) => {
                    outcome = read_answer(m, name, id, &answer);
                    break;
                }
                Err(Fail::Dead) => state.proc = None,
                Err(fail) => {
                    outcome = Err(error(m, fail));
                    break;
                }
            }
        }
        if outcome.is_err() {
            // Dropping the process kills it: after a time-out or a malformed answer, whatever it
            // writes next can't be matched to a call.
            state.proc = None;
            state.resting_until = Some(Instant::now() + COOLDOWN);
        }
        outcome
    }
}

/// The value in the answer to call `id`: `{"id", "ok": value}` or `{"id", "err": {"code", "msg"}}`.
fn read_answer(m: &PluginManifest, name: &str, id: u64, answer: &Json) -> Result<Value, PluginError> {
    let bad = |why: &str| Err(PluginError::Protocol(format!("`{}`: {name}: {why}", m.name)));
    if answer.get("id").and_then(Json::as_u64) != Some(id) {
        return bad("the answer is for another call");
    }
    if let Some(err) = answer.get("err") {
        let code = err.get("code").and_then(Json::as_str).unwrap_or("VALUE");
        log::debug!("plugin `{}`: {name}: {code}: {}", m.name, clip(err.get("msg").and_then(Json::as_str).unwrap_or("")));
        return Ok(Value::Error(error_from_code(code)));
    }
    match answer.get("ok") {
        Some(ok) => Ok(from_json(ok)),
        None => bad("the answer has neither `ok` nor `err`"),
    }
}

impl ExternalCaller for PluginHost {
    /// Never panics and returns within the time limit: a failure is `#N/A`, logged once.
    fn call(&self, name: &str, args: &[Value]) -> Value {
        self.try_call(name, args).unwrap_or_else(|e| {
            log::warn!("{e}; its functions are #N/A for {} s", COOLDOWN.as_secs());
            Value::Error(CellError::NA)
        })
    }
}

/// Starts every plugin declared by a `*.toml` file in `dir`, in name order. A folder that doesn't
/// exist declares none.
pub fn load_from_dir(dir: &Path) -> Vec<Result<Arc<PluginHost>, PluginError>> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut manifests: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml")))
        .collect();
    manifests.sort();
    manifests.truncate(MAX_PLUGINS);
    manifests.iter().map(|p| PluginManifest::load(p).and_then(|m| PluginHost::start(&m))).collect()
}

/// Starts the plugins of the settings folder (when `settings_folder`) and of the given manifest
/// files, and returns what went wrong. A plugin that fails to load never stops the others, or
/// the app.
pub fn load(manifests: &[PathBuf], settings_folder: bool) -> Vec<PluginError> {
    let mut results = Vec::new();
    if settings_folder && let Some(dir) = default_dir() {
        results.extend(load_from_dir(&dir));
    }
    results.extend(manifests.iter().map(|p| PluginManifest::load(p).and_then(|m| PluginHost::start(&m))));
    results.into_iter().filter_map(Result::err).collect()
}
