#![no_main]
use libfuzzer_sys::fuzz_target;
use termchat_core::signature;

fuzz_target!(|input: &[u8]| {
    let _ = signature::verify_clear(input);
    let _ = signature::verify(b"", input, true);
});
