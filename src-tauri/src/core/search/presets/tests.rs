use super::*;
use crate::core::search::keyword::keyword_pattern::check_patterns;
use crate::core::search::keyword::keyword_search::{MatcherSet, SearchEncoding};

/// Positive and negative samples of every built-in preset.
const SAMPLES: &[(&str, &[&[u8]], &[&[u8]])] = &[
    (
        "mobile-cn",
        &[b"tel 13812345678 ok", "号码：15900001111。".as_bytes()],
        &[b"12345678901", b"138123456789", b"a13812345678"],
    ),
    (
        "id-card-cn",
        &[
            b"11010519491231002X",
            "身份证440524199001010014号".as_bytes(),
        ],
        &[b"11010518491231002X", b"110105194913310021"],
    ),
    (
        "unionpay-card",
        &[b"card 6222021234567890123", b"6212345678901234"],
        &[b"4111111111111111", b"62123"],
    ),
    (
        "email",
        &[b"mail alice.bob@example.com now"],
        &[b"alice@localhost", b"@example.com"],
    ),
    (
        "plate-cn",
        &["车牌京A12345停".as_bytes(), "粤B1234学".as_bytes()],
        &["京I12345".as_bytes(), "沪A123".as_bytes()],
    ),
    (
        "ipv4",
        &[b"host 192.168.1.10 up", b"10.0.0.255"],
        &[b"999.1.1.1", b"1.2.3", b"256.1.1.1"],
    ),
    (
        "url",
        &[
            b"see https://example.com/a?b=1",
            b"http://192.168.1.1:8080/",
        ],
        &[b"ftp://example.com", b"http:/x"],
    ),
    (
        "mac",
        &[b"00:1A:2B:3C:4D:5E", b"00-1a-2b-3c-4d-5e"],
        &[b"00:1A:2B:3C:4D", b"001A2B3C4D5E"],
    ),
    (
        "bitcoin",
        &[
            b"1BoatSLRHtKNngkdXEeobR76b53LETtpyT",
            b"bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq",
        ],
        &[
            b"0BoatSLRHtKNngkdXEeobR76b53LETtpyT",
            b"BC1QAR0SRRR7XFKVY5L643LYDNW9RE59GTZZWF5MDQ",
        ],
    ),
    (
        "ethereum",
        &[b"0x52908400098527886E0F7030069857D2E4169EE7"],
        &[
            b"0x52908400098527886E0F7030069857D2E4169EE",
            b"0x52908400098527886E0F7030069857D2E4169EE7A",
        ],
    ),
    (
        "tron",
        &[b"TJCnKsPa7y5okkXvQAidZBzqx3QyQ6sxMW"],
        &[
            b"TJCnKsPa7y5okkXvQAidZBzqx3QyQ6sxM",
            b"tJCnKsPa7y5okkXvQAidZBzqx3QyQ6sxMW",
        ],
    ),
    (
        "private-key",
        &[
            b"-----BEGIN RSA PRIVATE KEY-----",
            b"-----BEGIN PRIVATE KEY-----",
        ],
        &[b"-----BEGIN PUBLIC KEY-----"],
    ),
    (
        "password-words",
        &[b"Password=1", "密码：".as_bytes(), b"\xc3\xdc\xc2\xeb"],
        &[b"pass word", b"pw d"],
    ),
    ("sqlite", &[b"SQLite format 3\0"], &[b"SQLite format 3 "]),
    ("zip", &[b"PK\x03\x04"], &[b"PK\x05\x06"]),
    ("jpeg", &[b"\xff\xd8\xff\xe0"], &[b"\xff\xd8\x00"]),
    ("png", &[b"\x89PNG\r\n\x1a\n"], &[b"\x89PNG\r\n\x1a\x00"]),
    ("pdf", &[b"%PDF-1.7"], &[b"%PDF 1.7"]),
    ("7z", &[b"7z\xbc\xaf\x27\x1c"], &[b"7z\xbc\xaf\x27\x00"]),
    (
        "rar",
        &[b"Rar!\x1a\x07\x01\x00", b"Rar!\x1a\x07\x00"],
        &[b"Rar!\x1a\x08"],
    ),
    ("registry-hive", &[b"regf"], &[b"REGF"]),
    ("evtx", &[b"ElfFile\0"], &[b"ElfChnk\0"]),
    (
        "kdbx",
        &[b"\x03\xd9\xa2\x9a\x67\xfb\x4b\xb5"],
        &[b"\x03\xd9\xa2\x9a\x65\xfb\x4b\xb5"],
    ),
    ("bitlocker", &[b"\xeb\x58\x90-FVE-FS-"], &[b"-FVE-FS_"]),
    ("luks", &[b"LUKS\xba\xbe\x00\x02"], &[b"LUKS\xba\xbf"]),
];

/// Whether a search with the preset's patterns, in every encoding and without case, hits `bytes`.
fn hits(matchers: &MatcherSet, bytes: &[u8]) -> bool {
    let mut out = Vec::new();
    matchers.scan_chunk(bytes, 0, &mut out);
    !out.is_empty()
}

#[test]
fn builtin_presets_check_in_every_encoding_and_match_their_samples() {
    let presets = builtin_presets();
    assert_eq!(presets.len(), 25);
    let ids: Vec<&str> = presets.iter().map(|preset| preset.id.as_str()).collect();
    assert_eq!(ids, SAMPLES.iter().map(|(id, ..)| *id).collect::<Vec<_>>());
    for preset in &presets {
        for check in check_patterns(&preset.patterns, false, &SearchEncoding::ALL) {
            assert!(check.valid, "{}: {:?}", preset.id, check.issue);
        }
        let matchers = MatcherSet::build_patterns(&preset.patterns, false, &SearchEncoding::ALL)
            .unwrap_or_else(|issues| panic!("{}: {issues:?}", preset.id));
        let (_, positives, negatives) = SAMPLES
            .iter()
            .find(|(id, ..)| *id == preset.id)
            .expect("samples");
        for sample in *positives {
            assert!(
                hits(&matchers, sample),
                "{} misses {:?}",
                preset.id,
                String::from_utf8_lossy(sample)
            );
        }
        for sample in *negatives {
            assert!(
                !hits(&matchers, sample),
                "{} hits {:?}",
                preset.id,
                String::from_utf8_lossy(sample)
            );
        }
    }
}

#[test]
fn builtin_presets_name_a_single_pattern_after_themselves() {
    let presets = builtin_presets();
    let phone = presets
        .iter()
        .find(|preset| preset.id == "mobile-cn")
        .expect("phone");
    assert_eq!(phone.patterns[0].label.as_deref(), Some("手机号"));
    let words = presets
        .iter()
        .find(|preset| preset.id == "password-words")
        .expect("words");
    assert!(words.patterns.iter().all(|pattern| pattern.label.is_none()));
    assert!(presets
        .iter()
        .all(|preset| preset.builtin && !preset.group.is_empty()));
}

fn user(name: &str, texts: &[&str]) -> SearchPreset {
    SearchPreset {
        id: String::new(),
        name: name.to_string(),
        group: " 我的 ".to_string(),
        patterns: texts
            .iter()
            .map(|text| SearchPattern::new(PatternKind::Text, *text))
            .collect(),
        builtin: false,
    }
}

#[test]
fn user_presets_are_saved_changed_and_deleted_beside_the_builtins() {
    let dir = tempfile::tempdir().expect("tempdir");
    let saved = save(dir.path(), user(" 账号 ", &["admin", " admin ", "root"])).expect("save");
    assert!(!saved.id.is_empty());
    assert_eq!(
        (
            saved.name.as_str(),
            saved.group.as_str(),
            saved.patterns.len()
        ),
        ("账号", "我的", 2)
    );
    let listed = list(Some(dir.path())).expect("list");
    assert_eq!(listed.len(), 26);
    assert_eq!(listed.last(), Some(&saved));
    assert_eq!(
        find(Some(dir.path()), &saved.id).expect("find"),
        Some(saved.clone())
    );

    let changed = save(
        dir.path(),
        SearchPreset {
            name: "账户".to_string(),
            ..saved.clone()
        },
    )
    .expect("change");
    assert_eq!(list(Some(dir.path())).expect("list").last(), Some(&changed));
    // A built-in cannot be overwritten, a missing one cannot be changed, an empty one is refused.
    assert!(save(
        dir.path(),
        SearchPreset {
            id: "mobile-cn".to_string(),
            ..saved.clone()
        }
    )
    .is_err());
    assert!(save(
        dir.path(),
        SearchPreset {
            id: "missing".to_string(),
            ..saved.clone()
        }
    )
    .is_err());
    assert!(save(dir.path(), user("  ", &["x"])).is_err());
    assert!(save(dir.path(), user("空", &["  "])).is_err());

    assert!(delete(dir.path(), &saved.id).expect("delete"));
    assert!(!delete(dir.path(), &saved.id).expect("delete again"));
    assert_eq!(list(Some(dir.path())).expect("list").len(), 25);
    assert_eq!(list(None).expect("builtins only").len(), 25);
}

#[test]
fn a_damaged_file_is_kept_and_replaced() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(PRESETS_FILE), b"{ not json").expect("damage");
    assert!(list(Some(dir.path())).is_err());
    save(dir.path(), user("新", &["x"])).expect("save over a damaged file");
    let kept = std::fs::read_dir(dir.path())
        .expect("dir")
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("search_presets.damaged-")
        })
        .count();
    assert_eq!(kept, 1);
    assert_eq!(list(Some(dir.path())).expect("list").len(), 26);
}

#[test]
fn presets_travel_as_json_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let first = save(dir.path(), user("甲", &["a"])).expect("save");
    let exported = dir.path().join("out.json");
    assert_eq!(export(&exported, vec![first.clone()]).expect("export"), 1);
    // An existing file is never replaced.
    assert!(export(&exported, vec![first.clone()]).is_err());

    let other = tempfile::tempdir().expect("tempdir");
    let imported = import(other.path(), &exported).expect("import");
    assert_eq!(imported.len(), 1);
    assert_ne!(imported[0].id, first.id);
    assert_eq!(
        (imported[0].name.as_str(), &imported[0].patterns),
        ("甲", &first.patterns)
    );
    // A bare list of presets reads too; anything else is refused.
    let bare = dir.path().join("bare.json");
    std::fs::write(
        &bare,
        serde_json::to_vec(&vec![user("乙", &["b"])]).expect("json"),
    )
    .expect("write");
    assert_eq!(import(other.path(), &bare).expect("bare").len(), 1);
    let wrong = dir.path().join("wrong.json");
    std::fs::write(&wrong, b"[1, 2]").expect("write");
    assert!(import(other.path(), &wrong).is_err());
    assert_eq!(list(Some(other.path())).expect("list").len(), 27);
}

#[test]
fn word_lists_read_by_their_mark_else_utf8_else_gbk() {
    assert_eq!(
        decode_word_list("密码\nadmin".as_bytes()),
        WordList {
            text: "密码\nadmin".to_string(),
            encoding: "UTF-8"
        }
    );
    assert_eq!(decode_word_list(b"\xef\xbb\xbfpass").text, "pass");
    assert_eq!(
        decode_word_list(b"\xff\xfeA\x00\xc6\x5bA\x00"),
        WordList {
            text: "A密A".to_string(),
            encoding: "UTF-16LE"
        }
    );
    assert_eq!(
        decode_word_list(b"\xc3\xdc\xc2\xeb\r\nroot"),
        WordList {
            text: "密码\r\nroot".to_string(),
            encoding: "GBK"
        }
    );
}

#[test]
fn word_list_lines_take_their_kind_from_a_prefix() {
    assert_eq!(
        patterns_of_lines(
            "password\r\n  RE:[0-9]{3,5} \n\nhex: 50 4B\nText:re:x\na,b",
            PatternKind::Text
        ),
        vec![
            SearchPattern::new(PatternKind::Text, "password"),
            SearchPattern::new(PatternKind::Regex, "[0-9]{3,5}"),
            SearchPattern::new(PatternKind::Hex, "50 4B"),
            SearchPattern::new(PatternKind::Text, "re:x"),
            SearchPattern::new(PatternKind::Text, "a,b"),
        ]
    );
    assert_eq!(
        patterns_of_lines(r"\d+", PatternKind::Regex),
        vec![SearchPattern::new(PatternKind::Regex, r"\d+")]
    );
}
