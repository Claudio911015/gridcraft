//! Functions that live outside this crate: a host (the plugin crate) registers them at run time
//! and [`crate::lookup`] finds them after the built-in ones.
//!
//! This module only stores the registrations and forwards calls through [`ExternalCaller`]; it
//! knows nothing about processes or protocols, so `functions` stays pure.
//!
//! [`FnSpec`] holds `&'static str`s and [`crate::lookup`] hands out `&'static FnSpec`, so a
//! registered function is leaked once (`Box::leak`) and lives for the rest of the process.
//! Registering the same function again reuses that allocation, which bounds the leak by the
//! number of distinct functions ever registered (capped at [`MAX_EXTERNAL`]).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock, RwLockReadGuard, RwLockWriteGuard};

use gridcraft_core::{CellError, Value};

use crate::{Arg, Category, Ctx, FnSpec};

/// The most external functions the registry accepts.
pub const MAX_EXTERNAL: usize = 4096;
const MAX_NAME: usize = 64;
const MAX_TEXT: usize = 1024;

/// Runs an external function. Implementations must not panic and must return in bounded time:
/// the caller is the calculation engine.
pub trait ExternalCaller: Send + Sync {
    /// `name` is the registered (upper-case) name; arrays arrive as `Value::Array`.
    fn call(&self, name: &str, args: &[Value]) -> Value;
}

/// What a host declares about one of its functions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalSpec {
    /// Letters, digits, `_` and `.`, starting with a letter; stored upper-case.
    pub name: String,
    pub min_args: usize,
    pub max_args: usize,
    /// Recalculated on every pass (constructors of objects kept by the host are).
    pub volatile: bool,
    pub signature: String,
    pub description: String,
}

/// A registered external function and where it came from.
#[derive(Clone)]
pub struct External {
    pub spec: &'static FnSpec,
    /// The name the host registered under (a plugin's manifest name).
    pub origin: Arc<str>,
}

struct Entry {
    spec: &'static FnSpec,
    origin: Arc<str>,
    caller: Arc<dyn ExternalCaller>,
}

fn registry() -> &'static RwLock<HashMap<&'static str, Entry>> {
    static REG: OnceLock<RwLock<HashMap<&'static str, Entry>>> = OnceLock::new();
    REG.get_or_init(|| RwLock::new(HashMap::new()))
}

// A panic while the lock was held can't leave the map half-updated (inserts are single calls),
// so a poisoned lock is still usable.
fn read() -> RwLockReadGuard<'static, HashMap<&'static str, Entry>> {
    registry().read().unwrap_or_else(|e| e.into_inner())
}

fn write() -> RwLockWriteGuard<'static, HashMap<&'static str, Entry>> {
    registry().write().unwrap_or_else(|e| e.into_inner())
}

/// Never reached through [`crate::call`], which forwards external functions to their caller.
fn not_callable(_: &[Arg], _: &mut dyn Ctx) -> Value {
    Value::Error(CellError::Name)
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_NAME
        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '.')
}

fn clip(s: &str) -> &str {
    match s.char_indices().nth(MAX_TEXT) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

/// Registers `specs` as functions served by `caller`, replacing earlier registrations of the same
/// names. Returns the names that were refused: a built-in always wins a name collision, and
/// names that aren't plain identifiers, inverted arities and anything past [`MAX_EXTERNAL`] are
/// rejected.
pub fn register_external(origin: &str, specs: Vec<ExternalSpec>, caller: Arc<dyn ExternalCaller>) -> Vec<String> {
    let origin: Arc<str> = Arc::from(clip(origin));
    let mut refused = Vec::new();
    let mut reg = write();
    for s in specs {
        let name = s.name.trim().to_ascii_uppercase();
        let builtin = crate::registry().1.contains_key(name.as_str());
        if !valid_name(&name) || builtin || s.min_args > s.max_args {
            refused.push(s.name);
            continue;
        }
        let (signature, description) = (clip(&s.signature), clip(&s.description));
        let same = |f: &FnSpec| {
            f.min_args == s.min_args
                && f.max_args == s.max_args
                && f.volatile == s.volatile
                && f.signature == signature
                && f.description == description
        };
        let spec: &'static FnSpec = match reg.get(name.as_str()) {
            Some(e) if same(e.spec) => e.spec,
            None if reg.len() >= MAX_EXTERNAL => {
                refused.push(s.name);
                continue;
            }
            _ => Box::leak(Box::new(FnSpec {
                name: leak(&name),
                min_args: s.min_args,
                max_args: s.max_args,
                category: Category::AddIn,
                volatile: s.volatile,
                scalar_args: &[],
                value_args: &[],
                signature: leak(signature),
                description: leak(description),
                imp: not_callable,
            })),
        };
        reg.insert(spec.name, Entry { spec, origin: origin.clone(), caller: caller.clone() });
    }
    refused
}

/// Removes every function registered under `origin` (their leaked specs stay allocated and are
/// reused if the same functions come back).
pub fn unregister_external(origin: &str) {
    write().retain(|_, e| &*e.origin != origin);
}

/// Looks up an external function by its upper-case name.
pub(crate) fn lookup(name: &str) -> Option<&'static FnSpec> {
    read().get(name).map(|e| e.spec)
}

/// The caller behind an external function, `None` for a built-in.
pub(crate) fn caller(name: &str) -> Option<Arc<dyn ExternalCaller>> {
    read().get(name).map(|e| e.caller.clone())
}

/// Every registered external function, sorted by name.
pub fn all_external() -> Vec<External> {
    let mut v: Vec<External> = read().values().map(|e| External { spec: e.spec, origin: e.origin.clone() }).collect();
    v.sort_by_key(|e| e.spec.name);
    v
}
