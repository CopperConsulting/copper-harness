//! copper-harness CLI: a harness of harnesses.
//!
//! Thin shell over `copper_harness::service::Service` (shared with the TUI
//! and API server). Exit codes: child exit code on harness failure; 124 on
//! timeout; 3 when the run succeeded but the JEV quality gate failed; 2 on
//! usage / config errors; 0 otherwise.

use clap::{Parser, Subcommand};
use copper_harness::config::Config;
use copper_harness::jev::JevOutcome;
use copper_harness::runner::RunResult;
use copper_harness::service::{RunOptions, Service};
use std::io::Read;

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
    /// Show recent run history (JSONL store)
    History {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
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
    let service = Service::new(config);

    let code = match cli.command {
        Command::Doctor { json } => cmd_doctor(&service, json),
        Command::List { json } => cmd_list(&service, json),
        Command::Run(args) => cmd_run(&service, args),
        Command::Race(args) => cmd_race(&service, args),
        Command::Route {
            json,
            candidates,
            file,
            prompt,
        } => cmd_route(&service, json, candidates, &file, &prompt),
        Command::History { json, limit } => cmd_history(&service, json, limit),
    };
    std::process::exit(code);
}

fn cmd_doctor(service: &Service, json: bool) -> i32 {
    let report = service.doctor();
    if json {
        // Preserve the v0.1 JSON shape (no null command/path/version keys
        // beyond what v0.1 emitted per kind).
        let rows: Vec<serde_json::Value> = report
            .harnesses
            .iter()
            .map(|h| {
                if h.kind == "api" {
                    serde_json::json!({
                        "harness": h.harness,
                        "kind": h.kind,
                        "installed": h.installed,
                        "detail": h.detail,
                        "verification": h.verification,
                    })
                } else {
                    serde_json::json!({
                        "harness": h.harness,
                        "kind": h.kind,
                        "command": h.command,
                        "installed": h.installed,
                        "path": h.path,
                        "version": h.version,
                        "verification": h.verification,
                        "source": h.source,
                    })
                }
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "harnesses": rows,
                "jev": {
                    "enabled": report.jev.enabled,
                    "key_present": report.jev.key_present,
                    "threshold": report.jev.threshold,
                    "endpoint": report.jev.endpoint,
                    "model": report.jev.model,
                }
            }))
            .unwrap()
        );
    } else {
        for h in &report.harnesses {
            let mark = if h.installed { "OK  " } else { "MISS" };
            let detail = h.version.as_deref().or(h.detail.as_deref()).unwrap_or("");
            println!(
                "{mark} {:<14} {:<28} {} [{}]",
                h.harness, h.command, detail, h.verification
            );
        }
        println!(
            "JEV: enabled={} key_present={} threshold={:.2} model={} (key value never shown)",
            report.jev.enabled, report.jev.key_present, report.jev.threshold, report.jev.model
        );
    }
    0
}

fn cmd_list(service: &Service, json: bool) -> i32 {
    let rows = service.list();
    if json {
        let rows: Vec<_> = rows
            .iter()
            .map(|s| {
                serde_json::json!({
                    "harness": s.harness,
                    "command": s.command,
                    "description": s.description,
                    "verification": s.verification,
                    "source": s.source,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows).unwrap());
    } else {
        for s in &rows {
            println!("{:<14} {} [{}]", s.harness, s.description, s.verification);
        }
        println!(
            "{:<14} JEV picks among installed harnesses (rules-only fallback flagged)",
            "auto"
        );
    }
    0
}

fn cmd_run(service: &Service, args: RunArgs) -> i32 {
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
        .unwrap_or_else(|| service.config().defaults.harness.clone());
    let opts = RunOptions {
        model: args.model.clone(),
        cwd: args.cwd.clone(),
        timeout_secs: args.timeout,
        yolo: args.yolo,
        dry_run: args.dry_run,
        score: !args.no_jev_score,
    };
    match service.run(&wanted, &prompt, &opts) {
        Ok(result) => {
            print_result(&result, args.json);
            exit_code_for(&result, args.dry_run)
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}

fn cmd_race(service: &Service, args: RaceArgs) -> i32 {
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
    let opts = RunOptions {
        model: args.model.clone(),
        cwd: args.cwd.clone(),
        timeout_secs: args.timeout,
        yolo: args.yolo,
        dry_run: args.dry_run,
        score: !args.no_jev_score,
    };
    let outcome = match service.race(&names, &prompt, &opts) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return 2;
        }
    };
    for e in &outcome.errors {
        eprintln!("error: {e}");
    }
    let results = &outcome.results;

    if args.first_success {
        if let Some(winner) = results.iter().find(|r| r.success()) {
            print_result(winner, args.json);
            return exit_code_for(winner, args.dry_run);
        }
        eprintln!("[copper-harness] race: no successful run");
        if args.json {
            println!("{}", serde_json::to_string_pretty(results).unwrap());
        } else {
            for r in results {
                print_result(r, false);
            }
        }
        return 1;
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(results).unwrap());
    } else {
        for r in results {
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
    service: &Service,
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
    let candidates: Option<Vec<String>> = candidates.map(|list| {
        list.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    });
    match service.route(&prompt, candidates) {
        Ok(outcome) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "recommended_harness": outcome.recommended_harness,
                        "source": outcome.source,
                        "detail": outcome.detail,
                        "candidates": outcome.candidates,
                        "note": outcome.note,
                    }))
                    .unwrap()
                );
            } else {
                println!(
                    "recommended: {} ({}; {})",
                    outcome.recommended_harness, outcome.source, outcome.detail
                );
                println!("candidates: {}", outcome.candidates.join(", "));
            }
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            2
        }
    }
}

fn cmd_history(service: &Service, json: bool, limit: usize) -> i32 {
    let entries = service.history(limit);
    if json {
        println!("{}", serde_json::to_string_pretty(&entries).unwrap());
    } else if entries.is_empty() {
        println!("no run history yet");
    } else {
        for e in &entries {
            let jev = match &e.jev {
                JevOutcome::Scored {
                    score, gate_pass, ..
                } => {
                    format!(
                        "jev {score:.2} {}",
                        if *gate_pass { "pass" } else { "FAIL" }
                    )
                }
                JevOutcome::RulesOnlyFallback { .. } => "jev fallback".to_string(),
                JevOutcome::NotScored { .. } => "jev n/a".to_string(),
            };
            println!(
                "{} {:<14} exit={} {}ms {} {}",
                e.ts_unix,
                e.harness,
                e.exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "none".into()),
                e.duration_ms,
                jev,
                e.prompt_preview.lines().next().unwrap_or("")
            );
        }
    }
    0
}
