//! Tests of the LovelyCarve patches (see LOVELYCARVE.md).

use grep_matcher::{Match, Matcher};
use regex_syntax::hir::{Hir, Look};

use crate::{
    ErrorLocation, RegexMatcherBuilder, SyntaxError, inner_literals,
};

fn location(patterns: &[&str]) -> Option<ErrorLocation> {
    RegexMatcherBuilder::new()
        .build_many(patterns)
        .expect_err("patterns must not build")
        .location()
}

#[test]
fn a_single_pattern_is_parsed_as_written() {
    // Wrapped in a group, `a)|(b` would close the wrapper and build.
    let err = RegexMatcherBuilder::new()
        .build("a)|(b")
        .expect_err("an unbalanced pattern must not build");
    assert!(matches!(err.syntax(), Some(SyntaxError::Parse(_))));
    assert_eq!(
        err.location(),
        Some(ErrorLocation { pattern: 0, start: 1, end: 2 })
    );
}

#[test]
fn errors_point_into_the_pattern_they_come_from() {
    // An unclosed group: the parser points at its opening parenthesis.
    assert_eq!(
        location(&["ab(cd"]),
        Some(ErrorLocation { pattern: 0, start: 2, end: 3 })
    );
    // The second of three patterns, joined into one alternation.
    assert_eq!(
        location(&["ok", "x{2,1}", "fine"]),
        Some(ErrorLocation { pattern: 1, start: 1, end: 6 })
    );
    // A translation error (an unknown Unicode class) is located too.
    let err = RegexMatcherBuilder::new()
        .build(r"a\p{Nope}")
        .expect_err("an unknown class must not build");
    assert!(matches!(err.syntax(), Some(SyntaxError::Translate(_))));
    assert_eq!(
        err.location(),
        Some(ErrorLocation { pattern: 0, start: 1, end: 9 })
    );
}

#[test]
fn size_limit_errors_say_so() {
    let err = RegexMatcherBuilder::new()
        .size_limit(100)
        .build(r"\w{50}")
        .expect_err("the regex is far over 100 bytes");
    assert_eq!(err.size_limit(), Some(100));
    assert_eq!(err.location(), None);
}

#[test]
fn an_hir_builds_like_a_pattern() {
    // `50 4B ?? 04`: a byte pattern with one wildcard byte.
    let hir = Hir::concat(vec![
        Hir::literal(&b"\x50\x4B"[..]),
        Hir::class(regex_syntax::hir::Class::Bytes(
            regex_syntax::hir::ClassBytes::new([
                regex_syntax::hir::ClassBytesRange::new(0, 0xFF),
            ]),
        )),
        Hir::literal(&b"\x04"[..]),
    ]);
    let matcher = RegexMatcherBuilder::new()
        .build_hir(hir)
        .expect("an HIR builds");
    let haystack = b"xx\x50\x4B\xFF\x04yy";
    assert_eq!(
        matcher.find_at(haystack, 0).ok().flatten(),
        Some(Match::new(2, 6))
    );
    assert_eq!(matcher.hir().properties().maximum_len(), Some(4));
    assert!(!matcher.hir().properties().is_utf8());
}

#[test]
fn the_hir_tells_length_and_assertions() {
    let matcher = RegexMatcherBuilder::new()
        .multi_line(true)
        .build(r"^\d{3}-[a-z]+")
        .expect("valid");
    let properties = matcher.hir().properties();
    assert_eq!(properties.minimum_len(), Some(5));
    assert_eq!(properties.maximum_len(), None);
    assert!(properties.look_set().contains(Look::StartLF));
    assert!(properties.is_utf8());
}

#[test]
fn inner_literals_are_contained_in_every_match() {
    let literals = |pattern: &str| {
        let matcher = RegexMatcherBuilder::new().build(pattern).expect("valid");
        inner_literals(matcher.hir())
    };
    assert_eq!(literals(r"[a-z]+@[a-z]+\.com"), Some(vec![b".com".to_vec()]));
    assert_eq!(
        literals(r"\w+(foo|bar)\w+"),
        Some(vec![b"foo".to_vec(), b"bar".to_vec()])
    );
    // Nothing every match must contain.
    assert_eq!(literals(r"\d{11}"), None);
    assert_eq!(literals(r"a|b*"), None);
    // Without a line terminator, line search keeps no literals of its own,
    // but these still come out.
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(true)
        .build("pass")
        .expect("valid");
    let found = inner_literals(matcher.hir()).expect("case variants");
    assert!(found.contains(&b"pass".to_vec()));
    assert!(found.contains(&b"PaSs".to_vec()));
}
