//! The volume table of loaded evidence, and the numbers of the volumes
//! containers hold kept in the case.
//!
//! A partition is numbered after its partition id, so its number needs no
//! keeping. The volumes containers hold (logical volumes, APFS volumes and
//! snapshots) are numbered in the order a session first sees them; the case
//! keeps those numbers so that every process that opens it, and every result
//! read straight from its files, names a volume the same way.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;

use crate::app::error::AppError;
use crate::core::casework::{case_ledger, case_paths};
use crate::core::common::ids::ImageId;
use crate::core::filesystem::evidence_session::EvidenceSession;
use crate::core::filesystem::volume_table::{self, TableVolume, VolumeRole, VolumeTable};
use crate::state::AppState;

/// The case setting that holds the numbers of one evidence item's contained
/// volumes, as a JSON object from root node id to number.
const NUMBERS_KEY: &str = "volume.numbers.";

fn numbers_key(image_id: &str) -> String {
    format!("{NUMBERS_KEY}{image_id}")
}

/// The numbers the case in `case_dir` keeps for the contained volumes of
/// `image_id`, by root node id. Empty without a ledger or a saved setting.
pub fn saved_numbers(case_dir: &Path, image_id: &str) -> BTreeMap<String, u32> {
    let ledger_path = case_paths::ledger_path(case_dir);
    if !ledger_path.is_file() {
        return BTreeMap::new();
    }
    let read = case_ledger::open(&ledger_path)
        .and_then(|ledger| case_ledger::setting(&ledger, &numbers_key(image_id)));
    match read {
        Ok(Some(value)) => serde_json::from_str(&value).unwrap_or_else(|error| {
            tracing::warn!("volume numbers of {image_id} unreadable: {error}");
            BTreeMap::new()
        }),
        Ok(None) => BTreeMap::new(),
        Err(error) => {
            tracing::warn!("volume numbers of {image_id} unreadable: {error:#}");
            BTreeMap::new()
        }
    }
}

/// The number volume `key` (a root node id or volume key) of `image_id` has,
/// from the case alone: a partition's from its id, a contained volume's as
/// the case keeps it.
pub fn saved_number(saved: &BTreeMap<String, u32>, key: &str) -> Option<u32> {
    if let Some(number) = key
        .strip_prefix("part:")
        .or_else(|| key.strip_prefix("unsupported:"))
        .and_then(|id| id.parse::<u32>().ok())
    {
        return Some(number);
    }
    saved.get(key).copied()
}

/// Seeds a session about to be published with the numbers the active case
/// keeps for it.
pub(crate) async fn seed_numbers(state: &AppState, image: &EvidenceSession) {
    let case_dir = {
        let active = state.active_case.lock().await;
        active.as_ref().map(|case| case.dir.clone())
    };
    let Some(case_dir) = case_dir else {
        return;
    };
    let image_id = image.id.to_string();
    let saved = tokio::task::spawn_blocking(move || saved_numbers(&case_dir, &image_id)).await;
    match saved {
        Ok(saved) if !saved.is_empty() => image.seed_volume_numbers(saved),
        Ok(_) => {}
        Err(error) => tracing::warn!("volume numbers: read crashed: {error}"),
    }
}

/// Builds the table of `image` (numbering the volumes containers hold) and
/// saves the numbers given since the last save when the active case holds
/// the evidence.
pub(crate) async fn table_and_save(
    state: &AppState,
    image: &Arc<EvidenceSession>,
) -> Result<Arc<VolumeTable>, AppError> {
    let session = Arc::clone(image);
    let table = tokio::task::spawn_blocking(move || volume_table::volume_table(&session))
        .await
        .map_err(|error| AppError::task_panicked("volume table", error))?;
    save_numbers(state, image).await;
    Ok(table)
}

/// Saves the numbers `image` gave since the last save, when the active case
/// holds it. A failed write is logged and tried again with the next save.
pub(crate) async fn save_numbers(state: &AppState, image: &Arc<EvidenceSession>) {
    let case_dir = {
        let active = state.active_case.lock().await;
        active
            .as_ref()
            .filter(|case| case.has_evidence(&image.id))
            .map(|case| case.dir.clone())
    };
    let Some(case_dir) = case_dir else {
        return;
    };
    let Some(numbers) = image.take_unsaved_volume_numbers() else {
        return;
    };
    let entry = match serde_json::to_string(&numbers) {
        Ok(value) => (numbers_key(&image.id), value),
        Err(error) => {
            tracing::warn!("volume numbers of {}: {error}", image.id);
            return;
        }
    };
    let image_id = image.id.clone();
    let written = tokio::task::spawn_blocking(move || {
        let ledger = case_ledger::open(&case_paths::ledger_path(&case_dir))?;
        case_ledger::settings_save(&ledger, &[entry])
    })
    .await;
    let failed = match written {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("{error:#}")),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = failed {
        tracing::warn!("volume numbers of {image_id} not saved: {error}");
        image.mark_volume_numbers_unsaved();
    }
}

/// One volume of an evidence item, as the desktop shows it.
#[derive(Debug, Clone, Serialize)]
pub struct VolumeView {
    /// `N` of `p<N>`.
    pub number: u32,
    /// `p<N>`.
    pub name: String,
    pub node_id: String,
    pub volume_key: String,
    pub role: VolumeRole,
    /// `ext4`, `lvm`, `apfs`, `apfscontainer`, `bitlocker`, …
    pub filesystem: String,
    pub size: u64,
    pub title: Option<String>,
    pub container: Option<u32>,
    pub member_of: Option<u32>,
    pub browsable: bool,
    pub indexed: bool,
}

impl From<&TableVolume> for VolumeView {
    fn from(volume: &TableVolume) -> Self {
        Self {
            number: volume.number,
            name: volume.name().to_owned(),
            node_id: volume.node.id.clone(),
            volume_key: volume.volume_key.clone(),
            role: volume.role,
            filesystem: volume.filesystem(),
            size: volume.size,
            title: volume.title.clone(),
            container: volume.container,
            member_of: volume.member_of,
            browsable: volume.browsable(),
            indexed: volume.indexed(),
        }
    }
}

/// The volume table of a loaded evidence item.
pub async fn fs_volumes(
    state: &crate::host::State<'_, AppState>,
    image_id: &ImageId,
) -> Result<Vec<VolumeView>, AppError> {
    let image = crate::app::access::loaded_image_app_error(state, image_id).await?;
    let table = table_and_save(state, &image).await?;
    Ok(table.volumes().iter().map(VolumeView::from).collect())
}
