//! ratatui rendering for the TUI. Layout:
//! header / [harness list + history | prompt + fields + results] / footer.

use crate::app::{format_history_entry, App, Focus, TextField};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;
use std::time::Duration;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn block(title: &str, focused: bool) -> Block<'_> {
    let style = if focused {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(style)
        .title(title.to_string())
}

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(area);
    render_header(frame, app, rows[0]);
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
        .split(rows[1]);
    render_left(frame, app, cols[0]);
    render_right(frame, app, cols[1]);
    render_footer(frame, app, rows[2]);
    if app.show_help {
        render_help(frame, area);
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let jev = match &app.jev {
        None => "JEV: probing…".to_string(),
        Some(j) if !j.enabled => "JEV: disabled in config".to_string(),
        Some(j) if j.key_present => {
            format!("JEV: on ({} gate {:.2})", j.model, j.threshold)
        }
        Some(_) => "JEV: enabled but no key (rules-only fallback)".to_string(),
    };
    let mut spans = vec![
        Span::styled(
            " copper-harness-tui ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(" {jev}  ")),
    ];
    if app.yolo {
        spans.push(Span::styled(
            " YOLO ON ",
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        spans.push(Span::styled(
            "yolo off",
            Style::default().fg(Color::DarkGray),
        ));
    }
    spans.push(Span::raw(if app.dry_run {
        "  DRY-RUN"
    } else {
        "  dry-run off"
    }));
    spans.push(Span::raw(if app.score {
        "  score on"
    } else {
        "  score off"
    }));
    if let Some(running) = &app.running {
        let frame_idx = (running.started.elapsed().as_millis() / 100) as usize % SPINNER.len();
        spans.push(Span::styled(
            format!(
                "  {} {} ({:.1}s)",
                SPINNER[frame_idx],
                running.label,
                running.started.elapsed().as_secs_f64()
            ),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_left(frame: &mut Frame, app: &App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(55),
            Constraint::Length(4),
            Constraint::Percentage(45),
        ])
        .split(area);

    let items: Vec<ListItem> = if !app.doctor_loaded {
        vec![ListItem::new("probing harnesses…")]
    } else if app.harnesses.is_empty() {
        vec![ListItem::new("no harnesses configured")]
    } else {
        app.harnesses
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let mark = if app.race_selected.contains(&i) {
                    "[x]"
                } else {
                    "[ ]"
                };
                let (dot, dot_color) = if h.installed {
                    ("●", Color::Green)
                } else {
                    ("○", Color::Red)
                };
                let version = h.version.as_deref().unwrap_or(if h.installed {
                    "(version unknown)"
                } else {
                    "not installed"
                });
                ListItem::new(Line::from(vec![
                    Span::raw(format!("{mark} ")),
                    Span::styled(dot, Style::default().fg(dot_color)),
                    Span::styled(
                        format!(" {:<11}", h.harness),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!("[{}] {version}", h.verification)),
                ]))
            })
            .collect()
    };
    let mut state = ListState::default();
    if app.doctor_loaded && !app.harnesses.is_empty() {
        state.select(Some(app.selected));
    }
    let list = List::new(items)
        .block(block(
            " Harnesses (j/k move, Space race-mark, Enter run) ",
            app.focus == Focus::Harnesses,
        ))
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    frame.render_stateful_widget(list, rows[0], &mut state);

    let detail = match app.selected_harness() {
        Some(h) => {
            let where_ = h
                .path
                .clone()
                .or_else(|| h.detail.clone())
                .unwrap_or_else(|| h.command.clone());
            format!(
                "{}\n{} · {} · {} · {}",
                h.description, h.kind, where_, h.verification, h.source
            )
        }
        None => "—".to_string(),
    };
    frame.render_widget(
        Paragraph::new(detail)
            .block(block(" Selected ", false))
            .wrap(Wrap { trim: true }),
        rows[1],
    );

    let history_items: Vec<ListItem> = if app.history.is_empty() {
        vec![ListItem::new("no runs recorded yet")]
    } else {
        app.history
            .iter()
            .map(|e| ListItem::new(format_history_entry(e)))
            .collect()
    };
    frame.render_widget(
        List::new(history_items).block(block(" History ", false)),
        rows[2],
    );
}

fn render_right(frame: &mut Frame, app: &App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(7),
            Constraint::Length(3),
            Constraint::Min(3),
        ])
        .split(area);

    // Prompt (multi-line; Enter inserts a newline, Ctrl-R runs).
    let prompt_block = block(
        " Prompt (Enter = newline, Ctrl-R = run) ",
        app.focus == Focus::Prompt,
    );
    let inner = prompt_block.inner(rows[0]);
    let (cursor_line, cursor_col) = app.prompt.line_col();
    let visible = inner.height.max(1) as usize;
    let scroll = cursor_line.saturating_sub(visible - 1) as u16;
    frame.render_widget(
        Paragraph::new(app.prompt.text.clone())
            .block(prompt_block)
            .scroll((scroll, 0)),
        rows[0],
    );
    if app.focus == Focus::Prompt && inner.width > 0 && inner.height > 0 {
        let x = inner.x + (cursor_col as u16).min(inner.width - 1);
        let y = inner.y + ((cursor_line - scroll as usize) as u16).min(inner.height - 1);
        frame.set_cursor_position((x, y));
    }

    // Model / cwd / timeout fields.
    let fields = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(34),
            Constraint::Percentage(43),
            Constraint::Percentage(23),
        ])
        .split(rows[1]);
    render_field(
        frame,
        &app.model,
        " Model (blank = default) ",
        app.focus == Focus::Model,
        fields[0],
    );
    render_field(
        frame,
        &app.cwd,
        " Cwd (blank = here) ",
        app.focus == Focus::Cwd,
        fields[1],
    );
    render_field(
        frame,
        &app.timeout,
        " Timeout secs ",
        app.focus == Focus::Timeout,
        fields[2],
    );

    let results_title = if app.running.is_some() {
        " Results (running…) "
    } else {
        " Results (PgUp/PgDn scroll) "
    };
    frame.render_widget(
        Paragraph::new(app.result_lines.join("\n"))
            .block(block(results_title, false))
            .wrap(Wrap { trim: false })
            .scroll((app.result_scroll, 0)),
        rows[2],
    );
}

fn render_field(frame: &mut Frame, field: &TextField, title: &str, focused: bool, area: Rect) {
    let field_block = block(title, focused);
    let inner = field_block.inner(area);
    // Show the tail when the text is wider than the field.
    let width = inner.width.max(1) as usize;
    let (_, col) = field.line_col();
    let chars: Vec<char> = field.text.chars().collect();
    let start = col.saturating_sub(width - 1).min(chars.len());
    let display: String = chars[start..].iter().collect();
    frame.render_widget(Paragraph::new(display).block(field_block), area);
    if focused && inner.width > 0 && inner.height > 0 {
        let x = inner.x + ((col - start) as u16).min(inner.width - 1);
        frame.set_cursor_position((x, inner.y));
    }
}

fn render_footer(frame: &mut Frame, app: &App, area: Rect) {
    let keys = match app.focus {
        Focus::Harnesses => {
            "j/k move · Space race-mark · Enter run · a run auto · R race · g JEV route · \
             y yolo · d dry-run · s score · D doctor · ? help · q quit"
        }
        Focus::Prompt => {
            "type prompt · Enter newline · Ctrl-R run · F6 race · F7 route · Tab next field · Esc quit"
        }
        _ => "type to edit · Ctrl-R run · F6 race · F7 route · Tab next field · Esc quit",
    };
    let lines = vec![
        Line::from(Span::styled(
            format!(" {}", app.status),
            Style::default().fg(Color::Yellow),
        )),
        Line::from(Span::styled(
            format!(" {keys}"),
            Style::default().fg(Color::DarkGray),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_help(frame: &mut Frame, area: Rect) {
    let width = area.width.saturating_sub(8).min(78);
    let height = 24.min(area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    };
    let text = "\
Keys
  Tab / Shift-Tab   cycle focus: prompt → model → cwd → timeout → harnesses
  Ctrl-R or F5      run selected harness (from any field)
  Enter             run selected (harness list) / newline (prompt)
  a                 run \"auto\" (JEV-routed)      [harness list]
  Space             mark/unmark harness for race  [harness list]
  R or F6           race marked harnesses
  g or F7           JEV route (marked harnesses = candidates, else all)
  y or F8           toggle yolo (permission bypass; default OFF)
  d / s             toggle dry-run / JEV scoring  [harness list]
  D                 re-run doctor                 [harness list]
  j/k, arrows       move in harness list; Home/G top/bottom
  PgUp / PgDn       scroll results
  Ctrl-W / Ctrl-U   delete word / to line start   [text fields]
  ?                 this help                     [harness list]
  q                 quit                          [harness list]
  Esc / Ctrl-C      quit (anywhere)

Runs execute on a worker thread; the UI stays responsive and shows a
spinner. JEV only routes/scores — it never approves critical actions.
A rules-only fallback is always flagged in the results pane.";
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(text)
            .block(block(" Help (? to close) ", true))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

/// Poll timeout for the event loop: short while running so the spinner
/// and elapsed timer animate, relaxed when idle.
pub fn poll_timeout(app: &App) -> Duration {
    if app.running.is_some() {
        Duration::from_millis(100)
    } else {
        Duration::from_millis(250)
    }
}
