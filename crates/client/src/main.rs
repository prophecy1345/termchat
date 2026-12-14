//! Terminal client (TUI) for termchat.

use std::io::stdout;
use std::time::Duration;

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, Event as TermEvent, EventStream, KeyEventKind,
};
use crossterm::terminal::SetTitle;
use futures_util::StreamExt;
use termchat::app::App;
use termchat::{data, ui};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("termchat {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    termchat::no_core_dumps();
    // Scriptable mode (ADR-024): a command runs without the TUI and exits.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plain = args == ["--plain"];
    if !plain && !args.is_empty() {
        std::process::exit(termchat::cli::run(&args).await);
    }
    let path = data::home().join("state");
    // A folder without locks (some network drives) must not stop termchat.
    let _lock = match data::lock(&path) {
        Ok(None) => {
            eprintln!("termchat.app is already open in another window");
            std::process::exit(1);
        }
        Ok(Some(file)) => Some(file),
        Err(_) => None,
    };
    if plain {
        let mut app = App::new(path);
        termchat::app::plain::run(&mut app).await?;
        return drain(app).await;
    }
    // Alternate screen, raw mode, and a panic hook that restores the terminal.
    let mut terminal = ratatui::init();
    // Pasted text arrives as one event instead of key presses: otherwise control
    // bytes inside a pasted string would fire hotkeys (delete, report, wipe).
    // Focus changes tell whether a new message needs a notification (ADR-008).
    let _ = crossterm::execute!(stdout(), EnableBracketedPaste, EnableFocusChange);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = crossterm::execute!(
            stdout(),
            DisableBracketedPaste,
            DisableMouseCapture,
            DisableFocusChange
        );
        hook(info);
    }));
    let result = run(&mut terminal, App::new(path)).await;
    let _ = crossterm::execute!(
        stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        DisableFocusChange,
        SetTitle("")
    );
    ratatui::restore();
    result
}

async fn run(terminal: &mut ratatui::DefaultTerminal, mut app: App) -> std::io::Result<()> {
    let mut keys = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut title = String::new();
    let mut mouse = false;
    while !app.quit {
        terminal.draw(|f| ui::render(f, &app))?;
        let now = app.title();
        if now != title {
            let _ = crossterm::execute!(stdout(), SetTitle(&now));
            title = now;
        }
        if app.settings.mouse != mouse {
            mouse = app.settings.mouse;
            let _ = match mouse {
                true => crossterm::execute!(stdout(), EnableMouseCapture),
                false => crossterm::execute!(stdout(), DisableMouseCapture),
            };
        }
        tokio::select! {
            ev = keys.next() => match ev {
                Some(Ok(TermEvent::Key(k))) if k.kind == KeyEventKind::Press => app.on_key(k),
                Some(Ok(TermEvent::Paste(text))) => app.on_paste(&text),
                Some(Ok(TermEvent::Mouse(e))) => app.on_mouse(e),
                Some(Ok(TermEvent::FocusGained)) => app.focused = Some(true),
                Some(Ok(TermEvent::FocusLost)) => app.focused = Some(false),
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(e),
                None => return Ok(()),
            },
            ev = app.relay_event() => app.on_relay(ev),
            _ = tick.tick() => app.on_tick(),
        }
    }
    drain(app).await
}

async fn drain(mut app: App) -> std::io::Result<()> {
    // A request or an accept sent just before Ctrl+Q must still reach the
    // relay: the ratchet has moved on, a lost frame stays lost.
    let until = tokio::time::Instant::now() + QUIT_WAIT;
    while !app.all_answered() {
        tokio::select! {
            ev = app.relay_event() => app.on_relay(ev),
            () = tokio::time::sleep_until(until) => break,
        }
    }
    Ok(())
}

/// The longest Ctrl+Q waits for the relay to take what was sent.
const QUIT_WAIT: Duration = Duration::from_secs(5);
