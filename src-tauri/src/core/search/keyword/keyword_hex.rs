//! Hex patterns: bytes, wildcards, jumps, alternatives and quoted strings.
//!
//! - **Bytes.** `50 4B 03 04`, `504B0304`, `50-4B-03-04`, `50:4B:03:04`,
//!   `0x50, 0x4B` and `\x50\x4B` are the same four bytes: spaces, commas,
//!   colons and hyphens separate, `0x` and `\x` prefix.
//! - **Wildcards.** `??` is any byte, `4?` and `?F` fix one nibble.
//! - **Jumps.** `[2-6]` skips two to six bytes, `[4]` exactly four; the
//!   shortest skip that leads to a match is taken.
//! - **Alternatives.** `( 31 32 | 41 42 43 )` matches either group.
//! - **Strings.** `"mimetype"` or `'mimetype'`, taken as written (no
//!   escapes), are matched in every selected encoding and follow the case
//!   switch: an ASCII letter matches either case, any other character as it
//!   is encoded.
//!
//! A pattern needs at least [`MIN_FIXED_BYTES`] fixed bytes (string bytes
//! count), may not begin or end with `??` or a jump, and may not match all
//! zero bytes (the scan skips all-zero windows and sparse ranges, see
//! [`crate::core::search::global_search_scan`]). A pattern of bytes alone is
//! at most [`MAX_PLAIN_BYTES`] long and goes to the keyword automaton; any
//! other is compiled as an HIR for the regex channel and matches at most
//! [`MAX_MATCH_BYTES`] bytes.

use regex_syntax::hir::{Class, ClassBytes, ClassBytesRange, Hir, Repetition};

use crate::core::search::keyword::keyword_search::SearchEncoding;

/// Fixed bytes a pattern needs at least.
pub const MIN_FIXED_BYTES: usize = 2;
/// The longest pattern of bytes alone.
pub const MAX_PLAIN_BYTES: usize = 256;
/// The longest match of a pattern with wildcards, jumps, alternatives or
/// strings.
pub const MAX_MATCH_BYTES: usize = 4096;

/// A parsed hex pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexPattern {
    items: Vec<Spanned>,
}

/// An item and the characters of the pattern it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Spanned {
    item: HexItem,
    start: usize,
    end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HexItem {
    Byte(u8),
    /// `??`.
    Any,
    /// `4?` (`mask` 0xF0) or `?F` (`mask` 0x0F): the bits of `mask` are
    /// those of `value`.
    Nibble {
        value: u8,
        mask: u8,
    },
    /// `[min-max]` bytes of anything.
    Jump {
        min: u32,
        max: u32,
    },
    /// A quoted string and its quote.
    Text {
        quote: char,
        text: String,
    },
    /// `( a | b )`.
    Group(Vec<Vec<Spanned>>),
}

/// What is wrong with a hex pattern, and where (character offsets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexError {
    pub kind: HexErrorKind,
    pub start: usize,
    pub end: usize,
    /// The 1-based position of the byte the error is in, where it is in one.
    pub ordinal: Option<usize>,
    /// The characters in error, for the message.
    pub token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HexErrorKind {
    /// Nothing but separators.
    Empty,
    /// A character that is neither a hex digit nor syntax.
    NotHex,
    /// A run of digits of odd length.
    OddDigits,
    /// A quote, bracket or parenthesis without its partner, or `|` outside
    /// parentheses.
    Unbalanced,
    /// A string between quotes is empty.
    EmptyString,
    /// `[...]` is not `[n]` or `[min-max]` with `0 < max`, `min <= max`.
    BadJump,
    /// Fewer than [`MIN_FIXED_BYTES`] fixed bytes.
    TooFewFixed,
    /// The pattern begins or ends with `??` or a jump.
    EdgeWildcard,
    /// Every byte the pattern fixes is zero, so it can match zero bytes.
    AllZero,
    /// Longer than [`MAX_PLAIN_BYTES`] bytes, or able to match more than
    /// [`MAX_MATCH_BYTES`].
    TooLong,
}

impl HexError {
    fn at(kind: HexErrorKind, start: usize, end: usize) -> Self {
        Self {
            kind,
            start,
            end,
            ordinal: None,
            token: None,
        }
    }
}

/// Parse `text` and check the rules every hex pattern follows (see the
/// module documentation).
pub fn parse(text: &str) -> Result<HexPattern, HexError> {
    let chars: Vec<char> = text.chars().collect();
    let mut parser = Parser {
        chars: &chars,
        position: 0,
        bytes: 0,
    };
    let items = parser.sequence(None)?;
    if items.is_empty() {
        return Err(HexError::at(HexErrorKind::Empty, 0, chars.len()));
    }
    let pattern = HexPattern { items };
    pattern.validate()?;
    Ok(pattern)
}

/// Whether `text` reads like hex bytes rather than words: `0x504B` or
/// `\x50\x4B`, two or more even runs of hex digits (`50 4B 03 04`), or one
/// run of at least two bytes that mixes digits and letters (`504B0304`, not
/// `2026` or `cafe`).
pub fn looks_like_hex(text: &str) -> bool {
    let trimmed = text.trim();
    let prefixed = trimmed.starts_with("0x")
        || trimmed.starts_with("0X")
        || trimmed.starts_with("\\x")
        || trimmed.starts_with("\\X");
    let mut runs: Vec<String> = Vec::new();
    for word in trimmed.split(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ':' | '-')) {
        if word.is_empty() {
            continue;
        }
        let word = word
            .strip_prefix("0x")
            .or_else(|| word.strip_prefix("0X"))
            .unwrap_or(word)
            .replace("\\x", "")
            .replace("\\X", "");
        if word.is_empty() || word.len() % 2 != 0 || !word.chars().all(|ch| ch.is_ascii_hexdigit())
        {
            return false;
        }
        runs.push(word);
    }
    match runs.as_slice() {
        [] => false,
        [run] => {
            let mixed = run.chars().any(|ch| ch.is_ascii_digit())
                && run.chars().any(|ch| ch.is_ascii_alphabetic());
            prefixed || (run.len() >= 4 && mixed)
        }
        _ => true,
    }
}
impl HexPattern {
    /// The pattern written the one way: upper-case byte pairs separated by
    /// single spaces, strings as written with their quotes.
    pub fn canonical(&self) -> String {
        canonical_sequence(&self.items)
    }

    /// The bytes of a pattern that is nothing but bytes.
    pub fn plain_bytes(&self) -> Option<Vec<u8>> {
        self.items
            .iter()
            .map(|spanned| match spanned.item {
                HexItem::Byte(byte) => Some(byte),
                _ => None,
            })
            .collect()
    }

    /// Whether the pattern holds a string, whose bytes depend on the
    /// encoding.
    pub fn has_text(&self) -> bool {
        has_text(&self.items)
    }

    /// The pattern as an HIR over raw bytes, its strings encoded in
    /// `encoding`; `None` when a string has a character `encoding` cannot
    /// express. Without a case-sensitive search an ASCII letter in a string
    /// matches either case.
    pub fn hir(&self, encoding: SearchEncoding, case_sensitive: bool) -> Option<Hir> {
        sequence_hir(&self.items, encoding, case_sensitive)
    }

    fn validate(&self) -> Result<(), HexError> {
        if let Some(edge) = edge_wildcard(&self.items) {
            return Err(HexError::at(
                HexErrorKind::EdgeWildcard,
                edge.start,
                edge.end,
            ));
        }
        let span = |kind| {
            let start = self.items.first().map_or(0, |item| item.start);
            let end = self.items.last().map_or(0, |item| item.end);
            HexError::at(kind, start, end)
        };
        if fixed_bytes(&self.items) < MIN_FIXED_BYTES {
            return Err(span(HexErrorKind::TooFewFixed));
        }
        if zero_capable(&self.items) {
            return Err(span(HexErrorKind::AllZero));
        }
        if self
            .plain_bytes()
            .is_some_and(|bytes| bytes.len() > MAX_PLAIN_BYTES)
        {
            return Err(span(HexErrorKind::TooLong));
        }
        Ok(())
    }

    /// The error of a pattern whose compiled form can match more than
    /// [`MAX_MATCH_BYTES`].
    pub fn too_long(&self) -> HexError {
        let start = self.items.first().map_or(0, |item| item.start);
        let end = self.items.last().map_or(0, |item| item.end);
        HexError::at(HexErrorKind::TooLong, start, end)
    }
}

struct Parser<'a> {
    chars: &'a [char],
    position: usize,
    /// Bytes parsed so far, for the ordinal of an error.
    bytes: usize,
}

impl Parser<'_> {
    /// Items up to the end, or up to `|` / `)` inside the group opened at
    /// `group`.
    fn sequence(&mut self, group: Option<usize>) -> Result<Vec<Spanned>, HexError> {
        let mut items = Vec::new();
        while let Some(&ch) = self.chars.get(self.position) {
            let start = self.position;
            match ch {
                _ if is_separator(ch) => self.position += 1,
                '"' | '\'' => items.push(self.text(ch)?),
                '[' => items.push(self.jump()?),
                ']' => return Err(HexError::at(HexErrorKind::Unbalanced, start, start + 1)),
                '(' => {
                    self.position += 1;
                    let mut alternatives = vec![self.sequence(Some(start))?];
                    while self.chars.get(self.position) == Some(&'|') {
                        self.position += 1;
                        alternatives.push(self.sequence(Some(start))?);
                    }
                    // The inner sequence stopped at `)` (checked there).
                    self.position += 1;
                    if alternatives.iter().any(Vec::is_empty) {
                        return Err(HexError::at(HexErrorKind::Unbalanced, start, self.position));
                    }
                    items.push(Spanned {
                        item: HexItem::Group(alternatives),
                        start,
                        end: self.position,
                    });
                }
                '|' | ')' => {
                    if group.is_none() {
                        return Err(HexError::at(HexErrorKind::Unbalanced, start, start + 1));
                    }
                    return Ok(items);
                }
                '\\' if matches!(self.chars.get(start + 1), Some('x' | 'X')) => {
                    self.position += 2;
                    self.run(start, &mut items)?;
                }
                _ if ch.is_ascii_hexdigit() || ch == '?' => self.run(start, &mut items)?,
                _ => return Err(self.not_hex(start)),
            }
        }
        match group {
            Some(open) => Err(HexError::at(HexErrorKind::Unbalanced, open, open + 1)),
            None => Ok(items),
        }
    }

    /// A run of hex digits and `?` (after an optional `0x`), split into
    /// bytes.
    fn run(&mut self, start: usize, items: &mut Vec<Spanned>) -> Result<(), HexError> {
        if self.chars.get(self.position) == Some(&'0')
            && matches!(self.chars.get(self.position + 1), Some('x' | 'X'))
        {
            self.position += 2;
        }
        let digits_start = self.position;
        while self
            .chars
            .get(self.position)
            .is_some_and(|ch| ch.is_ascii_hexdigit() || *ch == '?')
        {
            self.position += 1;
        }
        let digits = &self.chars[digits_start..self.position];
        if self
            .chars
            .get(self.position)
            .is_some_and(|ch| !is_separator(*ch) && !is_syntax(*ch))
            || digits.is_empty()
        {
            return Err(self.not_hex(start));
        }
        if !digits.len().is_multiple_of(2) {
            let mut error = HexError::at(HexErrorKind::OddDigits, start, self.position);
            error.ordinal = Some(self.bytes + digits.len() / 2 + 1);
            error.token = Some(self.chars[start..self.position].iter().collect());
            return Err(error);
        }
        for (index, [high, low]) in digits.as_chunks::<2>().0.iter().enumerate() {
            let item = match (*high, *low) {
                ('?', '?') => HexItem::Any,
                (high, '?') => HexItem::Nibble {
                    value: hex_value(high) << 4,
                    mask: 0xF0,
                },
                ('?', low) => HexItem::Nibble {
                    value: hex_value(low),
                    mask: 0x0F,
                },
                (high, low) => HexItem::Byte((hex_value(high) << 4) | hex_value(low)),
            };
            let pair_start = digits_start + index * 2;
            items.push(Spanned {
                item,
                start: if index == 0 { start } else { pair_start },
                end: pair_start + 2,
            });
            self.bytes += 1;
        }
        Ok(())
    }

    /// A string between `quote`s.
    fn text(&mut self, quote: char) -> Result<Spanned, HexError> {
        let start = self.position;
        let Some(close) = self.chars[start + 1..]
            .iter()
            .position(|ch| *ch == quote)
            .map(|offset| start + 1 + offset)
        else {
            return Err(HexError::at(HexErrorKind::Unbalanced, start, start + 1));
        };
        if close == start + 1 {
            return Err(HexError::at(HexErrorKind::EmptyString, start, close + 1));
        }
        self.position = close + 1;
        Ok(Spanned {
            item: HexItem::Text {
                quote,
                text: self.chars[start + 1..close].iter().collect(),
            },
            start,
            end: self.position,
        })
    }

    /// `[n]` or `[min-max]`.
    fn jump(&mut self) -> Result<Spanned, HexError> {
        let start = self.position;
        let Some(close) = self.chars[start..]
            .iter()
            .position(|ch| *ch == ']')
            .map(|offset| start + offset)
        else {
            return Err(HexError::at(HexErrorKind::Unbalanced, start, start + 1));
        };
        self.position = close + 1;
        let inside: String = self.chars[start + 1..close]
            .iter()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        let bad = || HexError::at(HexErrorKind::BadJump, start, close + 1);
        let number = |text: &str| -> Result<u32, HexError> {
            if text.is_empty() || !text.chars().all(|ch| ch.is_ascii_digit()) {
                return Err(bad());
            }
            text.parse::<u32>().map_err(|_| bad())
        };
        let (min, max) = match inside.split_once('-') {
            Some((min, max)) => (number(min)?, number(max)?),
            None => {
                let count = number(&inside)?;
                (count, count)
            }
        };
        if max == 0 || min > max {
            return Err(bad());
        }
        Ok(Spanned {
            item: HexItem::Jump { min, max },
            start,
            end: self.position,
        })
    }

    /// A `NotHex` error for the characters from `start` to the next
    /// separator.
    fn not_hex(&self, start: usize) -> HexError {
        let end = self.chars[start..]
            .iter()
            .position(|ch| is_separator(*ch))
            .map_or(self.chars.len(), |offset| start + offset)
            .max(start + 1)
            .min(self.chars.len());
        let mut error = HexError::at(HexErrorKind::NotHex, start, end);
        error.ordinal = Some(self.bytes + 1);
        error.token = Some(self.chars[start..end].iter().collect());
        error
    }
}

fn is_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, ',' | ':' | '-')
}

fn is_syntax(ch: char) -> bool {
    matches!(ch, '"' | '\'' | '[' | ']' | '(' | ')' | '|' | '\\')
}

fn hex_value(digit: char) -> u8 {
    digit.to_digit(16).map_or(0, |value| value as u8)
}

fn canonical_sequence(items: &[Spanned]) -> String {
    items
        .iter()
        .map(|spanned| match &spanned.item {
            HexItem::Byte(byte) => format!("{byte:02X}"),
            HexItem::Any => "??".to_string(),
            HexItem::Nibble { value, mask: 0xF0 } => format!("{:X}?", value >> 4),
            HexItem::Nibble { value, .. } => format!("?{:X}", value & 0x0F),
            HexItem::Jump { min, max } if min == max => format!("[{min}]"),
            HexItem::Jump { min, max } => format!("[{min}-{max}]"),
            HexItem::Text { quote, text } => format!("{quote}{text}{quote}"),
            HexItem::Group(alternatives) => format!(
                "( {} )",
                alternatives
                    .iter()
                    .map(|alternative| canonical_sequence(alternative))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_text(items: &[Spanned]) -> bool {
    items.iter().any(|spanned| match &spanned.item {
        HexItem::Text { .. } => true,
        HexItem::Group(alternatives) => {
            alternatives.iter().any(|alternative| has_text(alternative))
        }
        HexItem::Byte(_) | HexItem::Any | HexItem::Nibble { .. } | HexItem::Jump { .. } => false,
    })
}

/// The first `??` or jump at the start or the end of the pattern, alternatives
/// of a group there included.
fn edge_wildcard(items: &[Spanned]) -> Option<&Spanned> {
    fn wild(spanned: &Spanned, first: bool) -> Option<&Spanned> {
        match &spanned.item {
            HexItem::Any | HexItem::Jump { .. } => Some(spanned),
            HexItem::Group(alternatives) => alternatives.iter().find_map(|alternative| {
                let edge = if first {
                    alternative.first()
                } else {
                    alternative.last()
                };
                edge.and_then(|item| wild(item, first))
            }),
            HexItem::Byte(_) | HexItem::Nibble { .. } | HexItem::Text { .. } => None,
        }
    }
    items
        .first()
        .and_then(|item| wild(item, true))
        .or_else(|| items.last().and_then(|item| wild(item, false)))
}

/// The bytes every match fixes: bytes and string bytes, a group counting its
/// poorest alternative.
fn fixed_bytes(items: &[Spanned]) -> usize {
    items
        .iter()
        .map(|spanned| match &spanned.item {
            HexItem::Byte(_) => 1,
            HexItem::Text { text, .. } => text.len(),
            HexItem::Group(alternatives) => alternatives
                .iter()
                .map(|alternative| fixed_bytes(alternative))
                .min()
                .unwrap_or(0),
            HexItem::Any | HexItem::Nibble { .. } | HexItem::Jump { .. } => 0,
        })
        .sum()
}

/// Whether the pattern can match a run of zero bytes.
fn zero_capable(items: &[Spanned]) -> bool {
    items.iter().all(|spanned| match &spanned.item {
        HexItem::Byte(byte) => *byte == 0,
        HexItem::Any | HexItem::Jump { .. } => true,
        HexItem::Nibble { value, .. } => *value == 0,
        HexItem::Text { .. } => false,
        HexItem::Group(alternatives) => alternatives
            .iter()
            .any(|alternative| zero_capable(alternative)),
    })
}

fn any_byte() -> Hir {
    Hir::class(Class::Bytes(ClassBytes::new([ClassBytesRange::new(
        0x00, 0xFF,
    )])))
}

fn sequence_hir(items: &[Spanned], encoding: SearchEncoding, case_sensitive: bool) -> Option<Hir> {
    let mut parts = Vec::with_capacity(items.len());
    for spanned in items {
        parts.push(match &spanned.item {
            HexItem::Byte(byte) => Hir::literal([*byte]),
            HexItem::Any => any_byte(),
            HexItem::Nibble { value, mask } => {
                let bytes = (0u8..=0xFF).filter(|byte| byte & mask == *value);
                Hir::class(Class::Bytes(ClassBytes::new(
                    bytes.map(|byte| ClassBytesRange::new(byte, byte)),
                )))
            }
            HexItem::Jump { min, max } => Hir::repetition(Repetition {
                min: *min,
                max: Some(*max),
                greedy: false,
                sub: Box::new(any_byte()),
            }),
            HexItem::Text { text, .. } => text_hir(text, encoding, case_sensitive)?,
            HexItem::Group(alternatives) => {
                let mut branches = Vec::with_capacity(alternatives.len());
                for alternative in alternatives {
                    branches.push(sequence_hir(alternative, encoding, case_sensitive)?);
                }
                Hir::alternation(branches)
            }
        });
    }
    Some(Hir::concat(parts))
}

/// A string's bytes in `encoding`, an ASCII letter matching either case
/// unless the search matches case.
fn text_hir(text: &str, encoding: SearchEncoding, case_sensitive: bool) -> Option<Hir> {
    let mut parts = Vec::with_capacity(text.len());
    let mut buffer = [0u8; 4];
    for ch in text.chars() {
        let encoded = encoding.encode_exact(ch.encode_utf8(&mut buffer))?;
        if !case_sensitive && ch.is_ascii_alphabetic() {
            let other = if ch.is_ascii_lowercase() {
                ch.to_ascii_uppercase()
            } else {
                ch.to_ascii_lowercase()
            };
            let other = encoding.encode_exact(other.encode_utf8(&mut buffer))?;
            parts.push(Hir::alternation(vec![
                Hir::literal(encoded),
                Hir::literal(other),
            ]));
        } else {
            parts.push(Hir::literal(encoded));
        }
    }
    Some(Hir::concat(parts))
}

#[cfg(test)]
#[path = "keyword_hex_tests.rs"]
mod tests;
