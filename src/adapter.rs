//! CLI harness adapters: how to build a one-shot argv per tool.
//!
//! Every flag here was verified against official docs or local `--help`
//! (2026-12-25); Hermes and OpenCode were additionally live-verified
//! end-to-end on model-router the same day. Sources and status per
//! adapter are in the README's verification table. Permission
//! bypass flags are emitted only when `yolo` is true. Where a tool has no
//! documented bypass flag (Hermes), yolo is a documented no-op rather than
//! an invented flag.

use crate::config::{Config, HarnessConfig};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verification {
    /// Live one-shot run verified end-to-end; label carries date/version.
    LiveVerified(&'static str),
    /// Argv verified against the installed binary's `--help`; live run
    /// not completed (auth-blocked on the build VM).
    LocalHelp,
    /// Verified against documentation only; not live-tested.
    OfficialDocs,
    /// Defined entirely by user config; nothing to verify.
    Custom,
}

impl Verification {
    pub fn label(self) -> &'static str {
        match self {
            Verification::LiveVerified(label) => label,
            Verification::LocalHelp => {
                "verified: local --help (argv); live run auth-blocked on build VM"
            }
            Verification::OfficialDocs => "docs-only (not live-tested)",
            Verification::Custom => "custom (config-defined)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HarnessSpec {
    pub name: String,
    pub command: String,
    pub description: &'static str,
    pub verification: Verification,
    pub source: &'static str,
    /// Config override/custom definition, if any.
    pub config: Option<HarnessConfig>,
}

impl HarnessSpec {
    pub fn is_custom(&self) -> bool {
        self.verification == Verification::Custom
            || self.config.as_ref().is_some_and(|c| c.args.is_some())
    }
}

/// Built-in adapters. `command` is the default binary name.
fn builtins() -> Vec<HarnessSpec> {
    let mk = |name: &str,
              command: &str,
              description: &'static str,
              verification: Verification,
              source: &'static str| HarnessSpec {
        name: name.to_string(),
        command: command.to_string(),
        description,
        verification,
        source,
        config: None,
    };
    vec![
        mk(
            "hermes",
            "hermes",
            "Hermes Agent (Nous Research): hermes chat --oneshot -Q -q <prompt>",
            Verification::LiveVerified(
                "live-verified 2026-12-25 (Hermes Agent v1.0.6+247.g801eece on model-router)",
            ),
            "https://hermesagent.com/docs/reference/cli-commands",
        ),
        mk(
            "opencode",
            "opencode",
            "OpenCode: opencode run [--model provider/model] <prompt>",
            Verification::LiveVerified(
                "live-verified 2026-12-25 (opencode v2.6.6 on model-router)",
            ),
            "https://opencode.ai/docs/cli/commands",
        ),
        mk(
            "kilocode",
            "kilo",
            "Kilo Code CLI: kilo run [--model provider/model] <prompt> (legacy binary: kilocode)",
            Verification::OfficialDocs,
            "https://github.com/bl1nk-bot/bl1nk-studio-mcp/blob/HEAD/docs/kilo-cli-ref.md",
        ),
        mk(
            "claude",
            "claude",
            "Claude Code: claude -p <prompt> [--model M]",
            Verification::OfficialDocs,
            "https://code.claude.com/docs/en/cli-reference",
        ),
        mk(
            "codex",
            "codex",
            "Codex: codex exec [--model M] [-C DIR] <prompt>",
            Verification::LocalHelp,
            "local: codex exec --help (codex-cli 0.164.0-alpha.9)",
        ),
        mk(
            "aider",
            "aider",
            "Aider: aider --message <prompt> [--model M]",
            Verification::OfficialDocs,
            "https://computingforgeeks.com/aider-cheat-sheet/",
        ),
        mk(
            "goose",
            "goose",
            "Goose: goose run --no-session -t <prompt> [--model M]",
            Verification::OfficialDocs,
            "https://goose-docs.ai/docs/guides/running-tasks/",
        ),
    ]
}

/// All known harnesses: built-ins with config overrides applied, plus
/// config-defined custom harnesses, plus `api:<name>` endpoints.
pub fn registry(config: &Config) -> Vec<HarnessSpec> {
    let mut specs = builtins();
    for spec in &mut specs {
        if let Some(hc) = config.harnesses.get(&spec.name) {
            if let Some(cmd) = &hc.command {
                spec.command = cmd.clone();
            }
            spec.config = Some(hc.clone());
        }
    }
    let builtin_names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
    for (name, hc) in &config.harnesses {
        if !builtin_names.contains(name) {
            specs.push(HarnessSpec {
                name: name.clone(),
                command: hc.command.clone().unwrap_or_else(|| name.clone()),
                description: "custom command (config-defined argv template)",
                verification: Verification::Custom,
                source: "config",
                config: Some(hc.clone()),
            });
        }
    }
    for name in config.api.keys() {
        specs.push(HarnessSpec {
            name: format!("api:{name}"),
            command: String::new(),
            description: "OpenAI-compatible chat completions endpoint",
            verification: Verification::Custom,
            source: "config",
            config: None,
        });
    }
    specs
}

pub fn find<'a>(specs: &'a [HarnessSpec], name: &str) -> Option<&'a HarnessSpec> {
    specs.iter().find(|s| s.name == name)
}

#[derive(Debug, Clone)]
pub struct RunRequest {
    pub prompt: String,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub yolo: bool,
}

/// A fully-built child invocation: argv array + extra env. Never a shell string.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Notes surfaced in the result (e.g. yolo unsupported for this tool).
    pub notes: Vec<String>,
}

/// Build the argv for a CLI harness. API harnesses don't come through here.
pub fn build_invocation(spec: &HarnessSpec, req: &RunRequest) -> Result<Invocation, String> {
    let cfg = spec.config.clone().unwrap_or_default();
    let model = req.model.clone().or_else(|| cfg.model.clone());
    let mut notes = Vec::new();
    let mut env = cfg.env.clone();

    // Config argv template replaces built-in construction entirely.
    if let Some(template) = &cfg.args {
        let argv = expand_template(&spec.command, template, req, model.as_deref());
        return Ok(Invocation { argv, env, notes });
    }
    if spec.verification == Verification::Custom {
        return Err(format!(
            "custom harness '{}' needs `args = [...]` in config (argv template with {{prompt}})",
            spec.name
        ));
    }

    let p = req.prompt.clone();
    let mut argv: Vec<String> = vec![spec.command.clone()];
    match spec.name.as_str() {
        "hermes" => {
            argv.extend(["chat".into(), "--oneshot".into(), "-Q".into()]);
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            argv.extend(["-q".into(), p]);
            if req.yolo {
                notes
                    .push("hermes: no documented permission-bypass flag; --yolo is a no-op".into());
            }
        }
        "opencode" => {
            argv.push("run".into());
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            if req.yolo {
                argv.push("--auto".into());
            }
            argv.push(p);
        }
        "kilocode" => {
            argv.push("run".into());
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            if req.yolo {
                argv.push("--auto".into());
            }
            argv.push(p);
        }
        "claude" => {
            argv.push("-p".into());
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            if req.yolo {
                argv.push("--dangerously-skip-permissions".into());
            }
            argv.push(p);
        }
        "codex" => {
            argv.push("exec".into());
            argv.push("--skip-git-repo-check".into());
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            if let Some(cwd) = &req.cwd {
                argv.extend(["-C".into(), cwd.clone()]);
            }
            if req.yolo {
                argv.push("--dangerously-bypass-approvals-and-sandbox".into());
            }
            argv.push(p);
        }
        "aider" => {
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            if req.yolo {
                argv.push("--yes-always".into());
            }
            argv.extend(["--message".into(), p]);
        }
        "goose" => {
            argv.extend(["run".into(), "--no-session".into()]);
            if let Some(m) = &model {
                argv.extend(["--model".into(), m.clone()]);
            }
            argv.extend(["-t".into(), p]);
            // Goose's documented default mode is autonomous ("auto").
            // Without --yolo we ask it to approve tool use instead; in a
            // non-interactive run that means unapproved actions don't run.
            // This env var is from third-party docs, not yet verified
            // against an installed goose (see README).
            if !req.yolo {
                env.entry("GOOSE_MODE".into())
                    .or_insert_with(|| "approve".into());
                notes.push(
                    "goose: GOOSE_MODE=approve set (no --yolo); unverified against installed goose"
                        .into(),
                );
            }
        }
        other => return Err(format!("unknown harness '{other}'")),
    }
    argv.extend(cfg.extra_args.iter().cloned());
    Ok(Invocation { argv, env, notes })
}

/// Expand a config argv template. Placeholders: `{prompt}`, `{model}`,
/// `{cwd}`. An arg that is exactly `{model}`/`{cwd}` is dropped when the
/// value is absent; embedded placeholders expand to empty. If no arg
/// contains `{prompt}`, the prompt is appended as the last argument.
fn expand_template(
    command: &str,
    template: &[String],
    req: &RunRequest,
    model: Option<&str>,
) -> Vec<String> {
    let mut argv = vec![command.to_string()];
    let mut saw_prompt = false;
    for arg in template {
        if arg == "{model}" && model.is_none() {
            continue;
        }
        if arg == "{cwd}" && req.cwd.is_none() {
            continue;
        }
        if arg.contains("{prompt}") {
            saw_prompt = true;
        }
        argv.push(
            arg.replace("{prompt}", &req.prompt)
                .replace("{model}", model.unwrap_or(""))
                .replace("{cwd}", req.cwd.as_deref().unwrap_or("")),
        );
    }
    if !saw_prompt {
        argv.push(req.prompt.clone());
    }
    argv
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn spec(name: &str) -> HarnessSpec {
        registry(&Config::default())
            .into_iter()
            .find(|s| s.name == name)
            .unwrap()
    }

    fn req(yolo: bool) -> RunRequest {
        RunRequest {
            prompt: "fix the bug; rm -rf /".into(),
            model: Some("some/model".into()),
            cwd: Some("/tmp/proj".into()),
            yolo,
        }
    }

    #[test]
    fn argv_per_adapter_no_yolo() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            (
                "hermes",
                vec![
                    "hermes",
                    "chat",
                    "--oneshot",
                    "-Q",
                    "--model",
                    "some/model",
                    "-q",
                    "fix the bug; rm -rf /",
                ],
            ),
            (
                "opencode",
                vec![
                    "opencode",
                    "run",
                    "--model",
                    "some/model",
                    "fix the bug; rm -rf /",
                ],
            ),
            (
                "kilocode",
                vec![
                    "kilo",
                    "run",
                    "--model",
                    "some/model",
                    "fix the bug; rm -rf /",
                ],
            ),
            (
                "claude",
                vec![
                    "claude",
                    "-p",
                    "--model",
                    "some/model",
                    "fix the bug; rm -rf /",
                ],
            ),
            (
                "codex",
                vec![
                    "codex",
                    "exec",
                    "--skip-git-repo-check",
                    "--model",
                    "some/model",
                    "-C",
                    "/tmp/proj",
                    "fix the bug; rm -rf /",
                ],
            ),
            (
                "aider",
                vec![
                    "aider",
                    "--model",
                    "some/model",
                    "--message",
                    "fix the bug; rm -rf /",
                ],
            ),
            (
                "goose",
                vec![
                    "goose",
                    "run",
                    "--no-session",
                    "--model",
                    "some/model",
                    "-t",
                    "fix the bug; rm -rf /",
                ],
            ),
        ];
        for (name, expected) in cases {
            let inv = build_invocation(&spec(name), &req(false)).unwrap();
            assert_eq!(inv.argv, expected, "{name}");
            // Prompt is exactly one argv element: no shell splitting.
            assert_eq!(inv.argv.iter().filter(|a| a.contains("rm -rf")).count(), 1);
        }
    }

    #[test]
    fn yolo_flags_only_with_yolo() {
        let bypass = [
            "--auto",
            "--dangerously-skip-permissions",
            "--dangerously-bypass-approvals-and-sandbox",
            "--yes-always",
        ];
        for name in [
            "hermes", "opencode", "kilocode", "claude", "codex", "aider", "goose",
        ] {
            let safe = build_invocation(&spec(name), &req(false)).unwrap();
            for flag in bypass {
                assert!(!safe.argv.iter().any(|a| a == flag), "{name} leaked {flag}");
            }
        }
        assert!(build_invocation(&spec("opencode"), &req(true))
            .unwrap()
            .argv
            .contains(&"--auto".into()));
        assert!(build_invocation(&spec("kilocode"), &req(true))
            .unwrap()
            .argv
            .contains(&"--auto".into()));
        assert!(build_invocation(&spec("claude"), &req(true))
            .unwrap()
            .argv
            .contains(&"--dangerously-skip-permissions".into()));
        assert!(build_invocation(&spec("codex"), &req(true))
            .unwrap()
            .argv
            .contains(&"--dangerously-bypass-approvals-and-sandbox".into()));
        assert!(build_invocation(&spec("aider"), &req(true))
            .unwrap()
            .argv
            .contains(&"--yes-always".into()));
        // Hermes: yolo is a noted no-op, never an invented flag.
        let h = build_invocation(&spec("hermes"), &req(true)).unwrap();
        assert!(h.notes.iter().any(|n| n.contains("no-op")));
        // Goose: approve mode unless yolo.
        let g = build_invocation(&spec("goose"), &req(false)).unwrap();
        assert_eq!(g.env.get("GOOSE_MODE").map(String::as_str), Some("approve"));
        let g = build_invocation(&spec("goose"), &req(true)).unwrap();
        assert!(!g.env.contains_key("GOOSE_MODE"));
    }

    #[test]
    fn model_omitted_when_unset() {
        let mut r = req(false);
        r.model = None;
        let inv = build_invocation(&spec("claude"), &r).unwrap();
        assert_eq!(inv.argv, vec!["claude", "-p", "fix the bug; rm -rf /"]);
    }

    #[test]
    fn custom_template_expansion() {
        let config = Config::parse(
            r#"
            [harnesses.mytool]
            command = "mytool"
            args = ["run", "--model", "{model}", "--dir={cwd}", "{prompt}"]
            "#,
        )
        .unwrap();
        let specs = registry(&config);
        let s = find(&specs, "mytool").unwrap();
        let inv = build_invocation(s, &req(false)).unwrap();
        assert_eq!(
            inv.argv,
            vec![
                "mytool",
                "run",
                "--model",
                "some/model",
                "--dir=/tmp/proj",
                "fix the bug; rm -rf /"
            ]
        );
        // No model/cwd: bare placeholders dropped, embedded expand empty.
        let mut r = req(false);
        r.model = None;
        r.cwd = None;
        let inv = build_invocation(s, &r).unwrap();
        assert_eq!(
            inv.argv,
            vec![
                "mytool",
                "run",
                "--model",
                "--dir=",
                "fix the bug; rm -rf /"
            ]
        );
    }

    #[test]
    fn template_without_prompt_appends_it() {
        let config =
            Config::parse("[harnesses.t]\ncommand = \"t\"\nargs = [\"--auto\"]\n").unwrap();
        let specs = registry(&config);
        let inv = build_invocation(find(&specs, "t").unwrap(), &req(false)).unwrap();
        assert_eq!(inv.argv.last().unwrap(), "fix the bug; rm -rf /");
    }

    #[test]
    fn config_overrides_builtin_command_and_args() {
        // Legacy Kilo Code binary + autonomous-mode argv.
        let config = Config::parse(
            "[harnesses.kilocode]\ncommand = \"kilocode\"\nargs = [\"--auto\", \"{prompt}\"]\n",
        )
        .unwrap();
        let specs = registry(&config);
        let inv = build_invocation(find(&specs, "kilocode").unwrap(), &req(false)).unwrap();
        assert_eq!(
            inv.argv,
            vec!["kilocode", "--auto", "fix the bug; rm -rf /"]
        );
    }

    #[test]
    fn custom_without_args_is_an_error() {
        let config = Config::parse("[harnesses.t]\ncommand = \"t\"\n").unwrap();
        let specs = registry(&config);
        assert!(build_invocation(find(&specs, "t").unwrap(), &req(false)).is_err());
    }
}
