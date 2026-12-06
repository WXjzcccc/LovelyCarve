use super::*;
use crate::core::search::keyword::keyword_pattern::PatternKind;

fn text(value: &str) -> SearchPattern {
    SearchPattern::new(PatternKind::Text, value)
}

fn regex(value: &str) -> SearchPattern {
    SearchPattern::new(PatternKind::Regex, value)
}

fn hex(value: &str) -> SearchPattern {
    SearchPattern::new(PatternKind::Hex, value)
}

fn found(pattern: usize, start: usize, end: usize, encodings: &[&str]) -> ProbeMatch {
    ProbeMatch {
        pattern,
        start,
        end,
        encodings: encodings.iter().map(ToString::to_string).collect(),
    }
}

fn matches_of(
    patterns: &[SearchPattern],
    encodings: &[SearchEncoding],
    sample: &str,
) -> Vec<ProbeMatch> {
    let result = probe(patterns, false, encodings, sample);
    assert!(!result.truncated);
    result.matches
}

#[test]
fn an_ascii_keyword_is_reported_once_in_ascii() {
    let encodings = [SearchEncoding::Ascii, SearchEncoding::Utf8];
    assert_eq!(
        matches_of(&[text("abc")], &encodings, "xxabcxx"),
        vec![found(0, 2, 5, &["ASCII"])]
    );
}

#[test]
fn a_keyword_lists_every_encoding_it_is_found_in() {
    assert_eq!(
        matches_of(&[text("中文")], &SearchEncoding::ALL, "这是中文样本"),
        vec![found(0, 2, 4, &["UTF-8", "UTF-16LE", "UTF-16BE", "GBK"])]
    );
}

#[test]
fn ascii_bytes_inside_utf16_are_not_ascii_matches() {
    let encodings = [SearchEncoding::Ascii, SearchEncoding::Utf16Le];
    assert_eq!(
        matches_of(&[text("ab")], &encodings, "ab"),
        vec![found(0, 0, 2, &["ASCII", "UTF-16LE"])]
    );
}

#[test]
fn a_regex_match_covers_its_characters() {
    assert_eq!(
        matches_of(
            &[regex(r"1[3-9]\d{9}")],
            &[SearchEncoding::Utf8],
            "电话13812345678号"
        ),
        vec![found(0, 2, 13, &["UTF-8"])]
    );
}

#[test]
fn hex_matches_are_reported_in_the_encoding_of_the_bytes() {
    let encodings = [SearchEncoding::Utf8, SearchEncoding::Utf16Le];
    assert_eq!(
        matches_of(&[hex("E4 B8 AD")], &encodings, "a中b"),
        vec![found(0, 1, 2, &["UTF-8"])]
    );
    assert_eq!(
        matches_of(&[hex("2D 4E")], &encodings, "a中b"),
        vec![found(0, 1, 2, &["UTF-16LE"])]
    );
}

#[test]
fn a_match_inside_a_character_covers_the_whole_character() {
    assert_eq!(
        matches_of(&[hex("B8 AD 62")], &[SearchEncoding::Utf8], "a中b"),
        vec![found(0, 1, 3, &["UTF-8"])]
    );
}

#[test]
fn patterns_that_cannot_be_searched_are_left_out_and_the_others_keep_their_places() {
    let patterns = [regex("("), text("   "), text("bc"), hex("0G")];
    assert_eq!(
        matches_of(&patterns, &[SearchEncoding::Utf8], "abc"),
        vec![found(2, 1, 3, &["UTF-8"])]
    );
    assert_eq!(
        probe(&[regex("(")], false, &[], "abc"),
        ProbeResult::default()
    );
}

#[test]
fn a_pattern_equal_to_an_earlier_one_is_left_to_the_first() {
    let patterns = [hex("504b0304"), text("pk"), hex("50 4B 03 04"), text("pk ")];
    assert_eq!(
        matches_of(&patterns, &[SearchEncoding::Utf8], "PK\u{3}\u{4}"),
        vec![found(1, 0, 2, &["UTF-8"]), found(0, 0, 4, &["UTF-8"])]
    );
}

#[test]
fn encodings_that_cannot_write_the_sample_are_skipped() {
    let encodings = [SearchEncoding::Gbk, SearchEncoding::Utf16Le];
    assert_eq!(
        matches_of(&[text("xy")], &encodings, "xy😀"),
        vec![found(0, 0, 2, &["UTF-16LE"])]
    );
}

#[test]
fn matches_follow_the_case_switch() {
    let patterns = [text("ABC")];
    let encodings = [SearchEncoding::Utf8];
    assert_eq!(
        probe(&patterns, false, &encodings, "xabc").matches,
        vec![found(0, 1, 4, &["UTF-8"])]
    );
    assert_eq!(
        probe(&patterns, true, &encodings, "xabc"),
        ProbeResult::default()
    );
}

#[test]
fn matches_are_in_sample_order_and_cut_after_the_limit() {
    let sample = "ab".repeat(MAX_MATCHES + 200);
    let result = probe(
        &[text("ba"), text("ab")],
        false,
        &[SearchEncoding::Ascii],
        &sample,
    );
    assert!(result.truncated);
    assert_eq!(result.matches.len(), MAX_MATCHES);
    assert_eq!(
        result.matches[..3].to_vec(),
        vec![
            found(1, 0, 2, &["ASCII"]),
            found(0, 1, 3, &["ASCII"]),
            found(1, 2, 4, &["ASCII"]),
        ]
    );
}
