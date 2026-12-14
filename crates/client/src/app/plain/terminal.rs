use super::*;
use crossterm::{
    event::{
        DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange, Event,
        EventStream, KeyEventKind,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use futures_util::StreamExt;
use std::io::{self, IsTerminal, Write, stdout};
use zeroize::Zeroizing;

#[derive(Default)]
struct Terminal {
    alternate: bool,
    typing: bool,
}
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.close();
        let _ = execute!(stdout(), DisableBracketedPaste, DisableFocusChange);
        let _ = terminal::disable_raw_mode();
    }
}
impl Terminal {
    fn close(&mut self) -> io::Result<()> {
        if self.alternate {
            execute!(stdout(), LeaveAlternateScreen)?;
            self.alternate = false;
        }
        Ok(())
    }
    fn open(&mut self, s: &mut Session, m: &mut Main, arg: &str) -> io::Result<()> {
        let row = match s.row(m, arg) {
            Ok(i)
                if m.current().is_some()
                    && !m.messages()[i].mine
                    && matches!(m.messages()[i].once, Some(data::Once::Held(_))) =>
            {
                i
            }
            _ => {
                s.say("Secret unavailable");
                return Ok(());
            }
        };
        if std::env::var_os("TERM").is_some_and(|v| v == "dumb") {
            s.say("Secret window unavailable");
            return Ok(());
        }
        execute!(stdout(), EnterAlternateScreen)?;
        self.alternate = true;
        match m.engine.open_once(m.selected, row) {
            Ok(text) => {
                // Raw mode: a bare LF would not return to the line start.
                let safe = Zeroizing::new(engine::clean(&text).replace('\n', "\r\n"));
                write!(
                    stdout(),
                    "Secret. Enter or Esc closes this window.\r\n{}",
                    *safe
                )?;
                stdout().flush()?;
            }
            Err(e) => {
                self.close()?;
                s.say(e)
            }
        }
        Ok(())
    }
    fn print(&mut self, s: &mut Session) -> io::Result<()> {
        if self.alternate || s.out.is_empty() {
            return Ok(());
        }
        let mut out = stdout().lock();
        if self.typing {
            write!(out, "\r\n")?;
            self.typing = false
        }
        for line in s.out.drain(..) {
            write!(out, "{line}\r\n")?
        }
        out.flush()
    }
}
pub async fn run(app: &mut App) -> io::Result<()> {
    if matches!(app.screen, Screen::Setup(_)) {
        return Err(io::Error::other(
            "Create a profile with termchat init first",
        ));
    }
    if !io::stdin().is_terminal() || !stdout().is_terminal() {
        return Err(io::Error::other("--plain requires a terminal"));
    }
    terminal::enable_raw_mode()?;
    let mut term = Terminal::default();
    execute!(stdout(), EnableBracketedPaste, EnableFocusChange)?;
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut s = Session::default();
    let mut input = Input::default();
    s.say("Locked. Enter password");
    term.print(&mut s)?;
    while !app.quit {
        let unlocked = matches!(app.screen, Screen::Main(_));
        let event = tokio::select! {
            event=events.next()=>match event {Some(event)=>Some(event?),None=>break},
            ev=app.relay_event()=>{
                app.on_relay(ev);
                // A new contact can be inserted ahead of Notes or a group.
                // Keep the current input and draft bound to their original chat.
                if let Screen::Main(m)=&mut app.screen
                    && let Some((n,_))=s.active
                    && let Some(i)=locate(m,s.chats[n-1])
                    && i!=m.selected {
                    m.selected=i;
                    m.absorb();
                }
                None
            },
            _=tick.tick()=>{app.on_tick();None},
        };
        if let Some(event) = event {
            if let Event::Key(k) = event
                && k.kind == KeyEventKind::Press
                && k.modifiers.contains(KeyModifiers::CONTROL)
                && matches!(k.code, KeyCode::Char('c' | 'q' | 'd'))
            {
                break;
            }
            if matches!(event, Event::FocusLost | Event::FocusGained) {
                app.focused = Some(event == Event::FocusGained);
                if event == Event::FocusLost {
                    term.close()?
                }
            } else if !matches!(
                event,
                Event::Paste(_)
                    | Event::Key(KeyEvent {
                        kind: KeyEventKind::Press,
                        ..
                    })
            ) {
                continue;
            } else if app.idle_lock() {
                // Never apply a late keystroke to the password field.
            } else if term.alternate {
                if matches!(
                    event,
                    Event::Key(KeyEvent {
                        code: KeyCode::Esc | KeyCode::Enter,
                        ..
                    })
                ) {
                    term.close()?
                }
            } else if matches!(app.screen, Screen::Unlock(_)) {
                match event {
                    Event::Key(k) => app.on_key(k),
                    Event::Paste(text) => app.on_paste(&text),
                    _ => {}
                }
                if matches!(app.screen, Screen::Main(_)) {
                    s.say("Unlocked. /help lists commands")
                }
            } else if let Screen::Main(m) = &mut app.screen {
                let hidden = s.once;
                match event {
                    Event::Key(KeyEvent {
                        code: KeyCode::Esc, ..
                    }) => {
                        input = Input::default();
                        s.once = false;
                        s.say("Cancelled")
                    }
                    Event::Key(KeyEvent {
                        code: KeyCode::Enter,
                        ..
                    }) => {
                        if term.typing {
                            write!(stdout(), "\r\n")?;
                            stdout().flush()?;
                            term.typing = false
                        }
                        let line = input.take();
                        match split(&line) {
                            ("/lock", "") if !hidden => app.lock(),
                            ("/quit", "") if !hidden => break,
                            ("/open", arg) if !hidden => term.open(&mut s, m, arg)?,
                            _ => {
                                if let Err(e) = s.submit(m, &line) {
                                    s.say(e)
                                }
                                m.absorb();
                            }
                        }
                    }
                    _ => {
                        let echo = match event {
                            Event::Paste(text) => {
                                let text = Zeroizing::new(text.replace(['\r', '\n'], " "));
                                input.insert(&text);
                                if hidden {
                                    continue;
                                }
                                lines::clean(&text)
                            }
                            Event::Key(k) => match k.code {
                                KeyCode::Char(c)
                                    if !k.modifiers.contains(KeyModifiers::CONTROL)
                                        && !c.is_control() =>
                                {
                                    input.on_key(k);
                                    if hidden {
                                        continue;
                                    }
                                    lines::clean(&c.to_string())
                                }
                                KeyCode::Backspace | KeyCode::Char('u') => {
                                    input.on_key(k);
                                    if hidden {
                                        continue;
                                    }
                                    format!("\r\n{}", lines::clean(&input))
                                }
                                _ => continue,
                            },
                            _ => continue,
                        };
                        write!(stdout(), "{echo}")?;
                        stdout().flush()?;
                        term.typing = true;
                        continue;
                    }
                }
            }
        }
        match &mut app.screen {
            Screen::Setup(_) => break,
            Screen::Unlock(u) => {
                if unlocked {
                    term.close()?;
                    input = Input::default();
                    s = Session::default();
                    s.say("Locked. Enter password")
                }
                if !u.error.is_empty() {
                    s.say(std::mem::take(&mut u.error));
                    s.say("Enter password")
                }
            }
            Screen::Main(m) => {
                if !m.status.is_empty() {
                    s.say(std::mem::take(&mut m.status))
                }
                match m.popup.take() {
                    Some(Popup::Notice(note)) => s.say(note),
                    Some(_) => s.say("Action requires the full termchat interface"),
                    None => {}
                }
                let previous = s.active;
                s.refresh(m);
                if previous.is_some() && previous != s.active && !input.is_empty() {
                    input = Input::default();
                    s.say("Chat changed, input cancelled")
                }
            }
        }
        term.print(&mut s)?;
    }
    if let Screen::Main(m) = &mut app.screen {
        m.persist()
    }
    Ok(())
}
