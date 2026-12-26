//! TypeSafe JEV integration.
//!
//! Wire call: `POST https://api.typesafe.ai/v1/systemone`, model
//! `jev-latest`, payload `{model, state, questions}`, bearer key from
//! `TYPESAFE_API_KEY` or `TYPESAFE_JEV_API_KEY`. The key is read from the
//! environment at call time and is never logged, stored, or put in config.
//!
//! Uses: (a) `route` — a JEV `choice` question picks the best harness for
//! a prompt; (b) post-run scoring gate (default >= 0.70) logged in the
//! result JSON. When JEV is unavailable or no key is set, callers proceed
//! rules-only and the outcome is explicitly flagged as a fallback.
//! JEV never approves critical actions; it only routes and scores.

use crate::config::JevConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

/// Outcome attached to every run result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JevOutcome {
    /// JEV scored the run output.
    Scored {
        score: f64,
        threshold: f64,
        gate_pass: bool,
        model: String,
    },
    /// JEV unavailable / no key / disabled: rules-only, explicitly flagged.
    RulesOnlyFallback { reason: String },
    /// Scoring intentionally not run (dry-run, doctor, --no-jev-score).
    NotScored { reason: String },
}

impl JevOutcome {
    pub fn not_scored(reason: &str) -> Self {
        JevOutcome::NotScored {
            reason: reason.to_string(),
        }
    }
    pub fn fallback(reason: impl Into<String>) -> Self {
        JevOutcome::RulesOnlyFallback {
            reason: reason.into(),
        }
    }
}

pub struct JevClient {
    endpoint: String,
    model: String,
    pub threshold: f64,
    api_key: Option<String>,
}

impl JevClient {
    pub fn from_config(cfg: &JevConfig) -> Self {
        let api_key = std::env::var("TYPESAFE_API_KEY")
            .ok()
            .filter(|k| !k.is_empty())
            .or_else(|| {
                std::env::var("TYPESAFE_JEV_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });
        Self {
            endpoint: cfg.endpoint.clone(),
            model: cfg.model.clone(),
            threshold: cfg.threshold,
            api_key,
        }
    }

    pub fn has_key(&self) -> bool {
        self.api_key.is_some()
    }

    fn post(&self, state: &str, questions: Value) -> Result<Value, String> {
        let key = self
            .api_key
            .as_ref()
            .ok_or("no TYPESAFE_API_KEY / TYPESAFE_JEV_API_KEY in environment")?;
        let payload = build_payload(&self.model, state, questions);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(90))
            .redirects(0)
            .build();
        let resp = agent
            .post(&self.endpoint)
            .set("Authorization", &format!("Bearer {key}"))
            .set("Content-Type", "application/json")
            .send_json(payload);
        match resp {
            Ok(r) => r
                .into_json::<Value>()
                .map_err(|e| format!("JEV response not JSON: {e}")),
            Err(ureq::Error::Status(code, r)) => {
                let body = r.into_string().unwrap_or_default();
                Err(format!("JEV HTTP {code}: {}", truncate(&body, 300)))
            }
            Err(e) => Err(format!("JEV transport error: {e}")),
        }
    }

    /// Ask JEV which harness best fits this prompt. `candidates` are the
    /// harness names JEV may choose from (criteria keys).
    pub fn route(&self, prompt: &str, candidates: &[String]) -> Result<RouteDecision, String> {
        if candidates.is_empty() {
            return Err("no candidate harnesses to route to".into());
        }
        let questions = route_questions(candidates);
        let state = format!(
            "Task prompt for a coding agent:\n{}",
            truncate(prompt, 4000)
        );
        let resp = self.post(&state, questions)?;
        parse_route_response(&resp, candidates)
    }

    /// Score a completed run's output; returns the gate outcome to log.
    /// Any failure becomes an explicit rules-only fallback, never an error
    /// that blocks the run result.
    pub fn score_run(&self, prompt: &str, output: &str, exit_ok: bool) -> JevOutcome {
        let state = format!(
            "Prompt:\n{}\n\nAgent exit success: {exit_ok}\n\nAgent output:\n{}",
            truncate(prompt, 2000),
            truncate(output, 6000)
        );
        match self.post(&state, score_questions()) {
            Ok(resp) => match parse_score_response(&resp) {
                Some(score) => JevOutcome::Scored {
                    score,
                    threshold: self.threshold,
                    gate_pass: gate_pass(score, self.threshold),
                    model: resp
                        .get("model")
                        .and_then(Value::as_str)
                        .unwrap_or(&self.model)
                        .to_string(),
                },
                None => JevOutcome::fallback("JEV response had no parseable score"),
            },
            Err(e) => JevOutcome::fallback(e),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RouteDecision {
    pub harness: String,
    pub confidence: Option<f64>,
    pub probabilities: Value,
    pub model: Option<String>,
}

pub fn build_payload(model: &str, state: &str, questions: Value) -> Value {
    json!({ "model": model, "state": state, "questions": questions })
}

pub fn route_questions(candidates: &[String]) -> Value {
    let mut criteria = serde_json::Map::new();
    for c in candidates {
        criteria.insert(c.clone(), Value::String(describe_candidate(c)));
    }
    json!({
        "route": {
            "type": "choice",
            "instructions": "Which coding-agent harness is the best fit to execute this task prompt one-shot, considering task type (code edit, research, quick question) and reliability?",
            "criteria": criteria,
        }
    })
}

fn describe_candidate(name: &str) -> String {
    match name {
        "hermes" => {
            "Hermes Agent: general agent with tools/skills, good for research and multi-step tasks"
                .into()
        }
        "opencode" => "OpenCode: terminal coding agent, multi-provider models".into(),
        "kilocode" => "Kilo Code CLI: terminal coding agent with modes/agents".into(),
        "claude" => "Claude Code: strong agentic coding in a repo".into(),
        "codex" => "Codex: agentic coding in a repo, sandboxed exec".into(),
        "aider" => "Aider: surgical file edits with git commits, best with named files".into(),
        "goose" => "Goose: general agent with MCP extensions".into(),
        other if other.starts_with("api:") => {
            format!("Direct API chat completion ({other}): no tools, text answer only")
        }
        other => format!("Custom harness '{other}'"),
    }
}

pub fn score_questions() -> Value {
    json!({
        "quality": {
            "type": "noul",
            "instructions": "Did the agent successfully and completely accomplish the task in the prompt, based on its output?",
        }
    })
}

pub fn gate_pass(score: f64, threshold: f64) -> bool {
    score >= threshold
}

/// Parse a `choice` answer defensively: the live shape is winner +
/// probabilities + confidence, but exact key names have varied, so accept
/// the plausible spellings and validate the winner against candidates.
pub fn parse_route_response(resp: &Value, candidates: &[String]) -> Result<RouteDecision, String> {
    let answer = resp
        .get("answers")
        .and_then(|a| a.get("route"))
        .ok_or("JEV response missing answers.route")?;
    let winner = ["choice", "winner", "selected", "value", "answer"]
        .iter()
        .find_map(|k| answer.get(k).and_then(Value::as_str))
        .map(str::to_string)
        .or_else(|| {
            // Fall back to argmax of the probabilities map.
            let probs = answer.get("probabilities")?.as_object()?;
            probs
                .iter()
                .max_by(|a, b| {
                    a.1.as_f64()
                        .unwrap_or(0.0)
                        .partial_cmp(&b.1.as_f64().unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(k, _)| k.clone())
        })
        .ok_or("JEV route answer had no winner")?;
    if !candidates.iter().any(|c| c == &winner) {
        return Err(format!("JEV chose unknown harness '{winner}'"));
    }
    Ok(RouteDecision {
        harness: winner,
        confidence: answer.get("confidence").and_then(Value::as_f64),
        probabilities: answer.get("probabilities").cloned().unwrap_or(Value::Null),
        model: resp
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// Parse a `noul` answer (probability 0..1) defensively.
pub fn parse_score_response(resp: &Value) -> Option<f64> {
    let answer = resp.get("answers")?.get("quality")?;
    if let Some(n) = answer.as_f64() {
        return Some(n);
    }
    ["noul", "probability", "value", "score"]
        .iter()
        .find_map(|k| answer.get(k).and_then(Value::as_f64))
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().take(max_chars).collect::<String>() + "…[truncated]"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_shape() {
        let p = build_payload("jev-latest", "state text", score_questions());
        assert_eq!(p["model"], "jev-latest");
        assert_eq!(p["state"], "state text");
        assert_eq!(p["questions"]["quality"]["type"], "noul");
    }

    #[test]
    fn route_questions_carry_all_candidates() {
        let cands = vec![
            "codex".to_string(),
            "claude".to_string(),
            "api:local".to_string(),
        ];
        let q = route_questions(&cands);
        let criteria = q["route"]["criteria"].as_object().unwrap();
        assert_eq!(criteria.len(), 3);
        assert!(criteria.contains_key("api:local"));
        assert_eq!(q["route"]["type"], "choice");
    }

    #[test]
    fn parse_route_winner_and_confidence() {
        let resp = json!({
            "model": "jev-1.14.0",
            "answers": { "route": {
                "choice": "codex",
                "probabilities": {"codex": 0.8, "claude": 0.2},
                "confidence": 0.75
            }},
            "usage": {"input_tokens": 10, "output_tokens": 5}
        });
        let d = parse_route_response(&resp, &["codex".into(), "claude".into()]).unwrap();
        assert_eq!(d.harness, "codex");
        assert_eq!(d.confidence, Some(0.75));
        assert_eq!(d.model.as_deref(), Some("jev-1.14.0"));
    }

    #[test]
    fn parse_route_argmax_fallback_and_unknown_rejected() {
        let resp = json!({"answers": {"route": {"probabilities": {"claude": 0.9, "codex": 0.1}}}});
        let d = parse_route_response(&resp, &["codex".into(), "claude".into()]).unwrap();
        assert_eq!(d.harness, "claude");

        let resp = json!({"answers": {"route": {"choice": "nope"}}});
        assert!(parse_route_response(&resp, &["codex".into()]).is_err());
    }

    #[test]
    fn parse_score_shapes() {
        for resp in [
            json!({"answers": {"quality": {"noul": 0.82}}}),
            json!({"answers": {"quality": {"probability": 0.82}}}),
            json!({"answers": {"quality": 0.82}}),
        ] {
            assert_eq!(parse_score_response(&resp), Some(0.82));
        }
        assert_eq!(parse_score_response(&json!({"answers": {}})), None);
    }

    #[test]
    fn gate_threshold() {
        assert!(gate_pass(0.70, 0.70));
        assert!(gate_pass(0.99, 0.70));
        assert!(!gate_pass(0.69, 0.70));
        assert!(!gate_pass(0.0, 0.70));
    }

    #[test]
    fn no_key_means_fallback_not_error() {
        // Construct a client with no key regardless of test env.
        let client = JevClient {
            endpoint: "https://api.typesafe.ai/v1/systemone".into(),
            model: "jev-latest".into(),
            threshold: 0.70,
            api_key: None,
        };
        assert!(!client.has_key());
        match client.score_run("p", "out", true) {
            JevOutcome::RulesOnlyFallback { reason } => {
                assert!(reason.contains("TYPESAFE_API_KEY"));
            }
            other => panic!("expected fallback, got {other:?}"),
        }
        assert!(client.route("p", &["codex".into()]).is_err());
    }
}
