#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_engine::emoji::{self, MAX_GRID, MAX_PACK_FILE_BYTES, MAX_PACK_SPRITES};

fuzz_target!(|bytes: &[u8]| {
    let Ok(pack) = emoji::check_pack(bytes) else {
        return;
    };
    assert!(bytes.len() <= MAX_PACK_FILE_BYTES);
    assert!(!pack.sprites.is_empty() && pack.sprites.len() <= MAX_PACK_SPRITES);
    let mut names = std::collections::BTreeSet::new();
    for sprite in &pack.sprites {
        assert!(names.insert(&sprite.name));
        assert!(!sprite.rows.is_empty() && sprite.rows.len() <= MAX_GRID);
        let width = sprite.rows[0].len();
        assert!((1..=MAX_GRID).contains(&width));
        assert!(sprite.rows.iter().all(|row| row.len() == width));
        assert!(sprite.rows.iter().any(|row| row.bytes().any(|b| b != b'.')));
        assert!(sprite
            .rows
            .iter()
            .all(|row| row.bytes().all(|b| matches!(b, b'.' | b'1'..=b'4'))));
    }
    let canonical = emoji::canonical(&pack);
    assert!(canonical.len() <= MAX_PACK_FILE_BYTES);
    assert_eq!(emoji::check_pack(&canonical), Ok(pack.clone()));
    assert_eq!(canonical.len(), emoji::canonical_size(&pack));
    assert!(emoji::pack_valid(&pack));
});
