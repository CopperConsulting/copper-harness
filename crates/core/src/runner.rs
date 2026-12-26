//! Child-process execution with timeout, and the normalized result type.

use crate::adapter::Invocation;
use crate::jev::JevOutcome;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Normalized result for every harness kind (CLI, API, dry-run).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub harness: String,
    pub model: Option<String>,
    /// `None` when the process was killed (timeout) or never spawned.
    pub exit_code: Option<i32>,
    pub duration_ms: u128,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    /// The exact argv that was (or would be) spawned. Empty for API runs.
    pub argv: Vec<String>,
    pub notes: Vec<String>,
    /// JEV scoring outcome, or an explicit rules-only fallback flag.
    pub jev: JevOutcome,
}

impl RunResult {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0) && !self.timed_out
    }
}

/// Spawn argv[0] with argv[1..], stdin closed, capture stdout/stderr,
/// kill the child if it exceeds `timeout`. No shell is ever involved.
pub fn run_invocation(
    harness: &str,
    model: Option<String>,
    inv: &Invocation,
    cwd: Option<&str>,
    timeout: Duration,
) -> RunResult {
    let start = Instant::now();
    let base = |exit_code, stdout, stderr, timed_out| RunResult {
        harness: harness.to_string(),
        model: model.clone(),
        exit_code,
        duration_ms: start.elapsed().as_millis(),
        stdout,
        stderr,
        timed_out,
        argv: inv.argv.clone(),
        notes: inv.notes.clone(),
        jev: JevOutcome::not_scored("scoring not run"),
    };

    let mut cmd = Command::new(&inv.argv[0]);
    cmd.args(&inv.argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .envs(&inv.env);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return base(
                None,
                String::new(),
                format!("failed to spawn {}: {e}", inv.argv[0]),
                false,
            );
        }
    };

    // Drain pipes on threads so a chatty child can't deadlock on a full pipe.
    // Results come back over channels with a grace timeout: if the child is
    // killed but a grandchild still holds the pipe open, we must not block
    // forever waiting for EOF.
    let (tx, rx) = std::sync::mpsc::channel::<(bool, String)>();
    let mut out_pipe = child.stdout.take().expect("stdout piped");
    let mut err_pipe = child.stderr.take().expect("stderr piped");
    let tx_out = tx.clone();
    std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = out_pipe.read_to_string(&mut buf);
        let _ = tx_out.send((true, buf));
    });
    std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = err_pipe.read_to_string(&mut buf);
        let _ = tx.send((false, buf));
    });

    let deadline = start + timeout;
    let (exit_code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break (None, true);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                return base(None, String::new(), format!("wait failed: {e}"), false);
            }
        }
    };

    let grace = if timed_out {
        Duration::from_secs(1)
    } else {
        Duration::from_secs(5)
    };
    let (mut stdout, mut stderr) = (String::new(), String::new());
    for _ in 0..2 {
        match rx.recv_timeout(grace) {
            Ok((true, text)) => stdout = text,
            Ok((false, text)) => stderr = text,
            Err(_) => break,
        }
    }
    if timed_out {
        stderr.push_str(&format!(
            "\n[copper-harness] killed after {}s timeout",
            timeout.as_secs()
        ));
    }
    base(exit_code, stdout, stderr, timed_out)
}

/// Is `command` resolvable on PATH (or an existing path)?
pub fn which(command: &str) -> Option<String> {
    if command.contains('/') {
        let p = std::path::Path::new(command);
        return p.exists().then(|| command.to_string());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate.display().to_string());
        }
    }
    None
}

/// Probe `<command> --version` (or config override), short timeout.
pub fn probe_version(command: &str, version_args: &[String]) -> Option<String> {
    let inv = Invocation {
        argv: std::iter::once(command.to_string())
            .chain(version_args.iter().cloned())
            .collect(),
        env: Default::default(),
        notes: Vec::new(),
    };
    let result = run_invocation("doctor", None, &inv, None, Duration::from_secs(10));
    let text = if result.stdout.trim().is_empty() {
        result.stderr
    } else {
        result.stdout
    };
    let first = text.lines().next()?.trim().to_string();
    (!first.is_empty()).then_some(first)
}
