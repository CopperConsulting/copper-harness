//! copper-harness: a harness of harnesses.
//!
//! One-shot prompts to CLI coding agents (Hermes, OpenCode, Kilo Code,
//! Claude Code, Codex, Aider, Goose, plus config-defined custom commands),
//! direct OpenAI-compatible API calls, and TypeSafe JEV routing/scoring.
//!
//! Safety invariants:
//! - Child processes are spawned from argv arrays; the prompt is never
//!   interpolated into a shell string.
//! - Permission-bypass ("yolo") flags are added only behind `--yolo`.
//! - JEV scores/routes only; it never approves critical actions. When JEV
//!   is unavailable the run proceeds rules-only and says so in the result.

pub mod adapter;
pub mod api;
pub mod config;
pub mod history;
pub mod jev;
pub mod runner;
pub mod service;
