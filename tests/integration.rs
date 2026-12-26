//! Integration tests: drive the real binary against a fake harness script.
//! No live JEV key is used; JEV env vars are explicitly removed so the
//! rules-only fallback path is what gets exercised.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_copper-harness")
}

struct Fixture {
    dir: std::path::PathBuf,
    config: std::path::PathBuf,
}

fn fixture() -> Fixture {
    let dir = std::env::temp_dir().join(format!(
        "copper-harness-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    // Fake harness: echoes its argv (one per line) and a marker.
    let fake = dir.join("fake-agent.sh");
    let mut f = std::fs::File::create(&fake).unwrap();
    writeln!(f, "#!/bin/sh").unwrap();
    writeln!(f, "echo \"FAKE-AGENT-OUTPUT\"").unwrap();
    writeln!(f, "for a in \"$@\"; do echo \"ARG:$a\"; done").unwrap();
    writeln!(f, "echo \"some stderr\" >&2").unwrap();
    drop(f);
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Slow fake for the timeout test.
    let slow = dir.join("slow-agent.sh");
    std::fs::write(&slow, "#!/bin/sh\nsleep 30\n").unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();

    let config = dir.join("config.toml");
    std::fs::write(
        &config,
        format!(
            r#"
            [harnesses.fake]
            command = "{}"
            args = ["run", "--model", "{{model}}", "{{prompt}}"]
            model = "fake-model-1"

            [harnesses.slow]
            command = "{}"
            args = ["{{prompt}}"]
            "#,
            fake.display(),
            slow.display()
        ),
    )
    .unwrap();
    Fixture { dir, config }
}

fn run(fx: &Fixture, args: &[&str]) -> Output {
    Command::new(bin())
        .arg("--config")
        .arg(&fx.config)
        .args(args)
        .current_dir(&fx.dir)
        .env_remove("TYPESAFE_API_KEY")
        .env_remove("TYPESAFE_JEV_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn run_fake_harness_json_result() {
    let fx = fixture();
    let out = run(
        &fx,
        &["run", "--harness", "fake", "--json", "hello; rm -rf /"],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["harness"], "fake");
    assert_eq!(v["model"], "fake-model-1");
    assert_eq!(v["exit_code"], 0);
    assert_eq!(v["timed_out"], false);
    let stdout = v["stdout"].as_str().unwrap();
    assert!(stdout.contains("FAKE-AGENT-OUTPUT"));
    // Prompt arrived as exactly one argv element, unsplit by any shell.
    assert!(stdout.contains("ARG:hello; rm -rf /"), "stdout: {stdout}");
    assert!(v["stderr"].as_str().unwrap().contains("some stderr"));
    // No JEV key in env => explicit rules-only fallback flag.
    assert_eq!(v["jev"]["status"], "rules_only_fallback");
}

#[test]
fn dry_run_spawns_nothing() {
    let fx = fixture();
    let out = run(
        &fx,
        &[
            "run",
            "--harness",
            "claude",
            "--dry-run",
            "--json",
            "explain this repo",
        ],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["argv"],
        serde_json::json!(["claude", "-p", "explain this repo"])
    );
    assert_eq!(v["exit_code"], serde_json::Value::Null);
    assert_eq!(v["jev"]["status"], "not_scored");
}

#[test]
fn timeout_kills_child() {
    let fx = fixture();
    let out = run(
        &fx,
        &[
            "run",
            "--harness",
            "slow",
            "--timeout",
            "1",
            "--json",
            "take forever",
        ],
    );
    assert_eq!(out.status.code(), Some(124));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["timed_out"], true);
    assert_eq!(v["exit_code"], serde_json::Value::Null);
}

#[test]
fn race_and_route_and_doctor() {
    let fx = fixture();

    let out = run(&fx, &["race", "--harnesses", "fake,fake", "--json", "hi"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 2);

    // Route without a JEV key: rules-only fallback, still recommends.
    let out = run(
        &fx,
        &["route", "--candidates", "fake,codex", "--json", "fix a bug"],
    );
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["source"], "rules-only fallback");
    assert!(["fake", "codex"].contains(&v["recommended_harness"].as_str().unwrap()));

    let out = run(&fx, &["doctor", "--json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let names: Vec<&str> = v["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["harness"].as_str().unwrap())
        .collect();
    for expected in [
        "hermes", "opencode", "kilocode", "claude", "codex", "aider", "goose", "fake",
    ] {
        assert!(names.contains(&expected), "doctor missing {expected}");
    }
    assert_eq!(v["jev"]["key_present"], false);
}

#[test]
fn unknown_harness_is_usage_error() {
    let fx = fixture();
    let out = run(&fx, &["run", "--harness", "nope", "hi"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown harness"));
}
