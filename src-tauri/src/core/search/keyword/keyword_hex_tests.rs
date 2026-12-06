use super::*;

fn canonical(text: &str) -> String {
    match parse(text) {
        Ok(pattern) => pattern.canonical(),
        Err(err) => panic!("{text}: {err:?}"),
    }
}

fn error(text: &str) -> HexError {
    match parse(text) {
        Ok(pattern) => panic!("{text} parsed as {pattern:?}"),
        Err(err) => err,
    }
}

#[test]
fn every_way_of_writing_bytes_means_the_same() {
    for text in [
        "50 4B 03 04",
        "504B0304",
        "50-4B-03-04",
        "50:4B:03:04",
        "0x50, 0x4B, 0x03, 0x04",
        "0x504B0304",
        r"\x50\x4B\x03\x04",
        "  50 4b 3 04 ".replace(" 3 ", " 03 ").as_str(),
    ] {
        assert_eq!(canonical(text), "50 4B 03 04", "{text}");
        assert_eq!(
            parse(text).expect("valid").plain_bytes(),
            Some(vec![0x50, 0x4B, 0x03, 0x04])
        );
    }
}

#[test]
fn wildcards_jumps_alternatives_and_strings_round_trip() {
    for (text, expected) in [
        ("50 4b ?? ?? 14 00", "50 4B ?? ?? 14 00"),
        ("4? 4B 03 ?f", "4? 4B 03 ?F"),
        ("FF D8 [2-6] 4A 46 49 46", "FF D8 [2-6] 4A 46 49 46"),
        ("FF D8 [ 4 ] 4A", "FF D8 [4] 4A"),
        ("(3132|414243) 00 01", "( 31 32 | 41 42 43 ) 00 01"),
        ("50 4B 03 04 \"mimetype\"", "50 4B 03 04 \"mimetype\""),
        ("'RIFF' [4] 'WAVE'", "'RIFF' [4] 'WAVE'"),
        ("04 00 00 00 \"admin\" 00", "04 00 00 00 \"admin\" 00"),
        ("\"it's\" 00", "\"it's\" 00"),
    ] {
        assert_eq!(canonical(text), expected, "{text}");
        assert_eq!(canonical(expected), expected, "{expected} is stable");
    }
    assert!(parse("50 4B ?? 03").expect("valid").plain_bytes().is_none());
    assert!(parse("'RIFF' [4] 'WAVE'").expect("valid").has_text());
}

#[test]
fn errors_say_what_and_where() {
    let not_hex = error("50 4B 5G 00");
    assert_eq!(
        (not_hex.kind, not_hex.start, not_hex.end, not_hex.ordinal),
        (HexErrorKind::NotHex, 6, 8, Some(3))
    );
    assert_eq!(not_hex.token.as_deref(), Some("5G"));
    let odd = error("50 4B 0");
    assert_eq!((odd.kind, odd.ordinal), (HexErrorKind::OddDigits, Some(3)));
    assert_eq!(error("50 4B (31 32").kind, HexErrorKind::Unbalanced);
    assert_eq!(error("50 4B 31) 32").kind, HexErrorKind::Unbalanced);
    assert_eq!(error("50 4B | 32").kind, HexErrorKind::Unbalanced);
    assert_eq!(error("50 4B \"open").kind, HexErrorKind::Unbalanced);
    assert_eq!(error("50 4B [3 00").kind, HexErrorKind::Unbalanced);
    assert_eq!(error("50 4B \"\" 00").kind, HexErrorKind::EmptyString);
    for jump in ["50 [] 4B", "50 [6-2] 4B", "50 [0] 4B", "50 [x] 4B"] {
        assert_eq!(error(jump).kind, HexErrorKind::BadJump, "{jump}");
    }
    assert_eq!(error("  ,: ").kind, HexErrorKind::Empty);
}

#[test]
fn rules_every_pattern_follows() {
    assert_eq!(error("50").kind, HexErrorKind::TooFewFixed);
    assert_eq!(error("50 ?? ??").kind, HexErrorKind::EdgeWildcard);
    assert_eq!(error("?? 50 4B").kind, HexErrorKind::EdgeWildcard);
    assert_eq!(error("50 4B [2]").kind, HexErrorKind::EdgeWildcard);
    assert_eq!(error("(?? 50 | 51 52) 4B").kind, HexErrorKind::EdgeWildcard);
    assert_eq!(error("00 00 ?? 00").kind, HexErrorKind::AllZero);
    assert_eq!(error("00 00 (01 | 00) 00").kind, HexErrorKind::AllZero);
    assert_eq!(error("0? 00 00").kind, HexErrorKind::AllZero);
    assert!(parse("00 00 01").is_ok());
    assert!(parse("00 \"a\"").is_ok());
    let long = "41 ".repeat(MAX_PLAIN_BYTES + 1);
    assert_eq!(error(&long).kind, HexErrorKind::TooLong);
    assert!(parse(&"41 ".repeat(MAX_PLAIN_BYTES)).is_ok());
}

#[test]
fn hex_lookalikes_are_recognised() {
    for yes in [
        "50 4B 03 04",
        "504B0304",
        "0x504B",
        r"\x50\x4B",
        "dead beef",
        "0x41",
    ] {
        assert!(looks_like_hex(yes), "{yes}");
    }
    for no in ["2026", "cafe", "password", "50 4G", "123", "abc def"] {
        assert!(!looks_like_hex(no), "{no}");
    }
}

#[test]
fn hirs_follow_the_encoding_and_the_case_switch() {
    use grep_matcher::Matcher;

    let build = |hir: Hir| {
        grep_regex::RegexMatcherBuilder::new()
            .build_hir(hir)
            .expect("an HIR builds")
    };
    let found = |matcher: &grep_regex::RegexMatcher, haystack: &[u8]| {
        matcher
            .find_at(haystack, 0)
            .ok()
            .flatten()
            .map(|found| (found.start(), found.end()))
    };
    let pattern = parse("50 4B \"Ab\"").expect("valid");
    let utf16 = build(pattern.hir(SearchEncoding::Utf16Le, false).expect("UTF-16"));
    assert_eq!(found(&utf16, b"..PKa\x00B\x00.."), Some((2, 8)));
    let exact = build(pattern.hir(SearchEncoding::Utf8, true).expect("UTF-8"));
    assert_eq!(found(&exact, b"PKab"), None);
    assert_eq!(found(&exact, b"PKAb"), Some((0, 4)));
    // A character the encoding cannot express gives no variant.
    let chinese = parse("50 4B \"密码\"").expect("valid");
    assert!(chinese.hir(SearchEncoding::Ascii, true).is_none());
    let gbk = build(chinese.hir(SearchEncoding::Gbk, true).expect("GBK"));
    let mut haystack = b"PK".to_vec();
    haystack.extend(SearchEncoding::Gbk.encode("密码"));
    assert_eq!(found(&gbk, &haystack), Some((0, 6)));
    // Nibbles, jumps (shortest first) and alternatives.
    let masked = build(
        parse("4? (01 | 02 03) [1-3] FF")
            .expect("valid")
            .hir(SearchEncoding::Raw, true)
            .expect("bytes"),
    );
    assert_eq!(found(&masked, b"\x41\x02\x03\x00\xFF\xFF"), Some((0, 5)));
    assert_eq!(found(&masked, b"\x51\x01\x00\xFF"), None);
}
