use super::*;
use crate::app::tests::vim_main;
use data::{Once, Status};

fn received(id: u64) -> Msg {
    Msg {
        id: Some(id),
        at: 1797238860,
        text: "Hi".into(),
        status: Status::Received,
        unfetched: true,
        file: None,
        poll: None,
        event: None,
        once: None,
        ..Msg::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn spoken_events_and_stable_numbers() {
    let (dir, mut m) = vim_main("spoken");
    let i = m.engine.data.people();
    m.engine.data.contacts.insert(
        i,
        Contact {
            key: [7; 32],
            verified: true,
            petname: Some("bob".into()),
            messages: vec![received(1)],
            ..Contact::default()
        },
    );
    m.select(i);
    let mut s = Session::default();
    s.refresh(&m);
    assert_eq!(
        lines::message(&m, 0, 1, "09:01", None),
        "Message 1 from bob at 09:01: Hi"
    );
    assert!(s.out.contains(&format!("Chat {}, bob, 0 unread", i + 1)));
    s.out.clear();
    let mut own = received(2);
    own.mine = true;
    own.status = Status::Queued;
    own.text = "Hello".into();
    let mut secret = received(3);
    secret.once = Some(Once::Held("private".into()));
    secret.text = data::ONCE_WAITING.into();
    m.engine.data.contacts[i].messages.extend([own, secret]);
    s.refresh(&m);
    assert_eq!(s.out.len(), 3);
    assert_eq!(s.out[1], "Message 2 queued");
    assert_eq!(
        lines::message(&m, 1, 2, "09:02", Some(1)),
        "Message 2 from you in reply to 1 at 09:02: Hello"
    );
    assert_eq!(
        lines::message(&m, 2, 3, "09:08", None),
        "Secret 3 from bob at 09:08, open once with /open 3"
    );
    assert_eq!(
        lines::message(&m, 1, 2, "09:02", None),
        "Message 2 from you at 09:02: Hello"
    );
    m.engine.data.contacts[i].messages[1].once = Some(Once::Gone);
    assert_eq!(
        lines::message(&m, 1, 2, "09:02", None),
        "Secret 2 sent at 09:02"
    );
    m.engine.data.contacts[i].messages[1].once = None;
    assert!(s.submit(&mut m, "/reply 3 wrong").is_err());
    assert!(!s.out.join("").contains("private"));
    s.out.clear();
    s.refresh(&m);
    assert!(s.out.is_empty());
    for (state, expected) in [
        (Status::Sending(1), "Message 2 sending"),
        (Status::Sent, "Message 2 accepted by relay"),
    ] {
        m.engine.data.contacts[i].messages[1].status = state;
        s.refresh(&m);
        assert_eq!(s.out, [expected]);
        s.out.clear();
    }
    m.engine.data.contacts[i].messages[1].status = Status::Failed("offline".into());
    assert_eq!(
        lines::delivery(2, &m.messages()[1]).as_deref(),
        Some("Message 2 failed: offline")
    );
    m.engine.data.contacts[i].messages[1].status = Status::Sent;
    m.engine.data.contacts[i].messages[1].delivered = true;
    s.refresh(&m);
    assert_eq!(s.out, ["Message 2 delivered"]);
    s.out.clear();
    m.engine.data.contacts[i].messages[1].read = true;
    s.refresh(&m);
    assert_eq!(s.out, ["Message 2 read"]);
    s.out.clear();

    assert!(m.engine.open_once(i, 2).is_ok());
    assert!(m.engine.open_once(i, 2).is_err());
    s.refresh(&m);
    assert_eq!(s.out, ["Secret 3 opened"]);
    assert!(m.messages()[0].unfetched);
    m.engine.data.contacts[i].messages.remove(0);
    assert_eq!(s.row(&m, "3"), Ok(1));
    assert!(s.row(&m, "1").is_err());
    s.out.clear();
    s.refresh(&m);
    assert_eq!(s.out, ["Message 1 no longer available"]);
    let mut file = received(4);
    file.file = Some(data::FileMsg {
        id: 4,
        name: "map.png".into(),
        size: 122880,
        done: 1,
        data: None,
        large: None,
        picture: true,
    });
    m.engine.data.contacts[i].messages.push(file);
    assert_eq!(
        lines::message(&m, 2, 4, "09:04", None),
        "Image file 4 from bob at 09:04: map.png, 120 KiB, save it in termchat"
    );
    m.engine.data.contacts[i].messages[2]
        .file
        .as_mut()
        .unwrap()
        .large = Some(data::Large::default());
    assert_eq!(
        lines::message(&m, 2, 4, "09:04", None),
        "File offer 4 from bob at 09:04: map.png, 120 KiB, save it in termchat"
    );
    m.engine.data.contacts[i]
        .messages
        .extend((5..17).map(received));
    s.out.clear();
    s.page(&m, false);
    assert_eq!(s.out.len(), 10);
    s.out.clear();
    s.page(&m, true);
    assert_eq!(s.out.len(), 5);
    m.engine.data.contacts[i].messages[4].edited = true;
    assert_eq!(
        lines::message(&m, 4, 6, "09:09", None),
        "Edited message 6 from bob at 09:09: Hi"
    );
    m.engine.data.contacts[i].unread = 2;
    s.out.clear();
    s.list(&m, "");
    assert_eq!(s.out, [format!("Chat {}, 2 unread", i + 1)]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_history_and_groups() {
    let (dir, mut m) = vim_main("plain-group");
    m.engine.create_group("Garden").unwrap();
    m.engine.create_group_channel(0, "plans").unwrap();
    let mut s = Session::default();
    s.refresh(&m);
    let group = m.engine.data.people() + 1;
    s.submit(&mut m, &format!("/chat {group}")).unwrap();
    m.absorb();
    s.refresh(&m);
    s.submit(&mut m, "/channels").unwrap();
    assert!(
        s.out
            .iter()
            .any(|v| v.starts_with("Group Garden, channel 2, plans"))
    );
    m.engine
        .poll(0, "When?", vec!["Monday".into(), "Tuesday".into()], false)
        .unwrap();
    let p = m.messages().len() - 1;
    assert_eq!(
        lines::message(&m, p, 6, "09:06", None),
        "Poll 6 from you at 09:06, Monday 0 votes, Tuesday 0 votes: When?"
    );
    let start = engine::now() + 86400;
    m.engine.event(0, "Lunch", start, None, None).unwrap();
    let e = m.messages().len() - 1;
    let (day, time) = lines::local(start);
    assert_eq!(
        lines::message(&m, e, 7, "09:07", None),
        format!("Event 7 from you at 09:07, starts {day} at {time}: Lunch")
    );
    m.engine.data.groups[0].messages.push(Msg {
        status: Status::System,
        text: "bob joined".into(),
        file: None,
        poll: None,
        event: None,
        once: None,
        ..Msg::default()
    });
    assert_eq!(
        lines::message(&m, e + 1, 8, "09:10", None),
        "Group Garden at 09:10: bob joined"
    );
    let mut system = m.messages().last().unwrap().clone();
    system.text = "carol joined".into();
    m.engine.data.groups[0].messages.push(system);
    s.refresh(&m);
    s.out.clear();
    s.refresh(&m);
    assert!(s.out.is_empty());
    s.submit(&mut m, "/channel 2").unwrap();
    m.absorb();
    s.refresh(&m);
    for bad in [
        "/chat 0",
        "/chat -1",
        "/chat 18446744073709551616",
        "/channel 99",
        "/accept 99",
        "/reply 1",
        "/reply 0 test",
    ] {
        assert!(s.submit(&mut m, bad).is_err())
    }
    assert_ne!(m.feed, GroupFeed::default());
    s.submit(&mut m, "/channel 1").unwrap();
    m.absorb();
    s.refresh(&m);
    let len = m.messages().len();
    s.submit(&mut m, "/mut").unwrap();
    assert_eq!(m.messages().len(), len);
    assert!(s.out.last().unwrap().starts_with("unknown command"));
    for (text, want) in [("Hello", "Hello"), ("//help", "/help"), ("/1", "/1")] {
        s.submit(&mut m, text).unwrap();
        assert_eq!(m.messages().last().unwrap().text, want, "{}", m.status);
    }
    m.absorb();
    s.refresh(&m);
    let n = s.id(m.messages().last().unwrap());
    s.submit(&mut m, &format!("/reply {n} yes")).unwrap();
    m.absorb();
    s.submit(&mut m, &format!("/thread {n}")).unwrap();
    assert!(s.out.last().unwrap().ends_with(": yes"));
    s.submit(&mut m, "/search Hello").unwrap();
    assert!(s.out.last().unwrap().contains("Hello"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn old_settings_keep_the_normal_unlock_screen_and_keys() {
    use ratatui::{Terminal, backend::TestBackend};
    let dir = std::env::temp_dir().join(format!("plain-old-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state");
    std::fs::write(&path, "").unwrap();
    std::fs::write(settings::path(&path), "{}").unwrap();
    let mut app = App::new(path);
    assert_eq!(app.settings, Settings::default());
    app.on_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    assert!(matches!(&app.screen,Screen::Unlock(u) if &*u.input=="a"));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &app)).unwrap();
    let cells = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(cells.contains("│") && !cells.contains("--plain"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fuzz_numbered_commands_and_single_line_output() {
    for c in (0..=0x10ffff)
        .step_by(137)
        .filter_map(char::from_u32)
        .chain('\0'..='\x7f')
    {
        let line = format!("/reply {c}7{c} hi");
        let (cmd, args) = split(&line);
        assert_eq!(cmd, "/reply");
        let (n, _) = split(args);
        if let Ok(i) = index(n) {
            assert_eq!(n.parse::<usize>(), Ok(i + 1))
        }
        assert!(!lines::clean(&line).contains(char::is_control));
    }
}
