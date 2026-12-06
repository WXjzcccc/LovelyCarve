//! Trying the patterns of a search on a sample text.
//!
//! [`probe`] writes the sample in each selected encoding that can write it and
//! runs the search's own [`MatcherSet`] over those bytes, so a match here is
//! what the scan reports in bytes holding the sample. A pass keeps the hits of
//! its own encoding, the hits of raw hex patterns, and in the ASCII-compatible
//! UTF-8 and GBK the ASCII hits; the others are artifacts of reading the bytes
//! of one encoding in another (an ASCII keyword in the low bytes of UTF-16).
//! A match covers the characters its bytes fall in, counted in code points,
//! and lists the encodings it was found in.

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use super::keyword_pattern::{normalized_text, SearchPattern};
use super::keyword_search::{MatcherSet, SearchEncoding};

/// The longest sample, in bytes of UTF-8.
pub const MAX_SAMPLE_BYTES: usize = 64 * 1024;
/// The most matches one probe reports.
pub const MAX_MATCHES: usize = 1000;

/// One match: the pattern's place in the list given, the characters it covers
/// (code points, end exclusive) and the encodings it was found in, by label
/// in priority order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProbeMatch {
    pub pattern: usize,
    pub start: usize,
    pub end: usize,
    pub encodings: Vec<String>,
}

/// The matches of a probe in sample order, and whether more were left out
/// after [`MAX_MATCHES`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProbeResult {
    pub matches: Vec<ProbeMatch>,
    pub truncated: bool,
}

/// Match `patterns` on `sample` written in each of `encodings` (all of them
/// when empty). Patterns that cannot be searched are left out, and so is a
/// pattern equal to an earlier one (the search keeps the first); the others
/// keep their places.
pub fn probe(
    patterns: &[SearchPattern],
    match_case: bool,
    encodings: &[SearchEncoding],
    sample: &str,
) -> ProbeResult {
    let Some((matchers, places)) = searchable(patterns, match_case, encodings) else {
        return ProbeResult::default();
    };
    let passes = SearchEncoding::ALL
        .iter()
        .copied()
        .filter(|encoding| encodings.is_empty() || encodings.contains(encoding));
    // Keyed by characters, then pattern place: sample order.
    let mut found: BTreeMap<(usize, usize, usize), Vec<SearchEncoding>> = BTreeMap::new();
    let mut hits = Vec::new();
    for pass in passes {
        let Some(written) = WrittenSample::new(sample, pass) else {
            continue;
        };
        hits.clear();
        matchers.scan_chunk(&written.bytes, 0, &mut hits);
        for hit in &hits {
            let Some(reported) = reported_encoding(hit.encoding, pass) else {
                continue;
            };
            let Some(&place) = places.get(hit.keyword_index) else {
                continue;
            };
            let (start, end) = written.chars_of(hit.start, hit.len);
            let found_in = found.entry((start, end, place)).or_default();
            if !found_in.contains(&reported) {
                found_in.push(reported);
            }
        }
    }
    let truncated = found.len() > MAX_MATCHES;
    let matches = found
        .into_iter()
        .take(MAX_MATCHES)
        .map(|((start, end, pattern), mut found_in)| {
            found_in.sort();
            ProbeMatch {
                pattern,
                start,
                end,
                encodings: found_in
                    .into_iter()
                    .map(|encoding| encoding.label().to_string())
                    .collect(),
            }
        })
        .collect();
    ProbeResult { matches, truncated }
}

/// The matchers of the patterns that can be searched, each once, with each
/// matcher pattern's place in `patterns`; `None` when no pattern can be.
fn searchable(
    patterns: &[SearchPattern],
    match_case: bool,
    encodings: &[SearchEncoding],
) -> Option<(MatcherSet, Vec<usize>)> {
    let mut seen = HashSet::new();
    let mut places: Vec<usize> = patterns
        .iter()
        .enumerate()
        .filter(|(_, pattern)| {
            seen.insert((pattern.kind, normalized_text(pattern.kind, &pattern.text)))
        })
        .map(|(place, _)| place)
        .collect();
    while !places.is_empty() {
        let chosen: Vec<SearchPattern> = places
            .iter()
            .map(|&place| patterns[place].clone())
            .collect();
        match MatcherSet::build_patterns(&chosen, match_case, encodings) {
            Ok(matchers) => return Some((matchers, places)),
            Err(issues) => {
                let refused: HashSet<usize> = issues.iter().map(|(index, _)| *index).collect();
                if refused.is_empty() {
                    return None;
                }
                places = places
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| !refused.contains(index))
                    .map(|(_, place)| place)
                    .collect();
            }
        }
    }
    None
}

/// The encoding a hit found in the bytes of `pass` is reported in: its own,
/// the pass for raw bytes, or `None` for a hit of another encoding.
fn reported_encoding(hit: SearchEncoding, pass: SearchEncoding) -> Option<SearchEncoding> {
    match hit {
        SearchEncoding::Raw => Some(pass),
        SearchEncoding::Ascii
            if matches!(
                pass,
                SearchEncoding::Ascii | SearchEncoding::Utf8 | SearchEncoding::Gbk
            ) =>
        {
            Some(hit)
        }
        SearchEncoding::Ascii
        | SearchEncoding::Utf8
        | SearchEncoding::Utf16Le
        | SearchEncoding::Utf16Be
        | SearchEncoding::Gbk => (hit == pass).then_some(hit),
    }
}

/// The sample written in one encoding, and where each character starts.
struct WrittenSample {
    bytes: Vec<u8>,
    /// The byte offset of each character, then the length.
    starts: Vec<usize>,
}

impl WrittenSample {
    /// `None` when the encoding cannot write a character of `sample`.
    fn new(sample: &str, encoding: SearchEncoding) -> Option<Self> {
        let mut bytes = Vec::with_capacity(sample.len() * 2);
        let mut starts = Vec::with_capacity(sample.len() + 1);
        let mut buffer = [0u8; 4];
        for character in sample.chars() {
            starts.push(bytes.len());
            bytes.extend(encoding.encode_exact(character.encode_utf8(&mut buffer))?);
        }
        starts.push(bytes.len());
        Some(Self { bytes, starts })
    }

    /// The characters bytes `start..start + len` fall in (`len` at least one).
    fn chars_of(&self, start: usize, len: usize) -> (usize, usize) {
        let end = start + len.max(1);
        let first = self
            .starts
            .partition_point(|&offset| offset <= start)
            .saturating_sub(1);
        let last = self.starts.partition_point(|&offset| offset < end);
        (first, last.max(first + 1))
    }
}

#[cfg(test)]
#[path = "keyword_probe_tests.rs"]
mod tests;
