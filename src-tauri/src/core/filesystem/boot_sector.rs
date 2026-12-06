//! The filesystem parameters a FAT, exFAT or NTFS boot sector records, read
//! from the copy the volume's reader uses: the primary, the backup it turns to
//! while the primary is invalid, or one it rebuilt from the volume.
//!
//! Values are the stored fields, as examiners read them in the BIOS parameter
//! block. The few derived ones (cluster size, cluster count, where the root
//! directory and the data area begin) are computed as the readers compute
//! them. Sectors inside a volume are numbered from its first sector, in the
//! boot sector's own sector size.

use std::sync::Arc;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::core::common::error::Failure;
use crate::core::evidence::image::{DiskImage, Partition};
use crate::core::evidence::partitions::PartitionKind;
use crate::core::filesystem::evidence_session::EvidenceSession;
use crate::core::filesystem::volumes::{exfat, fat, fat_names};

pub(crate) const BOOT_SECTOR_LEN: usize = 512;

/// Which copy of the boot sector a volume reader uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BootSectorCopy {
    /// The volume's first sector.
    Primary,
    /// The backup copy the reader turns to while the primary is invalid.
    Backup,
    /// Rebuilt from the volume's other structures: no stored copy is valid.
    Reconstructed,
}

/// A boot sector as a volume reader found it.
#[derive(Clone, Debug)]
pub(crate) struct FoundBootSector {
    pub(crate) copy: BootSectorCopy,
    /// The copy's sector in the volume; `None` for a rebuilt one.
    pub(crate) sector: Option<u64>,
    pub(crate) bytes: [u8; BOOT_SECTOR_LEN],
}

impl FoundBootSector {
    pub(crate) fn primary(bytes: [u8; BOOT_SECTOR_LEN]) -> Self {
        Self {
            copy: BootSectorCopy::Primary,
            sector: Some(0),
            bytes,
        }
    }
}

/// The parameters of the boot sector a volume is read through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootSector {
    pub copy: BootSectorCopy,
    /// The copy's sector in the volume; `None` for a rebuilt one.
    pub sector: Option<u64>,
    #[serde(flatten)]
    pub parameters: BootParameters,
}

/// The fields of each filesystem's boot sector, tagged with the filesystem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "filesystem", rename_all = "lowercase")]
pub enum BootParameters {
    Fat12(FatBootParameters),
    Fat16(FatBootParameters),
    Fat32(FatBootParameters),
    Exfat(ExfatBootParameters),
    Ntfs(NtfsBootParameters),
}

/// A FAT12/16/32 BIOS parameter block and its extended boot record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FatBootParameters {
    pub oem_name: Option<String>,
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u8,
    pub cluster_size: u32,
    pub reserved_sectors: u16,
    pub fat_count: u8,
    pub sectors_per_fat: u32,
    /// Entries of the fixed root directory region; `None` on FAT32.
    pub root_entry_count: Option<u16>,
    pub total_sectors: u32,
    pub hidden_sectors: u32,
    pub media_descriptor: u8,
    /// FAT32: the root directory's first cluster.
    pub root_directory_cluster: Option<u32>,
    /// The root directory's first sector in the volume: the fixed region of
    /// FAT12/16, the first cluster of FAT32's.
    pub root_directory_sector: Option<u64>,
    /// The first sector of the data area (cluster 2) in the volume.
    pub data_start_sector: u64,
    pub cluster_count: u64,
    /// FAT32: the sector of the FSInfo structure in the volume.
    pub fs_info_sector: Option<u16>,
    /// FAT32: the sector of the backup boot sector in the volume.
    pub backup_boot_sector: Option<u16>,
    /// `XXXX-XXXX`; present with an extended boot signature.
    pub volume_serial: Option<String>,
    pub volume_label: Option<String>,
    pub file_system_type: Option<String>,
}

/// An exFAT main boot sector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExfatBootParameters {
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub cluster_size: u64,
    pub fat_count: u8,
    /// The first sector of the first FAT in the volume.
    pub fat_offset: u32,
    pub sectors_per_fat: u32,
    /// The first sector of the cluster heap (cluster 2) in the volume.
    pub cluster_heap_offset: u32,
    pub cluster_count: u32,
    pub root_directory_cluster: u32,
    /// The root directory's first sector in the volume.
    pub root_directory_sector: Option<u64>,
    pub total_sectors: u64,
    /// Sectors of the media before the volume as the boot sector records
    /// them; zero means the field is not used.
    pub partition_offset: u64,
    /// `XXXX-XXXX`.
    pub volume_serial: String,
    /// `major.minor`, such as `1.00`.
    pub revision: String,
    pub volume_flags: u16,
    /// `None` when the boot sector records no figure (`0xFF`).
    pub percent_in_use: Option<u8>,
}

/// An NTFS BIOS parameter block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NtfsBootParameters {
    pub oem_name: Option<String>,
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u32,
    pub cluster_size: u32,
    pub total_sectors: u64,
    pub hidden_sectors: u32,
    pub media_descriptor: u8,
    pub mft_cluster: u64,
    pub mft_mirror_cluster: u64,
    pub file_record_size: u32,
    pub index_record_size: u32,
    /// 16 uppercase hexadecimal digits.
    pub volume_serial: String,
}

/// The boot sector parameters of volume `volume_key` (`part:N`), read from the
/// copy its FAT, exFAT or NTFS reader uses. `None` for other filesystems and
/// volume keys, member devices of a multi-device filesystem and sessions
/// without source bytes. Fails when the reader finds no usable copy, or when
/// reading one met unreadable source sectors.
pub fn read(session: &Arc<EvidenceSession>, volume_key: &str) -> Result<Option<BootSector>> {
    let Some(partition_id) = volume_key
        .strip_prefix("part:")
        .and_then(|id| id.parse::<u8>().ok())
    else {
        return Ok(None);
    };
    let session = session.filesystem_session(volume_key);
    if session.is_index_only() {
        return Ok(None);
    }
    let image = session.disk_image();
    let Some(partition) = image
        .partitions
        .iter()
        .find(|partition| partition.id == partition_id && partition.opens_volume())
    else {
        return Ok(None);
    };
    let (found, faults) = image.collect_read_faults(|| find(image, partition));
    let Some(boot) = found? else {
        return Ok(None);
    };
    anyhow::ensure!(
        !faults.read_faults_detected,
        Failure::corrupt(format!(
            "reading the boot sector of {volume_key} met {} zero-filled bytes of unreadable source sectors",
            faults.synthetic_bytes
        ))
    );
    Ok(Some(boot))
}

fn find(image: &Arc<DiskImage>, partition: &Partition) -> Result<Option<BootSector>> {
    let sector_size = image.sector_size as u64;
    let base_offset = partition
        .start_lba
        .checked_mul(sector_size)
        .context(Failure::corrupt("partition offset overflow"))?;
    let length_bytes = partition
        .length_lba
        .checked_mul(sector_size)
        .context(Failure::corrupt("partition length overflow"))?;
    let (found, parameters) = match partition.kind {
        PartitionKind::Fat12 | PartitionKind::Fat16 | PartitionKind::Fat32 => {
            let found = fat::effective_boot_sector(image, base_offset, length_bytes)?;
            let parameters = fat_parameters(&found.bytes).map(match partition.kind {
                PartitionKind::Fat12 => BootParameters::Fat12,
                PartitionKind::Fat16 => BootParameters::Fat16,
                _ => BootParameters::Fat32,
            });
            (found, parameters)
        }
        PartitionKind::ExFat => {
            let found = exfat::effective_boot_sector(image, base_offset, length_bytes)?;
            let parameters = exfat_parameters(&found.bytes).map(BootParameters::Exfat);
            (found, parameters)
        }
        PartitionKind::Ntfs => {
            let found = FoundBootSector::primary(
                image
                    .read_range(base_offset, BOOT_SECTOR_LEN)?
                    .try_into()
                    .map_err(|_| {
                        anyhow::anyhow!(Failure::corrupt("NTFS boot sector read short"))
                    })?,
            );
            let parameters = ntfs_parameters(&found.bytes).map(BootParameters::Ntfs);
            (found, parameters)
        }
        _ => return Ok(None),
    };
    let parameters = parameters.with_context(|| {
        Failure::corrupt(format!(
            "{:?} boot sector holds no valid sector or cluster size",
            partition.kind
        ))
    })?;
    Ok(Some(BootSector {
        copy: found.copy,
        sector: found.sector,
        parameters,
    }))
}

/// The fields of a FAT12/16/32 boot sector, or `None` when its sector and
/// cluster sizes are not ones a FAT reader accepts. FAT32's layout is told by
/// the 16-bit FAT size and root entry count both being zero.
pub(crate) fn fat_parameters(boot: &[u8; BOOT_SECTOR_LEN]) -> Option<FatBootParameters> {
    let bytes_per_sector = u16_at(boot, 11);
    let sectors_per_cluster = boot[13];
    if !matches!(
        bytes_per_sector,
        512 | 1024 | 2048 | 4096 | 8192 | 16384 | 32768
    ) || !sectors_per_cluster.is_power_of_two()
    {
        return None;
    }
    let reserved_sectors = u16_at(boot, 14);
    let fat_count = boot[16];
    let root_entry_count = u16_at(boot, 17);
    let total_sectors = match u16_at(boot, 19) {
        0 => u32_at(boot, 32),
        sectors => u32::from(sectors),
    };
    let sectors_per_fat = match u16_at(boot, 22) {
        0 => u32_at(boot, 36),
        sectors => u32::from(sectors),
    };
    let fat32 = u16_at(boot, 22) == 0 && root_entry_count == 0;
    let root_region =
        u64::from(reserved_sectors) + u64::from(fat_count) * u64::from(sectors_per_fat);
    let data_start_sector =
        root_region + (u64::from(root_entry_count) * 32).div_ceil(u64::from(bytes_per_sector));
    let root_directory_cluster = fat32.then(|| u32_at(boot, 44));
    let root_directory_sector = match root_directory_cluster {
        None => Some(root_region),
        Some(cluster) => (cluster >= 2)
            .then(|| data_start_sector + (u64::from(cluster) - 2) * u64::from(sectors_per_cluster)),
    };
    // The extended boot record: a serial number from signature 0x28 on, the
    // label and type name with 0x29.
    let record = if fat32 { 66 } else { 38 };
    let signature = boot[record];
    let named = |range: std::ops::Range<usize>, decode: fn(&[u8]) -> String| {
        (signature == 0x29)
            .then(|| decode(&boot[range]))
            .and_then(trimmed)
    };
    Some(FatBootParameters {
        oem_name: trimmed(ascii(&boot[3..11])),
        bytes_per_sector,
        sectors_per_cluster,
        cluster_size: u32::from(bytes_per_sector) * u32::from(sectors_per_cluster),
        reserved_sectors,
        fat_count,
        sectors_per_fat,
        root_entry_count: (!fat32).then_some(root_entry_count),
        total_sectors,
        hidden_sectors: u32_at(boot, 28),
        media_descriptor: boot[21],
        root_directory_cluster,
        root_directory_sector,
        data_start_sector,
        cluster_count: u64::from(total_sectors).saturating_sub(data_start_sector)
            / u64::from(sectors_per_cluster),
        fs_info_sector: fat32.then(|| u16_at(boot, 48)),
        backup_boot_sector: fat32.then(|| u16_at(boot, 50)),
        volume_serial: matches!(signature, 0x28 | 0x29)
            .then(|| serial_text(u32_at(boot, record + 1))),
        volume_label: named(record + 5..record + 16, fat_names::decode),
        file_system_type: named(record + 16..record + 24, ascii),
    })
}

/// The fields of an exFAT main boot sector, or `None` without the `EXFAT`
/// name or with sector and cluster sizes the format does not allow.
pub(crate) fn exfat_parameters(boot: &[u8; BOOT_SECTOR_LEN]) -> Option<ExfatBootParameters> {
    let bytes_per_sector_shift = boot[108];
    let sectors_per_cluster_shift = boot[109];
    if &boot[3..11] != b"EXFAT   "
        || !(9..=12).contains(&bytes_per_sector_shift)
        || sectors_per_cluster_shift > 25 - bytes_per_sector_shift
    {
        return None;
    }
    let sectors_per_cluster = 1u32 << sectors_per_cluster_shift;
    let cluster_heap_offset = u32_at(boot, 88);
    let root_directory_cluster = u32_at(boot, 96);
    Some(ExfatBootParameters {
        bytes_per_sector: 1 << bytes_per_sector_shift,
        sectors_per_cluster,
        cluster_size: 1 << (bytes_per_sector_shift + sectors_per_cluster_shift),
        fat_count: boot[110],
        fat_offset: u32_at(boot, 80),
        sectors_per_fat: u32_at(boot, 84),
        cluster_heap_offset,
        cluster_count: u32_at(boot, 92),
        root_directory_cluster,
        root_directory_sector: (root_directory_cluster >= 2).then(|| {
            u64::from(cluster_heap_offset)
                + (u64::from(root_directory_cluster) - 2) * u64::from(sectors_per_cluster)
        }),
        total_sectors: u64_at(boot, 72),
        partition_offset: u64_at(boot, 64),
        volume_serial: serial_text(u32_at(boot, 100)),
        revision: format!("{}.{:02}", boot[105], boot[104]),
        volume_flags: u16_at(boot, 106),
        percent_in_use: (boot[112] != 0xFF).then_some(boot[112]),
    })
}

/// The fields of an NTFS boot sector, or `None` where the NTFS reader would
/// refuse it: no `0x55AA` signature, or sector, cluster or record sizes it
/// does not accept. Above 128, the sectors per cluster byte is a negated
/// power of two, as for clusters over 64 KiB; a record size byte is a cluster
/// count when positive and a negated power of two of bytes otherwise.
pub(crate) fn ntfs_parameters(boot: &[u8; BOOT_SECTOR_LEN]) -> Option<NtfsBootParameters> {
    let bytes_per_sector = u16_at(boot, 11);
    if boot[510..512] != [0x55, 0xAA]
        || !(512..=4096).contains(&bytes_per_sector)
        || !bytes_per_sector.is_power_of_two()
    {
        return None;
    }
    let sectors_per_cluster = match boot[13] {
        value @ 0..=128 => value.is_power_of_two().then_some(u32::from(value))?,
        value => {
            let exponent = 256 - u32::from(value);
            (exponent <= 12).then(|| 1 << exponent)?
        }
    };
    let cluster_size = sectors_per_cluster * u32::from(bytes_per_sector);
    if !(512..=2 * 1024 * 1024).contains(&cluster_size) {
        return None;
    }
    let record_size = |offset: usize| {
        let size = i8::from_le_bytes([boot[offset]]);
        let magnitude = u32::from(size.unsigned_abs());
        if size > 0 {
            cluster_size.checked_mul(magnitude)
        } else {
            (10..=12).contains(&magnitude).then(|| 1 << magnitude)
        }
    };
    Some(NtfsBootParameters {
        oem_name: trimmed(ascii(&boot[3..11])),
        bytes_per_sector,
        sectors_per_cluster,
        cluster_size,
        total_sectors: u64_at(boot, 40),
        hidden_sectors: u32_at(boot, 28),
        media_descriptor: boot[21],
        mft_cluster: u64_at(boot, 48),
        mft_mirror_cluster: u64_at(boot, 56),
        file_record_size: record_size(64)?,
        index_record_size: record_size(68)?,
        volume_serial: format!("{:016X}", u64_at(boot, 72)),
    })
}

fn u16_at(boot: &[u8; BOOT_SECTOR_LEN], offset: usize) -> u16 {
    u16::from_le_bytes([boot[offset], boot[offset + 1]])
}

fn u32_at(boot: &[u8; BOOT_SECTOR_LEN], offset: usize) -> u32 {
    u32::from_le_bytes([
        boot[offset],
        boot[offset + 1],
        boot[offset + 2],
        boot[offset + 3],
    ])
}

fn u64_at(boot: &[u8; BOOT_SECTOR_LEN], offset: usize) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&boot[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

/// A serial number as Windows prints it.
fn serial_text(serial: u32) -> String {
    format!("{:04X}-{:04X}", serial >> 16, serial & 0xFFFF)
}

fn ascii(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Text without the spaces and NULs that pad its field; `None` when nothing
/// else is left.
fn trimmed(text: String) -> Option<String> {
    let text = text.trim_end_matches([' ', '\0']);
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
#[path = "boot_sector_tests.rs"]
mod tests;
