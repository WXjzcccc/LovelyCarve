//! Search presets: named groups of patterns a search adds in one step.
//!
//! - **Built-in presets** ship with the application, read-only: forensic regexes (phone and ID
//!   numbers, addresses, wallets, key headers), a group of password keywords and file signatures.
//!   Their ids name them on the command line (`grep --preset`).
//! - **The user's presets** live in `search_presets.json` in the application data directory,
//!   beside the case list, shared by every case and by the CLI. A change holds a lock file from
//!   reading the list until the new one is in place; readers take no lock, since the file is
//!   replaced in one step. A list that cannot be read is kept beside a new one.
//! - **Files.** Presets travel as the same JSON between machines; a word list is a text file of
//!   one pattern a line, read as UTF-8 or UTF-16 by its byte order mark, else UTF-8 when it is
//!   valid, else GBK.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::core::common::error::{code_of, ErrorCode, Failure};
use crate::core::search::keyword::keyword_pattern::{
    normalize_patterns, PatternKind, SearchPattern,
};

/// The user's presets in the application data directory.
pub const PRESETS_FILE: &str = "search_presets.json";
/// Empty file beside it, locked while a process changes the list.
const LOCK_FILE: &str = "search_presets.lock";
const PRESETS_SCHEMA: u32 = 1;
/// Largest preset or word-list file read.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Most patterns one preset holds.
pub const MAX_PRESET_PATTERNS: usize = 1000;

/// A named group of patterns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPreset {
    /// A built-in's name on the command line; a user preset's generated id.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// The group the preset lists show it under.
    #[serde(default)]
    pub group: String,
    pub patterns: Vec<SearchPattern>,
    /// Built-in presets cannot be changed; a copy can.
    #[serde(default)]
    pub builtin: bool,
}

#[derive(Debug, Serialize, Deserialize)]
struct PresetsFile {
    schema_version: u32,
    presets: Vec<SearchPreset>,
}

impl Default for PresetsFile {
    fn default() -> Self {
        Self {
            schema_version: PRESETS_SCHEMA,
            presets: Vec::new(),
        }
    }
}

/// One built-in preset: id, name, group, kind and patterns.
type Builtin = (
    &'static str,
    &'static str,
    &'static str,
    PatternKind,
    &'static [&'static str],
);

const PERSONAL: &str = "个人信息";
const NETWORK: &str = "网络";
const CRYPTO: &str = "虚拟货币";
const CREDENTIALS: &str = "凭据";
const SIGNATURES: &str = "文件特征";

/// The built-in presets. `(?-u:\b)` keeps word boundaries to ASCII digits and letters, so a
/// number inside Chinese text still matches; addresses that are case-sensitive say `(?-i)`.
const BUILTINS: &[Builtin] = &[
    ("mobile-cn", "手机号", PERSONAL, PatternKind::Regex, &[r"(?-u:\b)1[3-9][0-9]{9}(?-u:\b)"]),
    ("id-card-cn", "身份证号", PERSONAL, PatternKind::Regex, &[r"(?-u:\b)[1-9][0-9]{5}(?:19|20)[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3}[0-9Xx](?-u:\b)"]),
    ("unionpay-card", "银行卡号（银联）", PERSONAL, PatternKind::Regex, &[r"(?-u:\b)62[0-9]{14,17}(?-u:\b)"]),
    ("email", "邮箱地址", PERSONAL, PatternKind::Regex, &[r"[A-Za-z0-9._%+-]+@(?:[A-Za-z0-9-]+\.)+[A-Za-z]{2,}"]),
    ("plate-cn", "车牌号", PERSONAL, PatternKind::Regex, &["[京津沪渝冀豫云辽黑湘皖鲁新苏浙赣鄂桂甘晋蒙陕吉闽贵粤青藏川宁琼][A-HJ-NP-Z][A-HJ-NP-Z0-9]{4,5}[A-HJ-NP-Z0-9挂学警港澳]"]),
    ("ipv4", "IPv4 地址", NETWORK, PatternKind::Regex, &[r"(?-u:\b)(?:(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])(?-u:\b)"]),
    ("url", "URL", NETWORK, PatternKind::Regex, &[r"https?://[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]+"]),
    ("mac", "MAC 地址", NETWORK, PatternKind::Regex, &[r"(?-u:\b)(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}(?-u:\b)"]),
    ("bitcoin", "比特币地址", CRYPTO, PatternKind::Regex, &[r"(?-i)(?-u:\b)(?:bc1[ac-hj-np-z02-9]{11,71}|[13][a-km-zA-HJ-NP-Z1-9]{25,34})(?-u:\b)"]),
    ("ethereum", "以太坊地址", CRYPTO, PatternKind::Regex, &[r"(?-u:\b)0x[0-9a-fA-F]{40}(?-u:\b)"]),
    ("tron", "波场地址", CRYPTO, PatternKind::Regex, &[r"(?-i)(?-u:\b)T[1-9A-HJ-NP-Za-km-z]{33}(?-u:\b)"]),
    ("private-key", "私钥头", CREDENTIALS, PatternKind::Regex, &["-----BEGIN (?:RSA |EC |DSA |OPENSSH |ENCRYPTED )?PRIVATE KEY-----"]),
    ("password-words", "口令关键词", CREDENTIALS, PatternKind::Text, &["password", "passwd", "pwd", "密码", "口令"]),
    ("sqlite", "SQLite", SIGNATURES, PatternKind::Hex, &["53 51 4C 69 74 65 20 66 6F 72 6D 61 74 20 33 00"]),
    ("zip", "ZIP", SIGNATURES, PatternKind::Hex, &["50 4B 03 04"]),
    ("jpeg", "JPEG", SIGNATURES, PatternKind::Hex, &["FF D8 FF"]),
    ("png", "PNG", SIGNATURES, PatternKind::Hex, &["89 50 4E 47 0D 0A 1A 0A"]),
    ("pdf", "PDF", SIGNATURES, PatternKind::Hex, &["25 50 44 46 2D"]),
    ("7z", "7z", SIGNATURES, PatternKind::Hex, &["37 7A BC AF 27 1C"]),
    ("rar", "RAR", SIGNATURES, PatternKind::Hex, &["52 61 72 21 1A 07"]),
    ("registry-hive", "注册表 hive", SIGNATURES, PatternKind::Hex, &["72 65 67 66"]),
    ("evtx", "EVTX", SIGNATURES, PatternKind::Hex, &["45 6C 66 46 69 6C 65 00"]),
    ("kdbx", "KDBX", SIGNATURES, PatternKind::Hex, &["03 D9 A2 9A 67 FB 4B B5"]),
    ("bitlocker", "BitLocker 卷", SIGNATURES, PatternKind::Hex, &["2D 46 56 45 2D 46 53 2D"]),
    ("luks", "LUKS", SIGNATURES, PatternKind::Hex, &["4C 55 4B 53 BA BE"]),
];

/// The built-in presets. A single-pattern preset names its pattern after itself.
pub fn builtin_presets() -> Vec<SearchPreset> {
    BUILTINS
        .iter()
        .map(|&(id, name, group, kind, texts)| SearchPreset {
            id: id.to_string(),
            name: name.to_string(),
            group: group.to_string(),
            patterns: texts
                .iter()
                .map(|&text| SearchPattern {
                    label: (texts.len() == 1).then(|| name.to_string()),
                    ..SearchPattern::new(kind, text)
                })
                .collect(),
            builtin: true,
        })
        .collect()
}

fn presets_path(app_data: &Path) -> PathBuf {
    app_data.join(PRESETS_FILE)
}

/// The user's presets, none before the first. A file that cannot be read is an error: taken for
/// an empty one, it would be lost with the next change.
fn load(app_data: &Path) -> anyhow::Result<PresetsFile> {
    let path = presets_path(app_data);
    let bytes = match std::fs::read(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(PresetsFile::default()),
        read => read.with_context(|| format!("read search presets {}", path.display()))?,
    };
    serde_json::from_slice(&bytes)
        .with_context(|| Failure::corrupt(format!("search presets {} are damaged", path.display())))
}

/// Replaces the file in one step: the new file is on disk before it takes the old one's place.
fn store(app_data: &Path, file: &PresetsFile) -> anyhow::Result<()> {
    let new_path = app_data.join(format!("{PRESETS_FILE}.new"));
    let mut out = File::create(&new_path)?;
    out.write_all(&serde_json::to_vec_pretty(file)?)?;
    out.sync_all()?;
    drop(out);
    std::fs::rename(&new_path, presets_path(app_data))?;
    Ok(())
}

/// Changes the user's presets, waiting for another process that changes them. A damaged file is
/// kept beside the new one.
fn update<T>(
    app_data: &Path,
    change: impl FnOnce(&mut Vec<SearchPreset>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    std::fs::create_dir_all(app_data)
        .with_context(|| format!("create data directory {}", app_data.display()))?;
    let lock_path = app_data.join(LOCK_FILE);
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open search presets lock {}", lock_path.display()))?;
    // Closing the file releases the lock.
    lock.lock()
        .with_context(|| format!("lock search presets {}", lock_path.display()))?;
    let mut file = match load(app_data) {
        Err(error) if code_of(&error) == Some(ErrorCode::CorruptData) => {
            let kept = app_data.join(format!(
                "search_presets.damaged-{}.json",
                chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
            ));
            std::fs::rename(presets_path(app_data), &kept)
                .with_context(|| format!("keep damaged search presets as {}", kept.display()))?;
            tracing::error!("{error:#}; kept as {}", kept.display());
            PresetsFile::default()
        }
        loaded => loaded?,
    };
    let result = change(&mut file.presets)?;
    store(app_data, &file)
        .with_context(|| format!("write search presets {}", presets_path(app_data).display()))?;
    Ok(result)
}

/// Every preset: the built-in ones, then the user's (none without a data directory).
pub fn list(app_data: Option<&Path>) -> anyhow::Result<Vec<SearchPreset>> {
    let mut presets = builtin_presets();
    if let Some(app_data) = app_data {
        presets.extend(
            load(app_data)?
                .presets
                .into_iter()
                .map(|preset| SearchPreset {
                    builtin: false,
                    ..preset
                }),
        );
    }
    Ok(presets)
}

/// The preset `id` names, built-in or the user's.
pub fn find(app_data: Option<&Path>, id: &str) -> anyhow::Result<Option<SearchPreset>> {
    Ok(list(app_data)?.into_iter().find(|preset| preset.id == id))
}

/// A preset as it is kept: name and group trimmed, patterns normalized, a non-empty name and at
/// least one pattern.
fn checked(preset: SearchPreset) -> anyhow::Result<SearchPreset> {
    let name = preset.name.trim().to_string();
    anyhow::ensure!(!name.is_empty(), Failure::invalid_input("预设名称不能为空"));
    let patterns = normalize_patterns(&preset.patterns, &[], &[]);
    anyhow::ensure!(
        !patterns.is_empty(),
        Failure::invalid_input("预设至少需要一个模式")
    );
    anyhow::ensure!(
        patterns.len() <= MAX_PRESET_PATTERNS,
        Failure::invalid_input(format!("预设最多 {MAX_PRESET_PATTERNS} 个模式"))
    );
    Ok(SearchPreset {
        id: preset.id,
        name,
        group: preset.group.trim().to_string(),
        patterns,
        builtin: false,
    })
}

/// Saves a user preset: a new one without an id (one is given), else the one with its id. A
/// built-in id is refused; copy the preset to change it.
pub fn save(app_data: &Path, preset: SearchPreset) -> anyhow::Result<SearchPreset> {
    let mut preset = checked(preset)?;
    anyhow::ensure!(
        !BUILTINS.iter().any(|&(id, ..)| id == preset.id),
        Failure::invalid_input("内置预设不能修改，请复制后再改")
    );
    update(app_data, |presets| {
        if preset.id.is_empty() {
            preset.id = uuid::Uuid::new_v4().to_string();
            presets.push(preset.clone());
            return Ok(preset);
        }
        match presets.iter_mut().find(|stored| stored.id == preset.id) {
            Some(stored) => *stored = preset.clone(),
            None => anyhow::bail!(Failure::not_found(format!("预设不存在：{}", preset.id))),
        }
        Ok(preset)
    })
}

/// Deletes a user preset; returns whether it was there.
pub fn delete(app_data: &Path, id: &str) -> anyhow::Result<bool> {
    if !presets_path(app_data).is_file() {
        return Ok(false);
    }
    update(app_data, |presets| {
        let before = presets.len();
        presets.retain(|preset| preset.id != id);
        Ok(presets.len() != before)
    })
}

/// Reads a file of at most [`MAX_FILE_BYTES`].
fn read_limited(path: &Path, what: &str) -> anyhow::Result<Vec<u8>> {
    let length = std::fs::metadata(path)
        .with_context(|| format!("read {what} {}", path.display()))?
        .len();
    anyhow::ensure!(
        length <= MAX_FILE_BYTES,
        Failure::invalid_input(format!(
            "{} 超过 {} MiB",
            path.display(),
            MAX_FILE_BYTES >> 20
        ))
    );
    std::fs::read(path).with_context(|| format!("read {what} {}", path.display()))
}

/// Adds the presets of a JSON file (an export, or a list of presets) as new user presets.
pub fn import(app_data: &Path, source: &Path) -> anyhow::Result<Vec<SearchPreset>> {
    let bytes = read_limited(source, "presets")?;
    let presets: Vec<SearchPreset> = match serde_json::from_slice::<PresetsFile>(&bytes) {
        Ok(file) => file.presets,
        Err(_) => serde_json::from_slice(&bytes).with_context(|| {
            Failure::invalid_input(format!("{} 不是预设文件", source.display()))
        })?,
    };
    let presets = presets
        .into_iter()
        .map(checked)
        .collect::<anyhow::Result<Vec<_>>>()?;
    update(app_data, |stored| {
        let imported: Vec<SearchPreset> = presets
            .into_iter()
            .map(|preset| SearchPreset {
                id: uuid::Uuid::new_v4().to_string(),
                ..preset
            })
            .collect();
        stored.extend(imported.iter().cloned());
        Ok(imported)
    })
}

/// Writes presets to a new JSON file; an existing file is never replaced.
pub fn export(destination: &Path, presets: Vec<SearchPreset>) -> anyhow::Result<usize> {
    let count = presets.len();
    let file = PresetsFile {
        schema_version: PRESETS_SCHEMA,
        presets: presets
            .into_iter()
            .map(|preset| SearchPreset {
                builtin: false,
                ..preset
            })
            .collect(),
    };
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .with_context(|| format!("create {}", destination.display()))?;
    out.write_all(&serde_json::to_vec_pretty(&file)?)?;
    out.sync_all()?;
    Ok(count)
}

/// A word list's text and the encoding it was read in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WordList {
    pub text: String,
    pub encoding: &'static str,
}

/// Decodes a word list: UTF-8 or UTF-16 by its byte order mark, else UTF-8 when it is valid,
/// else GBK.
pub fn decode_word_list(bytes: &[u8]) -> WordList {
    if let Some((encoding, skip)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[skip..]);
        return WordList {
            text: text.into_owned(),
            encoding: encoding.name(),
        };
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => WordList {
            text: text.to_string(),
            encoding: "UTF-8",
        },
        Err(_) => {
            let (text, _) = encoding_rs::GBK.decode_without_bom_handling(bytes);
            WordList {
                text: text.into_owned(),
                encoding: "GBK",
            }
        }
    }
}

/// Reads a word list file (see [`decode_word_list`]).
pub fn read_word_list(path: &Path) -> anyhow::Result<WordList> {
    Ok(decode_word_list(&read_limited(path, "word list")?))
}

/// The patterns of word-list lines: one a line, trimmed, blank lines dropped; `re:`, `hex:` or
/// `text:` before a line gives its kind, any other line has `kind`.
pub fn patterns_of_lines(text: &str, kind: PatternKind) -> Vec<SearchPattern> {
    const PREFIXES: [(&str, PatternKind); 3] = [
        ("re:", PatternKind::Regex),
        ("hex:", PatternKind::Hex),
        ("text:", PatternKind::Text),
    ];
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (line, kind) = PREFIXES
                .iter()
                .find(|(prefix, _)| {
                    line.get(..prefix.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
                })
                .map_or((line, kind), |&(prefix, kind)| {
                    (line[prefix.len()..].trim(), kind)
                });
            (!line.is_empty()).then(|| SearchPattern::new(kind, line))
        })
        .collect()
}

#[cfg(test)]
mod tests;
