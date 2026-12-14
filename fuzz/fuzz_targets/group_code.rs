#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::GroupCode;

// Pasted by the user from anywhere: a group join code (ADR-078). Never an
// invite, never a link code.
fuzz_target!(|data: &str| {
    if let Ok(code) = GroupCode::decode(data) {
        assert_eq!(GroupCode::decode(&code.encode()).as_ref(), Ok(&code));
        assert!(termchat_proto::Invite::decode(&code.encode()).is_err());
        assert!(termchat_proto::Invite::decode_link(&code.encode()).is_err());
    }
});
