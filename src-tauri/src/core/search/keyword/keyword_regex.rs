//! The regex channel of the keyword engine: every regex is compiled once by
//! the vendored `grep-regex` and searched on raw bytes and on decoded text,
//! window by window, each window going on from where the previous one
//! settled.
//!
//! - **Semantics.** Multi-line with CRLF: `^` and `$` match at line breaks
//!   (`\n` and `\r\n`), `.` matches anything but a line break unless the
//!   pattern says `(?s)`, and a match may span lines (`\s`, `\n`). Case is
//!   folded unless the search matches case; a pattern's own `(?i)` / `(?-i)`
//!   wins. Empty matches are skipped; the matches of one regex do not
//!   overlap.
//! - **Paths.** A regex that only matches valid UTF-8 runs on the raw bytes
//!   for ASCII or UTF-8 (one of them: a pure ASCII pattern takes the ASCII
//!   label when both are selected) and on the text GBK and UTF-16 decode to.
//!   A regex that can match other bytes (`(?-u)\xFF`) runs on the raw bytes
//!   only, whatever the encodings, and its hits carry no encoding
//!   ([`SearchEncoding::Raw`]). So does a byte pattern given as an HIR. One
//!   compiled matcher serves every path of a regex.
//! - **Decoded text.** A window is decoded once per text encoding, from a
//!   character boundary shortly before where its searches resume (UTF-16 at
//!   even source offsets, GBK at a byte that no character continues
//!   through), and match spans map back to source bytes through marks: for
//!   UTF-16 every [`MARK_EVERY`] characters, for GBK the places the decode is
//!   split at (after such a byte, near where the searches stop settling and
//!   every [`GBK_ANCHOR_EVERY`] bytes), so a window without matches is not
//!   walked character by character. GBK widths come from
//!   [`crate::core::search::keyword::gbk_units`]. A prefilter of the
//!   vendored crate's inner literals, encoded for the target encoding, skips
//!   decoding where none of them occurs.
//! - **Windows.** Every search path resumes where the previous window
//!   settled it. In a window that is not the last one, a match is settled
//!   only if it starts more than the regex's reach before the end of the
//!   window: its longest match (in source bytes; twice the UTF-8 length on
//!   decoded text) plus [`LOOK_MARGIN`], at most [`REGEX_CARRY_BYTES`]. Later
//!   matches wait for the next window, which holds them whole. A match no
//!   longer than the reach is therefore found exactly as one search over the
//!   whole source finds it; a longer match of an unbounded regex is cut at
//!   the end of its window.

use std::cell::Cell;
use std::collections::HashSet;

use aho_corasick::AhoCorasick;
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use regex_syntax::hir::Hir;

use crate::core::search::keyword::gbk_units::GbkUnits;
use crate::core::search::keyword::keyword_search::{ByteHit, SearchEncoding};

/// The longest reach a regex keeps for a match that may continue in the next
/// window. A match of an unbounded regex longer than this is cut at the end
/// of a window.
pub const REGEX_CARRY_BYTES: usize = 64 * 1024;

/// Source bytes on either side of a match that can decide it: look-around
/// assertions read one character next to the match, up to four bytes in
/// UTF-8, two UTF-16 units or one four-byte GB18030 sequence.
const LOOK_MARGIN: usize = 8;

/// One mark per this many decoded characters maps text offsets to source
/// offsets.
const MARK_EVERY: usize = 64;

/// Compile limits: the NFA of one regex, and the lazy DFA cache each search
/// thread keeps for it.
const NFA_SIZE_LIMIT: usize = 10 << 20;
const DFA_CACHE_LIMIT: usize = 4 << 20;

/// The text encodings a regex can be searched in after decoding, in priority
/// order.
const TEXT_ENCODINGS: [SearchEncoding; 3] = [
    SearchEncoding::Utf16Le,
    SearchEncoding::Utf16Be,
    SearchEncoding::Gbk,
];

/// A regex to compile, and the pattern index its hits report.
pub struct RegexSpec {
    pub pattern_index: usize,
    pub source: RegexSource,
}

/// How a regex is given.
pub enum RegexSource {
    /// As the user wrote it: searched on raw bytes and on decoded text.
    Text(String),
    /// A byte pattern built as an HIR: searched on raw bytes only, its hits
    /// reported in `encoding`.
    Bytes { hir: Hir, encoding: SearchEncoding },
}

/// Why a regex could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexBuildError {
    pub pattern_index: usize,
    pub kind: RegexErrorKind,
}

/// What is wrong with a regex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegexErrorKind {
    /// It does not parse or translate. `code` names the problem (see
    /// [`syntax_code`]); `span` holds byte offsets in the pattern when the
    /// error points at a place.
    Syntax {
        code: &'static str,
        message: String,
        span: Option<(usize, usize)>,
    },
    /// Its compiled form exceeds the size limit.
    TooLarge { limit: usize },
    /// It can only match the empty string, which hits nothing.
    EmptyOnly,
    /// None of the selected encodings can express it (a non-ASCII pattern
    /// with ASCII alone).
    NoEncoding,
}

/// One decoded-text path of a regex.
struct TextPath {
    encoding: SearchEncoding,
    /// The regex's inner literals in this encoding: a window from which none
    /// occurs past the resume point cannot match. `None` when the regex has
    /// no usable literals.
    prefilter: Option<AhoCorasick>,
}

/// One compiled regex and its search paths.
struct CompiledRegex {
    matcher: RegexMatcher,
    pattern_index: usize,
    /// The raw-byte path and the encoding its hits report.
    byte_path: Option<SearchEncoding>,
    text_paths: Vec<TextPath>,
    /// Source bytes before the end of a window within which a match is left
    /// to the next window: the reach of the longest match plus
    /// [`LOOK_MARGIN`].
    defer: usize,
    /// The cursor slot of the byte path, followed by one per text path.
    slot: usize,
}

impl CompiledRegex {
    fn byte_slot(&self) -> usize {
        self.slot
    }

    fn text_slot(&self, path: usize) -> usize {
        self.slot + usize::from(self.byte_path.is_some()) + path
    }
}

/// The compiled regexes of one search.
pub struct RegexMatcherSet {
    regexes: Vec<CompiledRegex>,
    slots: usize,
    /// A regex has positional assertions (`^`, `$`, `\b`, ...): its hits
    /// depend on the bytes around them, not on the bytes it covers alone.
    position_dependent: bool,
    /// The longest match in source bytes over all paths, `None` when a regex
    /// is unbounded.
    max_match_len: Option<usize>,
    /// Bytes a window must carry into the next one.
    carry: usize,
    /// Off in tests that compare results with and without the text
    /// prefilters.
    prefilters: bool,
}

/// Where each search path of an item goes on in its next window.
#[derive(Debug, Clone, Default)]
pub struct RegexCursor {
    /// Absolute source offset per path slot.
    resume: Vec<u64>,
}

/// One scan window: `bytes` start at source offset `start`; `last` when the
/// source ends with it.
#[derive(Debug, Clone, Copy)]
pub struct RegexWindow<'a> {
    pub bytes: &'a [u8],
    pub start: u64,
    pub last: bool,
}

/// Buffers a worker reuses across windows.
#[derive(Debug, Default)]
pub struct RegexScratch {
    text: TextWindow,
    seen: HashSet<(usize, usize, usize)>,
    /// Per regex, where its text path in the current encoding resumes and
    /// stops settling in this window; `None` when it is not searched.
    planned: Vec<Option<(usize, usize)>>,
    /// The settle limits of the planned searches, which a GBK decode anchors.
    limits: Vec<usize>,
}

impl RegexMatcherSet {
    /// Compile `specs` for the selected `encodings` (normalized, in
    /// [`SearchEncoding::ALL`] order). Every failure is reported, one per
    /// pattern index.
    pub fn build(
        specs: &[RegexSpec],
        case_sensitive: bool,
        encodings: &[SearchEncoding],
    ) -> Result<Self, Vec<RegexBuildError>> {
        let mut builder = RegexMatcherBuilder::new();
        builder
            .case_insensitive(!case_sensitive)
            .multi_line(true)
            .crlf(true)
            .line_terminator(None)
            .dot_matches_new_line(false)
            .unicode(true)
            .size_limit(NFA_SIZE_LIMIT)
            .dfa_size_limit(DFA_CACHE_LIMIT);
        let ascii = encodings.contains(&SearchEncoding::Ascii);
        let utf8 = encodings.contains(&SearchEncoding::Utf8);
        let mut regexes = Vec::with_capacity(specs.len());
        let mut failures = Vec::new();
        let mut slots = 0usize;
        for spec in specs {
            let fail = |kind| RegexBuildError {
                pattern_index: spec.pattern_index,
                kind,
            };
            let (built, raw_encoding, pattern_ascii) = match &spec.source {
                RegexSource::Text(pattern) => (builder.build(pattern), None, pattern.is_ascii()),
                RegexSource::Bytes { hir, encoding } => {
                    (builder.build_hir(hir.clone()), Some(*encoding), true)
                }
            };
            let matcher = match built {
                Ok(matcher) => matcher,
                Err(err) => {
                    failures.push(fail(build_error_kind(&err)));
                    continue;
                }
            };
            let properties = matcher.hir().properties();
            if properties.maximum_len() == Some(0) {
                failures.push(fail(RegexErrorKind::EmptyOnly));
                continue;
            }
            let (byte_path, text_encodings): (Option<SearchEncoding>, Vec<SearchEncoding>) =
                match raw_encoding {
                    Some(encoding) => (Some(encoding), Vec::new()),
                    None if !properties.is_utf8() => (Some(SearchEncoding::Raw), Vec::new()),
                    None => {
                        let byte_path = if ascii && pattern_ascii {
                            Some(SearchEncoding::Ascii)
                        } else {
                            utf8.then_some(SearchEncoding::Utf8)
                        };
                        let text = TEXT_ENCODINGS
                            .iter()
                            .copied()
                            .filter(|encoding| encodings.contains(encoding))
                            .collect();
                        (byte_path, text)
                    }
                };
            if byte_path.is_none() && text_encodings.is_empty() {
                failures.push(fail(RegexErrorKind::NoEncoding));
                continue;
            }
            let literals = if text_encodings.is_empty() {
                None
            } else {
                grep_regex::inner_literals(matcher.hir()).map(|literals| text_literals(&literals))
            };
            let text_paths: Vec<TextPath> = text_encodings
                .into_iter()
                .map(|encoding| TextPath {
                    encoding,
                    prefilter: literals
                        .as_deref()
                        .and_then(|literals| encoded_prefilter(literals, encoding)),
                })
                .collect();
            let max_len = properties.maximum_len();
            let reach = |scale: usize| {
                max_len.map_or(REGEX_CARRY_BYTES, |len| {
                    len.saturating_mul(scale).min(REGEX_CARRY_BYTES)
                })
            };
            let reach = if text_paths.is_empty() {
                reach(1)
            } else {
                reach(2)
            };
            let slot = slots;
            slots += usize::from(byte_path.is_some()) + text_paths.len();
            regexes.push(CompiledRegex {
                matcher,
                pattern_index: spec.pattern_index,
                byte_path,
                text_paths,
                defer: reach + LOOK_MARGIN,
                slot,
            });
        }
        if !failures.is_empty() {
            return Err(failures);
        }
        let position_dependent = regexes
            .iter()
            .any(|regex| !regex.matcher.hir().properties().look_set().is_empty());
        let max_match_len = regexes
            .iter()
            .map(|regex| {
                let len = regex.matcher.hir().properties().maximum_len()?;
                Some(if regex.text_paths.is_empty() {
                    len
                } else {
                    len.saturating_mul(2)
                })
            })
            .try_fold(0usize, |longest, len| Some(longest.max(len?)));
        let carry = regexes
            .iter()
            .map(|regex| regex.defer + LOOK_MARGIN)
            .max()
            .unwrap_or(0);
        Ok(Self {
            regexes,
            slots,
            position_dependent,
            max_match_len,
            carry,
            prefilters: true,
        })
    }

    /// Whether no regex was given.
    pub fn is_empty(&self) -> bool {
        self.regexes.is_empty()
    }

    /// Whether a regex has positional assertions. Such a regex can give
    /// different results over buffers with the same bytes and different
    /// surroundings (see
    /// [`crate::core::search::keyword::keyword_search::MatcherSet::zero_windows_never_match`]).
    pub fn position_dependent(&self) -> bool {
        self.position_dependent
    }

    /// The longest match in source bytes, `None` when a regex is unbounded.
    pub fn max_match_len(&self) -> Option<usize> {
        self.max_match_len
    }

    /// Bytes a window must carry into the next one: the longest deferral
    /// plus look-behind room for where the searches resume.
    pub fn carry_len(&self) -> usize {
        self.carry
    }

    /// The encodings the regexes of `pattern_index` are searched in, in
    /// [`SearchEncoding::ALL`] order; [`SearchEncoding::Raw`] for raw bytes.
    pub fn encodings_of(&self, pattern_index: usize) -> Vec<SearchEncoding> {
        let mut encodings: Vec<SearchEncoding> = self
            .regexes
            .iter()
            .filter(|regex| regex.pattern_index == pattern_index)
            .flat_map(|regex| {
                regex
                    .byte_path
                    .into_iter()
                    .chain(regex.text_paths.iter().map(|path| path.encoding))
            })
            .collect();
        encodings.sort();
        encodings.dedup();
        encodings
    }

    /// A cursor for an item whose first window starts at `start`.
    pub fn cursor(&self, start: u64) -> RegexCursor {
        RegexCursor {
            resume: vec![start; self.slots],
        }
    }

    /// Without the text prefilters, for tests that compare the results.
    #[cfg(test)]
    pub(crate) fn without_prefilters(mut self) -> Self {
        self.prefilters = false;
        self
    }

    /// Append the hits `window` settles, positions relative to the window.
    /// The same span of one regex found on several paths is reported once,
    /// in the encoding that comes first in [`SearchEncoding::ALL`].
    pub fn scan(
        &self,
        window: RegexWindow<'_>,
        cursor: &mut RegexCursor,
        out: &mut Vec<ByteHit>,
        scratch: &mut RegexScratch,
    ) {
        if self.regexes.is_empty() {
            return;
        }
        if cursor.resume.len() != self.slots {
            cursor.resume = vec![window.start; self.slots];
        }
        let buffer = window.bytes;
        let RegexScratch {
            text,
            seen,
            planned,
            limits,
        } = scratch;
        seen.clear();
        for regex in &self.regexes {
            let Some(encoding) = regex.byte_path else {
                continue;
            };
            let slot = regex.byte_slot();
            let from = relative(cursor.resume[slot], window.start, buffer.len());
            let Some(limit) = settle_limit(window, regex.defer, from) else {
                continue;
            };
            let resume = settle(
                &regex.matcher,
                buffer,
                from,
                limit,
                Haystack::Bytes,
                |start, end| {
                    push_hit(out, seen, start, end - start, regex.pattern_index, encoding);
                },
            );
            cursor.resume[slot] = window.start + resume.min(buffer.len()) as u64;
        }
        for encoding in TEXT_ENCODINGS {
            // Which regexes search this encoding now, from where and up to
            // where, and the earliest place any of them resumes: decoding
            // starts shortly before it.
            planned.clear();
            limits.clear();
            let mut earliest: Option<usize> = None;
            for regex in &self.regexes {
                let path = regex
                    .text_paths
                    .iter()
                    .position(|path| path.encoding == encoding);
                let plan = path.and_then(|path| {
                    let slot = regex.text_slot(path);
                    let from = relative(cursor.resume[slot], window.start, buffer.len());
                    let limit = settle_limit(window, regex.defer, from)?;
                    let prefilter = regex.text_paths[path].prefilter.as_ref();
                    if self.prefilters
                        && prefilter.is_some_and(|prefilter| !prefilter.is_match(&buffer[from..]))
                    {
                        // No required literal past the resume point: no match
                        // starts before the limit.
                        cursor.resume[slot] =
                            window.start + from.max(limit).min(buffer.len()) as u64;
                        return None;
                    }
                    earliest = Some(earliest.map_or(from, |earliest| earliest.min(from)));
                    limits.push(limit);
                    Some((from, limit))
                });
                planned.push(plan);
            }
            let Some(earliest) = earliest else {
                continue;
            };
            let start = decode_start(encoding, buffer, window.start, earliest);
            text.decode(encoding, buffer, start, limits);
            for (regex, plan) in self.regexes.iter().zip(planned.iter()) {
                let Some((from, limit)) = *plan else {
                    continue;
                };
                let Some(path) = regex
                    .text_paths
                    .iter()
                    .position(|path| path.encoding == encoding)
                else {
                    continue;
                };
                let slot = regex.text_slot(path);
                let text_from = text.text_at(buffer, from);
                let text_limit = if limit > buffer.len() {
                    usize::MAX
                } else {
                    text.text_at(buffer, limit)
                };
                let haystack = text.text.as_bytes();
                let resume = settle(
                    &regex.matcher,
                    haystack,
                    text_from,
                    text_limit,
                    Haystack::Text,
                    |start, end| {
                        let source_start = text.source_at(buffer, start);
                        let source_end = text.source_at(buffer, end);
                        push_hit(
                            out,
                            seen,
                            source_start,
                            source_end.saturating_sub(source_start),
                            regex.pattern_index,
                            encoding,
                        );
                    },
                );
                let resume = text.source_at(buffer, resume.min(haystack.len())).max(from);
                cursor.resume[slot] = window.start + resume.max(limit.min(buffer.len())) as u64;
            }
        }
    }
}

/// The kind of a build error of the vendored crate.
fn build_error_kind(err: &grep_regex::Error) -> RegexErrorKind {
    if let Some(limit) = err.size_limit() {
        return RegexErrorKind::TooLarge { limit };
    }
    RegexErrorKind::Syntax {
        code: syntax_code(err),
        message: match err.syntax() {
            Some(grep_regex::SyntaxError::Parse(parse)) => parse.kind().to_string(),
            Some(grep_regex::SyntaxError::Translate(translate)) => translate.kind().to_string(),
            _ => err.to_string(),
        },
        span: err
            .location()
            .map(|location| (location.start, location.end)),
    }
}

/// A stable name for the common syntax errors, which the frontend words;
/// `regexSyntax` for the rest, whose message says what it is.
fn syntax_code(err: &grep_regex::Error) -> &'static str {
    use regex_syntax::ast::ErrorKind as Parse;
    use regex_syntax::hir::ErrorKind as Translate;
    match err.syntax() {
        Some(grep_regex::SyntaxError::Parse(parse)) => match parse.kind() {
            Parse::GroupUnclosed => "regexGroupUnclosed",
            Parse::GroupUnopened => "regexGroupUnopened",
            Parse::ClassUnclosed => "regexClassUnclosed",
            Parse::ClassRangeInvalid | Parse::ClassRangeLiteral => "regexClassRangeInvalid",
            Parse::RepetitionMissing => "regexRepetitionMissing",
            Parse::RepetitionCountInvalid
            | Parse::RepetitionCountUnclosed
            | Parse::RepetitionCountDecimalEmpty => "regexRepetitionCountInvalid",
            Parse::EscapeUnrecognized => "regexEscapeUnrecognized",
            Parse::EscapeUnexpectedEof => "regexEscapeIncomplete",
            Parse::UnsupportedLookAround => "regexLookAround",
            Parse::UnsupportedBackreference => "regexBackreference",
            Parse::FlagUnrecognized => "regexFlagUnrecognized",
            _ => "regexSyntax",
        },
        Some(grep_regex::SyntaxError::Translate(translate)) => match translate.kind() {
            Translate::UnicodePropertyNotFound
            | Translate::UnicodePropertyValueNotFound
            | Translate::UnicodePerlClassNotFound => "regexUnicodeClass",
            _ => "regexSyntax",
        },
        _ => "regexSyntax",
    }
}

/// Append a hit unless the same span of the same pattern is already there.
fn push_hit(
    out: &mut Vec<ByteHit>,
    seen: &mut HashSet<(usize, usize, usize)>,
    start: usize,
    len: usize,
    pattern_index: usize,
    encoding: SearchEncoding,
) {
    if len > 0 && seen.insert((start, len, pattern_index)) {
        out.push(ByteHit {
            start,
            len,
            keyword_index: pattern_index,
            encoding,
        });
    }
}

/// `offset` relative to a window starting at `start`, clipped to the window.
fn relative(offset: u64, start: u64, len: usize) -> usize {
    usize::try_from(offset.saturating_sub(start))
        .unwrap_or(usize::MAX)
        .min(len)
}

/// Where matches stop being settled in `window` for a regex that defers the
/// last `defer` bytes: matches starting before it are reported. Past the end
/// of the window in the last one; `None` when nothing settles.
fn settle_limit(window: RegexWindow<'_>, defer: usize, from: usize) -> Option<usize> {
    if window.last {
        return Some(usize::MAX);
    }
    let limit = window.bytes.len().saturating_sub(defer);
    (limit > from).then_some(limit)
}

/// What a haystack holds, which decides how an empty match steps on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Haystack {
    Bytes,
    /// Valid UTF-8: steps go by whole characters.
    Text,
}

/// Report the matches of `matcher` in `haystack` that start at or after
/// `from` and before `limit`, leftmost first and not overlapping, and return
/// where the next search goes on: past the last match, and at least at
/// `limit`, since nothing before it can start a match that was not seen.
fn settle(
    matcher: &RegexMatcher,
    haystack: &[u8],
    from: usize,
    limit: usize,
    kind: Haystack,
    mut emit: impl FnMut(usize, usize),
) -> usize {
    let mut at = from;
    while at <= haystack.len() && at < limit {
        let Ok(Some(found)) = matcher.find_at(haystack, at) else {
            break;
        };
        if found.start() >= limit {
            break;
        }
        if found.end() > found.start() {
            emit(found.start(), found.end());
            at = found.end();
        } else {
            at = step(haystack, found.end(), kind);
        }
    }
    at.max(limit.min(haystack.len()))
}

/// The position after an empty match at `position`: the next byte, or the
/// next character on text.
fn step(haystack: &[u8], position: usize, kind: Haystack) -> usize {
    match kind {
        Haystack::Bytes => position + 1,
        Haystack::Text => {
            let width = haystack
                .get(position)
                .map_or(1, |&lead| utf8_width(lead).max(1));
            position + width
        }
    }
}

/// The length of the UTF-8 sequence a lead byte starts.
fn utf8_width(lead: u8) -> usize {
    match lead {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}

/// The inner literals as text: the longest valid UTF-8 prefix of each (the
/// extractor can cut a literal inside a character).
fn text_literals(literals: &[Vec<u8>]) -> Vec<String> {
    literals
        .iter()
        .map(|literal| match std::str::from_utf8(literal) {
            Ok(text) => text.to_string(),
            Err(err) => String::from_utf8_lossy(&literal[..err.valid_up_to()]).into_owned(),
        })
        .collect()
}

/// Encode required literals as a byte prefilter for `encoding`. Keep each
/// literal's longest contiguous fragment with an exact source-byte
/// representation; a match containing the literal also contains that
/// fragment. Exclude replacement characters for UTF-16 and keep only ASCII
/// for GBK, which can represent other characters in more than one byte form.
/// If a literal has no usable fragment, there is no prefilter: matches of
/// that alternative would be missed.
fn encoded_prefilter(literals: &[String], encoding: SearchEncoding) -> Option<AhoCorasick> {
    let keep: fn(char) -> bool = match encoding {
        SearchEncoding::Gbk => |ch| ch.is_ascii(),
        SearchEncoding::Utf16Le | SearchEncoding::Utf16Be => |ch| ch != '\u{FFFD}',
        SearchEncoding::Ascii | SearchEncoding::Utf8 | SearchEncoding::Raw => return None,
    };
    let mut needles: Vec<Vec<u8>> = Vec::new();
    for literal in literals {
        let fragment = longest_run(literal, keep);
        if fragment.is_empty() {
            return None;
        }
        let bytes = encoding.encode(fragment);
        if !needles.contains(&bytes) {
            needles.push(bytes);
        }
    }
    match AhoCorasick::new(&needles) {
        Ok(prefilter) => Some(prefilter),
        Err(err) => {
            tracing::warn!("keyword_regex: {encoding:?} prefilter build failed: {err}");
            None
        }
    }
}

/// Longest contiguous fragment of `text` whose characters all satisfy `keep`.
fn longest_run(text: &str, keep: fn(char) -> bool) -> &str {
    let mut best = "";
    let mut run_start: Option<usize> = None;
    for (index, ch) in text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
    {
        let at_end = index == text.len();
        match (at_end || !keep(ch), run_start) {
            (true, Some(start)) => {
                if index - start > best.len() {
                    best = &text[start..index];
                }
                run_start = None;
            }
            (false, None) => run_start = Some(index),
            (true, None) | (false, Some(_)) => {}
        }
    }
    best
}

/// Where decoding a window for `encoding` starts: a character boundary of a
/// decode of the whole source, at least [`LOOK_MARGIN`] bytes before
/// `earliest` (the first resume point) where the window allows. UTF-16 units
/// sit at even source offsets. In GBK no character continues through a byte
/// in `00..=2F` or `3A..=3F`, so the next character starts right after it;
/// without one, decoding starts at the window's first byte.
fn decode_start(
    encoding: SearchEncoding,
    buffer: &[u8],
    window_start: u64,
    earliest: usize,
) -> usize {
    let target = earliest.saturating_sub(LOOK_MARGIN).min(buffer.len());
    match encoding {
        SearchEncoding::Utf16Le | SearchEncoding::Utf16Be => {
            let odd = (window_start + target as u64) % 2 == 1;
            match (odd, target) {
                (false, _) => target,
                (true, 0) => 1.min(buffer.len()),
                (true, _) => target - 1,
            }
        }
        SearchEncoding::Gbk => buffer[..target]
            .iter()
            .rposition(|&byte| gbk_starts_character(byte))
            .map_or(0, |position| position + 1)
            .min(target),
        SearchEncoding::Ascii | SearchEncoding::Utf8 | SearchEncoding::Raw => target,
    }
}

/// Whether this byte is a GBK character of its own that no other character
/// continues through, whatever came before it.
fn gbk_starts_character(byte: u8) -> bool {
    matches!(byte, 0x00..=0x2F | 0x3A..=0x3F)
}

/// The anchors of a GBK decode of `buffer[start..]` into `out`, ascending,
/// past `start` and before the end: for each of `limits` and every
/// [`GBK_ANCHOR_EVERY`] bytes from `start`, the place right after the last
/// byte before it that no character continues through, if one lies within
/// [`GBK_ANCHOR_LOOKBACK`] bytes.
fn gbk_anchors(buffer: &[u8], start: usize, limits: &[usize], out: &mut Vec<usize>) {
    out.clear();
    let wanted = (1..)
        .map(|step| start.saturating_add(step * GBK_ANCHOR_EVERY))
        .take_while(|&place| place < buffer.len())
        .chain(
            limits
                .iter()
                .copied()
                .filter(|&limit| limit > start && limit < buffer.len()),
        );
    for place in wanted {
        let from = place.saturating_sub(GBK_ANCHOR_LOOKBACK).max(start);
        if let Some(position) = buffer[from..place]
            .iter()
            .rposition(|&byte| gbk_starts_character(byte))
        {
            out.push(from + position + 1);
        }
    }
    out.sort_unstable();
    out.dedup();
    out.retain(|&anchor| anchor > start && anchor < buffer.len());
}

/// Decode `bytes` as the next part of a GBK stream into `text`.
fn decode_gbk(decoder: &mut encoding_rs::Decoder, bytes: &[u8], text: &mut String, last: bool) {
    let mut read = 0;
    loop {
        let (result, consumed, _) = decoder.decode_to_string(&bytes[read..], text, last);
        read += consumed;
        match result {
            encoding_rs::CoderResult::InputEmpty => break,
            encoding_rs::CoderResult::OutputFull => {
                text.reserve(bytes.len() - read + 16);
            }
        }
    }
}

/// The places at most this many source bytes apart where a GBK decode is
/// anchored, so that a lookup walks at most about this far.
const GBK_ANCHOR_EVERY: usize = 16 * 1024;
/// How far before a place a GBK anchor is looked for.
const GBK_ANCHOR_LOOKBACK: usize = 4 * 1024;

/// A window decoded for one text encoding, with marks that map text offsets
/// to source offsets.
#[derive(Debug, Default)]
struct TextWindow {
    encoding: Option<SearchEncoding>,
    text: String,
    /// `(text offset, source offset)` at character boundaries, ascending,
    /// from the first character to the end of the decoded text: for UTF-16
    /// every [`MARK_EVERY`]th character, for GBK the anchors the decode was
    /// split at (see [`TextWindow::decode`]).
    marks: Vec<(usize, usize)>,
    /// The character boundary the last lookup walked to: lookups in
    /// ascending order, as the hits of a window come, go on from there.
    walked: Cell<(usize, usize)>,
    /// GBK anchors of the current decode, reused across windows.
    anchors: Vec<usize>,
}

impl TextWindow {
    /// Decode `buffer[start..]` as `encoding`. A GBK decode is split at
    /// anchors right after a byte no character continues through (see
    /// [`gbk_starts_character`]), nothing being pending there: one shortly
    /// before each of `limits` (where the searches stop settling, which
    /// their lookups ask about) and one about every [`GBK_ANCHOR_EVERY`]
    /// bytes. Each anchor is a mark, so marks cost no walk over the
    /// characters; a lookup walks from the nearest one.
    fn decode(&mut self, encoding: SearchEncoding, buffer: &[u8], start: usize, limits: &[usize]) {
        self.encoding = Some(encoding);
        self.text.clear();
        self.marks.clear();
        let start = start.min(buffer.len());
        self.walked.set((0, start));
        let source = &buffer[start..];
        match encoding {
            SearchEncoding::Utf16Le | SearchEncoding::Utf16Be => {
                let little_endian = encoding == SearchEncoding::Utf16Le;
                let units = source.as_chunks::<2>().0.iter().map(|pair| {
                    if little_endian {
                        u16::from_le_bytes(*pair)
                    } else {
                        u16::from_be_bytes(*pair)
                    }
                });
                let mut offset = start;
                for (count, decoded) in char::decode_utf16(units).enumerate() {
                    if count % MARK_EVERY == 0 {
                        self.marks.push((self.text.len(), offset));
                    }
                    let ch = decoded.unwrap_or('\u{FFFD}');
                    offset += ch.len_utf16() * 2;
                    self.text.push(ch);
                }
                self.marks.push((self.text.len(), offset));
            }
            SearchEncoding::Gbk => {
                let mut decoder = encoding_rs::GBK.new_decoder_without_bom_handling();
                let capacity = decoder
                    .max_utf8_buffer_length(source.len())
                    .unwrap_or(source.len() * 3);
                self.text.reserve(capacity);
                gbk_anchors(buffer, start, limits, &mut self.anchors);
                self.marks.push((0, start));
                let mut decoded = start;
                for &anchor in &self.anchors {
                    decode_gbk(
                        &mut decoder,
                        &buffer[decoded..anchor],
                        &mut self.text,
                        false,
                    );
                    self.marks.push((self.text.len(), anchor));
                    decoded = anchor;
                }
                decode_gbk(&mut decoder, &buffer[decoded..], &mut self.text, true);
                self.marks.push((self.text.len(), buffer.len()));
            }
            SearchEncoding::Ascii | SearchEncoding::Utf8 | SearchEncoding::Raw => {
                self.marks.push((0, start));
            }
        }
    }

    /// The source offset of the character at text offset `position` (the
    /// end of the decoded source at the end of the text).
    fn source_at(&self, buffer: &[u8], position: usize) -> usize {
        let mark = self.marks.partition_point(|&(text, _)| text <= position);
        let Some(&(mut text, mut source)) = self.marks.get(mark.saturating_sub(1)) else {
            return 0;
        };
        let (walked_text, walked_source) = self.walked.get();
        if walked_text > text && walked_text <= position {
            (text, source) = (walked_text, walked_source);
        }
        let mut walk = self.walker(buffer, text, source);
        while text < position {
            let Some((width, next_text)) = walk.next() else {
                break;
            };
            source += width;
            text = next_text;
        }
        self.walked.set((text, source));
        source
    }

    /// The text offset of the first character that starts at or after source
    /// offset `offset` (the end of the text past the decoded source).
    fn text_at(&self, buffer: &[u8], offset: usize) -> usize {
        let mark = self.marks.partition_point(|&(_, source)| source <= offset);
        let Some(&(mut text, mut source)) = self.marks.get(mark.saturating_sub(1)) else {
            return 0;
        };
        let (walked_text, walked_source) = self.walked.get();
        if walked_source > source && walked_source <= offset {
            (text, source) = (walked_text, walked_source);
        }
        let mut walk = self.walker(buffer, text, source);
        while source < offset {
            let Some((width, next_text)) = walk.next() else {
                return self.text.len();
            };
            source += width;
            text = next_text;
        }
        self.walked.set((text, source));
        text
    }

    /// Characters from a mark on: each one's source width and the text
    /// offset after it.
    fn walker<'w>(
        &'w self,
        buffer: &'w [u8],
        text: usize,
        source: usize,
    ) -> impl Iterator<Item = (usize, usize)> + 'w {
        let mut gbk = (self.encoding == Some(SearchEncoding::Gbk))
            .then(|| GbkUnits::new(buffer.get(source..).unwrap_or_default()));
        self.text
            .get(text..)
            .unwrap_or_default()
            .char_indices()
            .map(move |(position, ch)| {
                let width = match gbk.as_mut() {
                    Some(units) => units.next().unwrap_or(1),
                    None => ch.len_utf16() * 2,
                };
                (width, text + position + ch.len_utf8())
            })
    }
}

#[cfg(test)]
#[path = "keyword_regex_tests.rs"]
mod tests;
