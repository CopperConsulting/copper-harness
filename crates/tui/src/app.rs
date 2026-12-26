//! TUI state and key handling. Pure logic (no terminal, no service calls):
//! `handle_key` returns an [`Action`] for the event loop in `main.rs` to
//! execute on a worker thread via the shared core service layer.

use copper_harness::history::HistoryEntry;
use copper_harness::jev::JevOutcome;
use copper_harness::runner::RunResult;
use copper_harness::service::{
    DoctorReport, HarnessStatus, JevStatus, RaceOutcome, RouteOutcome, RunOptions,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::collections::BTreeSet;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Harnesses,
    Prompt,
    Model,
    Cwd,
    Timeout,
}

impl Focus {
    pub fn next(self) -> Self {
        match self {
            Focus::Harnesses => Focus::Prompt,
            Focus::Prompt => Focus::Model,
            Focus::Model => Focus::Cwd,
            Focus::Cwd => Focus::Timeout,
            Focus::Timeout => Focus::Harnesses,
        }
    }
    pub fn prev(self) -> Self {
        match self {
            Focus::Harnesses => Focus::Timeout,
            Focus::Prompt => Focus::Harnesses,
            Focus::Model => Focus::Prompt,
            Focus::Cwd => Focus::Model,
            Focus::Timeout => Focus::Cwd,
        }
    }
    pub fn is_text(self) -> bool {
        !matches!(self, Focus::Harnesses)
    }
}

/// Work for the event loop to run on a worker thread.
#[derive(Debug)]
pub enum Action {
    None,
    Quit,
    Run {
        harness: String,
        prompt: String,
        opts: RunOptions,
    },
    Race {
        names: Vec<String>,
        prompt: String,
        opts: RunOptions,
    },
    Route {
        prompt: String,
        candidates: Option<Vec<String>>,
    },
    RefreshDoctor,
}

/// A single- or multi-line editable text field; `cursor` is a byte index
/// that always sits on a char boundary.
#[derive(Debug, Clone, Default)]
pub struct TextField {
    pub text: String,
    pub cursor: usize,
}

impl TextField {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_char(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = prev_boundary(&self.text, self.cursor);
        self.text.drain(prev..self.cursor);
        self.cursor = prev;
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            let next = next_boundary(&self.text, self.cursor);
            self.text.drain(self.cursor..next);
        }
    }

    pub fn move_left(&mut self) {
        self.cursor = prev_boundary(&self.text, self.cursor);
    }

    pub fn move_right(&mut self) {
        self.cursor = next_boundary(&self.text, self.cursor);
    }

    /// Start of the line the cursor is on.
    pub fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)
    }

    /// End of the line the cursor is on (index of `\n` or text end).
    pub fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |i| self.cursor + i)
    }

    pub fn home(&mut self) {
        self.cursor = self.line_start();
    }

    pub fn end(&mut self) {
        self.cursor = self.line_end();
    }

    /// (line index, column in chars) of the cursor.
    pub fn line_col(&self) -> (usize, usize) {
        let before = &self.text[..self.cursor];
        let line = before.matches('\n').count();
        let col = before[self.line_start()..].chars().count();
        (line, col)
    }

    pub fn move_up(&mut self) {
        let start = self.line_start();
        if start == 0 {
            return;
        }
        let (_, col) = self.line_col();
        let prev_end = start - 1; // index of the '\n'
        let prev_start = self.text[..prev_end].rfind('\n').map_or(0, |i| i + 1);
        self.cursor = byte_at_col(&self.text, prev_start, prev_end, col);
    }

    pub fn move_down(&mut self) {
        let end = self.line_end();
        if end >= self.text.len() {
            return;
        }
        let (_, col) = self.line_col();
        let next_start = end + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map_or(self.text.len(), |i| next_start + i);
        self.cursor = byte_at_col(&self.text, next_start, next_end, col);
    }

    /// Ctrl-W: delete the word (and preceding spaces) before the cursor.
    /// Never crosses a newline.
    pub fn delete_word_back(&mut self) {
        let floor = self.line_start();
        let mut end = self.cursor;
        while end > floor {
            let p = prev_boundary(&self.text, end);
            if self.text[p..end]
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace())
            {
                break;
            }
            end = p;
        }
        while end > floor {
            let p = prev_boundary(&self.text, end);
            if self.text[p..end]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
            {
                break;
            }
            end = p;
        }
        self.text.drain(end..self.cursor);
        self.cursor = end;
    }

    /// Ctrl-U: delete from line start to cursor.
    pub fn delete_to_line_start(&mut self) {
        let start = self.line_start();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    pub fn trimmed_option(&self) -> Option<String> {
        let t = self.text.trim();
        (!t.is_empty()).then(|| t.to_string())
    }
}

fn prev_boundary(text: &str, idx: usize) -> usize {
    text[..idx].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_boundary(text: &str, idx: usize) -> usize {
    text[idx..]
        .char_indices()
        .nth(1)
        .map_or(text.len(), |(i, _)| idx + i)
}

fn byte_at_col(text: &str, start: usize, end: usize, col: usize) -> usize {
    text[start..end]
        .char_indices()
        .nth(col)
        .map_or(end, |(i, _)| start + i)
}

#[derive(Debug)]
pub struct Running {
    pub label: String,
    pub started: Instant,
}

pub struct App {
    pub harnesses: Vec<HarnessStatus>,
    pub jev: Option<JevStatus>,
    pub doctor_loaded: bool,
    pub selected: usize,
    /// Indices marked for racing (Space in the harness list).
    pub race_selected: BTreeSet<usize>,
    pub focus: Focus,
    pub prompt: TextField,
    pub model: TextField,
    pub cwd: TextField,
    pub timeout: TextField,
    /// Permission-bypass flags. Explicit toggle only, default OFF.
    pub yolo: bool,
    pub dry_run: bool,
    pub score: bool,
    pub running: Option<Running>,
    pub result_lines: Vec<String>,
    pub result_scroll: u16,
    pub history: Vec<HistoryEntry>,
    pub status: String,
    pub show_help: bool,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        Self {
            harnesses: Vec::new(),
            jev: None,
            doctor_loaded: false,
            selected: 0,
            race_selected: BTreeSet::new(),
            focus: Focus::Prompt,
            prompt: TextField::new(),
            model: TextField::new(),
            cwd: TextField::new(),
            timeout: TextField::new(),
            yolo: false,
            dry_run: false,
            score: true,
            running: None,
            result_lines: vec![
                "No run yet.".to_string(),
                String::new(),
                "Type a prompt, Tab to the harness list, Enter (or Ctrl-R anywhere) runs"
                    .to_string(),
                "the selected harness. Space marks harnesses for a race (R / F6).".to_string(),
                "g asks JEV to route. ? toggles full help.".to_string(),
            ],
            result_scroll: 0,
            history: Vec::new(),
            status: "probing harnesses (doctor)…".to_string(),
            show_help: false,
        }
    }

    pub fn selected_harness(&self) -> Option<&HarnessStatus> {
        self.harnesses.get(self.selected)
    }

    pub fn race_names(&self) -> Vec<String> {
        self.race_selected
            .iter()
            .filter_map(|&i| self.harnesses.get(i))
            .map(|h| h.harness.clone())
            .collect()
    }

    pub fn apply_doctor(&mut self, report: DoctorReport) {
        let first_load = !self.doctor_loaded;
        let keep = self.selected_harness().map(|h| h.harness.clone());
        let keep_race: BTreeSet<String> = self.race_names().into_iter().collect();
        self.harnesses = report.harnesses;
        self.jev = Some(report.jev);
        self.doctor_loaded = true;
        self.selected = if first_load {
            // Land on the first installed harness, not a dead entry.
            self.harnesses.iter().position(|h| h.installed).unwrap_or(0)
        } else {
            keep.and_then(|name| self.harnesses.iter().position(|h| h.harness == name))
                .unwrap_or(0)
        }
        .min(self.harnesses.len().saturating_sub(1));
        self.race_selected = self
            .harnesses
            .iter()
            .enumerate()
            .filter(|(_, h)| keep_race.contains(&h.harness))
            .map(|(i, _)| i)
            .collect();
        if self.running.is_none() {
            let installed = self.harnesses.iter().filter(|h| h.installed).count();
            self.status = format!(
                "doctor: {installed}/{} harnesses installed",
                self.harnesses.len()
            );
        }
    }

    pub fn apply_run(&mut self, outcome: Result<RunResult, String>) {
        self.running = None;
        match outcome {
            Ok(result) => {
                self.status = format!(
                    "{} finished: exit {} in {}",
                    result.harness,
                    result.exit_code.map_or("—".to_string(), |c| c.to_string()),
                    fmt_duration_ms(result.duration_ms)
                );
                self.result_lines = format_run_result(&result);
            }
            Err(e) => {
                self.status = format!("run failed: {e}");
                self.result_lines = vec![format!("error: {e}")];
            }
        }
        self.result_scroll = 0;
    }

    pub fn apply_race(&mut self, outcome: Result<RaceOutcome, String>) {
        self.running = None;
        match outcome {
            Ok(race) => {
                self.status = format!(
                    "race finished: {} result(s), {} error(s)",
                    race.results.len(),
                    race.errors.len()
                );
                let mut lines = Vec::new();
                for (i, result) in race.results.iter().enumerate() {
                    if i > 0 {
                        lines.push(String::new());
                        lines.push("=".repeat(60));
                        lines.push(String::new());
                    }
                    lines.extend(format_run_result(result));
                }
                for e in &race.errors {
                    lines.push(String::new());
                    lines.push(format!("error: {e}"));
                }
                if lines.is_empty() {
                    lines.push("race produced no results".to_string());
                }
                self.result_lines = lines;
            }
            Err(e) => {
                self.status = format!("race failed: {e}");
                self.result_lines = vec![format!("error: {e}")];
            }
        }
        self.result_scroll = 0;
    }

    pub fn apply_route(&mut self, outcome: Result<RouteOutcome, String>) {
        self.running = None;
        match outcome {
            Ok(route) => {
                if let Some(i) = self
                    .harnesses
                    .iter()
                    .position(|h| h.harness == route.recommended_harness)
                {
                    self.selected = i;
                }
                self.status = format!("route: {} via {}", route.recommended_harness, route.source);
                self.result_lines = format_route(&route);
            }
            Err(e) => {
                self.status = format!("route failed: {e}");
                self.result_lines = vec![format!("error: {e}")];
            }
        }
        self.result_scroll = 0;
    }

    fn build_opts(&self) -> Result<RunOptions, String> {
        let timeout_secs = match self.timeout.trimmed_option() {
            None => None,
            Some(t) => {
                let secs: u64 = t
                    .parse()
                    .map_err(|_| format!("timeout '{t}' is not a whole number of seconds"))?;
                if secs == 0 {
                    return Err("timeout must be greater than 0 seconds".to_string());
                }
                Some(secs)
            }
        };
        Ok(RunOptions {
            model: self.model.trimmed_option(),
            cwd: self.cwd.trimmed_option(),
            timeout_secs,
            yolo: self.yolo,
            dry_run: self.dry_run,
            score: self.score,
        })
    }

    /// Validate common preconditions; on failure set status and return None.
    fn checked_prompt_and_opts(&mut self) -> Option<(String, RunOptions)> {
        if self.running.is_some() {
            self.status = "already running — wait for it to finish".to_string();
            return None;
        }
        if self.prompt.text.trim().is_empty() {
            self.status = "prompt is empty".to_string();
            self.focus = Focus::Prompt;
            return None;
        }
        match self.build_opts() {
            Ok(opts) => Some((self.prompt.text.clone(), opts)),
            Err(e) => {
                self.status = e;
                self.focus = Focus::Timeout;
                None
            }
        }
    }

    fn request_run(&mut self, harness: String) -> Action {
        let Some((prompt, opts)) = self.checked_prompt_and_opts() else {
            return Action::None;
        };
        self.running = Some(Running {
            label: format!("running {harness}"),
            started: Instant::now(),
        });
        self.status = format!("running {harness}…");
        Action::Run {
            harness,
            prompt,
            opts,
        }
    }

    fn request_run_selected(&mut self) -> Action {
        match self.selected_harness() {
            Some(h) => {
                let name = h.harness.clone();
                self.request_run(name)
            }
            None => {
                self.status = "no harness selected (doctor still probing?)".to_string();
                Action::None
            }
        }
    }

    fn request_race(&mut self) -> Action {
        let names = self.race_names();
        if names.is_empty() {
            self.status =
                "no harnesses marked for racing — Tab to the list, Space marks".to_string();
            return Action::None;
        }
        let Some((prompt, opts)) = self.checked_prompt_and_opts() else {
            return Action::None;
        };
        self.running = Some(Running {
            label: format!("racing {}", names.join(", ")),
            started: Instant::now(),
        });
        self.status = format!("racing {}…", names.join(", "));
        Action::Race {
            names,
            prompt,
            opts,
        }
    }

    fn request_route(&mut self) -> Action {
        if self.running.is_some() {
            self.status = "already running — wait for it to finish".to_string();
            return Action::None;
        }
        if self.prompt.text.trim().is_empty() {
            self.status = "prompt is empty".to_string();
            self.focus = Focus::Prompt;
            return Action::None;
        }
        let marked = self.race_names();
        let candidates = (!marked.is_empty()).then_some(marked);
        self.running = Some(Running {
            label: "JEV routing".to_string(),
            started: Instant::now(),
        });
        self.status = "asking JEV to route…".to_string();
        Action::Route {
            prompt: self.prompt.text.clone(),
            candidates,
        }
    }

    fn toggle_yolo(&mut self) {
        self.yolo = !self.yolo;
        self.status = if self.yolo {
            "YOLO ON — permission-bypass flags will be passed to the harness".to_string()
        } else {
            "yolo off".to_string()
        };
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => return Action::Quit,
            KeyCode::Esc => return Action::Quit,
            KeyCode::Tab => {
                self.focus = self.focus.next();
                return Action::None;
            }
            KeyCode::BackTab => {
                self.focus = self.focus.prev();
                return Action::None;
            }
            KeyCode::Char('r') if ctrl => return self.request_run_selected(),
            KeyCode::F(5) => return self.request_run_selected(),
            KeyCode::F(6) => return self.request_race(),
            KeyCode::F(7) => return self.request_route(),
            KeyCode::F(8) => {
                self.toggle_yolo();
                return Action::None;
            }
            KeyCode::PageUp => {
                self.result_scroll = self.result_scroll.saturating_sub(10);
                return Action::None;
            }
            KeyCode::PageDown => {
                self.result_scroll = self.result_scroll.saturating_add(10);
                return Action::None;
            }
            _ => {}
        }
        if self.focus.is_text() {
            self.handle_text_key(key);
            Action::None
        } else {
            self.handle_list_key(key)
        }
    }

    fn active_field(&mut self) -> &mut TextField {
        match self.focus {
            Focus::Prompt => &mut self.prompt,
            Focus::Model => &mut self.model,
            Focus::Cwd => &mut self.cwd,
            Focus::Timeout | Focus::Harnesses => &mut self.timeout,
        }
    }

    fn handle_text_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let multiline = self.focus == Focus::Prompt;
        let digits_only = self.focus == Focus::Timeout;
        match key.code {
            KeyCode::Char('w') if ctrl => self.active_field().delete_word_back(),
            KeyCode::Char('u') if ctrl => self.active_field().delete_to_line_start(),
            KeyCode::Char('a') if ctrl => self.active_field().home(),
            KeyCode::Char('e') if ctrl => self.active_field().end(),
            KeyCode::Char(c) if !ctrl => {
                if digits_only && !c.is_ascii_digit() {
                    self.status = "timeout takes whole seconds (digits only)".to_string();
                } else {
                    self.active_field().insert_char(c);
                }
            }
            KeyCode::Enter if multiline => self.prompt.insert_char('\n'),
            KeyCode::Backspace => self.active_field().backspace(),
            KeyCode::Delete => self.active_field().delete(),
            KeyCode::Left => self.active_field().move_left(),
            KeyCode::Right => self.active_field().move_right(),
            KeyCode::Home => self.active_field().home(),
            KeyCode::End => self.active_field().end(),
            KeyCode::Up if multiline => self.prompt.move_up(),
            KeyCode::Down if multiline => self.prompt.move_down(),
            _ => {}
        }
    }

    fn handle_list_key(&mut self, key: KeyEvent) -> Action {
        match key.code {
            KeyCode::Char('q') => Action::Quit,
            KeyCode::Char('j') | KeyCode::Down => {
                if !self.harnesses.is_empty() {
                    self.selected = (self.selected + 1).min(self.harnesses.len() - 1);
                }
                Action::None
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                Action::None
            }
            KeyCode::Char('G') => {
                // Jump to bottom. ('g' alone is JEV route, below.)
                self.selected = self.harnesses.len().saturating_sub(1);
                Action::None
            }
            KeyCode::Home => {
                self.selected = 0;
                Action::None
            }
            KeyCode::End => {
                self.selected = self.harnesses.len().saturating_sub(1);
                Action::None
            }
            KeyCode::Char(' ') => {
                if !self.harnesses.is_empty() && !self.race_selected.remove(&self.selected) {
                    self.race_selected.insert(self.selected);
                }
                Action::None
            }
            KeyCode::Enter => self.request_run_selected(),
            KeyCode::Char('a') => self.request_run("auto".to_string()),
            KeyCode::Char('R') => self.request_race(),
            KeyCode::Char('g') => self.request_route(),
            KeyCode::Char('y') => {
                self.toggle_yolo();
                Action::None
            }
            KeyCode::Char('d') => {
                self.dry_run = !self.dry_run;
                self.status = if self.dry_run {
                    "dry-run ON — nothing will be spawned".to_string()
                } else {
                    "dry-run off".to_string()
                };
                Action::None
            }
            KeyCode::Char('s') => {
                self.score = !self.score;
                self.status = if self.score {
                    "JEV scoring on".to_string()
                } else {
                    "JEV scoring off".to_string()
                };
                Action::None
            }
            KeyCode::Char('D') => {
                self.status = "re-probing harnesses (doctor)…".to_string();
                Action::RefreshDoctor
            }
            KeyCode::Char('?') => {
                self.show_help = !self.show_help;
                Action::None
            }
            _ => Action::None,
        }
    }
}

pub fn fmt_duration_ms(ms: u128) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

pub fn format_jev(jev: &JevOutcome) -> String {
    match jev {
        JevOutcome::Scored {
            score,
            threshold,
            gate_pass,
            model,
        } => format!(
            "JEV score {score:.2} (threshold {threshold:.2}) gate {} [{model}]",
            if *gate_pass { "PASS" } else { "FAIL" }
        ),
        JevOutcome::RulesOnlyFallback { reason } => {
            format!("JEV rules-only fallback (not scored): {reason}")
        }
        JevOutcome::NotScored { reason } => format!("JEV not scored: {reason}"),
    }
}

pub fn format_run_result(result: &RunResult) -> Vec<String> {
    let mut lines = vec![
        format!(
            "{}  model={}  exit={}  duration={}{}",
            result.harness,
            result.model.as_deref().unwrap_or("(default)"),
            result.exit_code.map_or("—".to_string(), |c| c.to_string()),
            fmt_duration_ms(result.duration_ms),
            if result.timed_out { "  TIMED OUT" } else { "" }
        ),
        format_jev(&result.jev),
    ];
    for note in &result.notes {
        lines.push(format!("note: {note}"));
    }
    if !result.argv.is_empty() {
        lines.push(format!("argv: {}", result.argv.join(" ")));
    }
    lines.push(String::new());
    lines.push("--- stdout ---".to_string());
    if result.stdout.is_empty() {
        lines.push("(empty)".to_string());
    } else {
        lines.extend(result.stdout.lines().map(str::to_string));
    }
    if !result.stderr.is_empty() {
        lines.push(String::new());
        lines.push("--- stderr ---".to_string());
        lines.extend(result.stderr.lines().map(str::to_string));
    }
    lines
}

pub fn format_route(route: &RouteOutcome) -> Vec<String> {
    let mut lines = vec![
        format!("JEV route → {}", route.recommended_harness),
        format!("source: {}", route.source),
        format!("detail: {}", route.detail),
        format!("candidates: {}", route.candidates.join(", ")),
    ];
    if let Some(confidence) = route.confidence {
        lines.push(format!("confidence: {confidence:.2}"));
    }
    lines.push(format!("note: {}", route.note));
    lines.push(String::new());
    lines.push("Selected in the harness list — Enter / Ctrl-R runs it.".to_string());
    lines
}

pub fn format_history_entry(entry: &HistoryEntry) -> String {
    let mark = if entry.success { "ok " } else { "ERR" };
    let jev = match &entry.jev {
        JevOutcome::Scored {
            score, gate_pass, ..
        } => format!("JEV {score:.2}{}", if *gate_pass { "✓" } else { "✗" }),
        JevOutcome::RulesOnlyFallback { .. } => "JEV fallback".to_string(),
        JevOutcome::NotScored { .. } => "JEV —".to_string(),
    };
    let preview: String = entry
        .prompt_preview
        .chars()
        .map(|c| if c == '\n' { ' ' } else { c })
        .take(40)
        .collect();
    format!(
        "{mark} {} exit={} {} {jev}  {preview}",
        entry.harness,
        entry.exit_code.map_or("—".to_string(), |c| c.to_string()),
        fmt_duration_ms(entry.duration_ms)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use copper_harness::service::JevStatus;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
    }

    fn harness(name: &str, installed: bool) -> HarnessStatus {
        HarnessStatus {
            harness: name.to_string(),
            kind: "cli".to_string(),
            command: name.to_string(),
            installed,
            path: installed.then(|| format!("/usr/bin/{name}")),
            version: installed.then(|| format!("{name} 1.0")),
            detail: None,
            description: format!("{name} desc"),
            verification: "verified".to_string(),
            source: "builtin".to_string(),
        }
    }

    fn app_with_harnesses() -> App {
        let mut app = App::new();
        app.apply_doctor(DoctorReport {
            harnesses: vec![
                harness("codex", true),
                harness("claude", false),
                harness("opencode", true),
            ],
            jev: JevStatus {
                enabled: true,
                key_present: true,
                threshold: 0.7,
                endpoint: "https://example.invalid".to_string(),
                model: "jev-test".to_string(),
            },
        });
        app
    }

    #[test]
    fn defaults_yolo_off_score_on_focus_prompt() {
        let app = App::new();
        assert!(!app.yolo);
        assert!(!app.dry_run);
        assert!(app.score);
        assert_eq!(app.focus, Focus::Prompt);
    }

    #[test]
    fn focus_cycles_with_tab_and_backtab() {
        let mut app = App::new();
        assert_eq!(app.focus, Focus::Prompt);
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Model);
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Cwd);
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Timeout);
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Harnesses);
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Prompt);
        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.focus, Focus::Harnesses);
    }

    #[test]
    fn q_types_in_prompt_but_quits_in_list() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "quit?");
        assert_eq!(app.prompt.text, "quit?");
        app.focus = Focus::Harnesses;
        assert!(matches!(
            app.handle_key(key(KeyCode::Char('q'))),
            Action::Quit
        ));
    }

    #[test]
    fn esc_and_ctrl_c_quit_from_anywhere() {
        let mut app = app_with_harnesses();
        assert!(matches!(app.handle_key(key(KeyCode::Esc)), Action::Quit));
        assert!(matches!(app.handle_key(ctrl('c')), Action::Quit));
        app.focus = Focus::Harnesses;
        assert!(matches!(app.handle_key(ctrl('c')), Action::Quit));
    }

    #[test]
    fn list_navigation_clamps() {
        let mut app = app_with_harnesses();
        app.focus = Focus::Harnesses;
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(app.selected, 0);
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.selected, 2);
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(app.selected, 2, "clamped at bottom");
        app.handle_key(key(KeyCode::Home));
        assert_eq!(app.selected, 0);
        app.handle_key(key(KeyCode::Char('G')));
        assert_eq!(app.selected, 2);
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.selected, 1);
    }

    #[test]
    fn space_toggles_race_selection() {
        let mut app = app_with_harnesses();
        app.focus = Focus::Harnesses;
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char(' ')));
        assert_eq!(app.race_names(), vec!["codex", "opencode"]);
        app.handle_key(key(KeyCode::Char(' ')));
        assert_eq!(app.race_names(), vec!["codex"]);
    }

    #[test]
    fn enter_in_list_runs_selected_with_opts() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "fix the bug");
        app.model.text = "some-model".to_string();
        app.cwd.text = "/tmp/work".to_string();
        app.timeout.text = "120".to_string();
        app.focus = Focus::Harnesses;
        app.handle_key(key(KeyCode::Char('j')));
        match app.handle_key(key(KeyCode::Enter)) {
            Action::Run {
                harness,
                prompt,
                opts,
            } => {
                assert_eq!(harness, "claude");
                assert_eq!(prompt, "fix the bug");
                assert_eq!(opts.model.as_deref(), Some("some-model"));
                assert_eq!(opts.cwd.as_deref(), Some("/tmp/work"));
                assert_eq!(opts.timeout_secs, Some(120));
                assert!(!opts.yolo, "yolo stays off unless toggled");
                assert!(opts.score);
            }
            other => panic!("expected Run, got {other:?}"),
        }
        assert!(app.running.is_some(), "running indicator set");
        // A second run request while running is refused, not queued.
        assert!(matches!(app.handle_key(ctrl('r')), Action::None));
        assert!(app.status.contains("already running"));
    }

    #[test]
    fn ctrl_r_runs_from_prompt_and_a_runs_auto() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "hello");
        match app.handle_key(ctrl('r')) {
            Action::Run { harness, .. } => assert_eq!(harness, "codex"),
            other => panic!("expected Run, got {other:?}"),
        }
        app.running = None;
        app.focus = Focus::Harnesses;
        match app.handle_key(key(KeyCode::Char('a'))) {
            Action::Run { harness, .. } => assert_eq!(harness, "auto"),
            other => panic!("expected Run(auto), got {other:?}"),
        }
    }

    #[test]
    fn empty_prompt_blocks_run_race_and_route() {
        let mut app = app_with_harnesses();
        app.focus = Focus::Harnesses;
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(matches!(app.handle_key(key(KeyCode::Enter)), Action::None));
        assert_eq!(app.focus, Focus::Prompt, "focus moves to the empty prompt");
        app.focus = Focus::Harnesses;
        assert!(matches!(
            app.handle_key(key(KeyCode::Char('R'))),
            Action::None
        ));
        assert!(matches!(
            app.handle_key(key(KeyCode::Char('g'))),
            Action::None
        ));
        assert!(app.running.is_none());
    }

    #[test]
    fn race_needs_marked_harnesses_and_carries_names() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "race me");
        app.focus = Focus::Harnesses;
        assert!(matches!(
            app.handle_key(key(KeyCode::Char('R'))),
            Action::None
        ));
        assert!(app.status.contains("no harnesses marked"));
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char(' ')));
        match app.handle_key(key(KeyCode::F(6))) {
            Action::Race { names, prompt, .. } => {
                assert_eq!(names, vec!["codex", "opencode"]);
                assert_eq!(prompt, "race me");
            }
            other => panic!("expected Race, got {other:?}"),
        }
    }

    #[test]
    fn route_uses_marked_as_candidates_else_none() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "route me");
        match app.handle_key(key(KeyCode::F(7))) {
            Action::Route { candidates, .. } => assert_eq!(candidates, None),
            other => panic!("expected Route, got {other:?}"),
        }
        app.running = None;
        app.focus = Focus::Harnesses;
        app.handle_key(key(KeyCode::Char(' ')));
        match app.handle_key(key(KeyCode::Char('g'))) {
            Action::Route { candidates, .. } => {
                assert_eq!(candidates, Some(vec!["codex".to_string()]));
            }
            other => panic!("expected Route, got {other:?}"),
        }
    }

    #[test]
    fn yolo_only_via_explicit_toggle() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "yolo in prompt text");
        assert!(!app.yolo, "typing the word does not enable yolo");
        app.focus = Focus::Harnesses;
        app.handle_key(key(KeyCode::Char('y')));
        assert!(app.yolo);
        assert!(app.status.contains("YOLO ON"));
        match app.handle_key(key(KeyCode::Enter)) {
            Action::Run { opts, .. } => assert!(opts.yolo),
            other => panic!("expected Run, got {other:?}"),
        }
        app.running = None;
        app.handle_key(key(KeyCode::F(8)));
        assert!(!app.yolo);
    }

    #[test]
    fn timeout_field_digits_only_and_validated() {
        let mut app = app_with_harnesses();
        type_str(&mut app, "hi");
        app.focus = Focus::Timeout;
        type_str(&mut app, "12a3");
        assert_eq!(app.timeout.text, "123");
        app.timeout.text = "0".to_string();
        app.focus = Focus::Harnesses;
        assert!(matches!(app.handle_key(key(KeyCode::Enter)), Action::None));
        assert!(app.status.contains("greater than 0"));
        assert_eq!(app.focus, Focus::Timeout);
        app.timeout.text = "99999999999999999999999999".to_string();
        app.focus = Focus::Harnesses;
        assert!(matches!(app.handle_key(key(KeyCode::Enter)), Action::None));
        assert!(app.status.contains("not a whole number"));
    }

    #[test]
    fn text_editing_basics() {
        let mut f = TextField::new();
        for c in "héllo".chars() {
            f.insert_char(c);
        }
        assert_eq!(f.text, "héllo");
        f.move_left();
        f.move_left();
        f.insert_char('X');
        assert_eq!(f.text, "hélXlo");
        f.backspace();
        assert_eq!(f.text, "héllo");
        f.delete();
        assert_eq!(f.text, "hélo");
        f.home();
        assert_eq!(f.cursor, 0);
        f.end();
        assert_eq!(f.cursor, f.text.len());
        f.backspace();
        assert_eq!(f.text, "hél");
    }

    #[test]
    fn multiline_prompt_editing_and_cursor_moves() {
        let mut app = App::new();
        type_str(&mut app, "first line");
        app.handle_key(key(KeyCode::Enter));
        type_str(&mut app, "second");
        assert_eq!(app.prompt.text, "first line\nsecond");
        assert_eq!(app.prompt.line_col(), (1, 6));
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.prompt.line_col(), (0, 6));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.prompt.line_col(), (1, 6));
        app.handle_key(key(KeyCode::Home));
        assert_eq!(app.prompt.line_col(), (1, 0));
        app.handle_key(ctrl('w'));
        assert_eq!(
            app.prompt.text, "first line\nsecond",
            "nothing before cursor"
        );
        app.handle_key(key(KeyCode::End));
        app.handle_key(ctrl('w'));
        assert_eq!(app.prompt.text, "first line\n");
        app.handle_key(ctrl('u'));
        assert_eq!(app.prompt.text, "first line\n");
        app.handle_key(key(KeyCode::Backspace));
        assert_eq!(app.prompt.text, "first line");
    }

    #[test]
    fn apply_run_formats_stdout_stderr_and_jev_gate() {
        let mut app = app_with_harnesses();
        let result = RunResult {
            harness: "codex".to_string(),
            model: Some("m1".to_string()),
            exit_code: Some(0),
            duration_ms: 1500,
            stdout: "done\n".to_string(),
            stderr: "a warning".to_string(),
            timed_out: false,
            argv: vec!["codex".to_string(), "exec".to_string()],
            notes: vec!["routing: JEV chose codex".to_string()],
            jev: JevOutcome::Scored {
                score: 0.87,
                threshold: 0.7,
                gate_pass: true,
                model: "jev-test".to_string(),
            },
        };
        app.apply_run(Ok(result));
        let joined = app.result_lines.join("\n");
        assert!(joined.contains("exit=0"));
        assert!(joined.contains("1.5s"));
        assert!(joined.contains("JEV score 0.87"));
        assert!(joined.contains("gate PASS"));
        assert!(joined.contains("--- stdout ---"));
        assert!(joined.contains("done"));
        assert!(joined.contains("--- stderr ---"));
        assert!(joined.contains("a warning"));
        assert!(app.running.is_none());
    }

    #[test]
    fn apply_run_flags_rules_only_fallback() {
        let mut app = app_with_harnesses();
        let result = RunResult {
            harness: "claude".to_string(),
            model: None,
            exit_code: None,
            duration_ms: 42,
            stdout: String::new(),
            stderr: String::new(),
            timed_out: true,
            argv: Vec::new(),
            notes: Vec::new(),
            jev: JevOutcome::RulesOnlyFallback {
                reason: "no key".to_string(),
            },
        };
        app.apply_run(Ok(result));
        let joined = app.result_lines.join("\n");
        assert!(joined.contains("TIMED OUT"));
        assert!(joined.contains("rules-only fallback"));
        assert!(joined.contains("(empty)"));
    }

    #[test]
    fn apply_route_selects_recommended() {
        let mut app = app_with_harnesses();
        app.apply_route(Ok(RouteOutcome {
            recommended_harness: "opencode".to_string(),
            source: "jev".to_string(),
            detail: "confidence 0.90".to_string(),
            candidates: vec!["codex".to_string(), "opencode".to_string()],
            confidence: Some(0.9),
            probabilities: None,
            note: "recommendation only".to_string(),
        }));
        assert_eq!(app.selected, 2);
        assert!(app.result_lines.join("\n").contains("source: jev"));
    }

    #[test]
    fn doctor_refresh_keeps_selection_and_race_marks_by_name() {
        let mut app = app_with_harnesses();
        app.selected = 2;
        app.race_selected.insert(2);
        // Same harnesses, different order.
        app.apply_doctor(DoctorReport {
            harnesses: vec![
                harness("opencode", true),
                harness("codex", true),
                harness("claude", false),
            ],
            jev: JevStatus {
                enabled: false,
                key_present: false,
                threshold: 0.7,
                endpoint: String::new(),
                model: String::new(),
            },
        });
        assert_eq!(app.selected_harness().unwrap().harness, "opencode");
        assert_eq!(app.race_names(), vec!["opencode"]);
    }

    #[test]
    fn first_doctor_load_selects_first_installed() {
        let mut app = App::new();
        app.apply_doctor(DoctorReport {
            harnesses: vec![harness("hermes", false), harness("codex", true)],
            jev: JevStatus {
                enabled: false,
                key_present: false,
                threshold: 0.7,
                endpoint: String::new(),
                model: String::new(),
            },
        });
        assert_eq!(app.selected_harness().unwrap().harness, "codex");
    }

    #[test]
    fn history_entry_format() {
        let entry = HistoryEntry {
            ts_unix: 0,
            harness: "codex".to_string(),
            model: None,
            exit_code: Some(0),
            duration_ms: 250,
            timed_out: false,
            success: true,
            prompt_preview: "fix\nit".to_string(),
            jev: JevOutcome::Scored {
                score: 0.9,
                threshold: 0.7,
                gate_pass: true,
                model: "jev-test".to_string(),
            },
        };
        let line = format_history_entry(&entry);
        assert!(line.contains("ok  codex"));
        assert!(line.contains("JEV 0.90✓"));
        assert!(line.contains("fix it"));
    }

    #[test]
    fn results_scroll_keys() {
        let mut app = App::new();
        app.handle_key(key(KeyCode::PageDown));
        assert_eq!(app.result_scroll, 10);
        app.handle_key(key(KeyCode::PageUp));
        app.handle_key(key(KeyCode::PageUp));
        assert_eq!(app.result_scroll, 0);
    }
}
