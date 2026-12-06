//! The volumes of an evidence item and the boot sector parameters of one.

use crate::app::access::loaded_image_app_error;
use crate::app::error::AppError;
use crate::app::workflows::evidence::volumes::VolumeView;
use crate::core::common::ids::{ImageId, VolumeKey};
use crate::core::filesystem::boot_sector::{self, BootSector};
use crate::host::State;
use crate::state::AppState;

/// Every volume of a loaded evidence item, numbered as the evidence root
/// lists them (`p<N>`): the partition table's entries, then the logical
/// volumes, APFS volumes and snapshots their containers hold.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn fs_volumes(
    state: State<'_, AppState>,
    image_id: ImageId,
) -> Result<Vec<VolumeView>, AppError> {
    crate::app::workflows::evidence::volumes::fs_volumes(&state, &image_id).await
}

/// The parameters the boot sector of the FAT, exFAT or NTFS volume
/// `volume_key` (`part:N`) records, read from the copy its reader uses:
/// the primary, a backup or a rebuilt one. `None` for other volumes.
#[cfg_attr(feature = "desktop", tauri::command)]
pub async fn fs_boot_sector(
    state: State<'_, AppState>,
    image_id: ImageId,
    volume_key: VolumeKey,
) -> Result<Option<BootSector>, AppError> {
    let image = loaded_image_app_error(&state, &image_id).await?;
    tokio::task::spawn_blocking(move || {
        boot_sector::read(&image, &volume_key).map_err(AppError::from)
    })
    .await
    .map_err(|error| AppError::task_panicked("fs_boot_sector", error))?
}
