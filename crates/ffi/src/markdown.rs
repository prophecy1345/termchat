use termchat_engine::markdown::{self, Block, Span};

#[derive(uniffi::Enum)]
pub enum DiffLine {
    Added,
    Removed,
    Hunk,
    Header,
    Context,
}

impl From<markdown::DiffLine> for DiffLine {
    fn from(line: markdown::DiffLine) -> Self {
        use markdown::DiffLine::*;
        match line {
            Added => Self::Added,
            Removed => Self::Removed,
            Hunk => Self::Hunk,
            Header => Self::Header,
            Context => Self::Context,
        }
    }
}

#[derive(uniffi::Record)]
pub struct SavedBlock {
    pub name: String,
    pub label: String,
    pub text: String,
}

#[derive(uniffi::Enum)]
pub enum MarkdownBlock {
    Line {
        spans: Vec<MarkdownSpan>,
    },
    Quote {
        spans: Vec<MarkdownSpan>,
    },
    Bullet {
        spans: Vec<MarkdownSpan>,
    },
    Numbered {
        number: String,
        spans: Vec<MarkdownSpan>,
    },
    Code {
        lines: Option<Vec<DiffLine>>,
        text: String,
    },
}

#[derive(uniffi::Enum)]
pub enum MarkdownSpan {
    Plain {
        text: String,
    },
    Bold {
        text: String,
    },
    Italic {
        text: String,
    },
    Strike {
        text: String,
    },
    Code {
        text: String,
    },
    Link {
        label: String,
        address: String,
    },
    Emoji {
        reference: String,
        name: String,
        pack: Option<String>,
        rows: Vec<String>,
    },
}

/// What a formatting button leaves in the field.
#[derive(uniffi::Record)]
pub struct MarkEdit {
    pub text: String,
    /// In UTF-16 units, as Android counts.
    pub cursor: u32,
}

/// ADR-048: formatting button `mark` (an icon's name) on `text` with the
/// selection from `start` to `end`, in UTF-16 units, as every app does it.
#[uniffi::export]
pub fn apply_mark(text: String, start: u32, end: u32, mark: String) -> MarkEdit {
    // A UTF-16 index to a byte one, down to a char boundary if inside one.
    let byte = |at: u32| {
        let mut units = 0;
        for (b, c) in text.char_indices() {
            units += c.len_utf16();
            if units > at as usize {
                return b;
            }
        }
        text.len()
    };
    let (a, b) = (byte(start.min(end)), byte(start.max(end)));
    let mut text = text.clone();
    let cursor = match termchat_engine::icons::ALL
        .iter()
        .find(|i| i.name() == mark)
    {
        Some(&icon) => markdown::apply(&mut text, a..b, icon),
        None => b,
    };
    let cursor = text[..cursor].encode_utf16().count() as u32;
    MarkEdit { text, cursor }
}

#[uniffi::export]
pub fn parse_markdown(text: String) -> Option<Vec<MarkdownBlock>> {
    Some(
        markdown::parse(&text)?
            .into_iter()
            .map(MarkdownBlock::from)
            .collect(),
    )
}

pub fn convert_block(block: Block, packs: &[termchat_engine::emoji::Pack]) -> MarkdownBlock {
    fn convert_span(span: Span, packs: &[termchat_engine::emoji::Pack]) -> MarkdownSpan {
        match span {
            Span::Emoji {
                reference,
                name,
                pack,
            } => {
                let rows = termchat_engine::emoji::resolve_reference(packs, &reference)
                    .map(|sprite| sprite.rows)
                    .unwrap_or_default();
                MarkdownSpan::Emoji {
                    reference,
                    name,
                    pack,
                    rows,
                }
            }
            other => MarkdownSpan::from(other),
        }
    }
    fn convert_spans(
        spans: Vec<Span>,
        packs: &[termchat_engine::emoji::Pack],
    ) -> Vec<MarkdownSpan> {
        spans
            .into_iter()
            .map(|span| convert_span(span, packs))
            .collect()
    }
    match block {
        Block::Line { spans } => MarkdownBlock::Line {
            spans: convert_spans(spans, packs),
        },
        Block::Quote { spans } => MarkdownBlock::Quote {
            spans: convert_spans(spans, packs),
        },
        Block::Bullet { spans } => MarkdownBlock::Bullet {
            spans: convert_spans(spans, packs),
        },
        Block::Numbered { number, spans } => MarkdownBlock::Numbered {
            number,
            spans: convert_spans(spans, packs),
        },
        Block::Code { text, lines } => MarkdownBlock::Code {
            text,
            lines: lines.map(|v| v.into_iter().map(Into::into).collect()),
        },
    }
}

impl From<Block> for MarkdownBlock {
    fn from(block: Block) -> Self {
        fn convert(spans: Vec<Span>) -> Vec<MarkdownSpan> {
            spans.into_iter().map(MarkdownSpan::from).collect()
        }
        match block {
            Block::Line { spans } => Self::Line {
                spans: convert(spans),
            },
            Block::Quote { spans } => Self::Quote {
                spans: convert(spans),
            },
            Block::Bullet { spans } => Self::Bullet {
                spans: convert(spans),
            },
            Block::Numbered { number, spans } => Self::Numbered {
                number,
                spans: convert(spans),
            },
            Block::Code { text, lines } => Self::Code {
                text,
                lines: lines.map(|v| v.into_iter().map(Into::into).collect()),
            },
        }
    }
}

impl From<Span> for MarkdownSpan {
    fn from(span: Span) -> Self {
        match span {
            Span::Plain { text } => Self::Plain { text },
            Span::Bold { text } => Self::Bold { text },
            Span::Italic { text } => Self::Italic { text },
            Span::Strike { text } => Self::Strike { text },
            Span::Code { text } => Self::Code { text },
            Span::Link { label, address } => Self::Link { label, address },
            Span::Emoji {
                reference,
                name,
                pack,
            } => {
                let rows = match pack.as_deref() {
                    None => termchat_engine::emoji::builtin_sprite(&name)
                        .map(|sprite| sprite.rows)
                        .unwrap_or_default(),
                    Some(_) => Vec::new(),
                };
                Self::Emoji {
                    reference,
                    name,
                    pack,
                    rows,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_count_utf16_as_android_does() {
        // 🙂 is two UTF-16 units: a selection around it lands on its bytes.
        let edit = apply_mark("a🙂b".into(), 1, 3, "bold".into());
        assert_eq!((edit.text.as_str(), edit.cursor), ("a**🙂**b", 5));
        // Backwards works; inside a surrogate pair rounds down to the char.
        let edit = apply_mark("a🙂b".into(), 3, 1, "italic".into());
        assert_eq!(edit.text, "a*🙂*b");
        let edit = apply_mark("a🙂b".into(), 2, 2, "code".into());
        assert_eq!((edit.text.as_str(), edit.cursor), ("a``🙂b", 2));
        let edit = apply_mark("x".into(), 9, 9, "nothing".into());
        assert_eq!((edit.text.as_str(), edit.cursor), ("x", 1));
    }
}
