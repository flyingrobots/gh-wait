//! Composition root for the `gh-wait-view` terminal UI binary.

#![forbid(unsafe_code)]

use crossterm::event::{self, Event};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use gh_wait_adapters::view_fs::ViewFileSource;
use gh_wait_schema::{CliAction, CliArgs, ViewArgs, parse_cli_os};
use gh_wait_view::tui::{Action, ViewModel, render};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::env;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const HELP_SYNOPSIS: &str = "gh-wait-view [--history DIR] [--dag FILE] [--focus OWNER/REPO#N]";
const PKG_VERSION: &str = env!("CARGO_PKG_VERSION");
const REFRESH_INTERVAL: Duration = Duration::from_millis(1500);

fn main() -> ExitCode {
    let raw_args: Vec<OsString> = env::args_os().skip(1).collect();
    let is_root_version = raw_args.len() == 1
        && raw_args
            .first()
            .is_some_and(|arg| arg == "--version" || arg == "-V");

    let argv = if is_root_version {
        raw_args
    } else {
        let mut with_cmd: Vec<OsString> = Vec::with_capacity(raw_args.len().saturating_add(1));
        with_cmd.push(OsString::from("view"));
        with_cmd.extend(raw_args);
        with_cmd
    };

    match parse_cli_os(&argv) {
        Err(err) => {
            eprintln!("{}", err.message);
            ExitCode::from(2)
        }
        Ok(CliAction::Help { .. }) => {
            println!("{HELP_SYNOPSIS}");
            ExitCode::SUCCESS
        }
        Ok(CliAction::Version { .. }) => {
            println!("gh-wait-view {PKG_VERSION}");
            ExitCode::SUCCESS
        }
        Ok(CliAction::Command(CliArgs::View(view_args))) => match run_viewer(view_args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("gh-wait-view: {err}");
                ExitCode::from(1)
            }
        },
        Ok(CliAction::Command(_)) => {
            eprintln!("unexpected non-view command");
            ExitCode::from(2)
        }
    }
}

fn resolve_history_dir(args: &ViewArgs) -> PathBuf {
    if let Some(dir) = args.history.as_deref() {
        return PathBuf::from(dir);
    }
    if let Some(dir) = env::var_os("PARLEY_VOUS_HISTORY").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(xdg) = env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("parley-vous/history");
    }
    env::var_os("HOME")
        .map_or_default(PathBuf::from)
        .join(".local/state/parley-vous/history")
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        install_panic_restore_hook();
        enable_raw_mode()?;
        if let Err(err) = execute!(io::stdout(), EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
}

fn install_panic_restore_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev(info);
    }));
}

fn run_viewer(args: ViewArgs) -> io::Result<()> {
    let history_dir = resolve_history_dir(&args);
    let mut source = ViewFileSource::new(history_dir, args.dag.map(PathBuf::from));
    let initial_feed = source.read(None);
    let home = args.focus.unwrap_or_default();

    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    let size = terminal.size()?;
    let mut model = ViewModel::new(initial_feed, home, size.width, size.height);
    let mut next_refresh = Instant::now() + REFRESH_INTERVAL;

    loop {
        terminal.draw(|frame| render(frame, &model))?;

        let timeout = next_refresh.saturating_duration_since(Instant::now());
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) if model.handle_key(key) == Action::Quit => break,
                Event::Resize(cols, rows) => model.resize(cols, rows),
                _ => {}
            }
        }

        if Instant::now() >= next_refresh {
            let updated = source.read(Some(model.feed()));
            model.apply_feed(updated);
            next_refresh = Instant::now() + REFRESH_INTERVAL;
        }
    }

    Ok(())
}
