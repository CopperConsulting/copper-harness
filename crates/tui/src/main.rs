//! copper-harness-tui: terminal UI over the shared core service layer
//! (`copper_harness::service`). No adapter/JEV logic lives here; runs,
//! races, routing, doctor, and history all go through `Service`, exactly
//! like the CLI and API server. Runs execute on a worker thread and
//! report back over a channel so the UI stays responsive.

mod app;
mod ui;

use app::{Action, App};
use copper_harness::config::Config;
use copper_harness::runner::RunResult;
use copper_harness::service::{DoctorReport, RaceOutcome, RouteOutcome, Service};
use crossterm::event::{self, Event};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::ExecutableCommand;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{self, IsTerminal};
use std::process::ExitCode;
use std::sync::mpsc::{channel, Receiver, Sender};

const HELP: &str = "\
copper-harness-tui — terminal UI for copper-harness

USAGE:
    copper-harness-tui [--config PATH]

OPTIONS:
    --config PATH   config file (default: copper-harness search paths)
    -h, --help      print this help
    -V, --version   print version

Requires an interactive terminal (stdin and stdout must be TTYs).

KEYS:
    Tab / Shift-Tab   cycle focus: prompt -> model -> cwd -> timeout -> harnesses
    Ctrl-R or F5      run selected harness (from any field)
    Enter             run selected (harness list) / newline (prompt)
    a                 run \"auto\" (JEV-routed)          [harness list]
    Space             mark/unmark harness for race      [harness list]
    R or F6           race marked harnesses
    g or F7           JEV route (marked = candidates, else all available)
    y or F8           toggle yolo (permission bypass; default OFF, shown in header)
    d / s             toggle dry-run / JEV scoring      [harness list]
    D                 re-run doctor                     [harness list]
    j/k, arrows       move in harness list; Home/G top/bottom
    PgUp / PgDn       scroll results
    Ctrl-W / Ctrl-U   delete word / to line start       [text fields]
    ?                 help overlay                      [harness list]
    q                 quit                              [harness list]
    Esc / Ctrl-C      quit (anywhere)
";

enum WorkerMsg {
    Doctor(DoctorReport),
    Run(Result<RunResult, String>),
    Race(Result<RaceOutcome, String>),
    Route(Result<RouteOutcome, String>),
}

fn parse_args(args: &[String]) -> Result<Option<String>, String> {
    let mut config: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--config" {
            i += 1;
            config = Some(
                args.get(i)
                    .ok_or_else(|| "--config needs a PATH argument".to_string())?
                    .clone(),
            );
        } else if let Some(path) = arg.strip_prefix("--config=") {
            if path.is_empty() {
                return Err("--config needs a PATH argument".to_string());
            }
            config = Some(path.to_string());
        } else {
            return Err(format!("unknown argument '{arg}' (try --help)"));
        }
        i += 1;
    }
    Ok(config)
}

fn spawn_doctor(service: Service, tx: Sender<WorkerMsg>) {
    std::thread::spawn(move || {
        let _ = tx.send(WorkerMsg::Doctor(service.doctor()));
    });
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("copper-harness-tui {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let config_path = match parse_args(&args) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("copper-harness-tui: {e}");
            return ExitCode::from(2);
        }
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!(
            "copper-harness-tui: requires an interactive terminal \
             (stdin and stdout must be TTYs); use the copper-harness CLI for scripting"
        );
        return ExitCode::from(2);
    }
    let config = match Config::load(config_path.as_deref()) {
        Ok(config) => config,
        Err(e) => {
            eprintln!("copper-harness-tui: {e}");
            return ExitCode::from(2);
        }
    };
    let service = Service::new(config);
    match run_ui(service) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("copper-harness-tui: {e}");
            ExitCode::from(1)
        }
    }
}

fn run_ui(service: Service) -> io::Result<()> {
    let mut app = App::new();
    app.history = service.history(30);

    let (tx, rx): (Sender<WorkerMsg>, Receiver<WorkerMsg>) = channel();
    spawn_doctor(service.clone(), tx.clone());

    // Restore the terminal even if rendering panics.
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = io::stdout().execute(LeaveAlternateScreen);
        original_hook(info);
    }));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    stdout.execute(EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    let result = event_loop(&mut terminal, &mut app, &service, &tx, &rx);

    disable_raw_mode()?;
    terminal.backend_mut().execute(LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    service: &Service,
    tx: &Sender<WorkerMsg>,
    rx: &Receiver<WorkerMsg>,
) -> io::Result<()> {
    loop {
        terminal.draw(|frame| ui::render(frame, app))?;

        if event::poll(ui::poll_timeout(app))? {
            if let Event::Key(key) = event::read()? {
                match app.handle_key(key) {
                    Action::Quit => return Ok(()),
                    Action::None => {}
                    Action::RefreshDoctor => spawn_doctor(service.clone(), tx.clone()),
                    Action::Run {
                        harness,
                        prompt,
                        opts,
                    } => {
                        let service = service.clone();
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(WorkerMsg::Run(service.run(&harness, &prompt, &opts)));
                        });
                    }
                    Action::Race {
                        names,
                        prompt,
                        opts,
                    } => {
                        let service = service.clone();
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(WorkerMsg::Race(service.race(&names, &prompt, &opts)));
                        });
                    }
                    Action::Route { prompt, candidates } => {
                        let service = service.clone();
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(WorkerMsg::Route(service.route(&prompt, candidates)));
                        });
                    }
                }
            }
        }

        while let Ok(msg) = rx.try_recv() {
            match msg {
                WorkerMsg::Doctor(report) => app.apply_doctor(report),
                WorkerMsg::Run(outcome) => {
                    app.apply_run(outcome);
                    app.history = service.history(30);
                }
                WorkerMsg::Race(outcome) => {
                    app.apply_race(outcome);
                    app.history = service.history(30);
                }
                WorkerMsg::Route(outcome) => app.apply_route(outcome),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_config_arg_forms() {
        assert_eq!(parse_args(&[]).unwrap(), None);
        assert_eq!(
            parse_args(&["--config".to_string(), "a.toml".to_string()]).unwrap(),
            Some("a.toml".to_string())
        );
        assert_eq!(
            parse_args(&["--config=b.toml".to_string()]).unwrap(),
            Some("b.toml".to_string())
        );
        assert!(parse_args(&["--config".to_string()]).is_err());
        assert!(parse_args(&["--config=".to_string()]).is_err());
        assert!(parse_args(&["--bogus".to_string()]).is_err());
    }
}
