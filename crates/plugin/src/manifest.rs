//! The plugin manifest: which program to start. It is the only place a command can come from.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::PluginError;

/// The protocol version this host speaks.
pub const PROTOCOL: u32 = 1;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_NAME: usize = 64;
const MAX_ARGS: usize = 64;

fn default_timeout_ms() -> u64 {
    DEFAULT_TIMEOUT_MS
}

/// One plugin, as declared in a `*.toml` file:
///
/// ```toml
/// name = "demo"
/// command = "gridcraft-plugin-demo"
/// args = []
/// protocol = 1
/// timeout_ms = 30000
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// Shown as the origin of the plugin's functions.
    pub name: String,
    /// The program to start. A bare name is looked up on `PATH`; a relative path is relative to
    /// the manifest's folder.
    pub command: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    /// Must be [`PROTOCOL`].
    pub protocol: u32,
    /// Time limit of one call, in milliseconds (default 30 s).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

impl PluginManifest {
    /// Parses and validates a manifest. `dir` is the manifest's folder, for a relative `command`.
    pub fn from_toml(text: &str, dir: Option<&Path>) -> Result<PluginManifest, PluginError> {
        let mut m: PluginManifest = toml::from_str(text).map_err(|e| PluginError::Config(format!("doesn't parse: {e}")))?;
        m.name = m.name.trim().to_string();
        if m.name.is_empty() || m.name.chars().count() > MAX_NAME || m.name.chars().any(char::is_control) {
            return Err(PluginError::Config(format!("needs a `name` of 1 to {MAX_NAME} printable characters")));
        }
        if m.command.as_os_str().is_empty() {
            return Err(PluginError::Config(format!("`{}` has an empty `command`", m.name)));
        }
        if m.args.len() > MAX_ARGS {
            return Err(PluginError::Config(format!("`{}` has more than {MAX_ARGS} `args`", m.name)));
        }
        if m.protocol != PROTOCOL {
            return Err(PluginError::Config(format!("`{}` asks for protocol {}; this GridCraft speaks protocol {PROTOCOL}", m.name, m.protocol)));
        }
        if m.timeout_ms == 0 || m.timeout_ms > MAX_TIMEOUT_MS {
            return Err(PluginError::Config(format!("`{}` needs a `timeout_ms` between 1 and {MAX_TIMEOUT_MS}", m.name)));
        }
        // `./bin/plugin` and `bin/plugin` are relative to the manifest; `plugin` alone is on PATH.
        if let Some(dir) = dir
            && m.command.is_relative()
            && m.command.components().count() > 1
        {
            m.command = dir.join(&m.command);
        }
        Ok(m)
    }

    /// Reads a manifest file.
    pub fn load(path: &Path) -> Result<PluginManifest, PluginError> {
        use std::io::Read;
        let at = |e: &dyn std::fmt::Display| PluginError::Config(format!("{}: {e}", path.display()));
        let file = std::fs::File::open(path).map_err(|e| at(&e))?;
        let mut text = String::new();
        file.take(MAX_MANIFEST_BYTES + 1).read_to_string(&mut text).map_err(|e| at(&e))?;
        if text.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(at(&format!("is larger than {MAX_MANIFEST_BYTES} bytes")));
        }
        PluginManifest::from_toml(&text, path.parent()).map_err(|e| match e {
            PluginError::Config(m) => at(&m),
            other => other,
        })
    }
}

/// The folder whose `*.toml` files declare the user's plugins: `plugins` in GridCraft's settings
/// folder.
pub fn default_dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let settings = if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support/GridCraft"))
    } else if cfg!(windows) {
        var("APPDATA").map(|a| a.join("GridCraft"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config"))).map(|c| c.join("gridcraft"))
    };
    settings.map(|s| s.join("plugins"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn parses_a_manifest_with_defaults() {
        let m = PluginManifest::from_toml("name = \" demo \"\ncommand = \"gridcraft-plugin-demo\"\nprotocol = 1\n", None).unwrap();
        assert_eq!(m.name, "demo");
        assert_eq!(m.command, PathBuf::from("gridcraft-plugin-demo"));
        assert!(m.args.is_empty());
        assert_eq!(m.timeout_ms, 30_000);
    }

    #[test]
    fn a_relative_command_is_relative_to_the_manifest() {
        let dir = Path::new("/etc/plugins");
        let toml = |command: &str| format!("name = \"p\"\ncommand = \"{command}\"\nprotocol = 1\nargs = [\"--x\"]\ntimeout_ms = 500\n");
        let m = PluginManifest::from_toml(&toml("bin/p"), Some(dir)).unwrap();
        assert_eq!(m.command, dir.join("bin/p"));
        assert_eq!((m.args.as_slice(), m.timeout_ms), (["--x".to_string()].as_slice(), 500));
        // A bare name is left for PATH.
        assert_eq!(PluginManifest::from_toml(&toml("p"), Some(dir)).unwrap().command, PathBuf::from("p"));
    }

    /// The manifest shown in `docs/plugins.md` is one this code accepts.
    #[test]
    fn the_documented_manifest_parses() {
        let doc = include_str!("../../../docs/plugins.md");
        let example = doc.split("```toml\n").nth(1).and_then(|rest| rest.split("```").next()).expect("a toml block in docs/plugins.md");
        let m = PluginManifest::from_toml(example, None).unwrap();
        assert_eq!((m.name.as_str(), m.args.as_slice()), ("demo", ["plugin-demo".to_string()].as_slice()));
    }

    #[test]
    fn refuses_bad_manifests() {
        for bad in [
            "",
            "name = \"p\"",
            "name = \"\"\ncommand = \"p\"\nprotocol = 1",
            "name = \"p\"\ncommand = \"\"\nprotocol = 1",
            "name = \"p\"\ncommand = \"p\"\nprotocol = 2",
            "name = \"p\"\ncommand = \"p\"\nprotocol = 1\ntimeout_ms = 0",
            "name = \"p\"\ncommand = \"p\"\nprotocol = 1\ntimeout_ms = 999999999",
            "name = \"p\"\ncommand = \"p\"\nprotocol = 1\nshell = \"rm -rf\"",
            "name = [\"p\"]\ncommand = \"p\"\nprotocol = 1",
            "not toml at all {{{",
        ] {
            assert!(matches!(PluginManifest::from_toml(bad, None), Err(PluginError::Config(_))), "{bad}");
        }
    }
}
