//! GridCraft plugin host: worksheet functions served by a helper process.
//!
//! A plugin is a program the user declares in a manifest (`<settings>/plugins/*.toml`, or
//! `--plugin <file>`). The host starts it, asks which functions it serves, and registers them
//! with `gridcraft_functions::external`; a call then travels as one JSON line each way. The
//! plugin keeps its own state (the objects behind the handles its functions return), so it can
//! be written in any language and a fault in it never takes the spreadsheet down: a call that
//! outlives its time limit, or a plugin that dies, is an `#N/A` and a restart.
//!
//! **A workbook can never start a program.** Nothing here reads a workbook: the crate depends
//! only on `core` and `functions` (`cargo xtask layers` enforces it), and a manifest only ever
//! comes from the settings folder or the command line.
//!
//! The protocol and the manifest format are documented in `docs/plugins.md`.
//!
//! The browser has no child processes: on `wasm32` this crate is empty.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
mod codec;
#[cfg(not(target_arch = "wasm32"))]
pub mod demo;
#[cfg(not(target_arch = "wasm32"))]
mod host;
#[cfg(not(target_arch = "wasm32"))]
mod manifest;

#[cfg(not(target_arch = "wasm32"))]
pub use host::{PluginHost, load, load_from_dir};
#[cfg(not(target_arch = "wasm32"))]
pub use manifest::{PROTOCOL, PluginManifest, default_dir};

/// Why a plugin couldn't be loaded, or a call to it failed.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The manifest is missing, unreadable or wrong.
    #[error("plugin manifest {0}")]
    Config(String),
    /// The plugin's program couldn't be started, or stopped answering.
    #[error("plugin process: {0}")]
    Spawn(String),
    /// The plugin answered something the protocol doesn't allow.
    #[error("plugin protocol: {0}")]
    Protocol(String),
    /// No answer within the time limit.
    #[error("plugin gave no answer within {0} ms")]
    Timeout(u64),
}
