use std::io::{self, stdout};
use std::panic;
use std::time::Instant;

use crossterm::event::{DisableMouseCapture, EnableMouseCapture, EventStream};
use crossterm::execute;
use futures_util::{FutureExt as _, StreamExt as _};
use ratatui::DefaultTerminal;
use review_core::api::{Request, Transport};

use crate::app::{App, Exit};
use crate::draw;
use crate::timings::Timings;

/// Runs the interface until the user quits or the backend fails before showing anything.
///
/// Prints the latency summary to stderr after leaving the alternate screen
/// when `REVIEW_TIMINGS=1`.
pub async fn run(
    mut transport: impl Transport,
    started: Instant,
    revset: String,
) -> io::Result<Exit> {
    let mut terminal = ratatui::try_init()?;
    execute!(stdout(), EnableMouseCapture)?;
    let guard = TerminalGuard::install();

    let mut timings = Timings::new(started);
    let result = event_loop(&mut terminal, &mut transport, &mut timings, revset).await;

    drop(guard);
    if std::env::var_os("REVIEW_TIMINGS").is_some_and(|value| value == "1") {
        eprintln!("{}", timings.summary());
    }
    result
}

async fn event_loop(
    terminal: &mut DefaultTerminal,
    transport: &mut impl Transport,
    timings: &mut Timings,
    revset: String,
) -> io::Result<Exit> {
    let mut events = EventStream::new();
    let mut app = App::new(terminal.size()?.into(), revset);
    let mut waiting_since_view = None;
    terminal.draw(|frame| draw(frame, &app))?;

    loop {
        let mut backend_stopped = false;
        let requests = tokio::select! {
            biased;
            event = events.next() => {
                let Some(event) = event else {
                    return Ok(Exit::Quit);
                };
                let (next, requests, exit) = app.handle_terminal(event?);
                app = next;
                if let Some(exit) = exit {
                    return Ok(exit);
                }
                requests
            }
            update = transport.receive() => {
                match update {
                    Some(update) => app = app.handle_update(update),
                    None => backend_stopped = true,
                }
                Vec::new()
            }
        };
        if requests
            .iter()
            .any(|request| matches!(request, Request::Select(_)))
        {
            timings.selection_requested();
            waiting_since_view = Some(app.view.as_ref().map(|view| view.id));
        }
        requests
            .into_iter()
            .for_each(|request| transport.send(request));

        // Everything that is ready is applied before drawing, so a burst of updates costs one frame.
        while !backend_stopped {
            match transport.receive().now_or_never() {
                Some(Some(update)) => app = app.handle_update(update),
                Some(None) => backend_stopped = true,
                None => break,
            }
        }

        if let Some(message) = app.failure.take() {
            return Ok(Exit::Failed(message));
        }
        if backend_stopped {
            return Ok(Exit::Failed("the review backend stopped".to_owned()));
        }
        terminal.draw(|frame| draw(frame, &app))?;
        record_timings(&app, timings, &mut waiting_since_view);
    }
}

fn record_timings(
    app: &App,
    timings: &mut Timings,
    waiting_since_view: &mut Option<Option<review_core::api::ViewId>>,
) {
    if !app.commits.summaries().is_empty() {
        timings.commit_list_drawn();
    }
    let drawn_view = app.first_file_view();
    match (*waiting_since_view, drawn_view) {
        (Some(baseline), Some(drawn)) if baseline != Some(drawn) => {
            timings.diff_drawn();
            *waiting_since_view = None;
        }
        (None, Some(_)) if timings.is_waiting_for_diff() => timings.diff_drawn(),
        _ => {}
    }
}

/// Restores the terminal when dropped and when the program panics.
struct TerminalGuard;

impl TerminalGuard {
    fn install() -> Self {
        let original = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore_terminal();
            original(info);
        }));
        Self
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn restore_terminal() {
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
}
