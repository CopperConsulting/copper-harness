//! HTTP API server for copper-harness.
//!
//! This server executes commands (via the core service), so the security
//! posture is deliberately strict:
//!
//! - Every `/api/*` route except `GET /api/health` requires
//!   `Authorization: Bearer <token>`, where the token comes from the
//!   `COPPER_HARNESS_TOKEN` environment variable. There is no generated or
//!   default token: if the variable is unset the binary refuses to start
//!   (exit 2), unless `--no-auth` is passed *and* the bind address is
//!   loopback. `--no-auth` with a non-loopback bind is always refused, as
//!   is any non-loopback bind without a token.
//! - `yolo` (permission-bypass flags) in a request is rejected with 403
//!   unless the operator started the server with `--allow-yolo`.
//! - The working directory of a run must canonicalize to a path inside one
//!   of the `--allow-root` directories (default: the server's cwd).
//!   Symlink escapes are caught by canonicalizing both sides.
//! - Request bodies are capped at 256 KiB, prompts at 100_000 chars,
//!   `timeout_secs` at 1..=3600, and a race at 16 harnesses.
//! - CORS is allowlisted to the Vite dev origins
//!   `http://localhost:5173` and `http://127.0.0.1:5173` only.
//! - Logs contain method, path (no query string), status, and duration
//!   only — never tokens, headers, or prompt bodies.
//!
//! Static frontend files (when a dist directory is present) and
//! `/api/health` are served without auth so a browser UI can load and then
//! ask the operator for the token; all data/execution routes stay gated.

use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use copper_harness::service::{RunOptions, Service};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MAX_BODY_BYTES: usize = 256 * 1024;
pub const MAX_PROMPT_CHARS: usize = 100_000;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
pub const MAX_RACE_HARNESSES: usize = 16;
pub const MAX_HISTORY_LIMIT: usize = 500;
pub const DEFAULT_HISTORY_LIMIT: usize = 50;
const ALLOWED_ORIGINS: [&str; 2] = ["http://localhost:5173", "http://127.0.0.1:5173"];

/// Operator-controlled server settings. `roots` and `frontend_dir` must
/// already be canonicalized by the caller (see [`canonical_dir`]).
#[derive(Clone)]
pub struct ServerConfig {
    pub service: Service,
    /// `None` only in explicit loopback `--no-auth` mode.
    pub token: Option<String>,
    pub allow_yolo: bool,
    /// Canonical allowlist roots for run working directories; non-empty.
    pub roots: Vec<PathBuf>,
    /// Canonical frontend dist directory, if present.
    pub frontend_dir: Option<PathBuf>,
}

struct AppState {
    service: Service,
    token: Option<String>,
    allow_yolo: bool,
    roots: Vec<PathBuf>,
    frontend_dir: Option<PathBuf>,
}

/// Decide whether the server may start, and with what token.
///
/// Rules (see module docs): a token is required; `--no-auth` is allowed
/// only on loopback; non-loopback without a token is always refused.
pub fn resolve_auth(
    bind: SocketAddr,
    env_token: Option<String>,
    no_auth: bool,
) -> Result<Option<String>, String> {
    let token = env_token.filter(|t| !t.trim().is_empty());
    if no_auth {
        if !bind.ip().is_loopback() {
            return Err(format!(
                "--no-auth is refused with non-loopback bind {bind}: this server executes \
                 commands. Bind 127.0.0.1 or set COPPER_HARNESS_TOKEN."
            ));
        }
        return Ok(None);
    }
    match token {
        Some(t) => Ok(Some(t)),
        None => Err(
            "COPPER_HARNESS_TOKEN is not set. This server executes commands, so a bearer \
             token is required for all /api/* routes except /api/health. Set \
             COPPER_HARNESS_TOKEN to a long random secret, or pass --no-auth with a \
             loopback --bind (local development only)."
                .to_string(),
        ),
    }
}

/// Canonicalize a directory that must exist; used for roots/frontend.
pub fn canonical_dir(path: &Path) -> Result<PathBuf, String> {
    let canon = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if !canon.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    Ok(canon)
}

pub fn build_router(config: ServerConfig) -> Router {
    let state = Arc::new(AppState {
        service: config.service,
        token: config.token,
        allow_yolo: config.allow_yolo,
        roots: config.roots,
        frontend_dir: config.frontend_dir,
    });

    let protected = Router::new()
        .route("/api/harnesses", get(harnesses))
        .route("/api/doctor", get(doctor))
        .route("/api/run", post(run))
        .route("/api/race", post(race))
        .route("/api/route", post(route))
        .route("/api/history", get(history))
        .layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/api/health", get(health))
        .merge(protected)
        .fallback(fallback)
        .layer(middleware::from_fn(cors))
        .layer(middleware::from_fn(log_request))
        .with_state(state)
}

// ---------- errors ----------

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    fn bad_request(m: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, m)
    }
    fn forbidden(m: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, m)
    }
    /// Map a core service error string to a status. Unknown harness is
    /// distinguishable by prefix; other core errors are caller/config
    /// problems, so 400.
    fn from_core(message: String) -> Self {
        if message.starts_with("unknown harness") {
            Self::new(StatusCode::NOT_FOUND, message)
        } else {
            Self::bad_request(message)
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

// ---------- middleware ----------

/// Constant-time-ish byte comparison (length difference is folded in;
/// timing still leaks length, which is acceptable for a bearer token).
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff: u32 = (a.len() as u32) ^ (b.len() as u32);
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u32::from(x ^ y);
    }
    diff == 0
}

async fn require_auth(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let Some(expected) = &state.token else {
        // Explicit loopback --no-auth mode.
        return next.run(req).await;
    };
    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let (scheme, token) = v.split_once(' ')?;
            scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
        });
    match presented {
        Some(t) if ct_eq(t.as_bytes(), expected.as_bytes()) => next.run(req).await,
        _ => {
            let mut resp =
                ApiError::new(StatusCode::UNAUTHORIZED, "missing or invalid bearer token")
                    .into_response();
            resp.headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            resp
        }
    }
}

async fn cors(req: Request, next: Next) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .filter(|o| ALLOWED_ORIGINS.contains(o))
        .map(str::to_string);
    let is_preflight = req.method() == Method::OPTIONS
        && req
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    if is_preflight {
        // Answered before auth: preflights carry no credentials.
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if let Some(origin) = &origin {
            add_cors_headers(resp.headers_mut(), origin);
        }
        return resp;
    }
    let mut resp = next.run(req).await;
    if let Some(origin) = &origin {
        add_cors_headers(resp.headers_mut(), origin);
    }
    resp
}

fn add_cors_headers(headers: &mut HeaderMap, origin: &str) {
    if let Ok(v) = HeaderValue::from_str(origin) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type"),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
}

/// Log method/path/status/duration only — never headers, query, or body.
async fn log_request(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let start = Instant::now();
    let resp = next.run(req).await;
    eprintln!(
        "{} {} {} {}ms",
        method,
        path,
        resp.status().as_u16(),
        start.elapsed().as_millis()
    );
    resp
}

// ---------- request shapes & validation ----------

#[derive(Debug, Deserialize)]
struct RunRequest {
    harness: String,
    prompt: String,
    #[serde(flatten)]
    opts: OptFields,
}

#[derive(Debug, Deserialize)]
struct RaceRequest {
    harnesses: Vec<String>,
    prompt: String,
    #[serde(flatten)]
    opts: OptFields,
}

#[derive(Debug, Deserialize)]
struct RouteRequest {
    prompt: String,
    candidates: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct OptFields {
    model: Option<String>,
    cwd: Option<String>,
    timeout_secs: Option<u64>,
    yolo: Option<bool>,
    dry_run: Option<bool>,
    score: Option<bool>,
}

async fn read_json<T: serde::de::DeserializeOwned>(req: Request) -> ApiResult<T> {
    let bytes: Bytes = axum::body::to_bytes(req.into_body(), MAX_BODY_BYTES)
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("request body exceeds {MAX_BODY_BYTES} bytes"),
            )
        })?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ApiError::bad_request(format!("invalid JSON body: {e}")))
}

fn validate_prompt(prompt: &str) -> ApiResult<()> {
    if prompt.trim().is_empty() {
        return Err(ApiError::bad_request("prompt must not be empty"));
    }
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(ApiError::bad_request(format!(
            "prompt exceeds {MAX_PROMPT_CHARS} characters"
        )));
    }
    Ok(())
}

fn validate_harness_name(name: &str) -> ApiResult<()> {
    if name.trim().is_empty() || name.len() > 128 {
        return Err(ApiError::bad_request(
            "harness name must be 1..=128 characters",
        ));
    }
    Ok(())
}

/// Resolve the requested cwd against the allowlist roots.
/// Relative paths resolve against the first root; the result must
/// canonicalize (so it must exist) to a directory inside a root.
fn resolve_cwd(state: &AppState, requested: Option<&str>) -> ApiResult<String> {
    let Some(first_root) = state.roots.first() else {
        return Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server has no allow-root configured",
        ));
    };
    let Some(requested) = requested else {
        return Ok(first_root.to_string_lossy().into_owned());
    };
    if requested.trim().is_empty() {
        return Err(ApiError::bad_request("cwd must not be empty"));
    }
    let path = Path::new(requested);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        first_root.join(path)
    };
    let canon = joined
        .canonicalize()
        .map_err(|e| ApiError::bad_request(format!("cwd {requested}: {e}")))?;
    if !canon.is_dir() {
        return Err(ApiError::bad_request(format!(
            "cwd {requested} is not a directory"
        )));
    }
    if !state.roots.iter().any(|root| canon.starts_with(root)) {
        return Err(ApiError::forbidden(
            "cwd is outside the allowed roots (--allow-root)",
        ));
    }
    Ok(canon.to_string_lossy().into_owned())
}

fn build_options(state: &AppState, fields: &OptFields) -> ApiResult<RunOptions> {
    let yolo = fields.yolo.unwrap_or(false);
    if yolo && !state.allow_yolo {
        return Err(ApiError::forbidden(
            "yolo is disabled on this server (operator must pass --allow-yolo)",
        ));
    }
    if let Some(t) = fields.timeout_secs {
        if t == 0 || t > MAX_TIMEOUT_SECS {
            return Err(ApiError::bad_request(format!(
                "timeout_secs must be 1..={MAX_TIMEOUT_SECS}"
            )));
        }
    }
    if let Some(model) = &fields.model {
        if model.trim().is_empty() || model.len() > 256 {
            return Err(ApiError::bad_request("model must be 1..=256 characters"));
        }
    }
    let mut opts = RunOptions::new(); // score defaults to true
    opts.model = fields.model.clone();
    opts.cwd = Some(resolve_cwd(state, fields.cwd.as_deref())?);
    opts.timeout_secs = fields.timeout_secs;
    opts.yolo = yolo;
    opts.dry_run = fields.dry_run.unwrap_or(false);
    if let Some(score) = fields.score {
        opts.score = score;
    }
    Ok(opts)
}

// ---------- handlers ----------

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "version": VERSION }))
}

async fn harnesses(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({ "harnesses": state.service.list() }))
}

async fn doctor(State(state): State<Arc<AppState>>) -> ApiResult<Json<Value>> {
    // Doctor probes binaries on PATH (blocking); keep it off the reactor.
    let service = state.service.clone();
    let report = tokio::task::spawn_blocking(move || service.doctor())
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "doctor task failed"))?;
    Ok(Json(serde_json::to_value(report).unwrap_or(Value::Null)))
}

async fn run(State(state): State<Arc<AppState>>, req: Request) -> ApiResult<Json<Value>> {
    let body: RunRequest = read_json(req).await?;
    validate_harness_name(&body.harness)?;
    validate_prompt(&body.prompt)?;
    let opts = build_options(&state, &body.opts)?;
    let service = state.service.clone();
    let result =
        tokio::task::spawn_blocking(move || service.run(&body.harness, &body.prompt, &opts))
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "run task failed"))?
            .map_err(ApiError::from_core)?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

async fn race(State(state): State<Arc<AppState>>, req: Request) -> ApiResult<Json<Value>> {
    let body: RaceRequest = read_json(req).await?;
    if body.harnesses.is_empty() || body.harnesses.len() > MAX_RACE_HARNESSES {
        return Err(ApiError::bad_request(format!(
            "harnesses must contain 1..={MAX_RACE_HARNESSES} names"
        )));
    }
    for name in &body.harnesses {
        validate_harness_name(name)?;
    }
    validate_prompt(&body.prompt)?;
    let opts = build_options(&state, &body.opts)?;
    let service = state.service.clone();
    let outcome =
        tokio::task::spawn_blocking(move || service.race(&body.harnesses, &body.prompt, &opts))
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "race task failed"))?
            .map_err(ApiError::from_core)?;
    Ok(Json(
        json!({ "results": outcome.results, "errors": outcome.errors }),
    ))
}

async fn route(State(state): State<Arc<AppState>>, req: Request) -> ApiResult<Json<Value>> {
    let body: RouteRequest = read_json(req).await?;
    validate_prompt(&body.prompt)?;
    if let Some(candidates) = &body.candidates {
        if candidates.is_empty() || candidates.len() > MAX_RACE_HARNESSES {
            return Err(ApiError::bad_request(format!(
                "candidates must contain 1..={MAX_RACE_HARNESSES} names"
            )));
        }
        for name in candidates {
            validate_harness_name(name)?;
        }
    }
    let service = state.service.clone();
    let outcome = tokio::task::spawn_blocking(move || service.route(&body.prompt, body.candidates))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "route task failed"))?
        .map_err(ApiError::from_core)?;
    Ok(Json(serde_json::to_value(outcome).unwrap_or(Value::Null)))
}

async fn history(State(state): State<Arc<AppState>>, req: Request) -> ApiResult<Json<Value>> {
    let mut limit = DEFAULT_HISTORY_LIMIT;
    if let Some(query) = req.uri().query() {
        for pair in query.split('&') {
            if let Some(value) = pair.strip_prefix("limit=") {
                limit = value
                    .parse::<usize>()
                    .map_err(|_| ApiError::bad_request("limit must be a non-negative integer"))?;
            }
        }
    }
    let limit = limit.min(MAX_HISTORY_LIMIT);
    let service = state.service.clone();
    let entries = tokio::task::spawn_blocking(move || service.history(limit))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "history task failed"))?;
    Ok(Json(json!({ "entries": entries })))
}

// ---------- static frontend / fallback ----------

async fn fallback(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path == "/api" || path.starts_with("/api/") {
        return ApiError::new(StatusCode::NOT_FOUND, "unknown API route").into_response();
    }
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response();
    }
    let Some(frontend) = &state.frontend_dir else {
        if path == "/" {
            return Json(json!({
                "status": "ok",
                "version": VERSION,
                "note": "API only: no frontend/dist found; see /api/health",
            }))
            .into_response();
        }
        return ApiError::new(StatusCode::NOT_FOUND, "not found").into_response();
    };
    serve_static(frontend, &path, req.method() == Method::HEAD)
}

fn serve_static(frontend: &Path, url_path: &str, head_only: bool) -> Response {
    if let Some(file) = safe_join(frontend, url_path) {
        if file.is_file() {
            // Canonical containment check catches symlinks out of dist.
            if let Ok(canon) = file.canonicalize() {
                if canon.starts_with(frontend) {
                    return file_response(&canon, head_only);
                }
            }
            return ApiError::new(StatusCode::FORBIDDEN, "forbidden").into_response();
        }
    }
    // SPA fallback: unknown non-API paths get index.html.
    let index = frontend.join("index.html");
    if index.is_file() {
        return file_response(&index, head_only);
    }
    ApiError::new(StatusCode::NOT_FOUND, "not found").into_response()
}

/// Join a URL path under `base`, rejecting `..`, absolute, and
/// backslash/NUL tricks after percent-decoding.
fn safe_join(base: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path)?;
    if decoded.contains('\\') || decoded.contains('\0') {
        return None;
    }
    let mut out = base.to_path_buf();
    for component in Path::new(decoded.trim_start_matches('/')).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn file_response(path: &Path, head_only: bool) -> Response {
    let content_type = match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut resp = Response::new(if head_only {
                Body::empty()
            } else {
                Body::from(bytes.clone())
            });
            resp.headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            if let Ok(v) = HeaderValue::from_str(&bytes.len().to_string()) {
                resp.headers_mut().insert(header::CONTENT_LENGTH, v);
            }
            // Hashed assets could be cached, but correctness first:
            // never serve a stale SPA shell.
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            resp
        }
        Err(_) => ApiError::new(StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn auth_startup_rules() {
        // No token, no flag: refuse even on loopback.
        assert!(resolve_auth(addr("127.0.0.1:8787"), None, false).is_err());
        assert!(resolve_auth(addr("127.0.0.1:8787"), Some("  ".into()), false).is_err());
        // Token: allowed anywhere.
        assert_eq!(
            resolve_auth(addr("0.0.0.0:8787"), Some("secret".into()), false).unwrap(),
            Some("secret".to_string())
        );
        // --no-auth: loopback only, never non-loopback (even with token set,
        // the flag combination is refused rather than silently ignored).
        assert_eq!(
            resolve_auth(addr("127.0.0.1:8787"), None, true).unwrap(),
            None
        );
        assert_eq!(resolve_auth(addr("[::1]:8787"), None, true).unwrap(), None);
        assert!(resolve_auth(addr("0.0.0.0:8787"), None, true).is_err());
        assert!(resolve_auth(addr("192.168.1.5:8787"), Some("secret".into()), true).is_err());
    }

    #[test]
    fn ct_eq_works() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"abcd"));
        assert!(!ct_eq(b"", b"a"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn safe_join_rejects_escapes() {
        let base = Path::new("/srv/dist");
        assert_eq!(
            safe_join(base, "/assets/app.js"),
            Some(PathBuf::from("/srv/dist/assets/app.js"))
        );
        assert!(safe_join(base, "/../secret").is_none());
        assert!(safe_join(base, "/%2e%2e/secret").is_none());
        assert!(safe_join(base, "/a/../../secret").is_none());
        assert!(safe_join(base, "/a\\b").is_none());
    }
}
