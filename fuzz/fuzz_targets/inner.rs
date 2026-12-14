#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::{Body, Inner};

fuzz_target!(|data: &[u8]| {
    if let Ok(inner) = Inner::from_padded(data) {
        if let Body::GroupLabels { seq, labels, .. } = &inner.body {
            assert!(termchat_proto::check_group_labels(*seq, labels).is_ok());
        }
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
        // ADR-077: a secret that decodes is within its bounds.
        if let Body::Once { text, .. } = &inner.body {
            assert!(!text.is_empty() && text.len() <= termchat_proto::MAX_ONCE_BYTES);
        }
        match inner.body {
            // A kind from a newer version (ADR-025): read, never sent.
            Body::Unknown => assert!(inner.to_padded().is_err()),
            // Anything else accepted must re-pad to the same bytes.
            _ => assert_eq!(inner.to_padded().ok().as_deref(), Some(data)),
        }
    }
});
