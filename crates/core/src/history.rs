//! Append-only JSONL run-history store. One line per completed run;
//! prompt is stored as a short preview only, never credentials.

use crate::config::HistoryConfig;
use crate::jev::JevOutcome;
use crate::runner::RunResult;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub ts_unix: u64,
    pub harness: String,
    pub model: Option<String>,
    pub exit_code: Option<i32>,
    pub duration_ms: u128,
    pub timed_out: bool,
    pub success: bool,
    pub prompt_preview: String,
    pub jev: JevOutcome,
}

impl HistoryEntry {
    pub fn from_result(prompt: &str, result: &RunResult) -> Self {
        Self {
            ts_unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            harness: result.harness.clone(),
            model: result.model.clone(),
            exit_code: result.exit_code,
            duration_ms: result.duration_ms,
            timed_out: result.timed_out,
            success: result.success(),
            prompt_preview: prompt.chars().take(200).collect(),
            jev: result.jev.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HistoryStore {
    path: Option<PathBuf>,
}

impl HistoryStore {
    pub fn from_config(cfg: &HistoryConfig) -> Self {
        if let Ok(env) = std::env::var("COPPER_HARNESS_HISTORY") {
            if env == "off" || env.is_empty() {
                return Self { path: None };
            }
            return Self {
                path: Some(PathBuf::from(env)),
            };
        }
        if !cfg.enabled {
            return Self { path: None };
        }
        let path = cfg.path.as_ref().map(PathBuf::from).or_else(|| {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".local/share/copper-harness/history.jsonl"))
        });
        Self { path }
    }

    pub fn at_path(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub fn disabled() -> Self {
        Self { path: None }
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_ref()
    }

    /// Best-effort append; history failure never fails a run.
    pub fn append(&self, entry: &HistoryEntry) {
        let Some(path) = &self.path else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(line) = serde_json::to_string(entry) {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(f, "{line}");
            }
        }
    }

    /// Most recent `limit` entries, newest first. Corrupt lines are skipped.
    pub fn list(&self, limit: usize) -> Vec<HistoryEntry> {
        let Some(path) = &self.path else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Vec::new();
        };
        let mut entries: Vec<HistoryEntry> = text
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        entries.reverse();
        entries.truncate(limit);
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result() -> RunResult {
        RunResult {
            harness: "fake".into(),
            model: None,
            exit_code: Some(0),
            duration_ms: 12,
            stdout: "OK".into(),
            stderr: String::new(),
            timed_out: false,
            argv: vec!["fake".into()],
            notes: vec![],
            jev: JevOutcome::not_scored("test"),
        }
    }

    #[test]
    fn append_and_list_newest_first() {
        let dir = std::env::temp_dir().join(format!("ch-history-test-{}", std::process::id()));
        let store = HistoryStore::at_path(dir.join("history.jsonl"));
        store.append(&HistoryEntry::from_result("first", &result()));
        store.append(&HistoryEntry::from_result("second", &result()));
        let listed = store.list(10);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].prompt_preview, "second");
        assert_eq!(store.list(1).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn disabled_store_is_noop() {
        let store = HistoryStore::disabled();
        store.append(&HistoryEntry::from_result("x", &result()));
        assert!(store.list(10).is_empty());
    }
}
