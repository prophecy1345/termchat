//! Regression tests of the audit of 2026-12-05 (0.55.1, `0f6c246`).
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use termchat_engine::{Engine, Setup};

/// A wipe that fails after the state file is gone must not let the next
/// save write it back.
#[cfg(unix)]
#[tokio::test]
async fn a_wipe_that_fails_late_saves_nothing_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("termchat-1205-wipe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state");
    let setup = Setup {
        relay_url: "ws://127.0.0.1:1/",
        onion_url: None,
        tor: false,
        nickname: "bob",
        password: "correct horse battery staple violin",
    };
    let mut e = Engine::setup(&path, &setup).unwrap();
    // A folder that cannot be emptied fails the wipe at the very end.
    let stuck = termchat_engine::data::tor_dir(&path).join("stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    std::fs::write(stuck.join("f"), b"x").unwrap();
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o500)).unwrap();
    e.finish_wipe("");
    assert!(!path.exists());
    assert!(!e.persist());
    assert!(!path.exists());
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
