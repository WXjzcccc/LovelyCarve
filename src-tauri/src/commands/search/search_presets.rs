//! IPC for search presets: the built-in ones and the user's, kept in the application data
//! directory (see [`crate::core::search::presets`]), and the word lists a search reads patterns
//! from.

use std::path::PathBuf;

use crate::app::error::AppError;
use crate::core::common::error::ErrorCode;
use crate::core::search::presets::{self, SearchPreset, WordList};
use crate::host::AppHandle;

fn data_dir(app: &AppHandle) -> Result<PathBuf, AppError> {
    app.app_data_dir()
        .map(PathBuf::from)
        .ok_or_else(|| AppError::new(ErrorCode::Internal, "resolve app data dir: unavailable"))
}

/// Runs preset file work off the async workers.
async fn blocking<T: Send + 'static>(
    name: &'static str,
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| AppError::task_panicked(name, err))?
        .map_err(AppError::from)
}

/// Every preset: the built-in ones (read-only), then the user's.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn search_preset_list(app: AppHandle) -> Result<Vec<SearchPreset>, AppError> {
    let directory = app.app_data_dir().map(PathBuf::from);
    blocking("search_preset_list", move || {
        presets::list(directory.as_deref())
    })
    .await
}

/// Saves a user preset: a new one without an id, else the one with its id. Names are trimmed and
/// required, patterns normalized; a built-in preset is refused (copy it first).
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn search_preset_save(
    app: AppHandle,
    preset: SearchPreset,
) -> Result<SearchPreset, AppError> {
    let directory = data_dir(&app)?;
    blocking("search_preset_save", move || {
        presets::save(&directory, preset)
    })
    .await
}

/// Deletes a user preset; returns whether it was there.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn search_preset_delete(app: AppHandle, id: String) -> Result<bool, AppError> {
    let directory = data_dir(&app)?;
    blocking("search_preset_delete", move || {
        presets::delete(&directory, &id)
    })
    .await
}

/// Adds the presets of a JSON file as new user presets and returns them.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn search_preset_import(
    app: AppHandle,
    source: String,
) -> Result<Vec<SearchPreset>, AppError> {
    let directory = data_dir(&app)?;
    blocking("search_preset_import", move || {
        presets::import(&directory, &PathBuf::from(source))
    })
    .await
}

/// Writes the presets `ids` names to a new JSON file; returns how many. An existing file is never
/// replaced.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn search_preset_export(
    app: AppHandle,
    destination: String,
    ids: Vec<String>,
) -> Result<usize, AppError> {
    let directory = app.app_data_dir().map(PathBuf::from);
    blocking("search_preset_export", move || {
        let chosen: Vec<SearchPreset> = presets::list(directory.as_deref())?
            .into_iter()
            .filter(|preset| ids.contains(&preset.id))
            .collect();
        presets::export(&PathBuf::from(destination), chosen)
    })
    .await
}

/// Reads a word list: one pattern a line, decoded by its byte order mark, else as UTF-8 when
/// valid, else as GBK.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn search_word_list_read(path: String) -> Result<WordList, AppError> {
    blocking("search_word_list_read", move || {
        presets::read_word_list(&PathBuf::from(path))
    })
    .await
}
