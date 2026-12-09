#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_engine::picture::{
    decode, decode_android, is_image, prepare_ai, AI_OUTPUT, MAX_PIXELS, MAX_SHOWN,
};

// ADR-044: anything at all goes in; out comes an error or a picture within
// the limits, never a panic, a hang or a huge allocation.
fuzz_target!(|data: &[u8]| {
    for max_pixels in [6, MAX_PIXELS] {
        if let Ok(p) = decode(data, max_pixels) {
            assert!(is_image(data));
            assert!(p.width <= MAX_SHOWN && p.height <= MAX_SHOWN);
            assert_eq!(p.rgba.len(), p.width as usize * p.height as usize * 4);
        }
        if let Ok(p) = decode_android(data, max_pixels) {
            assert!(is_image(data));
            assert!(p.width <= MAX_SHOWN && p.height <= MAX_SHOWN);
            assert_eq!(p.rgba.len(), p.width as usize * p.height as usize * 4);
            assert!(p
                .rgba
                .chunks_exact(4)
                .all(|px| px[3] != 0 || px[..3].iter().all(|c| c == &0)));
        }
    }
    if let Ok(p) = prepare_ai(data) {
        assert!(p.bytes.len() <= AI_OUTPUT);
        assert!(p.bytes.starts_with(b"\xff\xd8\xff") || p.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
});
