//! TOML configuration.
//!
//! Load order (later wins, deep-merged per key):
//!   1. `~/.config/copper-harness/config.toml`
//!   2. `./copper-harness.toml`
//!
//! An explicit `--config PATH` replaces both.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub defaults: Defaults,
    pub jev: JevConfig,
    /// Per-harness overrides and custom harnesses, keyed by name.
    pub harnesses: BTreeMap<String, HarnessConfig>,
    /// OpenAI-compatible endpoints, keyed by name; addressed as `api:<name>`.
    pub api: BTreeMap<String, ApiConfig>,
    pub history: HistoryConfig,
}

/// Run-history store (JSONL). Env `COPPER_HARNESS_HISTORY` overrides `path`;
/// set it to `off` to disable regardless of config.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    pub enabled: bool,
    /// Default: `~/.local/share/copper-harness/history.jsonl`.
    pub path: Option<String>,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Defaults {
    /// Harness used when `--harness` is omitted (default: "auto").
    pub harness: String,
    pub timeout_secs: u64,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            harness: "auto".into(),
            timeout_secs: 600,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct JevConfig {
    pub enabled: bool,
    /// Post-run quality gate; scores below this fail the gate (default 0.70).
    pub threshold: f64,
    pub endpoint: String,
    pub model: String,
    /// Score every run's output with JEV after completion.
    pub score_runs: bool,
}

impl Default for JevConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: 0.70,
            endpoint: "https://api.typesafe.ai/v1/systemone".into(),
            model: "jev-latest".into(),
            score_runs: true,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HarnessConfig {
    /// Override the binary name/path (e.g. legacy `kilocode` instead of `kilo`).
    pub command: Option<String>,
    /// Full argv template (excluding argv[0]) with `{prompt}`, `{model}`,
    /// `{cwd}` placeholders. When present this replaces the built-in argv
    /// for a known harness, and defines a custom harness for a new name.
    pub args: Option<Vec<String>>,
    /// Extra args appended after the built-in argv (ignored with `args`).
    pub extra_args: Vec<String>,
    /// Default model for this harness when `--model` is omitted.
    pub model: Option<String>,
    /// Extra environment variables for the child (values are literal).
    pub env: BTreeMap<String, String>,
    /// Version probe args for `doctor` (default `["--version"]`).
    pub version_args: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiConfig {
    /// e.g. "https://openrouter.ai/api/v1" or "http://localhost:11434/v1".
    pub base_url: String,
    pub model: Option<String>,
    /// Name of the env var holding the API key. The key itself is never
    /// read from config, logged, or stored.
    pub api_key_env: Option<String>,
    /// Optional system prompt prepended to every request.
    pub system: Option<String>,
}

impl Config {
    pub fn load(explicit: Option<&str>) -> Result<Config, String> {
        if let Some(path) = explicit {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read config {path}: {e}"))?;
            return Self::parse(&text).map_err(|e| format!("{path}: {e}"));
        }
        let mut merged = toml::Value::Table(Default::default());
        for path in Self::search_paths() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let value: toml::Value = text
                    .parse()
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                deep_merge(&mut merged, value);
            }
        }
        merged
            .try_into()
            .map_err(|e| format!("invalid config: {e}"))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    fn search_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            paths.push(PathBuf::from(home).join(".config/copper-harness/config.toml"));
        }
        paths.push(PathBuf::from("copper-harness.toml"));
        paths
    }
}

/// Recursively merge `overlay` into `base`; overlay scalars/arrays win.
fn deep_merge(base: &mut toml::Value, overlay: toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(b), toml::Value::Table(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(existing) => deep_merge(existing, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, o) => *b = o,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.defaults.harness, "auto");
        assert_eq!(c.defaults.timeout_secs, 600);
        assert!((c.jev.threshold - 0.70).abs() < f64::EPSILON);
        assert_eq!(c.jev.model, "jev-latest");
        assert!(c.jev.enabled);
    }

    #[test]
    fn parses_full_config() {
        let c = Config::parse(
            r#"
            [defaults]
            harness = "codex"
            timeout_secs = 120

            [jev]
            threshold = 0.8

            [harnesses.kilocode]
            command = "kilocode"
            args = ["--auto", "{prompt}"]

            [harnesses.mytool]
            command = "mytool"
            args = ["run", "--model", "{model}", "{prompt}"]
            model = "m1"

            [api.openrouter]
            base_url = "https://openrouter.ai/api/v1"
            model = "anthropic/claude-sonnet-4"
            api_key_env = "OPENROUTER_API_KEY"
            "#,
        )
        .unwrap();
        assert_eq!(c.defaults.harness, "codex");
        assert_eq!(c.defaults.timeout_secs, 120);
        assert!((c.jev.threshold - 0.8).abs() < f64::EPSILON);
        // Untouched JEV fields keep defaults.
        assert_eq!(c.jev.endpoint, "https://api.typesafe.ai/v1/systemone");
        let kilo = &c.harnesses["kilocode"];
        assert_eq!(kilo.command.as_deref(), Some("kilocode"));
        assert_eq!(kilo.args.as_ref().unwrap().len(), 2);
        let api = &c.api["openrouter"];
        assert_eq!(api.api_key_env.as_deref(), Some("OPENROUTER_API_KEY"));
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(Config::parse("[jev]\ntreshold = 0.5\n").is_err());
    }

    #[test]
    fn deep_merge_overlay_wins_per_key() {
        let mut base: toml::Value = "[jev]\nthreshold = 0.7\nenabled = true\n".parse().unwrap();
        let overlay: toml::Value = "[jev]\nthreshold = 0.9\n".parse().unwrap();
        deep_merge(&mut base, overlay);
        let c: Config = base.try_into().unwrap();
        assert!((c.jev.threshold - 0.9).abs() < f64::EPSILON);
        assert!(c.jev.enabled);
    }
}
