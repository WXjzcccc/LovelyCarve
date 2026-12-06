use super::*;

fn text(value: &str) -> SearchPattern {
    SearchPattern::new(PatternKind::Text, value)
}

fn regex(value: &str) -> SearchPattern {
    SearchPattern::new(PatternKind::Regex, value)
}

fn hex(value: &str) -> SearchPattern {
    SearchPattern::new(PatternKind::Hex, value)
}

fn check(pattern: SearchPattern, encodings: &[SearchEncoding]) -> PatternCheck {
    check_patterns(&[pattern], false, encodings).remove(0)
}

#[test]
fn normalizing_merges_trims_and_keeps_the_first_of_equals() {
    let mut preset = regex(r"1[3-9]\d{9}");
    preset.label = Some("手机号".to_string());
    let typed = vec![
        hex("504b0304"),
        preset,
        text("  password "),
        hex("50 4B 03 04"),
        text("   "),
    ];
    let normalized = normalize_patterns(
        &typed,
        &["password".to_string(), "secret".to_string()],
        &[r"1[3-9]\d{9}".to_string(), r"\d+".to_string()],
    );
    let mut expected_preset = regex(r"1[3-9]\d{9}");
    expected_preset.label = Some("手机号".to_string());
    assert_eq!(
        normalized,
        vec![
            hex("50 4B 03 04"),
            expected_preset,
            text("password"),
            text("secret"),
            regex(r"\d+"),
        ]
    );
}

#[test]
fn text_patterns_report_their_encodings_and_hex_lookalikes() {
    let checked = check(text("密码"), &SearchEncoding::ALL);
    assert!(checked.valid);
    assert_eq!(checked.encodings, ["UTF-8", "UTF-16LE", "UTF-16BE", "GBK"]);
    assert_eq!(checked.suggestion, None);
    let checked = check(text("密码"), &[SearchEncoding::Ascii]);
    assert!(!checked.valid);
    assert_eq!(checked.issue.map(|issue| issue.code), Some("noEncoding"));
    // An emoji has no GBK bytes.
    let checked = check(text("😀"), &[SearchEncoding::Gbk, SearchEncoding::Utf8]);
    assert_eq!(checked.encodings, ["UTF-8"]);
    let checked = check(text("50 4B 03 04"), &SearchEncoding::ALL);
    assert!(checked.valid);
    assert_eq!(checked.suggestion, Some(PatternKind::Hex));
}

#[test]
fn regex_errors_point_into_the_text_as_typed() {
    let checked = check(regex("  ab(cd"), &SearchEncoding::ALL);
    assert!(!checked.valid);
    let issue = checked.issue.expect("issue");
    assert_eq!(issue.code, "regexGroupUnclosed");
    assert_eq!((issue.start, issue.end), (Some(4), Some(5)));
    // Character offsets, not bytes.
    let issue = check(regex("密码[a"), &SearchEncoding::ALL)
        .issue
        .expect("issue");
    assert_eq!(issue.code, "regexClassUnclosed");
    assert_eq!(issue.start, Some(2));
    assert_eq!(
        check(regex(r"(?<=a)b"), &SearchEncoding::ALL)
            .issue
            .map(|issue| issue.code),
        Some("regexLookAround")
    );
    assert_eq!(
        check(regex("^"), &SearchEncoding::ALL)
            .issue
            .map(|issue| issue.code),
        Some("emptyOnly")
    );
    let checked = check(
        regex(r"pass\d+"),
        &[SearchEncoding::Ascii, SearchEncoding::Utf16Le],
    );
    assert!(checked.valid);
    assert_eq!(checked.encodings, ["ASCII", "UTF-16LE"]);
    // A byte regex runs on raw bytes only.
    let checked = check(regex(r"(?-u)\xFF\xD8"), &[SearchEncoding::Gbk]);
    assert!(checked.valid);
    assert!(checked.encodings.is_empty());
}

#[test]
fn hex_patterns_normalize_and_report_bytes_and_variants() {
    let checked = check(hex(" 0x504B0304 "), &SearchEncoding::ALL);
    assert!(checked.valid);
    assert_eq!(checked.normalized, "50 4B 03 04");
    assert!(checked.encodings.is_empty());
    let checked = check(hex("50 4B 03 04 \"mimetype\""), &SearchEncoding::ALL);
    assert!(checked.valid);
    // ASCII, UTF-8 and GBK give the same bytes: one variant for them.
    assert_eq!(checked.encodings, ["ASCII", "UTF-16LE", "UTF-16BE"]);
    let checked = check(hex("50 4B \"密码\""), &[SearchEncoding::Ascii]);
    assert_eq!(checked.issue.map(|issue| issue.code), Some("noEncoding"));
    let issue = check(hex(" 50 4B 5G"), &SearchEncoding::ALL)
        .issue
        .expect("issue");
    assert_eq!(issue.code, "hexNotHex");
    assert_eq!(
        (issue.start, issue.end, issue.ordinal),
        (Some(7), Some(9), Some(3))
    );
    assert_eq!(issue.token.as_deref(), Some("5G"));
    let issue = check(hex("50 [1-4000] 4B [1-4000] 03"), &SearchEncoding::ALL)
        .issue
        .expect("issue");
    assert_eq!(issue.code, "hexTooLong");
}

#[test]
fn lowering_routes_each_kind_to_its_matcher() {
    let encodings = SearchEncoding::ALL;
    assert!(matches!(
        lower(&hex("50 4B 03 04"), false, &encodings),
        Ok(Lowered::Bytes(bytes)) if bytes == [0x50, 0x4B, 0x03, 0x04]
    ));
    let Ok(Lowered::Masked(variants)) = lower(&hex("50 4B ?? 04"), false, &encodings) else {
        panic!("a wildcard pattern is masked");
    };
    assert_eq!(variants.len(), 1);
    assert_eq!(variants[0].1, SearchEncoding::Raw);
    assert!(matches!(
        lower(&regex(r"\d+"), false, &encodings),
        Ok(Lowered::Regex(_))
    ));
}
