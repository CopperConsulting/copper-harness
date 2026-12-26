//! copper-harness-server: HTTP API over the copper-harness core service.
//!
//! Security: this server executes commands. A bearer token from the
//! `COPPER_HARNESS_TOKEN` environment variable is required for every
//! `/api/*` route except `GET /api/health`. If the variable is unset the
//! server refuses to start (exit 2) — there is no generated/default token.
//! `--no-auth` disables auth for local development only and is accepted
//! solely with a loopback `--bind`; `--no-auth` with a non-loopback bind,
//! or any non-loopback bind without a token, is always refused.

use clap::Parser;
use copper_harness::config::Config;
use copper_harness::service::Service;
use copper_harness_server::{build_router, canonical_dir, resolve_auth, ServerConfig};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "copper-harness-server",
    version,
    about = "API server for copper-harness (executes harness commands; token required)",
    long_about = "API server for copper-harness.\n\n\
        SECURITY: this server executes commands. Set COPPER_HARNESS_TOKEN to a long \
        random secret; every /api/* route except GET /api/health requires \
        'Authorization: Bearer <token>'. If COPPER_HARNESS_TOKEN is unset the server \
        refuses to start (exit 2). --no-auth disables auth for local development only \
        and is accepted solely with a loopback --bind; non-loopback binds always \
        require a token. Request yolo=true is rejected (403) unless --allow-yolo is \
        given. Run working directories must stay inside --allow-root (default: server \
        cwd)."
)]
struct Args {
    /// Address to bind, e.g. 127.0.0.1:8787
    #[arg(long, default_value = "127.0.0.1:8787")]
    bind: SocketAddr,

    /// Path to copper-harness config TOML (default: standard search paths)
    #[arg(long)]
    config: Option<String>,

    /// Allow requests with yolo=true (permission-bypass harness flags)
    #[arg(long)]
    allow_yolo: bool,

    /// Directory runs may execute in (repeatable; default: server cwd).
    /// Requested cwd must canonicalize inside one of these roots.
    #[arg(long = "allow-root")]
    allow_roots: Vec<PathBuf>,

    /// Frontend dist directory to serve (default: frontend/dist relative
    /// to cwd, then ../frontend/dist relative to the executable).
    /// Missing directory = API-only mode.
    #[arg(long)]
    frontend_dir: Option<PathBuf>,

    /// Disable bearer auth. LOOPBACK BINDS ONLY; refused otherwise.
    #[arg(long)]
    no_auth: bool,
}

fn fail(message: &str) -> ExitCode {
    eprintln!("copper-harness-server: error: {message}");
    ExitCode::from(2)
}

fn resolve_frontend(explicit: Option<PathBuf>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = explicit {
        candidates.push(dir);
    } else {
        candidates.push(PathBuf::from("frontend/dist"));
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                candidates.push(parent.join("../frontend/dist"));
            }
        }
    }
    for candidate in &candidates {
        if candidate.join("index.html").is_file() {
            match canonical_dir(candidate) {
                Ok(dir) => return Some(dir),
                Err(e) => eprintln!("copper-harness-server: warning: frontend dir {e}"),
            }
        }
    }
    eprintln!(
        "copper-harness-server: no frontend/dist found ({}); serving API only",
        candidates
            .iter()
            .map(|c| c.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    None
}

#[tokio::main]
async fn main() -> ExitCode {
    let args = Args::parse();

    let token = match resolve_auth(
        args.bind,
        std::env::var("COPPER_HARNESS_TOKEN").ok(),
        args.no_auth,
    ) {
        Ok(token) => token,
        Err(message) => return fail(&message),
    };
    if token.is_none() {
        eprintln!(
            "copper-harness-server: WARNING: --no-auth on loopback {} — anyone who can \
             reach this port can execute harness commands. Local development only.",
            args.bind
        );
    } else if token.as_deref().is_some_and(|t| t.len() < 16) {
        eprintln!(
            "copper-harness-server: WARNING: COPPER_HARNESS_TOKEN is shorter than 16 \
             characters; use a long random secret."
        );
    }
    if args.allow_yolo {
        eprintln!(
            "copper-harness-server: WARNING: --allow-yolo — authenticated requests may \
             use permission-bypass harness flags."
        );
    }

    let config = match Config::load(args.config.as_deref()) {
        Ok(config) => config,
        Err(message) => return fail(&format!("config: {message}")),
    };

    let root_inputs = if args.allow_roots.is_empty() {
        match std::env::current_dir() {
            Ok(cwd) => vec![cwd],
            Err(e) => return fail(&format!("cannot determine cwd: {e}")),
        }
    } else {
        args.allow_roots.clone()
    };
    let mut roots = Vec::new();
    for root in &root_inputs {
        match canonical_dir(root) {
            Ok(dir) => roots.push(dir),
            Err(e) => return fail(&format!("--allow-root {e}")),
        }
    }

    let frontend_dir = resolve_frontend(args.frontend_dir.clone());
    let app = build_router(ServerConfig {
        service: Service::new(config),
        token,
        allow_yolo: args.allow_yolo,
        roots: roots.clone(),
        frontend_dir: frontend_dir.clone(),
    });

    let listener = match tokio::net::TcpListener::bind(args.bind).await {
        Ok(listener) => listener,
        Err(e) => return fail(&format!("cannot bind {}: {e}", args.bind)),
    };
    eprintln!(
        "copper-harness-server {} listening on http://{} (auth: {}, allow-yolo: {}, \
         roots: {}, frontend: {})",
        copper_harness_server::VERSION,
        args.bind,
        if args.no_auth {
            "OFF (loopback)"
        } else {
            "bearer token"
        },
        args.allow_yolo,
        roots
            .iter()
            .map(|r| r.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
        frontend_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_else(|| "none (API only)".to_string()),
    );

    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
        eprintln!("copper-harness-server: shutting down");
    };
    match axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&format!("server error: {e}")),
    }
}
