//! Multi-encoding keyword and regex engine for logical file search.
//!
//! Compile keywords as byte patterns using the requested subset of ASCII, UTF-8, UTF-16LE,
//! UTF-16BE, and GBK. Combine those patterns in at most two Aho-Corasick automata and run
//! [`crate::core::search::keyword::keyword_regex`] in the same scan.
//!
//! - **Combined encoding paths.** Scan exact patterns and pure-ASCII case-insensitive patterns once
//!   each. The latter use the automaton's built-in ASCII folding and can include UTF-16 zero bytes.
//!   Non-ASCII patterns match exact encodings of whole-word case variants without folding GBK
//!   trails or UTF-16 high bytes. See [`super::keyword_literals`].
//! - **Chunked streaming.** Prepend the previous block's carry window, sized by
//!   [`MatcherSet::carry_len`], to the new block. Keyword hits wholly inside carry were reported
//!   earlier and are dropped; hits crossing the boundary are reported once. Regexes go on where
//!   the previous window settled them ([`ScanCursor`]), see
//!   [`crate::core::search::keyword::keyword_regex`].
//! - **Range deduplication across encodings.** Multiple encodings can match the same start and
//!   length, such as ASCII and UTF-8 on a pure ASCII keyword. Keep the highest-priority
//!   [`SearchEncoding::ALL`] hit. A keyword and a regex matching the same interval remain distinct
//!   records.

use super::keyword_literals::{LiteralMatchers, LiteralScratch};
use super::keyword_pattern::{self, Lowered, PatternIssue, PatternKind, SearchPattern};
use super::keyword_regex::{
    RegexCursor, RegexMatcherSet, RegexScratch, RegexSource, RegexSpec, RegexWindow,
};

/// One byte encoding for a keyword. See [`SearchEncoding::ALL`] for priority, which is also the
/// order of the variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SearchEncoding {
    Ascii,
    Utf8,
    Utf16Le,
    Utf16Be,
    Gbk,
    /// No text encoding: the hit of a byte pattern. Never selected, so not in
    /// [`SearchEncoding::ALL`]; its label is empty.
    Raw,
}

impl SearchEncoding {
    /// Encodings in priority order. Earlier encodings win when the same byte range matches multiple
    /// encodings.
    pub const ALL: [SearchEncoding; 5] = [
        SearchEncoding::Ascii,
        SearchEncoding::Utf8,
        SearchEncoding::Utf16Le,
        SearchEncoding::Utf16Be,
        SearchEncoding::Gbk,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ascii => "ASCII",
            Self::Utf8 => "UTF-8",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Gbk => "GBK",
            Self::Raw => "",
        }
    }

    /// Parse ASCII, UTF-8, GBK, UTF-16LE, and UTF-16BE labels case-insensitively.
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "ascii" => Some(Self::Ascii),
            "utf-8" | "utf8" => Some(Self::Utf8),
            "utf-16le" | "utf16le" => Some(Self::Utf16Le),
            "utf-16be" | "utf16be" => Some(Self::Utf16Be),
            "gbk" => Some(Self::Gbk),
            _ => None,
        }
    }

    /// The bytes of `text` in this encoding, or `None` when the encoding cannot express a
    /// character of it (anything but ASCII in ASCII, a character GBK has no bytes for).
    pub fn encode_exact(self, text: &str) -> Option<Vec<u8>> {
        match self {
            Self::Ascii => text.is_ascii().then(|| text.as_bytes().to_vec()),
            Self::Utf8 | Self::Raw => Some(text.as_bytes().to_vec()),
            Self::Utf16Le => Some(utf16_bytes(text, true)),
            Self::Utf16Be => Some(utf16_bytes(text, false)),
            Self::Gbk => {
                let (bytes, _, unmappable) = encoding_rs::GBK.encode(text);
                (!unmappable).then(|| bytes.into_owned())
            }
        }
    }

    /// Encode text as bytes. The ASCII path reuses UTF-8 encoding, which is byte-exact after
    /// construction has filtered out non-ASCII keywords.
    pub fn encode(self, text: &str) -> Vec<u8> {
        match self {
            Self::Ascii | Self::Utf8 | Self::Raw => encoding_rs::UTF_8.encode(text).0.into_owned(),
            Self::Utf16Le => utf16_bytes(text, true),
            Self::Utf16Be => utf16_bytes(text, false),
            Self::Gbk => encoding_rs::GBK.encode(text).0.into_owned(),
        }
    }

    /// Decode bytes for hit context or text regexes. Replace malformed sequences, including partial
    /// multibyte characters and broken UTF-16 surrogate pairs. Honor the selected encoding even if
    /// a block starts with FF FE or EF BB BF, so back-mapping from characters to byte offsets
    /// remains valid. Raw bytes come out as upper-case hex pairs separated by spaces.
    pub fn decode_to_string(self, bytes: &[u8]) -> String {
        match self {
            Self::Ascii | Self::Utf8 => encoding_rs::UTF_8
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            Self::Utf16Le => decode_utf16_bytes(bytes, true),
            Self::Utf16Be => decode_utf16_bytes(bytes, false),
            Self::Gbk => encoding_rs::GBK
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            Self::Raw => hex_pairs(bytes),
        }
    }
}

/// `bytes` as upper-case hex pairs separated by spaces.
pub fn hex_pairs(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 3);
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
    }
    out
}

/// Encode UTF-16 code units using the byte order selected by `little_endian`.
fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        let bytes = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        out.extend_from_slice(&bytes);
    }
    out
}

/// Decode UTF-16 bytes, discarding an odd trailing byte and replacing malformed surrogate pairs
/// with U+FFFD.
fn decode_utf16_bytes(bytes: &[u8], little_endian: bool) -> String {
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes(*pair)
            } else {
                u16::from_be_bytes(*pair)
            }
        })
        .collect::<Vec<_>>();
    char::decode_utf16(units)
        .map(|result| result.unwrap_or('\u{FFFD}'))
        .collect()
}

/// One hit. `start` is relative to the combined carry and new block. The caller maps it to an
/// absolute file offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteHit {
    pub start: usize,
    pub len: usize,
    pub keyword_index: usize,
    pub encoding: SearchEncoding,
}

/// Opaque multi-encoding matcher for the patterns of one search. A hit names its pattern by its
/// place in the list the set was built from.
pub struct MatcherSet {
    literals: LiteralMatchers,
    /// The regexes and the hex patterns with wildcards or strings.
    regexes: Option<RegexMatcherSet>,
    /// Per pattern, the encodings it is searched in ([`SearchEncoding::Raw`] for raw bytes).
    pattern_encodings: Vec<Vec<SearchEncoding>>,
}

/// Buffers a worker reuses from window to window and from source to source.
#[derive(Debug, Default)]
pub struct MatchScratch {
    pub(super) literals: LiteralScratch,
    regex: RegexScratch,
}

/// Where the regexes of one item (a source, or a segment of one) go on in its next window.
#[derive(Debug, Clone, Default)]
pub struct ScanCursor {
    regex: RegexCursor,
}

/// One scan window of an item: `bytes` begin with `carry_len` bytes of the previous window and
/// start at source offset `start`; `last` when the source ends with this window.
#[derive(Debug, Clone, Copy)]
pub struct ScanWindow<'a> {
    pub bytes: &'a [u8],
    pub carry_len: usize,
    pub start: u64,
    pub last: bool,
}

impl MatcherSet {
    /// Compatibility entry for all encodings and no regexes. Equivalent to
    /// `build_plan(keywords, &[], …, ALL)`.
    pub fn build(keywords: &[String], case_sensitive: bool) -> Self {
        Self::build_plan(keywords, &[], case_sensitive, &SearchEncoding::ALL)
            .unwrap_or_else(|_| empty_matcher_set())
    }

    /// Build a matcher for keywords and regexes: hits name the keywords first (blank ones and
    /// repeats dropped), then the regexes. Every pattern that cannot be searched is reported in one
    /// message, so the caller can reject invalid input.
    pub fn build_plan(
        keywords: &[String],
        regexes: &[String],
        case_sensitive: bool,
        encodings: &[SearchEncoding],
    ) -> Result<Self, String> {
        let mut patterns: Vec<SearchPattern> = Vec::new();
        for (kind, texts) in [(PatternKind::Text, keywords), (PatternKind::Regex, regexes)] {
            for text in texts {
                let pattern = SearchPattern::new(kind, text.as_str());
                if !text.trim().is_empty() && !patterns.contains(&pattern) {
                    patterns.push(pattern);
                }
            }
        }
        Self::build_patterns(&patterns, case_sensitive, encodings)
            .map_err(|issues| describe_issues(&patterns, &issues))
    }

    /// Build a matcher for `patterns` as given (normalize them first, see
    /// [`keyword_pattern::normalize_patterns`]): a hit's pattern index is its place in the list.
    /// Every pattern that cannot be searched is reported with what is wrong with it.
    pub fn build_patterns(
        patterns: &[SearchPattern],
        case_sensitive: bool,
        encodings: &[SearchEncoding],
    ) -> Result<Self, Vec<(usize, PatternIssue)>> {
        let encodings = normalize_encodings(encodings);
        let mut keywords: Vec<String> = Vec::new();
        let mut keyword_indexes: Vec<usize> = Vec::new();
        let mut raw: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut specs: Vec<RegexSpec> = Vec::new();
        let mut issues: Vec<(usize, PatternIssue)> = Vec::new();
        let mut pattern_encodings: Vec<Vec<SearchEncoding>> = vec![Vec::new(); patterns.len()];
        for (index, pattern) in patterns.iter().enumerate() {
            match keyword_pattern::lower(pattern, case_sensitive, &encodings) {
                Ok(Lowered::Text(text)) => {
                    pattern_encodings[index] = encodings
                        .iter()
                        .copied()
                        .filter(|encoding| encoding.encode_exact(&text).is_some())
                        .collect();
                    keywords.push(text);
                    keyword_indexes.push(index);
                }
                Ok(Lowered::Regex(text)) => specs.push(RegexSpec {
                    pattern_index: index,
                    source: RegexSource::Text(text),
                }),
                Ok(Lowered::Bytes(bytes)) => {
                    pattern_encodings[index] = vec![SearchEncoding::Raw];
                    raw.push((index, bytes));
                }
                Ok(Lowered::Masked(variants)) => {
                    for (hir, encoding) in variants {
                        specs.push(RegexSpec {
                            pattern_index: index,
                            source: RegexSource::Bytes { hir, encoding },
                        });
                    }
                }
                Err(issue) => issues.push((index, issue)),
            }
        }
        let regexes = if specs.is_empty() {
            None
        } else {
            match RegexMatcherSet::build(&specs, case_sensitive, &encodings) {
                Ok(set) => Some(set),
                Err(failures) => {
                    for failure in failures {
                        let index = failure.pattern_index;
                        if !issues.iter().any(|(issued, _)| *issued == index) {
                            let text = patterns[index].text.trim();
                            issues.push((index, keyword_pattern::regex_issue(text, &failure.kind)));
                        }
                    }
                    None
                }
            }
        };
        if !issues.is_empty() {
            issues.sort_by_key(|(index, _)| *index);
            return Err(issues);
        }
        if let Some(regexes) = &regexes {
            for (index, encodings) in pattern_encodings.iter_mut().enumerate() {
                if encodings.is_empty() {
                    *encodings = regexes.encodings_of(index);
                }
            }
        }
        let literals = LiteralMatchers::build(
            &keywords,
            &keyword_indexes,
            &raw,
            &encodings,
            case_sensitive,
        );
        Ok(MatcherSet {
            literals,
            regexes,
            pattern_encodings,
        })
    }

    /// The encodings pattern `index` is searched in, in [`SearchEncoding::ALL`] order;
    /// [`SearchEncoding::Raw`] for raw bytes.
    pub fn encodings_of(&self, index: usize) -> Vec<SearchEncoding> {
        self.pattern_encodings
            .get(index)
            .cloned()
            .unwrap_or_default()
    }
    /// Whether the set has a regex channel.
    pub fn has_regexes(&self) -> bool {
        self.regexes.is_some()
    }

    /// Longest pattern in bytes among all automata, or zero when no patterns exist.
    pub fn max_pattern_len(&self) -> usize {
        self.literals.max_pattern_len
    }

    /// The longest hit in source bytes, keywords and regexes together; `None` when a regex is
    /// unbounded.
    pub fn max_match_len(&self) -> Option<usize> {
        let regex = match &self.regexes {
            Some(regexes) => regexes.max_match_len()?,
            None => 0,
        };
        Some(self.max_pattern_len().max(regex))
    }

    /// Bytes a window must carry into the next one: `max_pattern_len - 1` for keywords, and for
    /// regexes the longest deferral plus room to look behind where they resume (see
    /// [`crate::core::search::keyword::keyword_regex`]).
    pub fn carry_len(&self) -> usize {
        let literal = self.max_pattern_len().saturating_sub(1);
        match &self.regexes {
            Some(regexes) => literal.max(regexes.carry_len()),
            None => literal,
        }
    }

    /// Whether an all-zero buffer of at most `window` bytes can never hold a
    /// hit; if so, a caller need not hand such a window to the matcher. A
    /// keyword hit depends on the bytes alone: no hit in `window` zero bytes
    /// means none in fewer. A regex with positional assertions (`^`, `$`,
    /// `\b`, ...) also depends on the bytes around a hit, so a set
    /// with one always answers `false`.
    pub fn zero_windows_never_match(&self, window: usize) -> bool {
        if self
            .regexes
            .as_ref()
            .is_some_and(RegexMatcherSet::position_dependent)
        {
            return false;
        }
        let zeros = vec![0u8; window];
        let mut hits = Vec::new();
        self.scan_chunk(&zeros, 0, &mut hits);
        hits.is_empty()
    }

    /// A cursor for an item whose first window starts at source offset `start`.
    pub fn cursor(&self, start: u64) -> ScanCursor {
        ScanCursor {
            regex: self
                .regexes
                .as_ref()
                .map_or_else(RegexCursor::default, |regexes| regexes.cursor(start)),
        }
    }

    /// Scan one window of an item. Keyword hits ending at or before `carry_len` were reported by
    /// the previous window and are dropped; regexes go on where `cursor` says and settle what this
    /// window decides. Deduplicate start and length across encodings in [`SearchEncoding::ALL`]
    /// order. Regex hits follow keyword hits without deduplication between the two kinds.
    pub fn scan_window(
        &self,
        window: ScanWindow<'_>,
        cursor: &mut ScanCursor,
        out: &mut Vec<ByteHit>,
        scratch: &mut MatchScratch,
    ) {
        // A window of carry alone (the end of a source right after a full
        // window) holds no keyword hit that was not reported.
        if window.carry_len < window.bytes.len() {
            self.literals
                .scan(window.bytes, window.carry_len, out, &mut scratch.literals);
        }
        if let Some(regexes) = &self.regexes {
            let regex_window = RegexWindow {
                bytes: window.bytes,
                start: window.start,
                last: window.last,
            };
            regexes.scan(regex_window, &mut cursor.regex, out, &mut scratch.regex);
        }
    }

    /// Scan `buffer` as the whole rest of a source whose first `carry_len` bytes were scanned
    /// before: hits ending at or before `carry_len` are dropped. A shorthand for one last window
    /// with a fresh cursor.
    pub fn scan_chunk(&self, buffer: &[u8], carry_len: usize, out: &mut Vec<ByteHit>) {
        self.scan_chunk_with(buffer, carry_len, out, &mut MatchScratch::default());
    }

    /// Like [`Self::scan_chunk`], but the caller reuses `scratch` for candidates and deduplication
    /// across chunks and small files.
    pub fn scan_chunk_with(
        &self,
        buffer: &[u8],
        carry_len: usize,
        out: &mut Vec<ByteHit>,
        scratch: &mut MatchScratch,
    ) {
        let first = out.len();
        let mut cursor = self.cursor(0);
        let window = ScanWindow {
            bytes: buffer,
            carry_len,
            start: 0,
            last: true,
        };
        self.scan_window(window, &mut cursor, out, scratch);
        if carry_len > 0 {
            let mut position = 0usize;
            out.retain(|hit| {
                let keep = position < first || hit.start + hit.len > carry_len;
                position += 1;
                keep
            });
        }
    }
}

/// Report summary counts in Debug output rather than internal automata or regex structures.
impl std::fmt::Debug for MatcherSet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MatcherSet")
            .field("has_regexes", &self.regexes.is_some())
            .field("patterns", &self.pattern_encodings.len())
            .field("max_pattern_len", &self.max_pattern_len())
            .finish()
    }
}

/// The issues of a refused build in one message: each pattern and what is wrong with it.
pub fn describe_issues(patterns: &[SearchPattern], issues: &[(usize, PatternIssue)]) -> String {
    issues
        .iter()
        .map(|(index, issue)| {
            let text = patterns
                .get(*index)
                .map_or("", |pattern| pattern.text.as_str());
            match issue.start {
                Some(start) => format!("{text}: {} (at {start})", issue.message),
                None => format!("{text}: {}", issue.message),
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}
/// Empty matcher, for a keyword list that could not be built at all.
fn empty_matcher_set() -> MatcherSet {
    MatcherSet {
        literals: LiteralMatchers::default(),
        regexes: None,
        pattern_encodings: Vec::new(),
    }
}
/// Deduplicate and sort encodings by [`SearchEncoding::ALL`], which determines range deduplication.
/// An empty list selects all encodings.
fn normalize_encodings(encodings: &[SearchEncoding]) -> Vec<SearchEncoding> {
    if encodings.is_empty() {
        return SearchEncoding::ALL.to_vec();
    }
    SearchEncoding::ALL
        .iter()
        .copied()
        .filter(|encoding| encodings.contains(encoding))
        .collect()
}

#[cfg(test)]
#[path = "keyword_search_tests.rs"]
mod tests;
