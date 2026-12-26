//! Direct API adapter: OpenAI-compatible chat completions.
//!
//! Covers OpenRouter / OmniRoute / Ollama-style endpoints via config:
//! `base_url` + `model` + `api_key_env` (env var *name*; the key value is
//! read at call time and never logged or stored).

use crate::config::ApiConfig;
use crate::jev::JevOutcome;
use crate::runner::RunResult;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub fn build_request_body(model: &str, system: Option<&str>, prompt: &str) -> Value {
    let mut messages = Vec::new();
    if let Some(sys) = system {
        messages.push(json!({"role": "system", "content": sys}));
    }
    messages.push(json!({"role": "user", "content": prompt}));
    json!({ "model": model, "messages": messages })
}

/// Extract `choices[0].message.content` from a chat-completions response.
pub fn parse_response(resp: &Value) -> Result<String, String> {
    resp.get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            let preview: String = resp.to_string().chars().take(300).collect();
            format!("unexpected chat-completions response shape: {preview}")
        })
}

pub fn run_api(
    harness_name: &str,
    cfg: &ApiConfig,
    model_override: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> RunResult {
    let start = Instant::now();
    let model = model_override
        .map(str::to_string)
        .or_else(|| cfg.model.clone());
    let mut result = RunResult {
        harness: harness_name.to_string(),
        model: model.clone(),
        exit_code: None,
        duration_ms: 0,
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
        argv: Vec::new(),
        notes: vec![format!(
            "POST {}/chat/completions",
            cfg.base_url.trim_end_matches('/')
        )],
        jev: JevOutcome::not_scored("scoring not run"),
    };
    let finish = |mut r: RunResult| {
        r.duration_ms = start.elapsed().as_millis();
        r
    };

    let Some(model) = model else {
        result.stderr = format!("no model for {harness_name}: set model in config or pass --model");
        return finish(result);
    };
    if cfg.base_url.is_empty() {
        result.stderr = format!("no base_url configured for {harness_name}");
        return finish(result);
    }

    let url = format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(0)
        .build();
    let mut request = agent.post(&url).set("Content-Type", "application/json");
    if let Some(env_name) = &cfg.api_key_env {
        match std::env::var(env_name) {
            Ok(key) if !key.is_empty() => {
                request = request.set("Authorization", &format!("Bearer {key}"));
            }
            _ => {
                result.stderr =
                    format!("env var {env_name} (api_key_env for {harness_name}) is not set");
                return finish(result);
            }
        }
    }

    let body = build_request_body(&model, cfg.system.as_deref(), prompt);
    match request.send_json(body) {
        Ok(resp) => match resp.into_json::<Value>() {
            Ok(value) => match parse_response(&value) {
                Ok(content) => {
                    result.exit_code = Some(0);
                    result.stdout = content;
                }
                Err(e) => result.stderr = e,
            },
            Err(e) => result.stderr = format!("response not JSON: {e}"),
        },
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            result.stderr = format!(
                "HTTP {code}: {}",
                body.chars().take(500).collect::<String>()
            );
        }
        Err(e) => {
            result.stderr = format!("transport error: {e}");
            // ureq surfaces timeouts as transport errors; flag likely ones.
            if e.to_string().to_lowercase().contains("timed out") {
                result.timed_out = true;
            }
        }
    }
    finish(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_body_with_and_without_system() {
        let b = build_request_body("m1", None, "hello");
        assert_eq!(b["model"], "m1");
        assert_eq!(b["messages"].as_array().unwrap().len(), 1);
        assert_eq!(b["messages"][0]["role"], "user");

        let b = build_request_body("m1", Some("be terse"), "hello");
        assert_eq!(b["messages"].as_array().unwrap().len(), 2);
        assert_eq!(b["messages"][0]["role"], "system");
    }

    #[test]
    fn parse_chat_completion() {
        let resp = json!({
            "choices": [{"message": {"role": "assistant", "content": "answer"}}]
        });
        assert_eq!(parse_response(&resp).unwrap(), "answer");
        assert!(parse_response(&json!({"error": "nope"})).is_err());
    }

    #[test]
    fn missing_model_and_key_are_clean_errors() {
        let cfg = ApiConfig {
            base_url: "http://localhost:1/v1".into(),
            model: None,
            api_key_env: None,
            system: None,
        };
        let r = run_api("api:test", &cfg, None, "hi", Duration::from_secs(1));
        assert_eq!(r.exit_code, None);
        assert!(r.stderr.contains("no model"));

        let cfg = ApiConfig {
            model: Some("m".into()),
            api_key_env: Some("COPPER_HARNESS_TEST_KEY_DEFINITELY_UNSET".into()),
            ..cfg
        };
        let r = run_api("api:test", &cfg, None, "hi", Duration::from_secs(1));
        assert!(r.stderr.contains("not set"));
        // The error names the env var, never a key value.
        assert!(!r.stderr.contains("Bearer"));
    }
}
