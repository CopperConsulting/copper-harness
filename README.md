# copper-harness

A harness of harnesses: one-shot prompts to CLI coding agents, direct
APIs, or whichever harness TypeSafe JEV routes to — scored by JEV
afterwards. Three frontends over one shared Rust core: CLI
(`copper-harness`), terminal UI (`copper-harness-tui`), and an API server
(`copper-harness-server`) with a Vue dashboard.

Built by Copper Consulting Agency.

## What it drives

| Harness | One-shot invocation | Model flag | `--yolo` adds | Verified |
|---|---|---|---|---|
| `hermes` | `hermes chat --oneshot -Q -q <prompt>` | `--model` | *(no documented bypass flag; no-op + note)* | **live-verified 2026-12-25** (Hermes Agent v1.0.6+247.g801eece) |
| `opencode` | `opencode run <prompt>` | `--model provider/model` | `--auto` | **live-verified 2026-12-25** (opencode v2.6.6) |
| `kilocode` | `kilo run <prompt>` | `--model provider/model` | `--auto` | docs-only (see note) |
| `claude` | `claude -p <prompt>` | `--model` | `--dangerously-skip-permissions` | docs-only (official docs) |
| `codex` | `codex exec --skip-git-repo-check <prompt>` | `--model`, `-C <cwd>` | `--dangerously-bypass-approvals-and-sandbox` | argv verified via local `--help`; live run auth-blocked on build VM |
| `aider` | `aider --message <prompt>` | `--model` | `--yes-always` | docs-only |
| `goose` | `goose run --no-session -t <prompt>` | `--model` | *(default mode is autonomous; without `--yolo` sets `GOOSE_MODE=approve`)* | docs-only; env var third-party |
| `api:<name>` | `POST {base_url}/chat/completions` | config / `--model` | n/a | OpenAI-compatible shape |
| custom | config argv template | `{model}` placeholder | whatever you put in the template | your config |

Verification sources (checked 2026-12-25):

- Hermes: <https://hermesagent.com/docs/reference/cli-commands> and
  <https://hermesagent.com/docs/user-guide/cli> — `hermes chat --oneshot -q`
  answers and exits; `-Q/--quiet` suppresses banner/tool previews;
  `--model` documented. (`hermes -z <prompt>` is the scripted one-shot that
  prints only the final answer; the `chat --oneshot` form was chosen
  because its `--model` flag is explicitly documented.)
- OpenCode: <https://opencode.ai/docs/cli/commands> — `opencode run
  [message..]` is non-interactive; `--model provider/model`; `--auto`
  auto-approves permissions not explicitly denied. Older releases used
  `--dangerously-skip-permissions`; if `--auto` errors on your version,
  override via config `args`.
- Kilo Code: current CLI is an OpenCode fork; binary `kilo` (npm
  `@kilocode/cli` also installs `kilocode`): `kilo run [--auto] <message>`,
  `--model provider/model`. Sources:
  <https://github.com/bl1nk-bot/bl1nk-studio-mcp/blob/HEAD/docs/kilo-cli-ref.md>,
  <https://docs.nebul.io/docs/integrations/kilo-cli>. **Legacy** Kilo CLI
  (pre-1.0) used `kilocode --auto "<prompt>"` instead — for that, set in
  config: `command = "kilocode"`, `args = ["--auto", "{prompt}"]`.
- Claude Code: <https://code.claude.com/docs/en/cli-reference> — `-p/--print`
  non-interactive, `--model`, `--dangerously-skip-permissions` =
  `--permission-mode bypassPermissions`.
- Codex: verified against the installed binary (`codex exec --help`,
  codex-cli 0.164.0-alpha.9): `codex exec [PROMPT]`, `-m/--model`,
  `-C/--cd`, `--skip-git-repo-check`,
  `--dangerously-bypass-approvals-and-sandbox`.
- Aider: `--message/-m` sends one message and exits; `--yes-always`
  auto-confirms; `--model`. Sources:
  <https://computingforgeeks.com/aider-cheat-sheet/>,
  <https://toolsbase.dev/en/reference/aider-commands>. (Official docs at
  aider.chat describe the same flags; not re-fetched for this table.)
- Goose: <https://goose-docs.ai/docs/guides/running-tasks/> — `goose run
  -t <text>` executes and exits; `--no-session`; `--model`. The
  `GOOSE_MODE=approve` behavior comes from third-party write-ups of
  `goose --help` output and is **not yet verified against an installed
  goose**; treat the no-`--yolo` posture as best-effort until then.

Live smoke test, 2026-12-25 on model-router: Hermes (Hermes Agent
v1.0.6+247.g801eece) and OpenCode (v2.6.6) one-shot runs returned the
expected output exactly, and JEV scoring ran live from this binary —
score 0.97, gate pass, model jev-1.14.0, `route` source=jev.
Claude/Kilo/Aider/Goose adapters remain docs-only, not live-tested.
Codex argv is verified against the installed binary, but its live run
was auth-blocked on the build VM. `copper-harness doctor` reports what
is actually installed on your machine, with versions and these
verification labels.

## Usage

```sh
copper-harness doctor                 # what's installed + versions + JEV key presence
copper-harness list                   # known harnesses

# One-shot runs (prompt as words, --file, or stdin)
copper-harness run --harness codex "explain this repo"
copper-harness run --harness claude --model sonnet --cwd ~/proj --json --file task.md
echo "summarize the diff" | copper-harness run --harness opencode
copper-harness run --harness auto "fix the failing test"   # JEV routes
copper-harness run --harness api:openrouter "quick question, no tools needed"
copper-harness run --harness codex --dry-run "show me the argv, run nothing"

# Same prompt, several harnesses, in parallel
copper-harness race --harnesses codex,claude,opencode --json "review src/main.rs"
copper-harness race --harnesses codex,claude --first-success "fix the build"

# Routing recommendation only (no run)
copper-harness route "research GRPO papers and summarize"

copper-harness history                # recent runs (JSONL store, --json, --limit)
```

Exit codes: the child's exit code on harness failure; `124` on timeout;
`3` when the run succeeded but the JEV quality gate failed; `2` on
usage/config errors; `0` otherwise. `race` exits `0` if any run succeeded.

Every run produces a normalized result (printed as JSON with `--json`):

```json
{
  "harness": "codex",
  "model": null,
  "exit_code": 0,
  "duration_ms": 42123,
  "stdout": "...",
  "stderr": "...",
  "timed_out": false,
  "argv": ["codex", "exec", "--skip-git-repo-check", "..."],
  "notes": ["routing: JEV chose codex (confidence 0.83)"],
  "jev": {"status": "scored", "score": 0.91, "threshold": 0.7, "gate_pass": true, "model": "jev-1.14.0"}
}
```

## TUI

```sh
copper-harness-tui [--config PATH]
```

ratatui/crossterm dashboard: harness list with installed/version/
verification status, prompt + model/cwd/timeout fields, results pane
(stdout/stderr/exit/duration/JEV score+gate or fallback flag), run
history. Runs execute on worker threads; the UI stays responsive.
Refuses to start without an interactive terminal (exit 2).

Keys: `Tab`/`Shift-Tab` cycle focus (prompt → model → cwd → timeout →
harnesses) · `Ctrl-R`/`F5` run selected · `Enter` run (harness list) /
newline (prompt) · `a` run `auto` · `Space` race-mark · `R`/`F6` race
marked · `g`/`F7` JEV route · `y`/`F8` yolo toggle (off by default, red
badge when on) · `d` dry-run · `s` JEV score · `D` re-doctor ·
`j`/`k`/arrows navigate · `PgUp`/`PgDn` scroll results · `?` help ·
`q` quit (harness list), `Esc`/`Ctrl-C` quit anywhere.

## API server + Vue frontend

```sh
# Build the dashboard once (or use `npm run dev` in frontend/ for Vite HMR)
cd frontend && npm install && npm run build && cd ..

export COPPER_HARNESS_TOKEN="$(openssl rand -hex 24)"   # required; keep it secret
copper-harness-server                       # 127.0.0.1:8787, serves frontend/dist
# open http://127.0.0.1:8787 and paste the token (kept in sessionStorage only)
```

Server flags: `--bind` (default `127.0.0.1:8787`), `--config PATH`,
`--allow-root DIR` (repeatable cwd allowlist; default: server cwd),
`--frontend-dir DIR`, `--allow-yolo` (off by default — see Security),
`--no-auth` (loopback only, loudly warned; refused on non-loopback).

| Endpoint | Auth | Body / params | Returns |
|---|---|---|---|
| `GET /api/health` | open | — | `{status, version}` |
| `GET /api/harnesses` | bearer | — | `{harnesses: [...]}` |
| `GET /api/doctor` | bearer | — | harness statuses + JEV status |
| `POST /api/run` | bearer | `{harness, prompt, model?, cwd?, timeout_secs?, yolo?, dry_run?, score?}` | normalized result |
| `POST /api/race` | bearer | `{harnesses: [...], prompt, ...}` | `{results, errors}` |
| `POST /api/route` | bearer | `{prompt, candidates?}` | JEV recommendation or flagged fallback |
| `GET /api/history?limit=N` | bearer | limit default 50, cap 500 | `{entries: [...]}` |

Errors are JSON `{error}` with 400 validation / 401 auth / 403
yolo-or-cwd / 404 unknown harness / 413 body-too-large. The Vue
dashboard (Vue 3 + Vite + TypeScript, dark UI) offers harness status
cards, a prompt composer (harness incl. `auto`, model, cwd, timeout,
dry-run), Run / Race / Route actions, result cards with JEV gate badges,
and a history table. It deliberately has **no yolo toggle**. Dev mode:
`cd frontend && npm run dev` (Vite proxies `/api` to `127.0.0.1:8787`).

### Server security model

This server executes commands, so it is locked down by default:

- Bearer token from `COPPER_HARNESS_TOKEN` required on every `/api/*`
  except health; unset token = refuse to start. Non-loopback bind
  without a token is always refused.
- `yolo: true` in a request is rejected (403) unless the server was
  started with `--allow-yolo`.
- Request `cwd` must canonicalize inside an `--allow-root` tree
  (symlink escapes rejected); default root is the server's cwd.
- Caps: 256 KiB body, 100k-char prompt, timeout 1–3600s, race ≤ 16
  harnesses. CORS only for the local Vite dev origins
  (`localhost:5173`, `127.0.0.1:5173`).
- Logs carry method/path/status/duration only — never the token,
  prompt, or output. Static dashboard + health are unauthenticated by
  design (the UI loads, then asks for the token); everything that can
  run or reveal anything requires it.

## TypeSafe JEV

- Wire call: `POST https://api.typesafe.ai/v1/systemone`, model
  `jev-latest`, payload `{model, state, questions}`, bearer key from
  `TYPESAFE_API_KEY` or `TYPESAFE_JEV_API_KEY` (environment only — never
  config, never logged). Redirects are refused; 90s timeout.
- **Routing** (`run --harness auto`, `route`): a JEV `choice` question over
  the currently-available harnesses (installed CLIs + configured `api:*`
  endpoints).
- **Scoring gate**: after each run, a JEV `noul` question scores whether
  the output accomplished the prompt; default gate `>= 0.70`, logged in
  the result JSON as `jev: {status: "scored", score, threshold,
  gate_pass, model}`. Gate failure exits `3` but still returns the output.
- **Fallback**: no key / JEV down / disabled ⇒ routing falls back to a
  fixed preference order and scoring is skipped, both **explicitly
  flagged** (`rules-only fallback` in notes / `jev.status =
  "rules_only_fallback"`). Nothing silently pretends JEV ran.
- JEV only routes and scores. It never approves critical actions; human
  gates are unchanged.

## Config

`~/.config/copper-harness/config.toml`, overridden per-key by
`./copper-harness.toml` (deep merge), or `--config PATH`. See
[`copper-harness.example.toml`](copper-harness.example.toml).

```toml
[defaults]
harness = "auto"        # or a fixed harness name
timeout_secs = 600

[jev]
threshold = 0.70
# enabled = true
# score_runs = true

# Override a built-in (binary, default model, extra args, env)
[harnesses.claude]
model = "sonnet"

# Legacy Kilo CLI:
# [harnesses.kilocode]
# command = "kilocode"
# args = ["--auto", "{prompt}"]

# Custom harness: argv template with {prompt} / {model} / {cwd}
[harnesses.mytool]
command = "mytool"
args = ["run", "--model", "{model}", "{prompt}"]
model = "mytool-default"

# OpenAI-compatible endpoints (OpenRouter, OmniRoute, Ollama, ...)
[api.openrouter]
base_url = "https://openrouter.ai/api/v1"
model = "anthropic/claude-sonnet-4"
api_key_env = "OPENROUTER_API_KEY"   # env var NAME; key never in config

[api.local]
base_url = "http://localhost:11434/v1"
model = "qwen3-coder"
# no api_key_env: no Authorization header sent
```

Template rules: an arg that is exactly `{model}` or `{cwd}` is dropped
when unset; embedded placeholders (e.g. `--dir={cwd}`) expand to empty;
if no arg contains `{prompt}`, the prompt is appended last.

## Safety

- Children are spawned from **argv arrays** — the prompt is one argv
  element, never shell-interpolated. Child stdin is closed.
- Permission-bypass flags are added **only** behind explicit `--yolo`.
  Without it, each tool keeps its own default approval posture (which in
  non-interactive mode generally means unapproved actions are denied).
- `--timeout` kills the child (default 600s). Note: grandchildren that
  inherit the output pipes can outlive the kill; output capture gives up
  after a short grace period rather than hanging.
- API/JEV keys come from environment variables only and are never printed
  (`doctor` reports presence, not values).

## Architecture

Cargo workspace; all adapter/JEV logic lives once in the core crate and
every frontend is a thin shell over its service layer:

```
crates/core    copper-harness-core (lib: copper_harness)
  adapter.rs   harness registry + per-tool argv construction
  runner.rs    spawn/timeout/capture, normalized RunResult, doctor probes
  api.rs       OpenAI-compatible chat-completions adapter
  jev.rs       JEV client: route choice, score gate, fallback outcomes
  config.rs    TOML config, deep-merge load order
  history.rs   append-only JSONL run-history store
  service.rs   Service: run / race / route / doctor / list / history
crates/cli     copper-harness        (clap; doctor/list/run/race/route/history)
crates/tui     copper-harness-tui    (ratatui + crossterm)
crates/server  copper-harness-server (axum + tokio; auth, caps, static SPA)
frontend/      Vue 3 + Vite + TypeScript dashboard (served by the server)
```

Run history: every non-dry-run appends one JSONL line (timestamp,
harness, model, exit, duration, JEV outcome, 200-char prompt preview) to
`~/.local/share/copper-harness/history.jsonl` — override with
`[history] path` in config or `COPPER_HARNESS_HISTORY` env (`off`
disables). CLI, TUI, and server all read/write the same store.

`race` runs one thread per harness and reports in completion order;
`--first-success` reports the first successful finisher (the others are
allowed to finish; they are not killed early).

## Build & test

```sh
cargo build --release --workspace   # copper-harness, -tui, -server
cargo test --workspace              # core/CLI/TUI/server; fake harnesses, mocked JEV
cargo clippy --workspace --all-targets
cd frontend && npm install && npm run build   # typecheck + Vite build
```

## Known gaps / owed

- Hermes and OpenCode live-verified 2026-12-25 (see above);
  Claude/Kilo/Aider/Goose adapters are docs-only and still need a live
  smoke test on a machine with them installed (flag drift between
  versions is the main risk). Codex argv verified via local `--help`;
  live run auth-blocked on the build VM.
- Goose `GOOSE_MODE=approve` posture unverified against installed goose.
- Hermes has no documented permission-bypass flag, so `--yolo` is a noted
  no-op there; Hermes' own approval config governs.
- JEV exercised live from this binary 2026-12-25 (score 0.97, gate pass,
  jev-1.14.0, route source=jev); response parsing stays defensive about
  winner/probabilities/confidence and noul/probability spellings.
- `race --first-success` does not kill losing runs early.
- No streaming output, session resume, or cost tracking yet. TUI race /
  JEV-route paths are unit-tested and pseudo-TTY smoke-tested, not yet
  exercised in a long interactive session; very narrow terminals will
  truncate list fields. Frontend verified by production build + served
  by the API server; no browser-driven UI test yet.
