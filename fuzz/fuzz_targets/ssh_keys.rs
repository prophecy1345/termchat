#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_engine::ssh::{Change, MAX_KEYS, find};

// ADR-082: a message and a file's content, split at the first NUL.
fuzz_target!(|data: &[u8]| {
    let Ok(data) = std::str::from_utf8(data) else {
        return;
    };
    let (text, existing) = data.split_once('\0').unwrap_or((data, ""));
    let keys = find(text);
    assert!(keys.len() <= MAX_KEYS);
    for key in &keys {
        let line = key.line();
        assert!(!line.contains('\n') && !line.contains('\r'));
        assert!(key.fingerprint().starts_with("SHA256:"));
        // What is shown is what parses back: the written line is the same key.
        assert_eq!(find(&line), [key.clone()]);
        match termchat_engine::ssh::change(existing, key) {
            Change::Already => {}
            Change::Append(more) => {
                assert!(more.ends_with(&format!("{line}\n")));
                assert!(matches!(
                    termchat_engine::ssh::change(&format!("{existing}{more}"), key),
                    Change::Already
                ));
            }
            Change::Replace { old, content } => {
                assert!(!old.is_empty() && key.hosts.is_some());
                assert!(content.ends_with(&format!("{line}\n")));
                assert!(content.len() <= existing.len() + line.len() + 2);
            }
        }
    }
});
