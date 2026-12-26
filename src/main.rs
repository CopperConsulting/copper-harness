//! copper-harness CLI: a harness of harnesses.
//!
//! Exit codes: child exit code on harness failure; 124 on timeout;
//! 3 when the run succeeded but the JEV quality gate failed; 2 on usage /
//! config errors; 0 otherwise.

use clap::{Parser, Subcommand};
use copper_harness::adapter::{self, HarnessSpec, RunRequest};
use copper_harness::api;
use copper_harness::config::Config;
use copper_harness::jev::{JevClient, JevOutcome};
use copper_harness::runner::{self, RunResult};
use std::io::Read;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "copper-harness",
    version,
    about = "Harness of harnesses: one-shot prompts to CLI coding agents + APIs, JEV-routed/scored"
)]
struct Cli {
    /// Config file (default: ~/.config/copper-harness/config.toml, then ./copper-harness.toml)
    #[arg(long, global = true)]
    config: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show which harnesses are installed, with versions
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// List known harnesses (built-in, custom, api:*)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Run one prompt on one harness (or `auto` = JEV-routed)
    Run(RunArgs),
    /// Run the same prompt on several harnesses in parallel
    Race(RaceArgs),
    /// Ask JEV which harness fits this prompt (recommendation only, no run)
    Route {
        #[arg(long)]
        json: bool,
        /// Comma-separated candidate harnesses (default: installed + api:*)
        #[arg(long)]
        candidates: Option<String>,
        #[arg(long)]
        file: Option<String>,
        /// Prompt words; omit or use `-` to read stdin
        prompt: Vec<String>,
    },
}

#[derive(clap::Args)]
struct RunArgs {
    /// Harness name, `api:<name>`, or `auto` (JEV picks; rules-only fallback)
    #[arg(long)]
    harness: Option<String>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    cwd: Option<String>,
    /// Timeout in seconds (default from config, 600)
    #[arg(long)]
    timeout: Option<u64>,
    #[arg(long)]
    json: bool,
    /// Print the argv/endpoint that would run; spawn nothing
    #[arg(long)]
    dry_run: bool,
    /// Allow the harness's permission-bypass flag (dangerous; opt-in only)
    #[arg(long)]
    yolo: bool,
    /// Skip the post-run JEV quality score
    #[arg(long)]
    no_jev_score: bool,
    #[arg(long)]
    file: Option<String>,
    /// Prompt words; omit or use `-` to read stdin
    prompt: Vec<String>,
}

#[derive(clap::Args)]
struct RaceArgs {
    /// Comma-separated harness names, e.g. codex,claude,api:local
    #[arg(long)]
    harnesses: String,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    cwd: Option<String>,
    #[arg(long)]
    timeout: Option<u64>,
    #[arg(long)]
    json: bool,
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    yolo: bool,
    #[arg(long)]
    no_jev_score: bool,
    /// Report only the fastest successful run instead of all results
    #[arg(long)]
    first_success: bool,
    #[arg(long)]
    file: Option<String>,
    prompt: Vec<String>,
}

fn read_prompt(words: &[String], file: &Option<String>) -> Result<String, String> {
    if let Some(path) = file {
        return std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read prompt file {path}: {e}"));
    }
    let joined = words.join(" ");
    if joined.is_empty() || joined == "-" {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("cannot read stdin: {e}"))?;
        if buf.trim().is_empty() {
            return Err("empty prompt (pass words, --file, or pipe stdin)".into());
        }
        return Ok(buf);
    }
    Ok(joined)
}

/// Harnesses usable right now: installed CLIs + configured api endpoints.
fn available(specs: &[HarnessSpec]) -> Vec<String> {
    specs
        .iter()
        .filter(|s| s.name.starts_with("api:") || runner::which(&s.command).is_some())
        .map(|s| s.name.clone())
        .collect()
}

/// Rules-only routing preference when JEV is unavailable.
const FALLBACK_ORDER: [&str; 7] = [
    "codex", "claude", "opencode", "kilocode", "hermes", "goose", "aider",
];

fn rules_pick(candidates: &[String]) -> Option<String> {
    for name in FALLBACK_ORDER {
        if candidates.iter().any(|c| c == name) {
            return Some(name.to_string());
        }
    }
    candidates.first().cloned()
}

/// Resolve `auto` via JEV, falling back to rules with an explicit flag.
/// Returns (harness, routing note).
fn resolve_auto(
    config: &Config,
    specs: &[HarnessSpec],
    prompt: &str,
) -> Result<(String, String), String> {
    let candidates = available(specs);
    if candidates.is_empty() {
        return Err(
            "no harness available: no CLI coder on PATH and no [api.*] endpoint configured; run `copper-harness doctor`"
                .into(),
        );
    }
    if !config.jev.enabled {
        let pick = rules_pick(&candidates).unwrap();
        return Ok((
            pick,
            "routing: rules-only fallback (JEV disabled in config)".into(),
        ));
    }
    let jev = JevClient::from_config(&config.jev);
    match jev.route(prompt, &candidates) {
        Ok(decision) => Ok((
            decision.harness.clone(),
            format!(
                "routing: JEV chose {} (confidence {})",
                decision.harness,
                decision
                    .confidence
                    .map(|c| format!("{c:.2}"))
                    .unwrap_or_else(|| "n/a".into())
            ),
        )),
        Err(e) => {
            let pick = rules_pick(&candidates).unwrap();
            Ok((
                pick.clone(),
                format!("routing: rules-only fallback ({e}); picked {pick}"),
            ))
        }
    }
}

struct ExecOpts {
    model: Option<String>,
    cwd: Option<String>,
    timeout: Duration,
    yolo: bool,
    dry_run: bool,
    score: bool,
}

fn execute(
    config: &Config,
    specs: &[HarnessSpec],
    name: &str,
    prompt: &str,
    opts: &ExecOpts,
) -> Result<RunResult, String> {
    let spec = adapter::find(specs, name).ok_or_else(|| {
        let known: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
        format!("unknown harness '{name}'; known: {}", known.join(", "))
    })?;

    let mut result = if let Some(api_name) = name.strip_prefix("api:") {
        let cfg = config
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
            api::run_api(name, cfg, opts.model.as_deref(), prompt, opts.timeout)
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
            runner::run_invocation(name, model, &inv, opts.cwd.as_deref(), opts.timeout)
        }
    };

    if opts.score && !opts.dry_run {
        if config.jev.enabled && config.jev.score_runs {
            let jev = JevClient::from_config(&config.jev);
            result.jev = jev.score_run(prompt, &result.stdout, result.success());
        } else {
            result.jev = JevOutcome::not_scored("JEV scoring disabled in config");
        }
    } else if !opts.dry_run {
        result.jev = JevOutcome::not_scored("--no-jev-score");
    }
    Ok(result)
}

fn print_result(result: &RunResult, json: bool) {
    if json {
        println!("{}", serde_json::to_string_pretty(result).unwrap());
        return;
    }
    print!("{}", result.stdout);
    if !result.stdout.is_empty() && !result.stdout.ends_with('\n') {
        println!();
    }
    if !result.stderr.trim().is_empty() {
        eprint!("{}", result.stderr);
        if !result.stderr.ends_with('\n') {
            eprintln!();
        }
    }
    for note in &result.notes {
        eprintln!("[copper-harness] {note}");
    }
    let jev_line = match &result.jev {
        JevOutcome::Scored {
            score,
            threshold,
            gate_pass,
            ..
        } => format!(
            "jev score {score:.2} (gate >={threshold:.2}: {})",
            if *gate_pass { "pass" } else { "FAIL" }
        ),
        JevOutcome::RulesOnlyFallback { reason } => {
            format!("jev: rules-only fallback ({reason})")
        }
        JevOutcome::NotScored { reason } => format!("jev: not scored ({reason})"),
    };
    eprintln!(
        "[copper-harness] {} exit={} {}ms{}; {}",
        result.harness,
        result
            .exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "none".into()),
        result.duration_ms,
        if result.timed_out { " TIMED OUT" } else { "" },
        jev_line
    );
    if !result.argv.is_empty() {
        eprintln!("[copper-harness] argv: {:?}", result.argv);
    }
}

fn exit_code_for(result: &RunResult, dry_run: bool) -> i32 {
    if dry_run {
        return 0;
    }
    if result.timed_out {
        return 124;
    }
    match result.exit_code {
        Some(0) => match &result.jev {
            JevOutcome::Scored {
                gate_pass: false, ..
            } => 3,
            _ => 0,
        },
        Some(code) => code,
        None => 1,
    }
}

fn main() {
    let cli = Cli::parse();
    let config = match Config::load(cli.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            std::process::exit(2);
        }
    };
    let specs = adapter::registry(&config);

    let code = match cli.command {
        Command::Doctor { json } => cmd_doctor(&config, &specs, json),
        Command::List { json } => cmd_list(&specs, json),
        Command::Run(args) => cmd_run(&config, &specs, args),
        Command::Race(args) => cmd_race(&config, &specs, args),
        Command::Route {
            json,
            candidates,
            file,
            prompt,
        } => cmd_route(&config, &specs, json, candidates, &file, &prompt),
    };
    std::process::exit(code);
}

fn cmd_doctor(config: &Config, specs: &[HarnessSpec], json: bool) -> i32 {
    let jev = JevClient::from_config(&config.jev);
    let mut rows = Vec::new();
    for spec in specs {
        if spec.name.starts_with("api:") {
            let api_name = spec.name.strip_prefix("api:").unwrap();
            let cfg = &config.api[api_name];
            rows.push(serde_json::json!({
                "harness": spec.name,
                "kind": "api",
                "installed": true,
                "detail": format!("{} model={} key_env={}",
                    cfg.base_url,
                    cfg.model.as_deref().unwrap_or("(unset)"),
                    cfg.api_key_env.as_deref().unwrap_or("(none)")),
                "verification": spec.verification.label(),
            }));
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
        rows.push(serde_json::json!({
            "harness": spec.name,
            "kind": if spec.is_custom() { "custom" } else { "cli" },
            "command": spec.command,
            "installed": path.is_some(),
            "path": path,
            "version": version,
            "verification": spec.verification.label(),
            "source": spec.source,
        }));
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "harnesses": rows,
                "jev": {
                    "enabled": config.jev.enabled,
                    "key_present": jev.has_key(),
                    "threshold": config.jev.threshold,
                    "endpoint": config.jev.endpoint,
                    "model": config.jev.model,
                }
            }))
            .unwrap()
        );
    } else {
        for row in &rows {
            let mark = if row["installed"].as_bool().unwrap_or(false) {
                "OK  "
            } else {
                "MISS"
            };
            let detail = row["version"]
                .as_str()
                .or_else(|| row["detail"].as_str())
                .unwrap_or("");
            println!(
                "{mark} {:<14} {:<28} {} [{}]",
                row["harness"].as_str().unwrap_or(""),
                row["command"].as_str().unwrap_or(""),
                detail,
                row["verification"].as_str().unwrap_or("")
            );
        }
        println!(
            "JEV: enabled={} key_present={} threshold={:.2} model={} (key value never shown)",
            config.jev.enabled,
            jev.has_key(),
            config.jev.threshold,
            config.jev.model
        );
    }
    0
}

fn cmd_list(specs: &[HarnessSpec], json: bool) -> i32 {
    if json {
        let rows: Vec<_> = specs
            .iter()
            .map(|s| {
                serde_json::json!({
                    "harness": s.name,
                    "command": s.command,
                    "description": s.description,
                    "verification": s.verification.label(),
                    "source": s.source,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
    } else {
        for s in specs {
            println!(
                "{:<14} {} [{}]",
                s.name,
                s.description,
                s.verification.label()
            );
        }
        println!(
            "{:<14} JEV picks among installed harnesses (rules-only fallback flagged)",
            "auto"
        );
    }
    0
}

fn cmd_run(config: &Config, specs: &[HarnessSpec], args: RunArgs) -> i32 {
    let prompt = match read_prompt(&args.prompt, &args.file) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    let wanted = args
        .harness
        .clone()
        .unwrap_or_else(|| config.defaults.harness.clone());
    let (name, routing_note) = if wanted == "auto" {
        match resolve_auto(config, specs, &prompt) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("error: {e}");
                return 2;
            }
        }
    } else {
        (wanted, String::new())
    };
    let opts = ExecOpts {
        model: args.model.clone(),
        cwd: args.cwd.clone(),
        timeout: Duration::from_secs(args.timeout.unwrap_or(config.defaults.timeout_secs)),
        yolo: args.yolo,
        dry_run: args.dry_run,
        score: !args.no_jev_score,
    };
    match execute(config, specs, &name, &prompt, &opts) {
        Ok(mut result) => {
            if !routing_note.is_empty() {
                result.notes.insert(0, routing_note);
            }
            print_result(&result, args.json);
            exit_code_for(&result, args.dry_run)
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}

fn cmd_race(config: &Config, specs: &[HarnessSpec], args: RaceArgs) -> i32 {
    let prompt = match read_prompt(&args.prompt, &args.file) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    let names: Vec<String> = args
        .harnesses
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if names.is_empty() {
        eprintln!("error: --harnesses needs at least one name");
        return 2;
    }
    let timeout = Duration::from_secs(args.timeout.unwrap_or(config.defaults.timeout_secs));

    // One thread per harness; results collected in completion order.
    let (tx, rx) = std::sync::mpsc::channel::<Result<RunResult, String>>();
    for name in &names {
        let tx = tx.clone();
        let config = config.clone();
        let specs = specs.to_vec();
        let name = name.clone();
        let prompt = prompt.clone();
        let opts = ExecOpts {
            model: args.model.clone(),
            cwd: args.cwd.clone(),
            timeout,
            yolo: args.yolo,
            dry_run: args.dry_run,
            score: !args.no_jev_score,
        };
        std::thread::spawn(move || {
            let _ = tx.send(execute(&config, &specs, &name, &prompt, &opts));
        });
    }
    drop(tx);
    let mut results: Vec<RunResult> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for item in rx {
        match item {
            Ok(r) => results.push(r),
            Err(e) => errors.push(e),
        }
    }
    for e in &errors {
        eprintln!("error: {e}");
    }

    if args.first_success {
        if let Some(winner) = results.iter().find(|r| r.success()) {
            print_result(winner, args.json);
            return exit_code_for(winner, args.dry_run);
        }
        eprintln!("[copper-harness] race: no successful run");
        if args.json {
            println!("{}", serde_json::to_string_pretty(&results).unwrap());
        } else {
            for r in &results {
                print_result(r, false);
            }
        }
        return 1;
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&results).unwrap());
    } else {
        for r in &results {
            println!("===== {} =====", r.harness);
            print_result(r, false);
        }
    }
    if results.iter().any(|r| r.success()) {
        0
    } else {
        1
    }
}

fn cmd_route(
    config: &Config,
    specs: &[HarnessSpec],
    json: bool,
    candidates: Option<String>,
    file: &Option<String>,
    prompt_words: &[String],
) -> i32 {
    let prompt = match read_prompt(prompt_words, file) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    let candidates: Vec<String> = match candidates {
        Some(list) => list
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        None => available(specs),
    };
    if candidates.is_empty() {
        eprintln!("error: no candidate harnesses (none installed, no api:* configured)");
        return 2;
    }

    let (harness, source, detail) = if !config.jev.enabled {
        (
            rules_pick(&candidates).unwrap(),
            "rules-only fallback",
            "JEV disabled in config".to_string(),
        )
    } else {
        let jev = JevClient::from_config(&config.jev);
        match jev.route(&prompt, &candidates) {
            Ok(d) => (
                d.harness.clone(),
                "jev",
                format!(
                    "confidence {} probabilities {}",
                    d.confidence
                        .map(|c| format!("{c:.2}"))
                        .unwrap_or_else(|| "n/a".into()),
                    d.probabilities
                ),
            ),
            Err(e) => (rules_pick(&candidates).unwrap(), "rules-only fallback", e),
        }
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "recommended_harness": harness,
                "source": source,
                "detail": detail,
                "candidates": candidates,
                "note": "recommendation only; JEV never approves critical actions",
            }))
            .unwrap()
        );
    } else {
        println!("recommended: {harness} ({source}; {detail})");
        println!("candidates: {}", candidates.join(", "));
    }
    0
}
