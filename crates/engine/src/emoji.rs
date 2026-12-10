use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub const MAX_PACK_FILE_BYTES: usize = 65_536;
pub const MAX_PACK_SPRITES: usize = 100;
pub const MAX_PACKS: usize = 16;
pub const MAX_PACKS_BYTES: usize = 256 * 1024;
pub const MAX_MESSAGE_EMOJI: usize = 64;
pub const MAX_LINE_EMOJI: usize = 8;
pub const MAX_NAME_CHARS: usize = 32;
pub const MAX_AUTHOR_BYTES: usize = 120;
pub const MAX_VERSION: u32 = 999_999;
pub const MAX_GRID: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sprite {
    pub name: String,
    pub rows: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pack {
    pub name: String,
    pub author: String,
    pub version: u32,
    pub sprites: Vec<Sprite>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackInfo {
    pub name: String,
    pub author: String,
    pub version: u32,
    pub sprites: usize,
    pub hash: [u8; 64],
    pub short_hash: String,
    pub canonical_size: usize,
    pub valid: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmojiChoice {
    pub reference: String,
    pub name: String,
    pub pack: Option<String>,
    pub rows: Vec<String>,
    pub shadowed: bool,
    /// ADR-069: the sprite is from the group's own pack.
    pub group: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub pack: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    #[error("line {line}: file is not UTF-8")]
    NotUtf8 { line: usize },
    #[error("line {line}: file is {size} bytes; the limit is {max}")]
    TooLarge {
        line: usize,
        size: usize,
        max: usize,
    },
    #[error("line {line}: the file is empty")]
    Empty { line: usize },
    #[error("line {line}: the final newline is missing")]
    FinalNewline { line: usize },
    #[error("line {line}: wrong header")]
    Header { line: usize },
    #[error("line {line}: names take 1-32 characters of a-z, 0-9 and _")]
    BadName { line: usize },
    #[error(
        "line {line}: author takes 1-120 UTF-8 bytes without control characters or edge whitespace"
    )]
    BadAuthor { line: usize },
    #[error("line {line}: version is a decimal integer 1-999999 without leading zeros")]
    BadVersion { line: usize },
    #[error("line {line}: exactly one blank line is needed here")]
    BlankLine { line: usize },
    #[error("line {line}: expected [sprite_name]")]
    SpriteHeader { line: usize },
    #[error("line {line}: a sprite needs at least one row")]
    MissingRows { line: usize },
    #[error("line {line}: grid rows take only ., 1, 2, 3 and 4")]
    GridCharacter { line: usize },
    #[error("line {line}: grid rows are at most 16 columns")]
    TooWide { line: usize },
    #[error("line {line}: a sprite has at most 16 rows")]
    TooTall { line: usize },
    #[error("line {line}: grid rows are {width} columns, not {expected}")]
    Ragged {
        line: usize,
        width: usize,
        expected: usize,
    },
    #[error("line {line}: a sprite needs at least one lit pixel")]
    Transparent { line: usize },
    #[error("line {line}: duplicate sprite name")]
    DuplicateSprite { line: usize },
    #[error("line {line}: a pack has at most 100 sprites")]
    TooManySprites { line: usize },
}

fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME_CHARS
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn prefixed<'a>(line: &'a str, prefix: &str, at: usize) -> Result<&'a str, PackError> {
    line.strip_prefix(prefix)
        .ok_or(PackError::Header { line: at })
}

fn parse_name(value: &str, line: usize) -> Result<String, PackError> {
    if valid_name(value) {
        Ok(value.to_string())
    } else {
        Err(PackError::BadName { line })
    }
}

fn parse_header(lines: &[&str]) -> Result<(String, String, u32), PackError> {
    if lines.first() != Some(&"termchat-emoji-pack 1") {
        return Err(PackError::Header { line: 1 });
    }
    let name = parse_name(
        prefixed(lines.get(1).copied().unwrap_or(""), "name: ", 2)?,
        2,
    )?;
    let author = prefixed(lines.get(2).copied().unwrap_or(""), "author: ", 3)?;
    let bad_author = author.is_empty()
        || author.len() > MAX_AUTHOR_BYTES
        || author.chars().any(termchat_proto::is_unsafe_char)
        || author.chars().next().is_some_and(char::is_whitespace)
        || author.chars().next_back().is_some_and(char::is_whitespace);
    if bad_author {
        return Err(PackError::BadAuthor { line: 3 });
    }
    let version = prefixed(lines.get(3).copied().unwrap_or(""), "version: ", 4)?;
    let bad_version = version.is_empty()
        || version.len() > 6
        || version.starts_with('0')
        || !version.bytes().all(|b| b.is_ascii_digit())
        || version
            .parse::<u32>()
            .ok()
            .is_none_or(|v| v == 0 || v > MAX_VERSION);
    if bad_version {
        return Err(PackError::BadVersion { line: 4 });
    }
    let version = version.parse::<u32>().unwrap_or(0);
    Ok((name, author.to_string(), version))
}

fn sprite_header(line: &str, at: usize) -> Result<String, PackError> {
    let Some(inner) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return Err(PackError::SpriteHeader { line: at });
    };
    parse_name(inner, at)
}

pub fn check_pack(bytes: &[u8]) -> Result<Pack, PackError> {
    if bytes.len() > MAX_PACK_FILE_BYTES {
        return Err(PackError::TooLarge {
            line: 1,
            size: bytes.len(),
            max: MAX_PACK_FILE_BYTES,
        });
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            let line = bytes[..e.valid_up_to()]
                .iter()
                .filter(|&&b| b == b'\n')
                .count()
                + 1;
            return Err(PackError::NotUtf8 { line });
        }
    };
    if text.is_empty() {
        return Err(PackError::Empty { line: 1 });
    }
    if !text.ends_with('\n') {
        return Err(PackError::FinalNewline {
            line: text.lines().count().max(1),
        });
    }
    let mut split = text.split('\n').collect::<Vec<_>>();
    split.pop();
    let lines = split
        .iter()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect::<Vec<_>>();
    let (name, author, version) = parse_header(&lines)?;
    if lines.get(4) != Some(&"") {
        return Err(PackError::BlankLine { line: 5 });
    }
    if lines.len() < 6 {
        return Err(PackError::SpriteHeader {
            line: lines.len() + 1,
        });
    }
    let mut sprites = Vec::new();
    let mut names = BTreeSet::new();
    let mut i = 5;
    while i < lines.len() {
        if lines[i].is_empty() {
            return Err(PackError::BlankLine { line: i + 1 });
        }
        if sprites.len() >= MAX_PACK_SPRITES {
            return Err(PackError::TooManySprites { line: i + 1 });
        }
        let sprite_name = sprite_header(lines[i], i + 1)?;
        if !names.insert(sprite_name.clone()) {
            return Err(PackError::DuplicateSprite { line: i + 1 });
        }
        i += 1;
        let rows_at = i + 1;
        let mut rows = Vec::new();
        let mut width = None;
        while i < lines.len() && !lines[i].is_empty() {
            let row = lines[i];
            if row
                .chars()
                .any(|c| !matches!(c, '.' | '1' | '2' | '3' | '4'))
            {
                return Err(PackError::GridCharacter { line: i + 1 });
            }
            if row.is_empty() || row.len() > MAX_GRID {
                return Err(PackError::TooWide { line: i + 1 });
            }
            if rows.len() >= MAX_GRID {
                return Err(PackError::TooTall { line: i + 1 });
            }
            match width {
                None => width = Some(row.len()),
                Some(expected) if expected != row.len() => {
                    return Err(PackError::Ragged {
                        line: i + 1,
                        width: row.len(),
                        expected,
                    });
                }
                _ => {}
            }
            rows.push(row.to_string());
            i += 1;
        }
        if rows.is_empty() {
            return Err(PackError::MissingRows { line: rows_at });
        }
        if rows.iter().all(|row| row.bytes().all(|b| b == b'.')) {
            return Err(PackError::Transparent { line: rows_at });
        }
        sprites.push(Sprite {
            name: sprite_name,
            rows,
        });
        if i < lines.len() {
            if i + 1 == lines.len() || lines[i + 1].is_empty() {
                return Err(PackError::BlankLine { line: i + 1 });
            }
            i += 1;
        }
    }
    sprites.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Pack {
        name,
        author,
        version,
        sprites,
    })
}

/// Reads a pack file from disk, at most one byte past the limit, so a huge
/// file or `/dev/zero` gets `TooLarge` from `check_pack` instead of eating memory.
pub fn read_pack_file(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_PACK_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn canonical(pack: &Pack) -> Vec<u8> {
    let mut out = format!(
        "termchat-emoji-pack 1\nname: {}\nauthor: {}\nversion: {}\n",
        pack.name, pack.author, pack.version
    );
    let mut sprites = pack.sprites.iter().collect::<Vec<_>>();
    sprites.sort_by(|a, b| a.name.cmp(&b.name));
    for sprite in sprites {
        out.push_str("\n[");
        out.push_str(&sprite.name);
        out.push_str("]\n");
        for row in &sprite.rows {
            out.push_str(row);
            out.push('\n');
        }
    }
    out.into_bytes()
}

pub fn canonical_size(pack: &Pack) -> usize {
    let head = 48 + pack.name.len() + pack.author.len() + pack.version.to_string().len();
    pack.sprites.iter().fold(head, |sum, sprite| {
        sum.saturating_add(4 + sprite.name.len())
            .saturating_add(sprite.rows.iter().map(|row| row.len() + 1).sum::<usize>())
    })
}

pub fn validate_pack(pack: &Pack) -> Result<(), PackError> {
    let size = canonical_size(pack);
    if size > MAX_PACK_FILE_BYTES {
        return Err(PackError::TooLarge {
            line: 1,
            size,
            max: MAX_PACK_FILE_BYTES,
        });
    }
    check_pack(&canonical(pack))?;
    Ok(())
}

pub fn pack_hash(pack: &Pack) -> [u8; 64] {
    termchat_core::sha512(&canonical(pack))
}

pub fn pack_valid(pack: &Pack) -> bool {
    validate_pack(pack).is_ok()
}

pub fn short_hash(hash: &[u8; 64]) -> String {
    hash[..4].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn pack_info(pack: &Pack) -> PackInfo {
    let hash = pack_hash(pack);
    PackInfo {
        name: pack.name.clone(),
        author: pack.author.clone(),
        version: pack.version,
        sprites: pack.sprites.len(),
        hash,
        short_hash: short_hash(&hash),
        canonical_size: canonical_size(pack),
        valid: pack_valid(pack),
    }
}

pub fn reference_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b':') {
        return None;
    }
    let part = |mut at: usize| {
        let start = at;
        while at < bytes.len()
            && at - start < MAX_NAME_CHARS
            && (bytes[at].is_ascii_lowercase() || bytes[at].is_ascii_digit() || bytes[at] == b'_')
        {
            at += 1;
        }
        (at > start).then_some(at)
    };
    let mut at = part(1)?;
    if bytes.get(at) == Some(&b'/') {
        at = part(at + 1)?;
    }
    if bytes.get(at) == Some(&b':') {
        Some(at + 1)
    } else {
        None
    }
}

pub fn missing_pack_reference(text: &str, packs: &[Pack]) -> Option<Reference> {
    let mut at = 0;
    while let Some(found) = text[at..].find(':') {
        let start = at + found;
        if let Some(len) = reference_len(&text[start..]) {
            let source = &text[start..start + len];
            if let Some(reference) = parse_reference(source)
                && reference.pack.is_some()
                && resolve_reference(packs, source).is_none()
            {
                return Some(reference);
            }
            at = start + len;
        } else {
            at = start + 1;
        }
    }
    None
}

pub fn parse_reference(reference: &str) -> Option<Reference> {
    let inner = reference.strip_prefix(':')?.strip_suffix(':')?;
    if inner.len() + 2 != reference.len() || inner.is_empty() {
        return None;
    }
    let (pack, name) = match inner.split_once('/') {
        Some((pack, name)) => (Some(pack), name),
        None => (None, inner),
    };
    if !valid_name(name) || pack.is_some_and(|p| !valid_name(p)) || inner.matches('/').count() > 1 {
        return None;
    }
    Some(Reference {
        pack: pack.map(str::to_string),
        name: name.to_string(),
    })
}

pub fn resolve_reference(packs: &[Pack], reference: &str) -> Option<Sprite> {
    let reference = parse_reference(reference)?;
    match reference.pack {
        None => builtin_sprite(&reference.name),
        Some(pack) => resolve(packs, &pack, &reference.name),
    }
}

/// The valid packs, smallest hash first (ADR-061 §3). Every lookup below
/// takes this list, so it checks nothing itself.
pub fn drawable(packs: &[Pack]) -> Vec<Pack> {
    let mut valid = packs
        .iter()
        .filter(|p| pack_valid(p))
        .map(|p| (pack_hash(p), p.clone()))
        .collect::<Vec<_>>();
    valid.sort_by_key(|(hash, _)| *hash);
    valid.into_iter().map(|(_, p)| p).collect()
}

/// `packs` comes from [`drawable`]: the first pack of that name wins.
pub fn resolve(packs: &[Pack], pack: &str, name: &str) -> Option<Sprite> {
    packs
        .iter()
        .filter(|p| p.name == pack)
        .find_map(|p| p.sprites.iter().find(|sprite| sprite.name == name))
        .cloned()
}

/// A picker tab's label: `built-in`, or the pack's name cut to a fixed
/// width, the rest shown as "…".
pub fn tab_label(pack: Option<&str>) -> String {
    const WIDTH: usize = 8;
    let name = pack.unwrap_or("built-in");
    match name.chars().count() > WIDTH {
        true => name.chars().take(WIDTH - 1).chain(['…']).collect(),
        false => name.into(),
    }
}

pub fn pack_file_name(pack: &str) -> String {
    format!("{pack}.emoji.txt")
}

pub fn ask_text(pack: &str, name: &str) -> String {
    format!("Please send the emoji pack \"{pack}\" for :{pack}/{name}:.")
}

pub fn builtin_sprite(name: &str) -> Option<Sprite> {
    let at = BUILTIN_NAMES.iter().position(|n| *n == name)?;
    Some(Sprite {
        name: name.into(),
        rows: BUILTIN[at].iter().map(|row| (*row).to_string()).collect(),
    })
}

pub fn builtin_names() -> &'static [&'static str] {
    &BUILTIN_NAMES
}

pub const BUILTIN_NAMES: [&str; 50] = [
    "smile",
    "grin",
    "laugh",
    "wink",
    "neutral",
    "surprised",
    "confused",
    "thinking",
    "sad",
    "cry",
    "angry",
    "sleepy",
    "sick",
    "cool",
    "heart",
    "broken_heart",
    "thumbs_up",
    "thumbs_down",
    "wave",
    "clap",
    "check",
    "cross",
    "question",
    "idea",
    "star",
    "fire",
    "sun",
    "moon",
    "cloud",
    "rain",
    "snow",
    "flower",
    "tree",
    "coffee",
    "cake",
    "pizza",
    "apple",
    "cat",
    "dog",
    "bird",
    "fish",
    "robot",
    "ghost",
    "gift",
    "party",
    "music",
    "book",
    "lock",
    "key",
    "rocket",
];

/// The built-in pack, drawn for termchat.app in the style of the reactions
/// (ADR-025): 1-pixel outlines, open inside. Same order as `BUILTIN_NAMES`.
const BUILTIN: [&[&str]; 50] = [
    // smile
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3..3...3..3",
        "3.........3",
        "3.3.....3.3",
        "3..3...3..3",
        ".3..333..3.",
        ".33.....33.",
        "...33333...",
    ],
    // grin
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3..3...3..3",
        "3.........3",
        "3.3333333.3",
        "3.3.3.3.3.3",
        ".3.33333.3.",
        ".33.....33.",
        "...33333...",
    ],
    // laugh
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3.3.3.3.3.3",
        "3.........3",
        "3.3333333.3",
        "3..3.4.3..3",
        ".3..333..3.",
        ".33.....33.",
        "...33333...",
    ],
    // wink
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3......3",
        "3..3..333.3",
        "3.........3",
        "3.3.....3.3",
        "3..3...3..3",
        ".3..333..3.",
        ".33.....33.",
        "...33333...",
    ],
    // neutral
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3..3...3..3",
        "3.........3",
        "3.........3",
        "3..33333..3",
        ".3.......3.",
        ".33.....33.",
        "...33333...",
    ],
    // surprised
    &[
        "...33333...",
        ".33.....33.",
        ".333...333.",
        "3..3...3..3",
        "3..3...3..3",
        "3.........3",
        "3...333...3",
        "3...3.3...3",
        ".3..333..3.",
        ".33.....33.",
        "...33333...",
    ],
    // confused
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3..3...3..3",
        "3.........3",
        "3...3.3...3",
        "3..3.3.3..3",
        ".3.......3.",
        ".33.....33.",
        "...33333...",
    ],
    // thinking
    &[
        "........111",
        "........1.1",
        "..33333.111",
        ".3.....3...",
        "3....33.31.",
        "3.3...3.3..",
        "3.3...3.3..",
        "3.......3..",
        "3...33..3..",
        ".3.....3...",
        "..33333....",
    ],
    // sad
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3..3...3..3",
        "3.........3",
        "3...333...3",
        "3..3...3..3",
        ".33.....33.",
        ".33.....33.",
        "...33333...",
    ],
    // cry
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "3..3...3..3",
        "3..3...3..3",
        "3..2......3",
        "3.2.233...3",
        "3..2...3..3",
        ".33.....33.",
        ".33.....33.",
        "...33333...",
    ],
    // angry
    &[
        "...44444...",
        ".44.....44.",
        ".44.....44.",
        "4..4...4..4",
        "4..4...4..4",
        "4.........4",
        "4.........4",
        "4..44444..4",
        ".44.....44.",
        ".44.....44.",
        "...44444...",
    ],
    // sleepy
    &[
        "...33333222",
        ".33.....32.",
        ".3......222",
        "3.........3",
        "3.33...33.3",
        "3.........3",
        "3.........3",
        "3...333...3",
        ".3.......3.",
        ".33.....33.",
        "...33333...",
    ],
    // sick
    &[
        "...22222...",
        ".22.....22.",
        ".22.2.2.22.",
        "2..2...2..2",
        "2.2.2.2.2.2",
        "2.........2",
        "2...2.2...2",
        "2..2.2.2..2",
        ".2.......2.",
        ".22.....22.",
        "...22222...",
    ],
    // cool
    &[
        "...33333...",
        ".33.....33.",
        ".3.......3.",
        "31111111113",
        "3111...1113",
        "3.1.....1.3",
        "3.3.....3.3",
        "3..3...3..3",
        ".3..333..3.",
        ".33.....33.",
        "...33333...",
    ],
    // heart
    &[
        ".444...444.",
        "4...4.4...4",
        "4....4....4",
        "4.........4",
        ".4.......4.",
        "..4.....4..",
        "...4...4...",
        "....4.4....",
        ".....4.....",
    ],
    // broken_heart
    &[
        ".44....444.",
        "4444..44444",
        "44444.44444",
        "4444.444444",
        ".4444.4444.",
        "..444.444..",
        "...44.44...",
        "....4.4....",
        ".....4.....",
    ],
    // thumbs_up
    &[
        "....22.....",
        "....2.2....",
        "....2.2....",
        "...2..2222.",
        "222.......2",
        "2.2....222.",
        "2.2.......2",
        "2.2....222.",
        "2.2.......2",
        "222.222222.",
    ],
    // thumbs_down
    &[
        "222.222222.",
        "2.2.......2",
        "2.2....222.",
        "2.2.......2",
        "2.2....222.",
        "222.......2",
        "...2..2222.",
        "....2.2....",
        "....2.2....",
        "....22.....",
    ],
    // wave
    &[
        "..2.2.2....",
        "..2.2.2.2..",
        "..2.2.2.2..",
        "2.2.2.2.2..",
        "22......2..",
        ".2......2..",
        "..2....2...",
        "...2..2....",
        "....22.....",
        "1........1.",
        ".1......1..",
    ],
    // clap
    &[
        ".1..1.1..1.",
        "1.........1",
        "...22.22...",
        "...22.22...",
        "..222.222..",
        "..222.222..",
        ".2222.2222.",
        ".2222.2222.",
        "..222.222..",
        "..22...22..",
        "..22...22..",
    ],
    // check
    &[
        "..........2",
        ".........2.",
        "........2..",
        ".......2...",
        "2.....2....",
        ".2...2.....",
        "..2.2......",
        "...2.......",
    ],
    // cross
    &[
        "4.......4",
        ".4.....4.",
        "..4...4..",
        "...4.4...",
        "....4....",
        "...4.4...",
        "..4...4..",
        ".4.....4.",
        "4.......4",
    ],
    // question
    &[
        "..222..", ".2...2.", ".....2.", "....2..", "...2...", "...2...", ".......", "...2...",
    ],
    // idea
    &[
        "...33333...",
        "..3.....3..",
        ".3.......3.",
        ".3...3...3.",
        ".3..3.3..3.",
        "..3.....3..",
        "...3...3...",
        "...11111...",
        "...1...1...",
        "...11111...",
        ".....1.....",
    ],
    // star
    &[
        ".....3.....",
        "....3.3....",
        "....3.3....",
        "3333...3333",
        ".3.......3.",
        "..3.....3..",
        "..3.....3..",
        ".3...3...3.",
        ".3..3.3..3.",
        "3..3...3..3",
        "333.....333",
    ],
    // fire
    &[
        ".....4.....",
        "....4.4....",
        "...4...4.4.",
        "..4.....4.4",
        "..4.......4",
        ".4...3....4",
        ".4..3.3...4",
        ".4.3...3..4",
        ".4.3...3.4.",
        "..4.333.4..",
        "...44444...",
    ],
    // sun
    &[
        ".....3.....",
        ".3...3...3.",
        "..3.....3..",
        "....333....",
        "...3...3...",
        "33.3...3.33",
        "...3...3...",
        "....333....",
        "..3.....3..",
        ".3...3...3.",
        ".....3.....",
    ],
    // moon
    &[
        "...3333....",
        "..3..3.....",
        ".3..3......",
        ".3.3.......",
        "3..3.......",
        "3..3.......",
        "3...3......",
        ".3...3...3.",
        ".3....333.3",
        "..3......3.",
        "...333333..",
    ],
    // cloud
    &[
        "....111....",
        "...1...1...",
        ".111....11.",
        "1.........1",
        "1.........1",
        ".111111111.",
    ],
    // rain
    &[
        "....111....",
        "...1...1...",
        ".111....11.",
        "1.........1",
        "1.........1",
        ".111111111.",
        "...........",
        ".2..2..2...",
        "2..2..2....",
        "...........",
        "..2..2..2..",
    ],
    // snow
    &[
        ".....2.....",
        "..2..2..2..",
        "...2.2.2...",
        "2...222...2",
        ".2...2...2.",
        "22222.22222",
        ".2...2...2.",
        "2...222...2",
        "...2.2.2...",
        "..2..2..2..",
        ".....2.....",
    ],
    // flower
    &[
        "...44.44...",
        "..4..4..4..",
        ".44..4..44.",
        "4..4333.4.4",
        "4...3.3...4",
        ".44.333.44.",
        "..4..4..4..",
        "...44144...",
        ".....1.....",
        "..11.1.11..",
        "....111....",
    ],
    // tree
    &[
        "....222....",
        "..22...22..",
        ".2.......2.",
        "2.........2",
        "2.........2",
        ".2.......2.",
        "..222.222..",
        "....1.1....",
        "....1.1....",
        "....1.1....",
        "..1111111..",
    ],
    // coffee
    &[
        "...2..2....",
        "..2..2.....",
        "...2..2....",
        "...........",
        "11111111...",
        "1......111.",
        "1......1.1.",
        "1......111.",
        ".1....1....",
        "..1111.....",
        "11111111...",
    ],
    // cake
    &[
        "..4..4..4..",
        "..3..3..3..",
        "..3..3..3..",
        ".333333333.",
        ".3.......3.",
        ".33.333.33.",
        ".3.3...3.3.",
        ".3.......3.",
        "33333333333",
    ],
    // pizza
    &[
        "33333333333",
        ".3.......3.",
        ".3333333.3.",
        "..3.4...3..",
        "..3....43..",
        "...3...3...",
        "...3.4.3...",
        "....3.3....",
        "....3.3....",
        ".....3.....",
    ],
    // apple
    &[
        ".....1.1...",
        ".....111...",
        "..444.444..",
        ".4...4...4.",
        "4.........4",
        "4.........4",
        "4.........4",
        ".4.......4.",
        ".4.......4.",
        "..4..4..4..",
        "...44.44...",
    ],
    // cat
    &[
        "2.........2",
        "22.......22",
        "2.2.....2.2",
        "2..22222..2",
        "2.........2",
        "2..2...2..2",
        "2.........2",
        ".2...1...2.",
        "..2.1.1.2..",
        "...22222...",
    ],
    // dog
    &[
        "..3333333..",
        ".3.......3.",
        "3.3.....3.3",
        "3.3.3.3.3.3",
        "3.3.....3.3",
        "33...1...33",
        "..3.111.3..",
        "..3..1..3..",
        "...3...3...",
        "....333....",
    ],
    // bird
    &[
        "...222.....",
        "..2...2....",
        ".2.1...2...",
        "22.....2...",
        "..2....2222",
        "..2.......2",
        "..2..2222.2",
        "...2.....2.",
        "....22222..",
        ".....3.3...",
        "....33.33..",
    ],
    // fish
    &[
        "...........",
        "...2222....",
        "..2....2..2",
        ".2.1....222",
        "2........2.",
        ".2......222",
        "..2....2..2",
        "...2222....",
    ],
    // robot
    &[
        ".....4.....",
        ".....1.....",
        "..1111111..",
        "..1.....1..",
        "111.2.2.111",
        "1.1.....1.1",
        "..1.222.1..",
        "..1.....1..",
        "..1111111..",
        "...1...1...",
        "..11...11..",
    ],
    // ghost
    &[
        "...11111...",
        "..1.....1..",
        ".1.......1.",
        ".1.2...2.1.",
        ".1.2...2.1.",
        ".1.......1.",
        ".1.......1.",
        ".1.......1.",
        ".1.......1.",
        ".1.1.1.1.1.",
        "..1.1.1.1..",
    ],
    // gift
    &[
        "..33...33..",
        ".3..3.3..3.",
        "..33.3.33..",
        "44444344444",
        "4....3....4",
        "44444344444",
        ".4...3...4.",
        ".4...3...4.",
        ".4...3...4.",
        ".4...3...4.",
        ".44444444..",
    ],
    // party
    &[
        "......1..4.",
        "...2...2...",
        ".4...3....2",
        "....333.1..",
        "....4333..4",
        "...444333..",
        "...3444333.",
        "..333444...",
        ".44333.....",
        ".444.......",
        "33.........",
    ],
    // music
    &[
        "....222222.",
        "....2....2.",
        "....222222.",
        "....2....2.",
        "....2....2.",
        "....2....2.",
        "..222..222.",
        ".2..2.2..2.",
        ".2..2.2..2.",
        "..22...22..",
    ],
    // book
    &[
        ".2222.2222.",
        "2....2....2",
        "2.11.2.11.2",
        "2....2....2",
        "2.11.2.11.2",
        "2....2....2",
        "2.11.2.11.2",
        "2....2....2",
        "22222222222",
    ],
    // lock
    &[
        "...333...",
        "..3...3..",
        ".3.....3.",
        ".3.....3.",
        "333333333",
        "3.......3",
        "3...1...3",
        "3...1...3",
        "3.......3",
        "333333333",
    ],
    // key
    &[
        "...........",
        ".333.......",
        "3...3......",
        "3.1.3333333",
        "3...3...3.3",
        ".333....3.3",
    ],
    // rocket
    &[
        ".....1.....",
        "....1.1....",
        "...1...1...",
        "...1.2.1...",
        "...1...1...",
        "...1...1...",
        "..11...11..",
        ".1.1...1.1.",
        ".1.11111.1.",
        "....4.4....",
        "...4...4...",
    ],
];

/// `packs` comes from [`drawable`].
pub fn emoji_choices(packs: &[Pack]) -> Vec<EmojiChoice> {
    choices(packs, None)
}

/// ADR-069: the picker of a group; `group` is its own pack, first in `packs`.
pub fn emoji_choices_in_group(packs: &[Pack], group: &Pack) -> Vec<EmojiChoice> {
    choices(packs, Some(group))
}

fn choices(packs: &[Pack], group: Option<&Pack>) -> Vec<EmojiChoice> {
    let mut out = BUILTIN_NAMES
        .iter()
        .filter_map(|name| {
            builtin_sprite(name).map(|sprite| EmojiChoice {
                reference: format!(":{name}:"),
                name: (*name).into(),
                pack: None,
                rows: sprite.rows,
                shadowed: false,
                group: false,
            })
        })
        .collect::<Vec<_>>();
    for (at, pack) in packs.iter().enumerate() {
        let shadowed = packs[..at].iter().any(|p| p.name == pack.name);
        for sprite in &pack.sprites {
            out.push(EmojiChoice {
                reference: format!(":{}/{}:", pack.name, sprite.name),
                name: sprite.name.clone(),
                pack: Some(pack.name.clone()),
                rows: sprite.rows.clone(),
                shadowed,
                group: at == 0 && group.is_some_and(|g| g == pack),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> &'static [u8] {
        br#"termchat-emoji-pack 1
name: garden
author: lin
version: 1

[berry]
..2..
.222.
23332
.222.
..2..
"#
    }

    #[test]
    fn valid_pack_round_trip_and_hash() {
        let pack = check_pack(valid()).unwrap();
        assert_eq!(pack.name, "garden");
        assert_eq!(pack.sprites.len(), 1);
        assert_eq!(check_pack(&canonical(&pack)).unwrap(), pack);
        assert!(pack_valid(&pack));
        assert_eq!(canonical(&pack).len(), canonical_size(&pack));
        assert_eq!(short_hash(&pack_hash(&pack)).len(), 8);
    }

    #[test]
    fn rejects_every_bad_shape() {
        let bad = [
            &b""[..],
            b"x",
            b"termchat-emoji-pack 1\n",
            b"termchat-emoji-pack 1\nname: Bad\nauthor: a\nversion: 1\n\n[a]\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: \nversion: 1\n\n[a]\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 01\n\n[a]\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n[a]\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\nx\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n11111111111111111\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n11\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n.\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n1\n\n[a]\n1\n",
            b"termchat-emoji-pack 1\nname: a\nauthor: a\nversion: 1\n\n[a]\n1\n\n",
            &vec![b'x'; MAX_PACK_FILE_BYTES + 1],
            &[0xff],
        ];
        for input in bad {
            assert!(check_pack(input).is_err());
        }
    }

    #[test]
    fn reading_a_pack_file_stops_past_the_limit() {
        let path =
            std::env::temp_dir().join(format!("termchat-big-{}.emoji.txt", std::process::id()));
        std::fs::write(&path, vec![b'.'; MAX_PACK_FILE_BYTES * 4]).unwrap();
        let bytes = read_pack_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(bytes.len(), MAX_PACK_FILE_BYTES + 1);
        assert!(matches!(
            check_pack(&bytes),
            Err(PackError::TooLarge { .. })
        ));
    }

    #[test]
    fn tab_labels_have_a_fixed_width() {
        assert_eq!(tab_label(None), "built-in");
        assert_eq!(tab_label(Some("garden")), "garden");
        assert_eq!(tab_label(Some("weathers")), "weathers");
        assert_eq!(tab_label(Some("weather_icons")), "weather…");
    }

    #[test]
    fn packs_in_the_docs_are_valid() {
        for doc in [
            include_str!("../../../docs/emoji-packs.md"),
            include_str!("../../../docs/emoji-packs.ru.md"),
        ] {
            let mut found = 0;
            for block in doc.split("```text\n").skip(1) {
                let Some((body, _)) = block.split_once("```") else {
                    continue;
                };
                if body.starts_with("termchat-emoji-pack") {
                    assert!(check_pack(body.as_bytes()).is_ok(), "{body}");
                    found += 1;
                }
            }
            assert_eq!(found, 2);
        }
    }

    #[test]
    fn builtins_are_fifty_valid_original_shapes() {
        assert_eq!(BUILTIN_NAMES.len(), 50);
        assert_eq!(BUILTIN_NAMES.iter().collect::<BTreeSet<_>>().len(), 50);
        for name in BUILTIN_NAMES {
            let sprite = builtin_sprite(name).unwrap();
            assert!(!sprite.rows.is_empty() && sprite.rows.len() <= 16);
            let width = sprite.rows[0].len();
            assert!((1..=16).contains(&width));
            assert!(sprite.rows.iter().all(|row| row.len() == width));
            assert!(sprite.rows.iter().any(|row| row.chars().any(|c| c != '.')));
            assert!(
                sprite
                    .rows
                    .iter()
                    .all(|row| row.chars().all(|c| matches!(c, '.' | '1'..='4')))
            );
        }
    }

    #[test]
    fn duplicate_names_resolve_by_hash_and_choices_mark_shadowed() {
        let one = check_pack(valid()).unwrap();
        let two_bytes = br#"termchat-emoji-pack 1
name: garden
author: lin
version: 2

[berry]
1..
.1.
..1
"#;
        let two = check_pack(two_bytes).unwrap();
        let broken = Pack {
            name: "garden".into(),
            ..Pack::default()
        };
        let packs = drawable(&[two.clone(), broken, one.clone()]);
        assert_eq!(packs.len(), 2, "an invalid pack is never drawn");
        let winner = if pack_hash(&one) < pack_hash(&two) {
            &one
        } else {
            &two
        };
        assert_eq!(
            resolve(&packs, "garden", "berry").as_ref(),
            Some(&winner.sprites[0])
        );
        assert!(emoji_choices(&packs).iter().any(|c| c.shadowed));
    }
}
