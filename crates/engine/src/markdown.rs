//! ADR-048: Markdown shared by the three clients.

#![forbid(unsafe_code)]

use crate::emoji::{self, Pack};
use crate::engine::clean;
use crate::icons::Icon;
use termchat_proto::MAX_TEXT_BYTES;

#[derive(Debug, PartialEq, Eq)]
pub enum Block {
    Line {
        spans: Vec<Span>,
    },
    Quote {
        spans: Vec<Span>,
    },
    Bullet {
        spans: Vec<Span>,
    },
    Numbered {
        number: String,
        spans: Vec<Span>,
    },
    Code {
        text: String,
        lines: Option<Vec<DiffLine>>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Span {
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
    },
}

const FENCE: &str = "```";

struct EmojiState<'a> {
    packs: &'a [Pack],
    message: usize,
    line: usize,
}

/// Parse a display copy of the message. On `None`, show it via `clean_text`.
pub fn parse(text: &str) -> Option<Vec<Block>> {
    parse_with_packs(text, &[])
}

/// The same, with the account's installed emoji packs.
pub fn parse_with_packs(text: &str, packs: &[Pack]) -> Option<Vec<Block>> {
    if text.len() > MAX_TEXT_BYTES {
        return None;
    }
    let mut emoji = EmojiState {
        packs,
        message: 0,
        line: 0,
    };
    let mut blocks = Vec::new();
    for part in parts(text) {
        blocks.push(match part {
            Part::Line(line) => {
                emoji.line = 0;
                block(&line, packs, &mut emoji)
            }
            Part::Code { body, diff, .. } => {
                let text = body.replace('\t', " ");
                let lines = diff.then(|| diff_lines(&text));
                Block::Code { text, lines }
            }
        });
    }
    Some(blocks)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLine {
    Added,
    Removed,
    Hunk,
    Header,
    Context,
}

fn diff_lines(text: &str) -> Vec<DiffLine> {
    let mut hunk = false;
    text.split('\n')
        .map(|line| {
            if line.starts_with("diff --git") {
                hunk = false;
                DiffLine::Header
            } else if line.starts_with("@@") {
                hunk = true;
                DiffLine::Hunk
            } else if (!hunk && (line.starts_with("--- ") || line.starts_with("+++ ")))
                || ["index ", "new file", "deleted file", "rename "]
                    .iter()
                    .any(|p| line.starts_with(p))
            {
                DiffLine::Header
            } else if line.starts_with('+') {
                DiffLine::Added
            } else if line.starts_with('-') {
                DiffLine::Removed
            } else {
                DiffLine::Context
            }
        })
        .collect()
}

enum Part {
    Line(String),
    Code {
        body: String,
        diff: bool,
        removed: usize,
    },
}

// Use the same fence boundaries and sanitisation for rendering and export.
// Count available closers once, so unmatched openers never rescan the suffix.
fn parts(text: &str) -> impl Iterator<Item = Part> + '_ {
    let mut lines = text
        .lines()
        .chain((text.is_empty() || text.ends_with('\n')).then_some(""));
    // Android parses a display copy. A control inside a fence must not
    // change where a saved block ends relative to that copy.
    let closer = |row: &str| row == FENCE || (row.contains('`') && clean(row) == FENCE);
    let mut fences = lines.clone().filter(|s| closer(s)).count();
    std::iter::from_fn(move || {
        let line = clean(lines.next()?);
        let tagged = matches!(line.as_str(), "```diff" | "```patch");
        if line == FENCE {
            fences -= 1;
        }
        if fences == 0 || !(tagged || line == FENCE) {
            return Some(Part::Line(line));
        }
        fences -= 1;
        let mut removed = 0;
        let mut body = String::new();
        for (i, row) in lines.by_ref().take_while(|s| !closer(s)).enumerate() {
            if i != 0 {
                body.push('\n');
            }
            for c in row.chars() {
                if c != '\t' && (termchat_proto::is_unsafe_char(c) || c == '\u{200b}') {
                    removed += 1;
                } else {
                    body.push(c);
                }
            }
        }
        let diff = tagged
            || body
                .lines()
                .find(|s| !s.trim().is_empty())
                .is_some_and(|s| clean(s).starts_with("diff --git "));
        Some(Part::Code {
            body,
            diff,
            removed,
        })
    })
}

pub struct SavedBlock {
    pub name: &'static str,
    pub label: String,
    pub text: String,
}

/// Menu entries are independent of the display formatting preference.
pub fn save_blocks(text: &str) -> Vec<SavedBlock> {
    if text.len() > MAX_TEXT_BYTES || !text.contains('`') {
        return Vec::new();
    }
    let mut blocks: Vec<_> = parts(text)
        .filter_map(|part| {
            let Part::Code {
                mut body,
                diff,
                removed,
            } = part
            else {
                return None;
            };
            body.truncate(body.trim_end_matches('\n').len());
            body.push('\n');
            let mut label = String::from("Save block");
            if removed > 0 {
                label.push_str(&format!(" · {removed} hidden characters removed"));
            }
            Some(SavedBlock {
                name: if diff { "block.diff" } else { "block.txt" },
                label,
                text: body,
            })
        })
        .collect();
    if blocks.len() > 1 {
        for (i, block) in blocks.iter_mut().enumerate() {
            let first: String = block
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(32)
                .collect();
            block.label.insert_str(
                "Save block".len(),
                &format!(" {} · {}", i + 1, first.replace('\t', " ")),
            );
        }
    }
    blocks
}

fn list_prefix(line: &str) -> Option<(&str, &str)> {
    if let Some(body) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some(("", body));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    Some((&line[..digits], line[digits..].strip_prefix(". ")?))
}

fn block<'a>(line: &str, packs: &'a [Pack], emoji: &mut EmojiState<'a>) -> Block {
    if let Some(body) = line.strip_prefix("> ") {
        return Block::Quote {
            spans: inline(body, packs, emoji),
        };
    }
    if let Some((number, body)) = list_prefix(line)
        && list_prefix(body).is_none()
    {
        let spans = inline(body, packs, emoji);
        return if number.is_empty() {
            Block::Bullet { spans }
        } else {
            Block::Numbered {
                number: number.to_owned(),
                spans,
            }
        };
    }
    Block::Line {
        spans: inline(line, packs, emoji),
    }
}

#[derive(Clone, Copy)]
enum Kind {
    // The two italic markers have separate closing positions.
    Mark(Mark),
    Escape,
    Label,
    Image,
    EndLabel,
    Paren,
    EndParen,
    BareAddress,
    Emoji,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Bold,
    Star,
    Underscore,
    Strike,
    Code,
}

struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    close: Option<usize>,
}

fn reference_parts(reference: &str) -> Option<(Option<&str>, &str)> {
    let inner = reference.strip_prefix(':')?.strip_suffix(':')?;
    Some(match inner.split_once('/') {
        Some((pack, name)) => (Some(pack), name),
        None => (None, inner),
    })
}

fn resolved_reference(reference: &str, packs: &[Pack]) -> Option<(Option<String>, String)> {
    let (pack, name) = reference_parts(reference)?;
    match pack {
        None if emoji::builtin_sprite(name).is_some() => Some((None, name.to_string())),
        Some(pack) if emoji::resolve(packs, pack, name).is_some() => {
            Some((Some(pack.to_string()), name.to_string()))
        }
        _ => None,
    }
}

fn emoji_span(reference: &str, state: &mut EmojiState<'_>) -> Option<Span> {
    if state.line >= emoji::MAX_LINE_EMOJI || state.message >= emoji::MAX_MESSAGE_EMOJI {
        return None;
    }
    let (pack, name) = resolved_reference(reference, state.packs)?;
    state.line += 1;
    state.message += 1;
    Some(Span::Emoji {
        reference: reference.to_string(),
        name,
        pack,
    })
}

fn styled_inner(text: &str, style: Mark, packs: &[Pack], state: &mut EmojiState<'_>) -> Vec<Span> {
    let tokens = tokens(text, packs);
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut start = 0;
    let styled = |text: String| match style {
        Mark::Bold => Span::Bold { text },
        Mark::Star | Mark::Underscore => Span::Italic { text },
        Mark::Strike => Span::Strike { text },
        Mark::Code => Span::Code { text },
    };
    for token in tokens {
        match token.kind {
            Kind::Escape => {
                plain.push_str(&text[start..token.start]);
                plain.push_str(&text[token.start + 1..token.end]);
                start = token.end;
            }
            Kind::Emoji => {
                let reference = &text[token.start..token.end];
                if let Some(span) = emoji_span(reference, state) {
                    plain.push_str(&text[start..token.start]);
                    if !plain.is_empty() {
                        spans.push(styled(std::mem::take(&mut plain)));
                        plain.clear();
                    }
                    spans.push(span);
                    start = token.end;
                }
            }
            _ => {}
        }
    }
    plain.push_str(&text[start..]);
    if !plain.is_empty() {
        spans.push(styled(plain));
    }
    spans
}

fn tokens(line: &str, packs: &[Pack]) -> Vec<Token> {
    let mut chars = line.char_indices().peekable();
    let mut tokens = Vec::new();
    while let Some((start, ch)) = chars.next() {
        let rest = &line[start..];
        let kind = match ch {
            '*' | '_' | '~' | '`' => {
                let mut count = 1;
                while chars.next_if(|&(_, next)| next == ch).is_some() {
                    count += 1;
                }
                let mark = match (ch, count) {
                    ('*', 2) => Mark::Bold,
                    ('*', 1) => Mark::Star,
                    ('_', 1) => {
                        let before = line[..start].chars().next_back();
                        let after = chars.peek().map(|&(_, next)| next);
                        if before.is_some_and(char::is_alphanumeric)
                            && after.is_some_and(char::is_alphanumeric)
                        {
                            continue;
                        }
                        Mark::Underscore
                    }
                    ('~', 2) => Mark::Strike,
                    ('`', 1) => Mark::Code,
                    _ => continue,
                };
                Kind::Mark(mark)
            }
            // As in CommonMark, so `C:\Users` and `\d+` keep their backslash.
            '\\' if chars
                .next_if(|&(_, next)| next.is_ascii_punctuation())
                .is_some() =>
            {
                Kind::Escape
            }
            '!' if rest.starts_with("![") => {
                chars.next();
                Kind::Image
            }
            '[' => Kind::Label,
            ']' => Kind::EndLabel,
            '(' => Kind::Paren,
            ')' => Kind::EndParen,
            ':' if emoji::reference_len(rest)
                .is_some_and(|len| resolved_reference(&rest[..len], packs).is_some()) =>
            {
                for _ in 1..emoji::reference_len(rest).unwrap_or(1) {
                    chars.next();
                }
                Kind::Emoji
            }
            ':' if rest.starts_with("://")
                && line[..start].ends_with(|ch: char| ch.is_ascii_alphanumeric()) =>
            {
                Kind::BareAddress
            }
            '<' if rest.starts_with("<!--") => {
                chars.nth(2);
                while let Some((at, ch)) = chars.next() {
                    if ch == '-' && line[at..].starts_with("-->") {
                        chars.nth(1);
                        break;
                    }
                }
                continue;
            }
            '<' if rest.as_bytes().get(1).is_some_and(|&next| {
                next.is_ascii_alphabetic() || matches!(next, b'/' | b'!' | b'?')
            }) =>
            {
                // Leave the entire literal tag together, including any quoted >.
                let mut quote = None;
                for (_, ch) in chars.by_ref() {
                    match quote {
                        Some(q) if ch == q => quote = None,
                        None if matches!(ch, '\'' | '"') => quote = Some(ch),
                        None if ch == '>' => break,
                        _ => {}
                    }
                }
                continue;
            }
            _ => continue,
        };
        tokens.push(Token {
            kind,
            start,
            end: chars.peek().map_or(line.len(), |&(next, _)| next),
            close: None,
        });
    }
    tokens
}

fn pair(tokens: &mut [Token]) {
    let mut marks = [None; 5];
    let mut labels = Vec::new();
    let mut parens = Vec::new();
    // Record closing positions once, including on lines with many failed openers.
    for (i, token) in tokens.iter_mut().enumerate().rev() {
        token.close = match token.kind {
            Kind::Mark(mark) => marks[mark as usize].replace(i),
            Kind::Label | Kind::Image => labels.pop(),
            Kind::EndLabel => {
                labels.push(i);
                None
            }
            Kind::Paren => parens.pop(),
            Kind::EndParen => {
                parens.push(i);
                None
            }
            Kind::Escape | Kind::BareAddress | Kind::Emoji => None,
        };
    }
}

fn unescape(text: &str) -> String {
    let mut chars = text.chars().peekable();
    let mut out = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next_if(char::is_ascii_punctuation)
        {
            out.push(next);
        } else {
            out.push(ch);
        }
    }
    out
}

fn inline<'a>(line: &str, packs: &'a [Pack], emoji: &mut EmojiState<'a>) -> Vec<Span> {
    let mut tokens = tokens(line, packs);
    pair(&mut tokens);
    let mut spans = Vec::new();
    let mut plain = String::new();
    let mut start = 0;
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        i += 1;
        let (spans_out, end) = match (token.kind, token.close) {
            (Kind::Escape, _) => {
                plain.push_str(&line[start..token.start]);
                plain.push_str(&line[token.start + 1..token.end]);
                start = token.end;
                continue;
            }
            (Kind::Mark(mark), Some(end)) if token.end < tokens[end].start => {
                let text = &line[token.end..tokens[end].start];
                if mark == Mark::Code {
                    (
                        vec![Span::Code {
                            text: text.to_owned(),
                        }],
                        end,
                    )
                } else {
                    (styled_inner(text, mark, packs, emoji), end)
                }
            }
            (Kind::Label | Kind::Image, Some(end)) => {
                i = end + 1;
                let Some(open) = tokens.get(i).filter(|open| {
                    matches!(open.kind, Kind::Paren) && open.start == tokens[end].end
                }) else {
                    continue;
                };
                let Some(close) = open.close else {
                    break;
                };
                i = close + 1;
                let address = &line[open.end..tokens[close].start];
                if matches!(token.kind, Kind::Image)
                    || token.end == tokens[end].start
                    || address.is_empty()
                    || address.chars().any(char::is_whitespace)
                {
                    continue;
                }
                let span = Span::Link {
                    label: unescape(&line[token.end..tokens[end].start]),
                    address: unescape(address),
                };
                (vec![span], close)
            }
            (Kind::Emoji, _) => {
                let reference = &line[token.start..token.end];
                match emoji_span(reference, emoji) {
                    Some(span) => (vec![span], i - 1),
                    None => continue,
                }
            }
            (Kind::BareAddress, _) => {
                let end = line[token.start..]
                    .find(char::is_whitespace)
                    .map_or(line.len(), |offset| token.start + offset);
                while tokens.get(i).is_some_and(|next| next.start < end) {
                    i += 1;
                }
                continue;
            }
            _ => continue,
        };
        plain.push_str(&line[start..token.start]);
        if !plain.is_empty() {
            spans.push(Span::Plain {
                text: std::mem::take(&mut plain),
            });
        }
        spans.extend(spans_out);
        i = end + 1;
        start = tokens[end].end;
    }
    plain.push_str(&line[start..]);
    if !plain.is_empty() {
        spans.push(Span::Plain { text: plain });
    }
    spans
}

/// ADR-048: a formatting button on `text` with `selection` (bytes, start
/// first): wraps it, fences it, or prefixes each of its lines. Where the
/// cursor goes, in bytes: inside new markup, or after a link's label.
/// The same in every app; an empty selection is the cursor.
pub fn apply(text: &mut String, selection: std::ops::Range<usize>, mark: Icon) -> usize {
    let (start, end) = (selection.start, selection.end);
    let selected = &text[start..end];
    let (before, after) = match mark {
        Icon::Bold => ("**", "**"),
        Icon::Italic => ("*", "*"),
        Icon::Strike => ("~~", "~~"),
        Icon::Code => ("`", "`"),
        Icon::Link if start == end => ("[", "]()"),
        Icon::Link => {
            text.insert_str(end, "]()");
            text.insert(start, '[');
            return end + 3;
        }
        Icon::CodeBlock => (
            if start == 0 || text[..start].ends_with('\n') {
                "```\n"
            } else {
                "\n```\n"
            },
            if end == text.len() || text[end..].starts_with('\n') {
                "\n```"
            } else {
                "\n```\n"
            },
        ),
        Icon::Quote | Icon::List => {
            let prefix = if mark == Icon::Quote { "> " } else { "- " };
            let line = text[..start].rfind('\n').map_or(0, |n| n + 1);
            let mut replacement = prefix.to_owned();
            let mut lines = text[line..end].split_inclusive('\n').peekable();
            while let Some(chunk) = lines.next() {
                replacement.push_str(chunk);
                if lines.peek().is_some() {
                    replacement.push_str(prefix);
                }
            }
            text.replace_range(line..end, &replacement);
            return line + replacement.len();
        }
        _ => return end,
    };
    // The end marker goes after the selection, or below its last line in a fence.
    let after = if mark == Icon::CodeBlock && selected.ends_with('\n') {
        &after[1..]
    } else {
        after
    };
    text.insert_str(end, after);
    text.insert_str(start, before);
    end + before.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_fences_and_hunks() {
        use DiffLine::*;
        for tag in ["diff", "patch", ""] {
            let input = format!(
                "```{tag}\r\n\r\ndiff --git a b\r\nindex 1\n--- a\n+++ b\n@@ -1 +1 @@\n--- x\n+++ x\n same\ndiff --git b c\n--- b\n+++ c\n```"
            );
            let blocks = parse(&input).unwrap();
            let Block::Code {
                lines: Some(lines), ..
            } = &blocks[0]
            else {
                panic!()
            };
            assert_eq!(
                lines,
                &[
                    Context, Header, Header, Header, Header, Hunk, Removed, Added, Context, Header,
                    Header, Header
                ]
            );
            assert_eq!(save_blocks(&input)[0].name, "block.diff");
        }
        for tag in ["diff", "patch"] {
            assert!(
                matches!(&parse(&format!("```{tag}\n+x\n-y\n```")).unwrap()[..],
                [Block::Code { lines: Some(k), .. }] if k == &[Added, Removed])
            );
        }
        assert!(matches!(
            &parse("```\n- пункт\ndiff --git a b\n```").unwrap()[..],
            [Block::Code { lines: None, .. }]
        ));
        assert!(save_blocks("```diff\n+x").is_empty());
    }

    #[test]
    fn saved_blocks_match_display_except_tabs_and_final_lf() {
        let input = "```patch\r\n+\t\u{202e}x\u{200b}\r\n\r\n```\r\n```\n```";
        let blocks = save_blocks(input);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "+\tx\n");
        assert!(blocks[0].label.contains("2 hidden characters removed"));
        assert_eq!(blocks[1].text, "\n");
        assert_eq!(blocks[1].name, "block.txt");
        assert!(matches!(&parse(input).unwrap()[0], Block::Code { text, .. } if text == "+ x\n"));
    }

    #[test]
    fn export_and_display_agree_on_sanitised_fences() {
        let input = "```diff\n+ok\n`\u{202e}``\noutside\n```";
        let saved = save_blocks(input);
        assert_eq!(saved[0].text, "+ok\n");
        assert_eq!(parse(input), parse(&crate::engine::clean_text(input)));
    }

    fn plain(text: &str) -> Span {
        Span::Plain { text: text.into() }
    }

    fn inline_text(text: &str) -> Vec<Span> {
        let mut emoji = EmojiState {
            packs: &[],
            message: 0,
            line: 0,
        };
        inline(text, &[], &mut emoji)
    }

    #[test]
    fn inline_styles_and_full_link_address() {
        let input = r"**жирный** *star* _under_ ~~strike~~ `**x**\y` [сайт](https://example.org/wiki/A_(B)?x=1#part)";
        assert_eq!(
            parse(input),
            Some(vec![Block::Line {
                spans: vec![
                    Span::Bold {
                        text: "жирный".into()
                    },
                    plain(" "),
                    Span::Italic {
                        text: "star".into()
                    },
                    plain(" "),
                    Span::Italic {
                        text: "under".into()
                    },
                    plain(" "),
                    Span::Strike {
                        text: "strike".into()
                    },
                    plain(" "),
                    Span::Code {
                        text: r"**x**\y".into()
                    },
                    plain(" "),
                    Span::Link {
                        label: "сайт".into(),
                        address: "https://example.org/wiki/A_(B)?x=1#part".into(),
                    },
                ],
            }])
        );
        assert_eq!(
            inline_text(r"[a\]b](file:///a\)b)"),
            vec![Span::Link {
                label: "a]b".into(),
                address: "file:///a)b".into()
            }]
        );
    }

    #[test]
    fn blocks_and_line_breaks() {
        let input = "> **quote**\n- one\n* two\n007. numbered\n```\n- `raw`\n\nlast\n```\n";
        assert_eq!(
            parse(input),
            Some(vec![
                Block::Quote {
                    spans: vec![Span::Bold {
                        text: "quote".into()
                    }]
                },
                Block::Bullet {
                    spans: vec![plain("one")]
                },
                Block::Bullet {
                    spans: vec![plain("two")]
                },
                Block::Numbered {
                    number: "007".into(),
                    spans: vec![plain("numbered")]
                },
                Block::Code {
                    text: "- `raw`\n\nlast".into(),
                    lines: None
                },
                Block::Line { spans: vec![] },
            ])
        );
        assert_eq!(
            parse("```\n**still text with Markdown**"),
            Some(vec![
                Block::Line {
                    spans: vec![plain("```")]
                },
                Block::Line {
                    spans: vec![Span::Bold {
                        text: "still text with Markdown".into()
                    }]
                },
            ])
        );
    }

    #[test]
    fn unsupported_and_unmatched_markup_is_literal() {
        for input in [
            "**unclosed",
            "~~unclosed",
            "[unclosed](example.org/**literal**",
            "[empty]()",
            "[space](not a **URL**)",
            "![**remote**](https://example.org/image.webp)",
            "<img alt='**remote**' src='https://example.org/image.webp'>",
            "<img alt='> [example](https://example.org) **text**'>",
            "<!-- a > **literal** -->",
            "<!-- [example](https://example.org)",
            "https://example.org/*raw*",
            "snake_case_with_underscores",
            "часть_один_два",
            "# heading",
            "| table |",
            "[^footnote]",
            "||spoiler||",
            "  - nested",
            "- - nested",
        ] {
            assert_eq!(
                parse(input),
                Some(vec![Block::Line {
                    spans: vec![plain(input)]
                }]),
                "{input}"
            );
        }
        assert_eq!(
            inline_text(r"\*escaped\* \🪶 \\ C:\Users\me **\d+\***"),
            vec![
                plain(r"*escaped* \🪶 \ C:\Users\me "),
                Span::Bold {
                    text: r"\d+*".into()
                },
            ]
        );
        assert_eq!(
            inline_text("**one**_two_"),
            vec![
                Span::Bold { text: "one".into() },
                Span::Italic { text: "two".into() },
            ]
        );
    }

    #[test]
    fn sanitizes_output_and_limits_input_bytes() {
        assert_eq!(
            parse("**a\u{1b}b** [x\u{202e}](https://example.org/\u{2066}y)"),
            Some(vec![Block::Line {
                spans: vec![
                    Span::Bold { text: "ab".into() },
                    plain(" "),
                    Span::Link {
                        label: "x".into(),
                        address: "https://example.org/y".into()
                    },
                ],
            }])
        );
        let mut input = "я".repeat(MAX_TEXT_BYTES / 2);
        assert!(parse(&input).is_some());
        input.push('\u{1b}');
        assert!(parse(&input).is_none());
    }

    #[test]
    fn long_runs_and_failed_link_openers() {
        for input in [
            "*".repeat(MAX_TEXT_BYTES),
            "[x](".repeat(MAX_TEXT_BYTES / 4),
        ] {
            assert_eq!(
                parse(&input),
                Some(vec![Block::Line {
                    spans: vec![plain(&input)]
                }])
            );
        }
    }

    fn applied(text: &str, sel: std::ops::Range<usize>, mark: Icon) -> (String, usize) {
        let mut t = text.to_string();
        let at = apply(&mut t, sel, mark);
        assert!(t.is_char_boundary(at));
        (t, at)
    }

    fn emoji(reference: &str) -> Span {
        let inner = reference.trim_matches(':');
        let (pack, name) = inner
            .split_once('/')
            .map_or((None, inner), |(p, n)| (Some(p), n));
        Span::Emoji {
            reference: reference.into(),
            name: name.into(),
            pack: pack.map(|p| p.to_string()),
        }
    }

    fn pack() -> Pack {
        emoji::check_pack(
            br#"termchat-emoji-pack 1
name: garden
author: lin
version: 1

[berry]
1.
.1
"#,
        )
        .unwrap()
    }

    #[test]
    fn emoji_references_resolve_only_where_allowed() {
        assert_eq!(
            parse("hi :smile: and :missing:"),
            Some(vec![Block::Line {
                spans: vec![plain("hi "), emoji(":smile:"), plain(" and :missing:")],
            }])
        );
        assert_eq!(
            parse("`:smile:` [:smile:](https://example.org/:smile:)"),
            Some(vec![Block::Line {
                spans: vec![
                    Span::Code {
                        text: ":smile:".into()
                    },
                    plain(" "),
                    Span::Link {
                        label: ":smile:".into(),
                        address: "https://example.org/:smile:".into()
                    },
                ],
            }])
        );
        assert_eq!(
            parse("```\n:smile:\n```"),
            Some(vec![Block::Code {
                text: ":smile:".into(),
                lines: None
            }])
        );
        assert_eq!(
            parse(r"\:smile: :smile\: x:smile:y"),
            Some(vec![Block::Line {
                spans: vec![plain(":smile: :smile: x"), emoji(":smile:"), plain("y")],
            }])
        );
    }

    #[test]
    fn emoji_inside_emphasis_and_custom_pack() {
        assert_eq!(
            parse("**hi :smile: there**"),
            Some(vec![Block::Line {
                spans: vec![
                    Span::Bold { text: "hi ".into() },
                    emoji(":smile:"),
                    Span::Bold {
                        text: " there".into()
                    },
                ],
            }])
        );
        assert_eq!(
            parse_with_packs(":garden/berry: :other/berry: :garden/missing:", &[pack()]),
            Some(vec![Block::Line {
                spans: vec![
                    emoji(":garden/berry:"),
                    plain(" :other/berry: :garden/missing:"),
                ],
            }])
        );
    }

    #[test]
    fn emoji_caps_leave_later_references_as_text() {
        let line = ":smile:".repeat(9);
        let Block::Line { spans } = parse(&line).unwrap().remove(0) else {
            panic!("line");
        };
        assert_eq!(
            spans
                .iter()
                .filter(|s| matches!(s, Span::Emoji { .. }))
                .count(),
            8
        );
        assert!(spans.iter().any(|s| *s == plain(":smile:")));

        let message = (0..9)
            .map(|_| ":smile::smile::smile::smile::smile::smile::smile::smile:")
            .collect::<Vec<_>>()
            .join("\n");
        let count: usize = parse(&message)
            .unwrap()
            .into_iter()
            .map(|block| match block {
                Block::Line { spans } => spans
                    .iter()
                    .filter(|s| matches!(s, Span::Emoji { .. }))
                    .count(),
                _ => 0,
            })
            .sum();
        assert_eq!(count, 64);
    }

    #[test]
    fn marks_wrap_fence_and_prefix_as_every_app_did() {
        // Unicode: byte offsets on char boundaries, the cursor inside.
        let t = "дай 🙂 ок";
        let (s, e) = (t.find('🙂').unwrap(), t.find(" ок").unwrap());
        assert_eq!(
            applied(t, s..e, Icon::Bold),
            ("дай **🙂** ок".into(), e + 2)
        );
        // Link: no selection, the cursor in the label; with one, in the address.
        assert_eq!(applied("x", 1..1, Icon::Link), ("x[]()".into(), 2));
        assert_eq!(
            applied("see this", 4..8, Icon::Link),
            ("see [this]()".into(), 11)
        );
        // A fence on its own lines; a selection ending in a newline keeps it.
        assert_eq!(
            applied("beforeafter", 6..6, Icon::CodeBlock),
            ("before\n```\n\n```\nafter".into(), 11)
        );
        assert_eq!(
            applied("a\ncode\nb", 2..7, Icon::CodeBlock),
            ("a\n```\ncode\n```\nb".into(), 11)
        );
        // Quote and list: every selected line, from the start of the first.
        assert_eq!(
            applied("one\ntwo\nthree", 5..9, Icon::Quote),
            ("one\n> two\n> three".into(), 13)
        );
        assert_eq!(applied("а\nбв", 5..5, Icon::List), ("а\n- бв".into(), 7));
        assert_eq!(applied("x", 0..1, Icon::Menu), ("x".into(), 1));
    }
}
