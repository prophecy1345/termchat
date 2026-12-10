//! ADR-070: arbitrary side-file bytes must never panic in the strict
//! fixed-size parser. Platform AEAD failure is covered separately.
#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_core::store::parse_device_file;

fuzz_target!(|data: &[u8]| {
    let _ = parse_device_file(data);
});
