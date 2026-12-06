use super::*;

/// A hit with its absolute source offset.
type AbsoluteHit = (u64, usize, usize, SearchEncoding);

fn specs(patterns: &[&str]) -> Vec<RegexSpec> {
    patterns
        .iter()
        .enumerate()
        .map(|(index, pattern)| RegexSpec {
            pattern_index: index,
            source: RegexSource::Text((*pattern).to_string()),
        })
        .collect()
}

fn build(patterns: &[&str], case_sensitive: bool, encodings: &[SearchEncoding]) -> RegexMatcherSet {
    match RegexMatcherSet::build(&specs(patterns), case_sensitive, encodings) {
        Ok(set) => set,
        Err(failures) => panic!("{patterns:?}: {failures:?}"),
    }
}

/// Every hit of `buffer` scanned as one last window.
fn scan_all(set: &RegexMatcherSet, buffer: &[u8]) -> Vec<ByteHit> {
    let mut hits = Vec::new();
    let window = RegexWindow {
        bytes: buffer,
        start: 0,
        last: true,
    };
    set.scan(
        window,
        &mut set.cursor(0),
        &mut hits,
        &mut RegexScratch::default(),
    );
    hits
}

fn absolute(hits: Vec<ByteHit>, start: u64) -> Vec<AbsoluteHit> {
    hits.into_iter()
        .map(|hit| {
            (
                start + hit.start as u64,
                hit.len,
                hit.keyword_index,
                hit.encoding,
            )
        })
        .collect()
}

/// Scan `data` the way the scan window does: `chunk` new bytes at a time
/// behind a carry of `carry` bytes, the window the source ends in marked as
/// the last one, and a pass over the carry alone when the source ends right
/// at a window boundary.
fn scan_windows(
    set: &RegexMatcherSet,
    data: &[u8],
    chunk: usize,
    carry: usize,
) -> Vec<AbsoluteHit> {
    let mut found = Vec::new();
    let mut cursor = set.cursor(0);
    let mut scratch = RegexScratch::default();
    let mut carry_len = 0usize;
    let mut position = 0usize;
    loop {
        let read = chunk.min(data.len() - position);
        if read == 0 && position == 0 {
            break;
        }
        let start = position - carry_len;
        let bytes = &data[start..position + read];
        // A short read is the end of the source; an empty one after a full
        // window leaves the carry alone to settle.
        let last = read < chunk;
        let mut hits = Vec::new();
        set.scan(
            RegexWindow {
                bytes,
                start: start as u64,
                last,
            },
            &mut cursor,
            &mut hits,
            &mut scratch,
        );
        found.extend(absolute(hits, start as u64));
        position += read;
        if last {
            break;
        }
        carry_len = carry.min(bytes.len());
    }
    found.sort();
    found
}
fn whole(set: &RegexMatcherSet, data: &[u8]) -> Vec<AbsoluteHit> {
    let mut hits = absolute(scan_all(set, data), 0);
    hits.sort();
    hits
}

fn xorshift(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

/// Text, GBK, UTF-16 and binary runs with the patterns' matches planted in
/// them, line breaks of both kinds, and a run of zero bytes.
fn mixed_data(len: usize, seed: u32) -> Vec<u8> {
    let mut state = seed;
    let mut data = Vec::with_capacity(len + 256);
    let plants: [&[u8]; 8] = [
        b"pass12345",
        b"name@host.com",
        b"\nkey=value line\r\n",
        b" word ",
        b"a----z",
        b"\xFF\xD8\x00\x10",
        b"2026",
        b"\r\n\r\n",
    ];
    while data.len() < len {
        match xorshift(&mut state) % 9 {
            0..=2 => {
                for _ in 0..(xorshift(&mut state) % 40) {
                    let byte = b' ' + (xorshift(&mut state) % 95) as u8;
                    data.push(byte);
                }
            }
            3 => data.extend_from_slice(plants[(xorshift(&mut state) % 8) as usize]),
            4 => data.extend(SearchEncoding::Gbk.encode("密码是 pass987 密马")),
            5 => data.extend(SearchEncoding::Utf16Le.encode("密码 pass42 word")),
            6 => data.extend(SearchEncoding::Utf16Be.encode("key=x\nname@a.com")),
            7 => {
                for _ in 0..(xorshift(&mut state) % 24) {
                    data.push(xorshift(&mut state) as u8);
                }
            }
            _ => data.extend(std::iter::repeat_n(
                0u8,
                (xorshift(&mut state) % 300) as usize,
            )),
        }
    }
    data
}

const MIXED_PATTERNS: [&str; 10] = [
    r"pass\d{3,6}",
    r"[a-z]+@[a-z]+\.com",
    r"^key=.*$",
    r"\bword\b",
    "密[码马]",
    r"(?-u)\xFF\xD8[\x00-\xFF]{2}",
    r"a.{0,20}z",
    r"\d+",
    r"(?s)k.y",
    r"\r\n\s*\r\n",
];

#[test]
fn windows_find_what_one_search_over_the_source_finds() {
    for (seed, len) in [(0x9E37_79B9_u32, 40_000), (0x2545_F491, 70_000), (7, 9_000)] {
        let data = mixed_data(len, seed);
        for case_sensitive in [false, true] {
            let set = build(&MIXED_PATTERNS, case_sensitive, &SearchEncoding::ALL);
            let reference = whole(&set, &data);
            assert!(
                reference.len() > 100,
                "seed {seed}: {} hits",
                reference.len()
            );
            let carry = set.carry_len() + 64;
            for chunk in [97, 1000, 4096, 65_536, len / 3, len] {
                assert_eq!(
                    scan_windows(&set, &data, chunk, carry),
                    reference,
                    "seed {seed} chunk {chunk} case {case_sensitive}"
                );
            }
        }
    }
}

#[test]
fn a_source_ending_at_a_window_boundary_settles_its_last_window() {
    let set = build(&[r"tail\d+"], true, &[SearchEncoding::Ascii]);
    let mut data = vec![b'.'; 4096 - 7];
    data.extend_from_slice(b"tail123");
    assert_eq!(data.len(), 4096);
    let carry = set.carry_len() + 64;
    let expected = vec![(4089u64, 7usize, 0usize, SearchEncoding::Ascii)];
    assert_eq!(whole(&set, &data), expected);
    // The source is two windows long: the second read returns nothing.
    assert_eq!(scan_windows(&set, &data, 2048, carry), expected);
    assert_eq!(scan_windows(&set, &data, 4096, carry), expected);
}

#[test]
fn prefilters_change_nothing_but_speed() {
    for seed in [3u32, 0xDEAD_BEEF] {
        let data = mixed_data(30_000, seed);
        for case_sensitive in [false, true] {
            let filtered = build(&MIXED_PATTERNS, case_sensitive, &SearchEncoding::ALL);
            assert!(
                filtered
                    .regexes
                    .iter()
                    .any(|regex| regex.text_paths.iter().any(|path| path.prefilter.is_some())),
                "some regex must have a prefilter"
            );
            let unfiltered =
                build(&MIXED_PATTERNS, case_sensitive, &SearchEncoding::ALL).without_prefilters();
            assert_eq!(whole(&filtered, &data), whole(&unfiltered, &data));
            let carry = filtered.carry_len() + 64;
            assert_eq!(
                scan_windows(&filtered, &data, 1500, carry),
                scan_windows(&unfiltered, &data, 1500, carry),
                "seed {seed} case {case_sensitive}"
            );
        }
    }
}

#[test]
fn ascii_regex_hits_raw_bytes() {
    let set = build(&[r"pass\d+"], true, &SearchEncoding::ALL);
    let hits = scan_all(&set, b"login pass123 ok");
    // ASCII, UTF-8 and GBK agree on an all-ASCII buffer; the ASCII hit stays.
    assert_eq!(
        hits,
        vec![ByteHit {
            start: 6,
            len: 7,
            keyword_index: 0,
            encoding: SearchEncoding::Ascii,
        }]
    );
}

#[test]
fn a_pure_ascii_pattern_takes_one_byte_path() {
    let set = build(
        &[r"pass\d+"],
        true,
        &[SearchEncoding::Ascii, SearchEncoding::Utf8],
    );
    assert_eq!(set.regexes[0].byte_path, Some(SearchEncoding::Ascii));
    let set = build(&[r"pass\d+"], true, &[SearchEncoding::Utf8]);
    assert_eq!(set.regexes[0].byte_path, Some(SearchEncoding::Utf8));
    assert_eq!(
        scan_all(&set, b"xx pass42")[0].encoding,
        SearchEncoding::Utf8
    );
    let set = build(
        &["密码"],
        true,
        &[SearchEncoding::Ascii, SearchEncoding::Utf8],
    );
    assert_eq!(set.regexes[0].byte_path, Some(SearchEncoding::Utf8));
}

#[test]
fn lines_decide_anchors_and_dot() {
    let set = build(&[r"^key=.*$"], true, &[SearchEncoding::Ascii]);
    let text = b"key=one\r\nkey=two\nxkey=no\nkey=three";
    let spans: Vec<(usize, usize)> = scan_all(&set, text)
        .into_iter()
        .map(|hit| (hit.start, hit.len))
        .collect();
    // `.` stops at the line break, `$` matches before `\r\n` and `\n`, `^`
    // after them.
    assert_eq!(spans, vec![(0, 7), (9, 7), (25, 9)]);
    // `(?s)` lets the dot cross lines; `\s` crosses them anyway.
    let set = build(
        &[r"(?s)one.{2}key", r"one\s+key"],
        true,
        &[SearchEncoding::Ascii],
    );
    let found: Vec<usize> = scan_all(&set, text)
        .into_iter()
        .map(|hit| hit.keyword_index)
        .collect();
    assert_eq!(found, vec![0, 1]);
}

#[test]
fn byte_patterns_ignore_the_encodings() {
    // Only GBK selected: a regex that matches raw bytes still runs, on the
    // bytes, and its hit has no encoding.
    let set = build(&[r"(?-u)\xFF\xD8\xFF"], true, &[SearchEncoding::Gbk]);
    let hits = scan_all(&set, b"ab\xFF\xD8\xFFcd");
    assert_eq!(
        hits,
        vec![ByteHit {
            start: 2,
            len: 3,
            keyword_index: 0,
            encoding: SearchEncoding::Raw,
        }]
    );
}

#[test]
fn gbk_regex_maps_back_to_byte_offsets() {
    // The GBK character class stays whole; splitting encoded bytes would make
    // a class of single bytes.
    let set = build(&["密[码马]"], true, &[SearchEncoding::Gbk]);
    let mut sample = Vec::new();
    sample.extend_from_slice(b"xx");
    sample.extend_from_slice(&SearchEncoding::Gbk.encode("密码"));
    sample.extend_from_slice(b"yy");
    let hits = scan_all(&set, &sample);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].start, hits[0].len), (2, 4));
    assert_eq!(hits[0].encoding, SearchEncoding::Gbk);
}

#[test]
fn gbk_channel_ignores_a_leading_byte_order_mark() {
    // A block beginning with FF FE still decodes as GBK. The FE lead consumes
    // the following `x`, and decoding realigns at the second one.
    let set = build(&["密码"], true, &[SearchEncoding::Gbk]);
    let mut sample = vec![0xFF, 0xFE, b'x', b'x'];
    sample.extend_from_slice(&SearchEncoding::Gbk.encode("密码"));
    let hits = scan_all(&set, &sample);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].start, hits[0].len), (4, 4));
}

#[test]
fn gbk_offsets_account_for_single_byte_euro_and_four_byte_sequences() {
    // GBK byte 0x80 is the euro sign and 81 30 81 30 is U+0080. Two source
    // bytes for every non-ASCII character would misplace later hits.
    let set = build(&["密码"], true, &[SearchEncoding::Gbk]);
    let mut sample = vec![0x80, 0x80, 0x80, b'x', 0x81, 0x30, 0x81, 0x30];
    sample.extend_from_slice(&SearchEncoding::Gbk.encode("密码"));
    let hits = scan_all(&set, &sample);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].start, hits[0].len), (8, 4));
}

#[test]
fn utf16_regex_maps_back_to_byte_offsets() {
    let set = build(&[r"pass\w+"], true, &[SearchEncoding::Utf16Le]);
    let mut sample = vec![b'!', 0x00];
    sample.extend(SearchEncoding::Utf16Le.encode("pass_word"));
    let hits = scan_all(&set, &sample);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].start, hits[0].len), (2, "pass_word".len() * 2));
    assert_eq!(hits[0].encoding, SearchEncoding::Utf16Le);
}

#[test]
fn utf16_text_is_aligned_to_even_source_offsets() {
    // A window starting at an odd offset still decodes the units at even
    // source offsets.
    let set = build(&["word"], true, &[SearchEncoding::Utf16Le]);
    let mut data = vec![b'.'; 10];
    data.extend(SearchEncoding::Utf16Le.encode("a word"));
    let mut hits = Vec::new();
    set.scan(
        RegexWindow {
            bytes: &data[1..],
            start: 1,
            last: true,
        },
        &mut set.cursor(1),
        &mut hits,
        &mut RegexScratch::default(),
    );
    assert_eq!(absolute(hits, 1), vec![(14, 8, 0, SearchEncoding::Utf16Le)]);
}

#[test]
fn case_insensitive_utf16_regex_passes_its_prefilter() {
    // `(?i)` case variants are prefilter literals, so mixed case still
    // matches.
    let set = build(&[r"secret\d"], false, &[SearchEncoding::Utf16Be]);
    assert!(set.regexes[0].text_paths[0].prefilter.is_some());
    let sample = SearchEncoding::Utf16Be.encode("..SeCrEt7..");
    let hits = scan_all(&set, &sample);
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].start, hits[0].len), (4, 14));
}

#[test]
fn text_marks_map_offsets_through_surrogate_pairs_and_gbk_widths() {
    let mut window = TextWindow::default();
    // a (2 bytes), the emoji (4), then 300 more characters so marks are used.
    let text = format!("a😀b{}", "密".repeat(300));
    let bytes = SearchEncoding::Utf16Le.encode(&text);
    window.decode(SearchEncoding::Utf16Le, &bytes, 0, &[]);
    assert_eq!(window.text, text);
    assert_eq!(window.source_at(&bytes, 5), 6); // b
    assert_eq!(window.text_at(&bytes, 6), 5);
    // Inside the emoji's four bytes, the next character is b.
    assert_eq!(window.text_at(&bytes, 3), 5);
    let last = text.len() - "密".len();
    assert_eq!(window.source_at(&bytes, last), bytes.len() - 2);
    assert_eq!(window.source_at(&bytes, text.len()), bytes.len());

    let gbk_text = format!("a{}b", "密码".repeat(100));
    let gbk = SearchEncoding::Gbk.encode(&gbk_text);
    window.decode(SearchEncoding::Gbk, &gbk, 0, &[]);
    assert_eq!(window.text, gbk_text);
    let b = gbk_text.len() - 1;
    assert_eq!(window.source_at(&gbk, b), gbk.len() - 1);
    assert_eq!(window.text_at(&gbk, gbk.len() - 1), b);
    assert_eq!(window.text_at(&gbk, 2), 1 + "密".len()); // mid-character
}

/// Every character boundary of a GBK decode of `buffer[start..]`, walked one
/// character at a time: `(text offset, source offset)`, the end included.
fn gbk_boundaries(buffer: &[u8], start: usize) -> Vec<(usize, usize)> {
    let (text, _) = encoding_rs::GBK.decode_without_bom_handling(&buffer[start..]);
    let mut units = GbkUnits::new(&buffer[start..]);
    let mut source = start;
    let mut boundaries = Vec::new();
    for (position, _) in text.char_indices() {
        boundaries.push((position, source));
        source += units.next().unwrap_or(1);
    }
    boundaries.push((text.len(), source));
    boundaries
}

#[test]
fn an_anchored_gbk_decode_maps_like_one_walk_over_every_character() {
    let mut window = TextWindow::default();
    let mut state = 0x1234_5678_u32;
    // Text, GBK and binary runs, and stretches of two-byte characters with
    // no byte an anchor could follow.
    let mut data = mixed_data(90_000, 0x0BAD_5EED);
    data.extend(SearchEncoding::Gbk.encode(&"密码".repeat(5_000)));
    data.extend((0..20_000).map(|_| xorshift(&mut state) as u8));
    for (start, limits) in [
        (0usize, vec![]),
        (0, vec![40_000, 40_001, 70_000]),
        (17, vec![data.len() - 300, usize::MAX]),
        (5_000, vec![104_000, 120_000]),
    ] {
        window.decode(SearchEncoding::Gbk, &data, start, &limits);
        let (expected, _) = encoding_rs::GBK.decode_without_bom_handling(&data[start..]);
        assert_eq!(window.text, expected, "start {start}");
        let boundaries = gbk_boundaries(&data, start);
        for mark in &window.marks {
            assert!(
                boundaries.binary_search(mark).is_ok(),
                "mark {mark:?} is not a boundary"
            );
        }
        assert!(window.marks.len() > 5, "{} marks", window.marks.len());
        // Lookups in ascending order (as hits come), then out of order.
        let mut order: Vec<usize> = (0..boundaries.len()).step_by(7).collect();
        order.extend((0..boundaries.len()).rev().step_by(13));
        for index in order {
            let (text, source) = boundaries[index];
            assert_eq!(window.source_at(&data, text), source, "text {text}");
            assert_eq!(window.text_at(&data, source), text, "source {source}");
            // Inside a character: the next character.
            if let Some(&(next_text, next_source)) = boundaries.get(index + 1) {
                if next_source > source + 1 {
                    assert_eq!(window.text_at(&data, source + 1), next_text);
                }
            }
        }
    }
}

#[test]
fn gbk_decoding_starts_after_a_byte_no_character_continues_through() {
    let mut data = SearchEncoding::Gbk.encode("密码密码");
    data.push(b' ');
    data.extend(SearchEncoding::Gbk.encode("密码密码密码"));
    // The space at offset 8 is the last such byte before 30 - LOOK_MARGIN.
    assert_eq!(decode_start(SearchEncoding::Gbk, &data, 0, 30), 9);
    // None before the target: the window's first byte.
    assert_eq!(decode_start(SearchEncoding::Gbk, &data, 0, 12), 0);
    assert_eq!(decode_start(SearchEncoding::Utf16Le, &data, 3, 20), 11);
    assert_eq!(decode_start(SearchEncoding::Utf16Le, &data, 4, 20), 12);
}

#[test]
fn empty_matches_are_skipped_and_empty_only_patterns_rejected() {
    let set = build(&["a*"], true, &[SearchEncoding::Ascii]);
    assert!(scan_all(&set, b"bbb").is_empty());
    assert_eq!(scan_all(&set, b"baab")[0].start, 1);
    let failures = RegexMatcherSet::build(&specs(&["^", r"\b"]), true, &SearchEncoding::ALL)
        .err()
        .expect("empty-only patterns fail");
    assert_eq!(
        failures,
        vec![
            RegexBuildError {
                pattern_index: 0,
                kind: RegexErrorKind::EmptyOnly,
            },
            RegexBuildError {
                pattern_index: 1,
                kind: RegexErrorKind::EmptyOnly,
            },
        ]
    );
}

#[test]
fn invalid_regexes_are_reported_once_with_their_place() {
    let failures = RegexMatcherSet::build(
        &specs(&["ok", "ab[unclosed", "x{3,1}"]),
        true,
        &SearchEncoding::ALL,
    )
    .err()
    .expect("invalid patterns fail");
    let places: Vec<(usize, Option<(usize, usize)>)> = failures
        .iter()
        .map(|failure| match &failure.kind {
            RegexErrorKind::Syntax { span, .. } => (failure.pattern_index, *span),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    // The unclosed class points at its bracket, the bad count at the braces.
    assert_eq!(places, vec![(1, Some((2, 3))), (2, Some((1, 6)))]);
}

#[test]
fn patterns_no_selected_encoding_expresses_are_rejected() {
    let failures = RegexMatcherSet::build(&specs(&["密码"]), true, &[SearchEncoding::Ascii])
        .err()
        .expect("ASCII cannot express it");
    assert_eq!(failures[0].kind, RegexErrorKind::NoEncoding);
}

#[test]
fn case_insensitive_flag_matches_any_case() {
    let set = build(&["PASS"], false, &[SearchEncoding::Ascii]);
    assert_eq!(scan_all(&set, b"x pass y").len(), 1);
    // A pattern's own flag wins.
    let set = build(&["(?-i)PASS"], false, &[SearchEncoding::Ascii]);
    assert!(scan_all(&set, b"x pass y").is_empty());
}

#[test]
fn reach_and_carry_follow_the_longest_match() {
    let set = build(&[r"[0-9]{17}[0-9Xx]"], true, &[SearchEncoding::Ascii]);
    assert_eq!(set.regexes[0].defer, 18 + LOOK_MARGIN);
    assert_eq!(set.max_match_len(), Some(18));
    // Decoded text can take twice the UTF-8 length in source bytes.
    let set = build(&[r"[0-9]{17}[0-9Xx]"], true, &[SearchEncoding::Utf16Le]);
    assert_eq!(set.regexes[0].defer, 36 + LOOK_MARGIN);
    let set = build(&[r"\w+"], true, &SearchEncoding::ALL);
    assert_eq!(set.regexes[0].defer, REGEX_CARRY_BYTES + LOOK_MARGIN);
    assert_eq!(set.max_match_len(), None);
    assert_eq!(set.carry_len(), REGEX_CARRY_BYTES + 2 * LOOK_MARGIN);
}

#[test]
fn encoded_prefilter_keeps_only_round_trippable_fragments() {
    let strings =
        |items: &[&str]| -> Vec<String> { items.iter().map(|item| (*item).to_string()).collect() };
    // The UTF-16 prefilter looks for the literal's encoded bytes with zero
    // bytes between them.
    let utf16 = encoded_prefilter(&strings(&["zqx"]), SearchEncoding::Utf16Le).expect("utf16");
    assert!(utf16.is_match(&SearchEncoding::Utf16Le.encode("..zqx..")));
    assert!(!utf16.is_match(b"..zqx.."));
    // GBK keeps the longest ASCII fragment, and has no prefilter without one.
    let gbk = encoded_prefilter(&strings(&["paſs"]), SearchEncoding::Gbk).expect("gbk");
    assert!(gbk.is_match(b"xxpaxx"));
    assert!(encoded_prefilter(&strings(&["密码"]), SearchEncoding::Gbk).is_none());
    assert!(encoded_prefilter(&strings(&["ok", "密码"]), SearchEncoding::Gbk).is_none());
}

#[test]
fn text_literals_cut_partial_characters() {
    // The extractor can cut a literal inside a character.
    let literals = vec!["密码".as_bytes()[..4].to_vec(), b"ok".to_vec()];
    assert_eq!(
        text_literals(&literals),
        vec!["密".to_string(), "ok".to_string()]
    );
}

#[test]
fn longest_run_splits_on_rejected_chars() {
    let ascii: fn(char) -> bool = |ch| ch.is_ascii();
    assert_eq!(longest_run("ab密cde", ascii), "cde");
    assert_eq!(longest_run("密码", ascii), "");
    assert_eq!(longest_run("abc", ascii), "abc");
}
