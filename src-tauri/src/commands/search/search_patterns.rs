//! IPC for trying the patterns of a search before it starts: checking each one, and matching
//! them on a sample text. Neither needs evidence or a case.

use crate::app::error::AppError;
use crate::core::search::global_search::{self, GlobalSearchOptions};
use crate::core::search::keyword::keyword_pattern::{
    self, PatternCheck, PatternKind, SearchPattern,
};
use crate::core::search::keyword::keyword_probe::{self, ProbeResult};

/// The patterns of `options` in the order given: `patterns`, then `keys` as text, then
/// `regexes`.
fn given_patterns(options: &GlobalSearchOptions) -> Vec<SearchPattern> {
    let keys = options
        .keys
        .iter()
        .map(|text| SearchPattern::new(PatternKind::Text, text.as_str()));
    let regexes = options
        .regexes
        .iter()
        .map(|text| SearchPattern::new(PatternKind::Regex, text.as_str()));
    options
        .patterns
        .iter()
        .cloned()
        .chain(keys)
        .chain(regexes)
        .collect()
}

/// Check every pattern of a search before it starts, in the order given (`patterns`, then
/// `keys` as text, then `regexes`): its normalized text, the encodings it is searched in, what
/// is wrong with it (a code the frontend words, its place, and an English message) and a
/// suggestion of another kind. `global_search_start` refuses the patterns this marks invalid.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn global_search_check(
    options: GlobalSearchOptions,
) -> Result<Vec<PatternCheck>, AppError> {
    let encodings = global_search::resolve_encodings(&options.codepages)
        .map_err(|err| AppError::invalid_input(err.to_string()))?;
    let patterns = given_patterns(&options);
    let match_case = options.match_case;
    tokio::task::spawn_blocking(move || {
        keyword_pattern::check_patterns(&patterns, match_case, &encodings)
    })
    .await
    .map_err(|err| AppError::task_panicked("global_search_check", err))
}

/// Match the patterns of a search on `sample` written in each selected encoding that can write
/// it, with the matchers the scan uses (see [`keyword_probe`]). A match names its pattern by its
/// place in the order [`global_search_check`] takes; patterns that cannot be searched are left
/// out. A sample over [`keyword_probe::MAX_SAMPLE_BYTES`] is refused.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn global_search_probe(
    options: GlobalSearchOptions,
    sample: String,
) -> Result<ProbeResult, AppError> {
    if sample.len() > keyword_probe::MAX_SAMPLE_BYTES {
        return Err(AppError::invalid_input(format!(
            "样本超过 {} KiB",
            keyword_probe::MAX_SAMPLE_BYTES / 1024
        )));
    }
    let encodings = global_search::resolve_encodings(&options.codepages)
        .map_err(|err| AppError::invalid_input(err.to_string()))?;
    let patterns = given_patterns(&options);
    let match_case = options.match_case;
    tokio::task::spawn_blocking(move || {
        keyword_probe::probe(&patterns, match_case, &encodings, &sample)
    })
    .await
    .map_err(|err| AppError::task_panicked("global_search_probe", err))
}
