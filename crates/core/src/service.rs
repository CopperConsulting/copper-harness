//! Shared service layer used identically by the CLI, TUI, and API server:
//! run / race / route / doctor / list / history over the adapter registry.
//! No adapter or JEV logic lives outside this crate.

use crate::adapter::{self, HarnessSpec, RunRequest};
use crate::api;
use crate::config::Config;
use crate::history::{HistoryEntry, HistoryStore};
use crate::jev::{JevClient, JevOutcome};
use crate::runner::{self, RunResult};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub model: Option<String>,
    pub cwd: Option<String>,
    /// `None` = config default.
    pub timeout_secs: Option<u64>,
    /// Permission-bypass flags; explicit opt-in only, never default.
    pub yolo: bool,
    pub dry_run: bool,
    /// Post-run JEV quality score (subject to config).
    pub score: bool,
}

impl RunOptions {
    pub fn new() -> Self {
        Self {
            score: true,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HarnessInfo {
    pub harness: String,
    pub command: String,
    pub description: String,
    pub verification: String,
    pub source: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HarnessStatus {
    pub harness: String,
    pub kind: String,
    pub command: String,
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub detail: Option<String>,
    pub description: String,
    pub verification: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct JevStatus {
    pub enabled: bool,
    pub key_present: bool,
    pub threshold: f64,
    pub endpoint: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub harnesses: Vec<HarnessStatus>,
    pub jev: JevStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteOutcome {
    pub recommended_harness: String,
    /// "jev" or "rules-only fallback" — fallback is always explicit.
    pub source: String,
    pub detail: String,
    pub candidates: Vec<String>,
    pub confidence: Option<f64>,
    pub probabilities: Option<Value>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RaceOutcome {
    /// Results in completion order.
    pub results: Vec<RunResult>,
    pub errors: Vec<String>,
}

#[derive(Clone)]
pub struct Service {
    config: Config,
    specs: Vec<HarnessSpec>,
    history: HistoryStore,
}

impl Service {
    pub fn new(config: Config) -> Self {
        let specs = adapter::registry(&config);
        let history = HistoryStore::from_config(&config.history);
        Self {
            config,
            specs,
            history,
        }
    }

    pub fn with_history(mut self, history: HistoryStore) -> Self {
        self.history = history;
        self
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn specs(&self) -> &[HarnessSpec] {
        &self.specs
    }

    pub fn list(&self) -> Vec<HarnessInfo> {
        self.specs
            .iter()
            .map(|s| HarnessInfo {
                harness: s.name.clone(),
                command: s.command.clone(),
                description: s.description.to_string(),
                verification: s.verification.label().to_string(),
                source: s.source.to_string(),
                kind: kind_of(s).to_string(),
            })
            .collect()
    }

    pub fn doctor(&self) -> DoctorReport {
        let jev = JevClient::from_config(&self.config.jev);
        let mut harnesses = Vec::new();
        for spec in &self.specs {
            if let Some(api_name) = spec.name.strip_prefix("api:") {
                let cfg = &self.config.api[api_name];
                harnesses.push(HarnessStatus {
                    harness: spec.name.clone(),
                    kind: "api".into(),
                    command: String::new(),
                    installed: true,
                    path: None,
                    version: None,
                    detail: Some(format!(
                        "{} model={} key_env={}",
                        cfg.base_url,
                        cfg.model.as_deref().unwrap_or("(unset)"),
                        cfg.api_key_env.as_deref().unwrap_or("(none)")
                    )),
                    description: spec.description.to_string(),
                    verification: spec.verification.label().to_string(),
                    source: spec.source.to_string(),
                });
                continue;
            }
            let path = runner::which(&spec.command);
            let version = path.as_ref().and_then(|_| {
                let vargs = spec
                    .config
                    .as_ref()
                    .and_then(|c| c.version_args.clone())
                    .unwrap_or_else(|| vec!["--version".to_string()]);
                runner::probe_version(&spec.command, &vargs)
            });
            harnesses.push(HarnessStatus {
                harness: spec.name.clone(),
                kind: kind_of(spec).to_string(),
                command: spec.command.clone(),
                installed: path.is_some(),
                path,
                version,
                detail: None,
                description: spec.description.to_string(),
                verification: spec.verification.label().to_string(),
                source: spec.source.to_string(),
            });
        }
        DoctorReport {
            harnesses,
            jev: JevStatus {
                enabled: self.config.jev.enabled,
                key_present: jev.has_key(),
                threshold: self.config.jev.threshold,
                endpoint: self.config.jev.endpoint.clone(),
                model: self.config.jev.model.clone(),
            },
        }
    }

    /// Harnesses usable right now: installed CLIs + configured api endpoints.
    pub fn available(&self) -> Vec<String> {
        self.specs
            .iter()
            .filter(|s| s.name.starts_with("api:") || runner::which(&s.command).is_some())
            .map(|s| s.name.clone())
            .collect()
    }

    pub fn route(
        &self,
        prompt: &str,
        candidates: Option<Vec<String>>,
    ) -> Result<RouteOutcome, String> {
        let candidates = candidates.unwrap_or_else(|| self.available());
        if candidates.is_empty() {
            return Err("no candidate harnesses (none installed, no api:* configured)".into());
        }
        let note = "recommendation only; JEV never approves critical actions".to_string();
        if !self.config.jev.enabled {
            return Ok(RouteOutcome {
                recommended_harness: rules_pick(&candidates).unwrap(),
                source: "rules-only fallback".into(),
                detail: "JEV disabled in config".into(),
                candidates,
                confidence: None,
                probabilities: None,
                note,
            });
        }
        let jev = JevClient::from_config(&self.config.jev);
        match jev.route(prompt, &candidates) {
            Ok(d) => Ok(RouteOutcome {
                detail: format!(
                    "confidence {} probabilities {}",
                    d.confidence
                        .map(|c| format!("{c:.2}"))
                        .unwrap_or_else(|| "n/a".into()),
                    d.probabilities
                ),
                recommended_harness: d.harness,
                source: "jev".into(),
                candidates,
                confidence: d.confidence,
                probabilities: Some(d.probabilities),
                note,
            }),
            Err(e) => Ok(RouteOutcome {
                recommended_harness: rules_pick(&candidates).unwrap(),
                source: "rules-only fallback".into(),
                detail: e,
                candidates,
                confidence: None,
                probabilities: None,
                note,
            }),
        }
    }

    /// Run one prompt. `harness` may be a name, `api:<name>`, or `auto`
    /// (JEV-routed, rules-only fallback flagged in result notes).
    pub fn run(&self, harness: &str, prompt: &str, opts: &RunOptions) -> Result<RunResult, String> {
        let (name, routing_note) = if harness == "auto" {
            let outcome = self.route(prompt, None).map_err(|e| {
                if e.starts_with("no candidate") {
                    "no harness available: no CLI coder on PATH and no [api.*] endpoint configured; run `copper-harness doctor`".to_string()
                } else {
                    e
                }
            })?;
            let note = if outcome.source == "jev" {
                format!(
                    "routing: JEV chose {} (confidence {})",
                    outcome.recommended_harness,
                    outcome
                        .confidence
                        .map(|c| format!("{c:.2}"))
                        .unwrap_or_else(|| "n/a".into())
                )
            } else {
                format!(
                    "routing: rules-only fallback ({}); picked {}",
                    outcome.detail, outcome.recommended_harness
                )
            };
            (outcome.recommended_harness, note)
        } else {
            (harness.to_string(), String::new())
        };
        let mut result = self.execute(&name, prompt, opts)?;
        if !routing_note.is_empty() {
            result.notes.insert(0, routing_note);
        }
        if !opts.dry_run {
            self.history
                .append(&HistoryEntry::from_result(prompt, &result));
        }
        Ok(result)
    }

    /// Same prompt on several harnesses in parallel (one thread each).
    pub fn race(
        &self,
        names: &[String],
        prompt: &str,
        opts: &RunOptions,
    ) -> Result<RaceOutcome, String> {
        if names.is_empty() {
            return Err("race needs at least one harness name".into());
        }
        let (tx, rx) = std::sync::mpsc::channel::<Result<RunResult, String>>();
        for name in names {
            let tx = tx.clone();
            let service = self.clone();
            let name = name.clone();
            let prompt = prompt.to_string();
            let opts = opts.clone();
            std::thread::spawn(move || {
                let _ = tx.send(service.run(&name, &prompt, &opts));
            });
        }
        drop(tx);
        let mut results = Vec::new();
        let mut errors = Vec::new();
        for item in rx {
            match item {
                Ok(r) => results.push(r),
                Err(e) => errors.push(e),
            }
        }
        Ok(RaceOutcome { results, errors })
    }

    pub fn history(&self, limit: usize) -> Vec<HistoryEntry> {
        self.history.list(limit)
    }

    fn execute(&self, name: &str, prompt: &str, opts: &RunOptions) -> Result<RunResult, String> {
        let spec = adapter::find(&self.specs, name).ok_or_else(|| {
            let known: Vec<&str> = self.specs.iter().map(|s| s.name.as_str()).collect();
            format!("unknown harness '{name}'; known: {}", known.join(", "))
        })?;
        let timeout = Duration::from_secs(
            opts.timeout_secs
                .unwrap_or(self.config.defaults.timeout_secs),
        );

        let mut result = if let Some(api_name) = name.strip_prefix("api:") {
            let cfg = self
                .config
                .api
                .get(api_name)
                .ok_or_else(|| format!("no [api.{api_name}] in config"))?;
            if opts.dry_run {
                RunResult {
                    harness: name.to_string(),
                    model: opts.model.clone().or_else(|| cfg.model.clone()),
                    exit_code: None,
                    duration_ms: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: false,
                    argv: Vec::new(),
                    notes: vec![format!(
                        "dry-run: POST {}/chat/completions",
                        cfg.base_url.trim_end_matches('/')
                    )],
                    jev: JevOutcome::not_scored("dry-run"),
                }
            } else {
                api::run_api(name, cfg, opts.model.as_deref(), prompt, timeout)
            }
        } else {
            let req = RunRequest {
                prompt: prompt.to_string(),
                model: opts.model.clone(),
                cwd: opts.cwd.clone(),
                yolo: opts.yolo,
            };
            let inv = adapter::build_invocation(spec, &req)?;
            let model = opts
                .model
                .clone()
                .or_else(|| spec.config.as_ref().and_then(|c| c.model.clone()));
            if opts.dry_run {
                RunResult {
                    harness: name.to_string(),
                    model,
                    exit_code: None,
                    duration_ms: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: false,
                    argv: inv.argv.clone(),
                    notes: std::iter::once("dry-run: nothing spawned".to_string())
                        .chain(inv.notes.iter().cloned())
                        .collect(),
                    jev: JevOutcome::not_scored("dry-run"),
                }
            } else {
                runner::run_invocation(name, model, &inv, opts.cwd.as_deref(), timeout)
            }
        };

        if opts.score && !opts.dry_run {
            if self.config.jev.enabled && self.config.jev.score_runs {
                let jev = JevClient::from_config(&self.config.jev);
                result.jev = jev.score_run(prompt, &result.stdout, result.success());
            } else {
                result.jev = JevOutcome::not_scored("JEV scoring disabled in config");
            }
        } else if !opts.dry_run {
            result.jev = JevOutcome::not_scored("--no-jev-score");
        }
        Ok(result)
    }
}

fn kind_of(spec: &HarnessSpec) -> &'static str {
    if spec.name.starts_with("api:") {
        "api"
    } else if spec.is_custom() {
        "custom"
    } else {
        "cli"
    }
}

/// Rules-only routing preference when JEV is unavailable.
const FALLBACK_ORDER: [&str; 7] = [
    "codex", "claude", "opencode", "kilocode", "hermes", "goose", "aider",
];

pub fn rules_pick(candidates: &[String]) -> Option<String> {
    for name in FALLBACK_ORDER {
        if candidates.iter().any(|c| c == name) {
            return Some(name.to_string());
        }
    }
    candidates.first().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_service() -> Service {
        let config = Config::parse(
            r#"
[jev]
enabled = false
[harnesses.fake]
command = "printf"
args = ["OK:%s", "{prompt}"]
"#,
        )
        .unwrap();
        Service::new(config).with_history(HistoryStore::disabled())
    }

    #[test]
    fn run_custom_harness_and_route_fallback() {
        let svc = fake_service();
        let result = svc.run("fake", "hello", &RunOptions::new()).unwrap();
        assert!(result.success(), "{result:?}");
        assert_eq!(result.stdout, "OK:hello");
        let route = svc
            .route("do a thing", Some(vec!["fake".to_string()]))
            .unwrap();
        assert_eq!(route.source, "rules-only fallback");
        assert_eq!(route.recommended_harness, "fake");
    }

    #[test]
    fn race_collects_results() {
        let svc = fake_service();
        let outcome = svc
            .race(
                &["fake".to_string(), "fake".to_string()],
                "hi",
                &RunOptions::new(),
            )
            .unwrap();
        assert_eq!(outcome.results.len(), 2);
        assert!(outcome.errors.is_empty());
    }

    #[test]
    fn doctor_and_list_shape() {
        let svc = fake_service();
        let doctor = svc.doctor();
        assert!(doctor
            .harnesses
            .iter()
            .any(|h| h.harness == "fake" && h.installed));
        assert!(!doctor.jev.enabled);
        assert!(svc.list().iter().any(|h| h.harness == "codex"));
    }

    #[test]
    fn unknown_harness_errors() {
        let svc = fake_service();
        assert!(svc.run("nope", "x", &RunOptions::new()).is_err());
    }
}
