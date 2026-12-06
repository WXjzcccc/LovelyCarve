//! The patterns of a search, as the user wrote them: text, regex or hex.
//!
//! - **Normalizing.** [`normalize_patterns`] merges the typed list with the
//!   older `keys` / `regexes` lists, trims each pattern, drops blank ones,
//!   writes a hex pattern the one way ([`super::keyword_hex`]) and keeps the
//!   first of patterns with the same kind and normalized text. The order is
//!   the user's, and a hit names its pattern by its place in that order.
//! - **Lowering.** [`lower`] turns one normalized pattern into what the
//!   matchers compile: a keyword, a regex, the bytes of a plain hex pattern
//!   (keyword automaton, no encoding), or one HIR per encoding for a hex
//!   pattern with wildcards or strings (regex channel). Problems found here
//!   and when the regex channel compiles are [`PatternIssue`]s, which name a
//!   code the frontend words, and where the problem is.
//! - **Checking.** [`check_patterns`] reports every pattern on its own: its
//!   normalized text, the encodings it is searched in, what is wrong with it
//!   and a suggestion (a text that reads like hex bytes).

use std::collections::HashSet;

use regex_syntax::hir::Hir;
use serde::{Deserialize, Serialize};

use super::keyword_hex::{self, HexError, HexErrorKind};
use super::keyword_regex::RegexErrorKind;
use super::keyword_search::{MatcherSet, SearchEncoding};

/// What a pattern is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PatternKind {
    Text,
    Regex,
    Hex,
}

impl PatternKind {
    /// The kind a stored hit records.
    pub fn hit_kind(self) -> &'static str {
        match self {
            Self::Text => "keyword",
            Self::Regex => "regex",
            Self::Hex => "hex",
        }
    }
}

/// One pattern of a search. `label` names the preset it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPattern {
    pub kind: PatternKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl SearchPattern {
    pub fn new(kind: PatternKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            label: None,
        }
    }

    /// How the pattern is shown: its preset name, else its text.
    pub fn display(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.text)
    }
}

/// What is wrong with a pattern. `code` names the problem for the frontend
/// to word; `message` says it in English for logs and the command line.
/// Offsets count characters of the pattern as it was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatternIssue {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    /// The 1-based byte of a hex pattern the problem is in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordinal: Option<usize>,
    /// The characters in error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl PatternIssue {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            start: None,
            end: None,
            ordinal: None,
            token: None,
        }
    }

    fn at(mut self, start: usize, end: usize) -> Self {
        self.start = Some(start);
        self.end = Some(end);
        self
    }
}

/// The check of one pattern (see [`check_patterns`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatternCheck {
    pub kind: PatternKind,
    /// The pattern as it was given.
    pub text: String,
    /// The pattern as the search runs it.
    pub normalized: String,
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<PatternIssue>,
    /// The encodings the pattern is searched in, by label; empty for a
    /// pattern of raw bytes.
    pub encodings: Vec<String>,
    /// Another kind the pattern is probably meant as.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<PatternKind>,
}

/// A normalized pattern in the form the matchers compile.
pub enum Lowered {
    Text(String),
    Regex(String),
    /// A hex pattern of bytes alone.
    Bytes(Vec<u8>),
    /// A hex pattern with wildcards, jumps, alternatives or strings: one HIR
    /// per encoding its strings take (one, [`SearchEncoding::Raw`], without
    /// strings), each reporting hits in that encoding.
    Masked(Vec<(Hir, SearchEncoding)>),
}

/// Merge the typed patterns with the `keys` and `regexes` lists (in that
/// order), trim each, drop blank ones, write hex patterns the one way and keep
/// the first of patterns with the same kind and text.
pub fn normalize_patterns(
    patterns: &[SearchPattern],
    keys: &[String],
    regexes: &[String],
) -> Vec<SearchPattern> {
    let typed = patterns.iter().cloned();
    let keys = keys
        .iter()
        .map(|text| SearchPattern::new(PatternKind::Text, text.as_str()));
    let regexes = regexes
        .iter()
        .map(|text| SearchPattern::new(PatternKind::Regex, text.as_str()));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for pattern in typed.chain(keys).chain(regexes) {
        let text = normalized_text(pattern.kind, &pattern.text);
        if text.is_empty() {
            continue;
        }
        if seen.insert((pattern.kind, text.clone())) {
            out.push(SearchPattern {
                kind: pattern.kind,
                text,
                label: pattern.label.filter(|label| !label.trim().is_empty()),
            });
        }
    }
    out
}

/// The text a pattern runs as: trimmed, and a valid hex pattern written the
/// one way.
pub(super) fn normalized_text(kind: PatternKind, text: &str) -> String {
    let trimmed = text.trim();
    match kind {
        PatternKind::Hex => keyword_hex::parse(trimmed)
            .map_or_else(|_| trimmed.to_string(), |pattern| pattern.canonical()),
        PatternKind::Text | PatternKind::Regex => trimmed.to_string(),
    }
}

/// Lower one pattern for `encodings` (normalized, in priority order). Its
/// text is trimmed here; offsets in an issue count characters of the
/// trimmed text.
pub fn lower(
    pattern: &SearchPattern,
    case_sensitive: bool,
    encodings: &[SearchEncoding],
) -> Result<Lowered, PatternIssue> {
    let text = pattern.text.trim();
    if text.is_empty() {
        return Err(PatternIssue::new("empty", "the pattern is empty"));
    }
    match pattern.kind {
        PatternKind::Text => {
            if !encodings
                .iter()
                .any(|encoding| encoding.encode_exact(text).is_some())
            {
                return Err(no_encoding(text));
            }
            Ok(Lowered::Text(text.to_string()))
        }
        PatternKind::Regex => Ok(Lowered::Regex(text.to_string())),
        PatternKind::Hex => {
            let hex = keyword_hex::parse(text).map_err(hex_issue)?;
            if let Some(bytes) = hex.plain_bytes() {
                return Ok(Lowered::Bytes(bytes));
            }
            let variant_encodings: Vec<SearchEncoding> = if hex.has_text() {
                encodings.to_vec()
            } else {
                vec![SearchEncoding::Raw]
            };
            let mut variants: Vec<(Hir, SearchEncoding)> = Vec::new();
            for encoding in variant_encodings {
                let Some(hir) = hex.hir(encoding, case_sensitive) else {
                    continue;
                };
                if hir
                    .properties()
                    .maximum_len()
                    .is_none_or(|len| len > keyword_hex::MAX_MATCH_BYTES)
                {
                    return Err(hex_issue(hex.too_long()));
                }
                // ASCII, UTF-8 and GBK spell an ASCII string alike: the first
                // encoding keeps it.
                if !variants.iter().any(|(existing, _)| *existing == hir) {
                    variants.push((hir, encoding));
                }
            }
            if variants.is_empty() {
                return Err(no_encoding(text));
            }
            Ok(Lowered::Masked(variants))
        }
    }
}

fn no_encoding(text: &str) -> PatternIssue {
    PatternIssue::new(
        "noEncoding",
        format!("no selected encoding can express {text}"),
    )
}

/// The issue of a hex parse error.
fn hex_issue(error: HexError) -> PatternIssue {
    let (code, message) = match error.kind {
        HexErrorKind::Empty => ("empty", "the pattern is empty"),
        HexErrorKind::NotHex => ("hexNotHex", "not a hex byte"),
        HexErrorKind::OddDigits => ("hexOddDigits", "an odd number of hex digits"),
        HexErrorKind::Unbalanced => (
            "hexUnbalanced",
            "a quote, bracket or parenthesis without its partner",
        ),
        HexErrorKind::EmptyString => ("hexEmptyString", "an empty string"),
        HexErrorKind::BadJump => ("hexBadJump", "a jump is written [n] or [min-max]"),
        HexErrorKind::TooFewFixed => ("hexTooFewFixed", "fewer than two fixed bytes"),
        HexErrorKind::EdgeWildcard => (
            "hexEdgeWildcard",
            "the pattern begins or ends with ?? or a jump",
        ),
        HexErrorKind::AllZero => ("hexAllZero", "the pattern can match zero bytes alone"),
        HexErrorKind::TooLong => ("hexTooLong", "the pattern is too long"),
    };
    let mut issue = PatternIssue::new(code, message).at(error.start, error.end);
    issue.ordinal = error.ordinal;
    issue.token = error.token;
    issue
}

/// The issue of a regex the regex channel refused; `text` is the trimmed
/// pattern its byte offsets count in.
pub fn regex_issue(text: &str, kind: &RegexErrorKind) -> PatternIssue {
    match kind {
        RegexErrorKind::Syntax {
            code,
            message,
            span,
        } => {
            let issue = PatternIssue::new(code, message.clone());
            match span {
                Some((start, end)) => issue.at(char_offset(text, *start), char_offset(text, *end)),
                None => issue,
            }
        }
        RegexErrorKind::TooLarge { limit } => PatternIssue::new(
            "regexTooLarge",
            format!("the compiled regex exceeds {limit} bytes"),
        ),
        RegexErrorKind::EmptyOnly => {
            PatternIssue::new("emptyOnly", "the pattern only matches the empty string")
        }
        RegexErrorKind::NoEncoding => no_encoding(text),
    }
}

/// Characters before byte offset `offset` of `text`.
fn char_offset(text: &str, offset: usize) -> usize {
    text.char_indices()
        .take_while(|(index, _)| *index < offset)
        .count()
}

/// The issues of refused patterns as one message for a command's error: each
/// pattern and what is wrong with it.
pub fn issue_summary(patterns: &[SearchPattern], issues: &[(usize, PatternIssue)]) -> String {
    let parts: Vec<String> = issues
        .iter()
        .map(|(index, issue)| {
            let text = patterns
                .get(*index)
                .map_or("", |pattern| pattern.text.as_str());
            format!("{text}（{}）", issue_reason(issue))
        })
        .collect();
    format!("模式无效：{}", parts.join("；"))
}

/// What is wrong with a pattern, in words.
fn issue_reason(issue: &PatternIssue) -> String {
    let column = issue.start.map_or(0, |start| start + 1);
    let ordinal = issue.ordinal.unwrap_or(0);
    let token = issue.token.as_deref().unwrap_or("");
    match issue.code {
        "empty" => "为空".to_string(),
        "noEncoding" => "所选编码都无法表达".to_string(),
        "emptyOnly" => "只能匹配空串".to_string(),
        "regexTooLarge" => "编译后超出大小上限".to_string(),
        "regexGroupUnclosed" => format!("正则第 {column} 列：分组未闭合"),
        "regexGroupUnopened" => format!("正则第 {column} 列：多余的右括号"),
        "regexClassUnclosed" => format!("正则第 {column} 列：字符类未闭合"),
        "regexClassRangeInvalid" => format!("正则第 {column} 列：字符范围无效"),
        "regexRepetitionMissing" => format!("正则第 {column} 列：量词前缺少内容"),
        "regexRepetitionCountInvalid" => format!("正则第 {column} 列：重复次数无效"),
        "regexEscapeUnrecognized" => format!("正则第 {column} 列：无法识别的转义"),
        "regexEscapeIncomplete" => format!("正则第 {column} 列：转义不完整"),
        "regexLookAround" => format!("正则第 {column} 列：不支持环视"),
        "regexBackreference" => format!("正则第 {column} 列：不支持反向引用"),
        "regexFlagUnrecognized" => format!("正则第 {column} 列：无法识别的标志"),
        "regexUnicodeClass" => format!("正则第 {column} 列：未知的 Unicode 类"),
        "hexNotHex" => format!("第 {ordinal} 个字节不是十六进制：{token}"),
        "hexOddDigits" => format!("第 {ordinal} 个字节只有一位：{token}"),
        "hexUnbalanced" => "引号或括号不配对".to_string(),
        "hexEmptyString" => "引号里没有内容".to_string(),
        "hexBadJump" => "跳转写作 [n] 或 [最少-最多]".to_string(),
        "hexTooFewFixed" => "至少需要 2 个确定的字节".to_string(),
        "hexEdgeWildcard" => "首尾不能是通配或跳转".to_string(),
        "hexAllZero" => "只由 00 和通配组成".to_string(),
        "hexTooLong" => "模式太长".to_string(),
        _ if issue.start.is_some() => format!("第 {column} 列：{}", issue.message),
        _ => issue.message.clone(),
    }
}

/// Check every pattern on its own, in the order given, as a search with
/// `case_sensitive` over `encodings` would run it.
pub fn check_patterns(
    patterns: &[SearchPattern],
    case_sensitive: bool,
    encodings: &[SearchEncoding],
) -> Vec<PatternCheck> {
    patterns
        .iter()
        .map(|pattern| check_pattern(pattern, case_sensitive, encodings))
        .collect()
}

fn check_pattern(
    pattern: &SearchPattern,
    case_sensitive: bool,
    encodings: &[SearchEncoding],
) -> PatternCheck {
    let lead = pattern
        .text
        .chars()
        .take_while(|ch| ch.is_whitespace())
        .count();
    let trimmed = pattern.text.trim();
    let normalized = normalized_text(pattern.kind, &pattern.text);
    let single = SearchPattern {
        kind: pattern.kind,
        text: normalized.clone(),
        label: None,
    };
    // A hex pattern's offsets count in the text as given, so it is checked
    // as given.
    let checked = SearchPattern {
        text: if pattern.kind == PatternKind::Hex {
            trimmed.to_string()
        } else {
            normalized.clone()
        },
        ..single.clone()
    };
    let (issue, searched) = match MatcherSet::build_patterns(&[checked], case_sensitive, encodings)
    {
        Ok(matchers) => (None, matchers.encodings_of(0)),
        Err(mut issues) => (issues.pop().map(|(_, issue)| issue), Vec::new()),
    };
    let issue = issue.map(|mut issue| {
        issue.start = issue.start.map(|start| start + lead);
        issue.end = issue.end.map(|end| end + lead);
        issue
    });
    let suggestion = match pattern.kind {
        PatternKind::Text => keyword_hex::looks_like_hex(trimmed).then_some(PatternKind::Hex),
        PatternKind::Regex => {
            (issue.is_some() && keyword_hex::looks_like_hex(trimmed)).then_some(PatternKind::Hex)
        }
        PatternKind::Hex => None,
    };
    PatternCheck {
        kind: pattern.kind,
        text: pattern.text.clone(),
        normalized,
        valid: issue.is_none(),
        issue,
        encodings: searched
            .into_iter()
            .filter(|encoding| *encoding != SearchEncoding::Raw)
            .map(|encoding| encoding.label().to_string())
            .collect(),
        suggestion,
    }
}

#[cfg(test)]
#[path = "keyword_pattern_tests.rs"]
mod tests;
