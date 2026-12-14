//! Slash commands live only in the message composer.
use super::{Input, Main, Popup, SearchAllState, engine, refresh_search_all};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Expire,
    File,
    Search,
    Mute,
    Once,
    Help,
}

/// Name, arguments, what it does (shown by `/help`), action.
const COMMANDS: &[(&str, &str, &str, Action)] = &[
    (
        "/expire",
        "off|5m|1h|1d|1w",
        "disappearing messages in this chat",
        Action::Expire,
    ),
    ("/file", "path", "send a file", Action::File),
    (
        "/search",
        "text",
        "search this chat, or all chats",
        Action::Search,
    ),
    (
        "/mute",
        "off|1h|1d|always",
        "mute this chat, group or channel",
        Action::Mute,
    ),
    (
        "/once",
        "",
        "send a secret they can open once",
        Action::Once,
    ),
    ("/help", "", "this list", Action::Help),
];

/// The rows of the `/help` window.
pub(crate) fn help_rows() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    COMMANDS
        .iter()
        .map(|&(name, args, about, _)| (name, args, about))
}

fn usage(name: &str, arg: &str) -> String {
    format!("{name} {arg}").trim_end().to_owned()
}

pub(super) fn reserved(text: &str) -> bool {
    text.strip_prefix('/')
        .is_some_and(|s| s.starts_with('/') || s.starts_with(char::is_alphabetic))
}

fn parse(text: &str) -> Result<(Action, &str), String> {
    let (name, arg) = text
        .split_once(char::is_whitespace)
        .map_or((text, ""), |(n, a)| (n, a.trim()));
    let Some(&(_, syntax, _, action)) = COMMANDS.iter().find(|c| c.0 == name) else {
        return Err(format!("unknown command {name}, // sends text"));
    };
    if syntax.is_empty() != arg.is_empty()
        || (syntax.contains('|') && !syntax.split('|').any(|s| s == arg))
    {
        return Err(format!("usage: {}", usage(name, syntax)));
    }
    Ok((action, arg))
}

impl Main {
    pub(crate) fn command_hint(&self) -> Option<String> {
        if !self.input.starts_with('/') || self.input.starts_with("//") {
            return None;
        }
        let prefix = self.input.split_whitespace().next()?;
        let matches: Vec<_> = COMMANDS
            .iter()
            .filter(|c| c.0 == prefix || (prefix == &*self.input && c.0.starts_with(prefix)))
            .collect();
        match matches.as_slice() {
            [] => None,
            [(name, syntax, _, _)] => Some(usage(name, syntax)),
            _ => Some(matches.iter().map(|c| c.0).collect::<Vec<_>>().join("  ")),
        }
    }

    pub(super) fn run_command(&mut self) -> bool {
        if !reserved(&self.input) || self.input.starts_with("//") {
            return false;
        }
        let line = self.input.take();
        self.status = match parse(&line).and_then(|(action, arg)| self.execute(action, arg)) {
            Ok(done) => done,
            Err(e) => {
                // A mistyped command or `/etc/hosts …` meant as text must not be lost.
                self.input = Input::from(line.as_str());
                e
            }
        };
        true
    }

    pub(super) fn open_search(&mut self, arg: &str) {
        self.popup = Some(if self.current().is_some() {
            Popup::Search(Input::from(arg))
        } else {
            let mut state = SearchAllState {
                input: Input::from(arg),
                ..Default::default()
            };
            refresh_search_all(&self.engine, &mut state);
            Popup::SearchAll(state)
        });
    }

    fn execute(&mut self, action: Action, arg: &str) -> Result<String, String> {
        let group = self.group_index();
        if group.is_none()
            && self.current().is_none()
            && !matches!(action, Action::Help | Action::Search)
        {
            return Err("open a chat first".into());
        }
        match action {
            Action::Help => {
                self.popup = Some(Popup::Commands);
                Ok("input commands".into())
            }
            Action::Search => {
                self.open_search(arg);
                Ok("search".into())
            }
            // ADR-077: a contact's chat only; the engine says why not.
            Action::Once if group.is_some() => {
                Err("a secret goes to a contact, not a group".into())
            }
            Action::Once => {
                self.popup = Some(Popup::SendOnce(Input::default()));
                Ok("send once".into())
            }
            Action::File => match self.submit_send_file(arg)? {
                Popup::Notice(note) => Ok(note),
                popup => {
                    self.popup = Some(popup);
                    Ok("review file".into())
                }
            },
            Action::Expire => {
                let timer = match arg {
                    "off" => None,
                    "1w" => Some(604_800),
                    _ => Some(
                        crate::cli::seconds(arg)
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or("invalid timer")?,
                    ),
                };
                if let Some(g) = group {
                    self.engine.set_group_timer(g, timer)?;
                } else {
                    self.engine.edit(self.selected, |c| c.expires_in = timer);
                }
                Ok(format!("disappearing: {arg}"))
            }
            Action::Mute => {
                let until = match arg {
                    "off" => None,
                    "always" => Some(u64::MAX),
                    _ => Some(engine::now() + crate::cli::seconds(arg).ok_or("invalid mute")?),
                };
                let scope = match group {
                    Some(g) if self.feed != engine::GroupFeed::default() => {
                        self.engine
                            .set_channel_mute(g, self.write_channel()?, until)?;
                        "channel"
                    }
                    Some(g) => {
                        let old = self.engine.data.groups[g].muted_until;
                        self.engine.data.groups[g].muted_until = until;
                        if !self.engine.persist() {
                            self.engine.data.groups[g].muted_until = old;
                            return Err("could not save the group mute".into());
                        }
                        "group"
                    }
                    None => {
                        self.engine.edit(self.selected, |c| c.muted_until = until);
                        "chat"
                    }
                };
                Ok(format!("{scope} mute: {arg}"))
            }
        }
    }

    pub(super) fn complete(&mut self) {
        if let Some(cycle) = &mut self.completion {
            self.input
                .replace_before_cursor(cycle.start, &cycle.names[0]);
            cycle.names.rotate_left(1);
            return;
        }
        let before = self.input.before_cursor();
        let start = before
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
        let word = &before[start..];
        let names = if start == 0 && word.starts_with('/') {
            COMMANDS
                .iter()
                .filter(|c| c.0.starts_with(word))
                // A command that takes an argument gets its space, ready for it.
                .map(|c| {
                    if c.1.is_empty() {
                        c.0.to_owned()
                    } else {
                        format!("{} ", c.0)
                    }
                })
                .collect()
        } else if word.starts_with('@') {
            let Some(group) = self.current_group() else {
                return;
            };
            let prefix = word.to_lowercase();
            let mut names: Vec<_> = group
                .members()
                .iter()
                .filter_map(|m| group.base_name_of(&m.ed25519))
                .map(|name| format!("@{name}"))
                .filter(|name| name.to_lowercase().starts_with(&prefix))
                .collect();
            names.sort();
            names.dedup();
            names
        } else {
            return;
        };
        self.completion = Cycle::begin(&mut self.input, start, names);
    }
}

pub(super) struct Cycle {
    start: usize,
    names: Vec<String>,
}

impl Cycle {
    fn begin(input: &mut Input, start: usize, names: Vec<String>) -> Option<Self> {
        let mut common = names.first()?.as_str();
        for name in &names[1..] {
            while !name.starts_with(common) {
                common = common.strip_suffix(|_: char| true)?;
            }
        }
        if names.len() == 1 || common.len() >= input.before_cursor().len() - start {
            input.replace_before_cursor(start, common);
        }
        (names.len() > 1).then_some(Self { start, names })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn syntax_and_durations() {
        assert_eq!(
            parse("/file   ~/two words  "),
            Ok((Action::File, "~/two words"))
        );
        assert_eq!(parse("/search  чат  1 "), Ok((Action::Search, "чат  1")));
        assert_eq!(parse("/help"), Ok((Action::Help, "")));
        for text in [
            "/help x",
            "/file   ",
            "/search",
            "/expire 30s",
            "/mute 1w",
            "/mute 1d off",
            "/usr/bin",
            "/ошибка",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
        for text in ["/", "/ ", "/1", " /help"] {
            assert!(!reserved(text));
        }
        for arg in ["off", "5m", "1h", "1d", "1w"] {
            assert_eq!(parse(&format!("/expire {arg}")), Ok((Action::Expire, arg)));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn composer_commands() {
        let dir = std::env::temp_dir().join(format!("termchat-commands-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state");

        let engine = engine::Engine::setup(
            &path,
            &engine::Setup {
                relay_url: "ws://127.0.0.1:9/",
                onion_url: None,
                tor: false,
                nickname: "alice",
                password: "correct horse battery staple violin",
            },
        )
        .unwrap();
        let mut main = Main::new(engine, &path);
        let g = main.engine.create_group("team").unwrap();
        main.popup = None;
        let press = |main: &mut Main, code| {
            main.on_key(
                KeyEvent::new(code, KeyModifiers::NONE),
                false,
                &mut Settings::default(),
            )
        };
        main.select(0);
        main.input.insert("/he");
        assert_eq!(main.command_hint().as_deref(), Some("/help"));
        press(&mut main, KeyCode::Tab);
        press(&mut main, KeyCode::Enter);
        assert!(matches!(main.popup.take(), Some(Popup::Commands)));
        for (arg, seconds) in [
            ("5m", Some(300)),
            ("1h", Some(3600)),
            ("1d", Some(86400)),
            ("1w", Some(604800)),
            ("off", None),
        ] {
            main.input.insert(&format!("/expire {arg}"));
            main.send();
            assert_eq!(main.current().unwrap().expires_in, seconds);
        }
        main.input.insert("/search hello");
        main.send();
        assert!(matches!(main.popup.take(), Some(Popup::Search(s)) if &*s == "hello"));
        main.select(main.engine.data.people() + g);
        main.input.insert("/search hello");
        main.send();
        assert!(matches!(main.popup.take(), Some(Popup::SearchAll(s)) if &*s.input == "hello"));
        let file = dir.join("two words.txt");
        std::fs::write(&file, b"test").unwrap();
        main.input.insert(&format!("/file {}", file.display()));
        main.send();
        assert!(
            main.messages().last().is_some_and(|m| m.file.is_some()),
            "{}",
            main.status
        );
        let before = main.messages().len();
        main.input = Input::from("/expier 1h");
        press(&mut main, KeyCode::Enter);

        assert_eq!(main.status, "unknown command /expier, // sends text");
        assert_eq!(&*main.input, "/expier 1h");
        assert_eq!(main.messages().len(), before);
        for (line, expected) in [
            ("//help", "/help"),
            ("//текст", "/текст"),
            ("/1", "/1"),
            ("// TODO", "// TODO"),
            ("///x", "//x"),
        ] {
            main.input = Input::from(line);
            main.send();
            assert_eq!(
                main.messages().last().map(|m| m.text.as_str()),
                Some(expected)
            );
        }
        main.input = Input::from("/expire 1w");
        main.send();
        assert!(main.status.contains("main admin"));
        main.input = Input::from("/mute 1d");
        main.send();
        assert!(engine::muted(main.engine.data.groups[g].muted_until));
        main.input = Input::from("/mute off");
        main.send();
        assert_eq!(main.engine.data.groups[g].muted_until, None);
        let dev = main.engine.create_group_channel(g, "dev").unwrap();
        main.switch_feed(engine::GroupFeed::Channel(dev));
        main.input.insert("/mute always");
        main.send();
        assert_eq!(
            main.engine.data.groups[g].channel_mute(&dev),
            Some(u64::MAX)
        );
        assert_eq!(main.engine.data.groups[g].muted_until, None);
        let roster = main.engine.data.groups[g].roster.as_mut().unwrap();
        for (n, name) in [(1, "alice"), (2, "alina")] {
            roster.members.push(termchat_core::proto::RosterMember {
                ed25519: [n; 32],
                curve25519: [n; 32],
                nickname: name.into(),
                reader: [0; 16],
            });
        }
        for (line, outputs) in [
            ("/ex", vec!["/expire "]),
            ("/he", vec!["/help"]),
            ("/z", vec!["/z"]),
            ("/", vec!["/", "/expire ", "/file "]),
            ("Привет @alic", vec!["Привет @alice"]),
            ("@z", vec!["@z"]),
            ("@a", vec!["@ali", "@alice", "@alina", "@alice"]),
        ] {
            main.input = Input::from(line);
            main.completion = None;
            for expected in outputs {
                press(&mut main, KeyCode::Tab);
                assert_eq!(&*main.input, expected);
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
