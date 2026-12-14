#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::{Body, GroupCiphertext, GroupInner};

// ADR-027: the two parsers of a group message.
fuzz_target!(|data: &[u8]| {
    if let Ok(c) = GroupCiphertext::decode(data) {
        // Anything accepted must encode back to the same bytes.
        assert_eq!(c.encode(), data);
    }
    if let Ok(inner) = GroupInner::from_padded(data) {
        if let Body::GroupChannels { seq, channels, .. }
        | Body::GroupChannelsV2 { seq, channels, .. } = &inner.body
        {
            assert_eq!(
                channels.iter().any(|c| c.admins_only),
                matches!(inner.body, Body::GroupChannelsV2 { .. })
            );
            assert!(termchat_proto::check_group_channels(*seq, channels).is_ok());
        }
        if let Body::ChannelRules {
            seq, slow, speakers, ..
        } = &inner.body
        {
            assert!(termchat_proto::check_channel_rules(*seq, *slow, speakers).is_ok());
        }
        // ADR-077: a secret goes one to one, never in a group.
        assert!(!matches!(inner.body, Body::Once { .. }));
        if let Body::InChannel { channel, body } = &inner.body {
            // ADR-075: the inner post decoded on its own, never a wrapper.
            let post = termchat_proto::channel_post(channel, body);
            assert!(!matches!(post, Ok(Body::InChannel { .. }) | Err(_)));
        }
        match inner.body {
            // A kind from a newer version (ADR-025): read, never sent.
            Body::Unknown => assert!(inner.to_padded().is_err()),
            _ => assert_eq!(inner.to_padded().ok().as_deref(), Some(data)),
        }
    }
});
