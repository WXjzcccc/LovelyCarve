//! Boot sectors built field by field, and volumes read through the copy their
//! reader picks.

use serde_json::json;

use super::*;
use crate::core::common::error::{code_of, ErrorCode};
use crate::core::evidence::image::BadRegion;
use crate::core::evidence::partitions::SectorSource;

fn put(boot: &mut [u8; BOOT_SECTOR_LEN], offset: usize, bytes: &[u8]) {
    boot[offset..offset + bytes.len()].copy_from_slice(bytes);
}

/// The boot sector of a FAT32 volume as Windows formats a 64 MiB USB drive:
/// 512-byte sectors and clusters, 38 reserved sectors, two FATs of 1009
/// sectors, 2048 sectors before the volume.
fn fat32_boot() -> [u8; BOOT_SECTOR_LEN] {
    let mut boot = [0; BOOT_SECTOR_LEN];
    put(&mut boot, 0, &[0xEB, 0x58, 0x90]);
    put(&mut boot, 3, b"MSDOS5.0");
    put(&mut boot, 11, &512u16.to_le_bytes());
    boot[13] = 1;
    put(&mut boot, 14, &38u16.to_le_bytes());
    boot[16] = 2;
    boot[21] = 0xF8;
    put(&mut boot, 28, &2048u32.to_le_bytes());
    put(&mut boot, 32, &131_072u32.to_le_bytes());
    put(&mut boot, 36, &1009u32.to_le_bytes());
    put(&mut boot, 44, &2u32.to_le_bytes());
    put(&mut boot, 48, &1u16.to_le_bytes());
    put(&mut boot, 50, &6u16.to_le_bytes());
    boot[66] = 0x29;
    put(&mut boot, 67, &0x736B_429Du32.to_le_bytes());
    put(&mut boot, 71, b"NO NAME    ");
    put(&mut boot, 82, b"FAT32   ");
    put(&mut boot, 510, &[0x55, 0xAA]);
    boot
}

fn exfat_boot() -> [u8; BOOT_SECTOR_LEN] {
    let mut boot = [0; BOOT_SECTOR_LEN];
    put(&mut boot, 0, &[0xEB, 0x76, 0x90]);
    put(&mut boot, 3, b"EXFAT   ");
    put(&mut boot, 64, &2048u64.to_le_bytes());
    put(&mut boot, 72, &4096u64.to_le_bytes());
    put(&mut boot, 80, &24u32.to_le_bytes());
    put(&mut boot, 84, &8u32.to_le_bytes());
    put(&mut boot, 88, &64u32.to_le_bytes());
    put(&mut boot, 92, &504u32.to_le_bytes());
    put(&mut boot, 96, &5u32.to_le_bytes());
    put(&mut boot, 100, &0xDEAD_BEEFu32.to_le_bytes());
    put(&mut boot, 104, &[0x00, 0x01]);
    boot[108] = 9;
    boot[109] = 3;
    boot[110] = 1;
    boot[112] = 7;
    put(&mut boot, 510, &[0x55, 0xAA]);
    boot
}

fn ntfs_boot() -> [u8; BOOT_SECTOR_LEN] {
    let mut boot = [0; BOOT_SECTOR_LEN];
    put(&mut boot, 0, &[0xEB, 0x52, 0x90]);
    put(&mut boot, 3, b"NTFS    ");
    put(&mut boot, 11, &512u16.to_le_bytes());
    boot[13] = 8;
    boot[21] = 0xF8;
    put(&mut boot, 28, &206_848u32.to_le_bytes());
    put(&mut boot, 40, &419_428_351u64.to_le_bytes());
    put(&mut boot, 48, &786_432u64.to_le_bytes());
    put(&mut boot, 56, &2u64.to_le_bytes());
    boot[64] = 0xF6;
    boot[68] = 1;
    put(&mut boot, 72, &0x0123_4567_89AB_CDEFu64.to_le_bytes());
    put(&mut boot, 510, &[0x55, 0xAA]);
    boot
}

#[test]
fn fat32_fields_read_as_stored() {
    assert_eq!(
        fat_parameters(&fat32_boot()),
        Some(FatBootParameters {
            oem_name: Some("MSDOS5.0".into()),
            bytes_per_sector: 512,
            sectors_per_cluster: 1,
            cluster_size: 512,
            reserved_sectors: 38,
            fat_count: 2,
            sectors_per_fat: 1009,
            root_entry_count: None,
            total_sectors: 131_072,
            hidden_sectors: 2048,
            media_descriptor: 0xF8,
            root_directory_cluster: Some(2),
            root_directory_sector: Some(2056),
            data_start_sector: 2056,
            cluster_count: 129_016,
            fs_info_sector: Some(1),
            backup_boot_sector: Some(6),
            volume_serial: Some("736B-429D".into()),
            volume_label: Some("NO NAME".into()),
            file_system_type: Some("FAT32".into()),
        })
    );
}

#[test]
fn fat16_root_directory_is_a_fixed_region() {
    let mut boot = [0; BOOT_SECTOR_LEN];
    put(&mut boot, 3, b"mkfs.fat");
    put(&mut boot, 11, &512u16.to_le_bytes());
    boot[13] = 4;
    put(&mut boot, 14, &4u16.to_le_bytes());
    boot[16] = 2;
    put(&mut boot, 17, &512u16.to_le_bytes());
    put(&mut boot, 19, &40_960u16.to_le_bytes());
    boot[21] = 0xF8;
    put(&mut boot, 22, &40u16.to_le_bytes());
    put(&mut boot, 28, &63u32.to_le_bytes());
    // Signature 0x28 records the serial number only.
    boot[38] = 0x28;
    put(&mut boot, 39, &0x1234_ABCDu32.to_le_bytes());
    put(&mut boot, 43, b"NOT A LABEL");
    assert_eq!(
        fat_parameters(&boot),
        Some(FatBootParameters {
            oem_name: Some("mkfs.fat".into()),
            bytes_per_sector: 512,
            sectors_per_cluster: 4,
            cluster_size: 2048,
            reserved_sectors: 4,
            fat_count: 2,
            sectors_per_fat: 40,
            root_entry_count: Some(512),
            total_sectors: 40_960,
            hidden_sectors: 63,
            media_descriptor: 0xF8,
            root_directory_cluster: None,
            root_directory_sector: Some(84),
            data_start_sector: 116,
            cluster_count: 10_211,
            fs_info_sector: None,
            backup_boot_sector: None,
            volume_serial: Some("1234-ABCD".into()),
            volume_label: None,
            file_system_type: None,
        })
    );
}

#[test]
fn fat_sizes_a_reader_refuses_yield_nothing() {
    // 0 and 256 bytes per sector, 0 and 3 sectors per cluster.
    for (offset, bytes) in [
        (11, &[0u8, 0][..]),
        (11, &[0, 1][..]),
        (13, &[0][..]),
        (13, &[3][..]),
    ] {
        let mut boot = fat32_boot();
        put(&mut boot, offset, bytes);
        assert_eq!(fat_parameters(&boot), None, "offset {offset}");
    }
}

#[test]
fn exfat_fields_read_as_stored() {
    assert_eq!(
        exfat_parameters(&exfat_boot()),
        Some(ExfatBootParameters {
            bytes_per_sector: 512,
            sectors_per_cluster: 8,
            cluster_size: 4096,
            fat_count: 1,
            fat_offset: 24,
            sectors_per_fat: 8,
            cluster_heap_offset: 64,
            cluster_count: 504,
            root_directory_cluster: 5,
            root_directory_sector: Some(88),
            total_sectors: 4096,
            partition_offset: 2048,
            volume_serial: "DEAD-BEEF".into(),
            revision: "1.00".into(),
            volume_flags: 0,
            percent_in_use: Some(7),
        })
    );
    let mut unknown = exfat_boot();
    unknown[112] = 0xFF;
    assert_eq!(
        exfat_parameters(&unknown).and_then(|boot| boot.percent_in_use),
        None
    );
    let mut fat = exfat_boot();
    put(&mut fat, 3, b"MSDOS5.0");
    assert_eq!(exfat_parameters(&fat), None);
}

#[test]
fn ntfs_fields_read_as_stored() {
    assert_eq!(
        ntfs_parameters(&ntfs_boot()),
        Some(NtfsBootParameters {
            oem_name: Some("NTFS".into()),
            bytes_per_sector: 512,
            sectors_per_cluster: 8,
            cluster_size: 4096,
            total_sectors: 419_428_351,
            hidden_sectors: 206_848,
            media_descriptor: 0xF8,
            mft_cluster: 786_432,
            mft_mirror_cluster: 2,
            file_record_size: 1024,
            index_record_size: 4096,
            volume_serial: "0123456789ABCDEF".into(),
        })
    );
}

#[test]
fn ntfs_sizes_follow_the_reader() {
    // Above 128 the byte is a negated power of two: 0xF4 is 4096 sectors, a
    // 2 MiB cluster.
    let mut large = ntfs_boot();
    large[13] = 0xF4;
    assert_eq!(
        ntfs_parameters(&large).map(|boot| (
            boot.sectors_per_cluster,
            boot.cluster_size,
            boot.index_record_size
        )),
        Some((4096, 2 * 1024 * 1024, 2 * 1024 * 1024))
    );
    for (offset, byte) in [(13, 3), (13, 0xF3), (64, 0), (68, 0xF7), (510, 0)] {
        let mut boot = ntfs_boot();
        boot[offset] = byte;
        assert_eq!(ntfs_parameters(&boot), None, "offset {offset}");
    }
}

#[test]
fn boot_sectors_serialize_flat_with_their_filesystem() {
    let boot = BootSector {
        copy: BootSectorCopy::Backup,
        sector: Some(6),
        parameters: BootParameters::Fat32(fat_parameters(&fat32_boot()).expect("FAT32")),
    };
    let json = serde_json::to_value(&boot).unwrap();
    assert_eq!(
        [
            &json["copy"],
            &json["sector"],
            &json["filesystem"],
            &json["rootDirectoryCluster"],
            &json["sectorsPerCluster"],
            &json["rootEntryCount"],
        ],
        [
            &json!("backup"),
            &json!(6),
            &json!("fat32"),
            &json!(2),
            &json!(1),
            &json!(null)
        ]
    );
}

/// Sectors of a disk; reading `unreadable` gives zeroes and records them.
struct Disk {
    bytes: Vec<u8>,
    unreadable: Option<usize>,
}

impl SectorSource for Disk {
    fn read(&self, offset: u64, len: usize) -> anyhow::Result<Vec<u8>> {
        Ok(self.read_traced(offset, len)?.0)
    }

    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_traced(&self, offset: u64, len: usize) -> anyhow::Result<(Vec<u8>, Vec<BadRegion>)> {
        let end = (offset as usize).saturating_add(len).min(self.bytes.len());
        let start = (offset as usize).min(end);
        let mut bytes = self.bytes[start..end].to_vec();
        let mut faults = Vec::new();
        if let Some(sector) = self.unreadable {
            let (from, to) = ((sector * 512).max(start), (sector * 512 + 512).min(end));
            if from < to {
                bytes[from - start..to - start].fill(0);
                faults.push(BadRegion {
                    offset: from as u64,
                    len: (to - from) as u64,
                });
            }
        }
        Ok((bytes, faults))
    }
}

fn session(bytes: Vec<u8>, unreadable: Option<usize>, kind: PartitionKind) -> Arc<EvidenceSession> {
    let partition = Partition {
        id: 0,
        kind,
        start_lba: 0,
        length_lba: (bytes.len() / 512) as u64,
        label: None,
        unique_guid: None,
        amiga_geometry: None,
        member_of: None,
    };
    let source: Arc<dyn SectorSource + Send + Sync> = Arc::new(Disk { bytes, unreadable });
    let image = DiskImage::from_assembled("boot".into(), source, vec![partition], 512).unwrap();
    Arc::new(EvidenceSession::from(image))
}

/// A FAT32 volume of 100 sectors with its boot sector at sectors 0 and 6.
fn fat32_volume() -> Vec<u8> {
    let mut boot = fat32_boot();
    put(&mut boot, 14, &32u16.to_le_bytes());
    put(&mut boot, 28, &0u32.to_le_bytes());
    put(&mut boot, 32, &100u32.to_le_bytes());
    put(&mut boot, 36, &1u32.to_le_bytes());
    let mut bytes = vec![0; 100 * 512];
    bytes[..512].copy_from_slice(&boot);
    bytes[6 * 512..7 * 512].copy_from_slice(&boot);
    bytes
}

#[test]
fn volumes_report_the_copy_their_reader_uses() {
    let primary = read(
        &session(fat32_volume(), None, PartitionKind::Fat32),
        "part:0",
    )
    .unwrap()
    .expect("FAT32");
    assert_eq!(
        (primary.copy, primary.sector),
        (BootSectorCopy::Primary, Some(0))
    );
    // An unreadable backup does not matter while the primary is valid.
    assert_eq!(
        read(
            &session(fat32_volume(), Some(6), PartitionKind::Fat32),
            "part:0"
        )
        .unwrap(),
        Some(primary.clone())
    );

    let mut wiped = fat32_volume();
    wiped[..512].fill(0);
    assert_eq!(
        read(&session(wiped, None, PartitionKind::Fat32), "part:0").unwrap(),
        Some(BootSector {
            copy: BootSectorCopy::Backup,
            sector: Some(6),
            parameters: primary.parameters,
        })
    );

    let mut exfat = vec![0; 4096 * 512];
    exfat[12 * 512..13 * 512].copy_from_slice(&exfat_boot());
    let backup = read(&session(exfat, None, PartitionKind::ExFat), "part:0")
        .unwrap()
        .expect("exFAT");
    assert_eq!(
        (backup.copy, backup.sector, backup.parameters),
        (
            BootSectorCopy::Backup,
            Some(12),
            BootParameters::Exfat(exfat_parameters(&exfat_boot()).expect("exFAT"))
        )
    );

    let mut ntfs = vec![0; 16 * 512];
    ntfs[..512].copy_from_slice(&ntfs_boot());
    assert_eq!(
        read(&session(ntfs, None, PartitionKind::Ntfs), "part:0").unwrap(),
        Some(BootSector {
            copy: BootSectorCopy::Primary,
            sector: Some(0),
            parameters: BootParameters::Ntfs(ntfs_parameters(&ntfs_boot()).expect("NTFS")),
        })
    );
}

#[test]
fn other_volumes_have_no_boot_sector_parameters() {
    let volume = session(fat32_volume(), None, PartitionKind::Fat32);
    assert_eq!(read(&volume, "lvm:0:1").unwrap(), None);
    assert_eq!(read(&volume, "part:1").unwrap(), None);
    assert_eq!(read(&volume, "unsupported:0").unwrap(), None);
    let ext = session(fat32_volume(), None, PartitionKind::Ext4);
    assert_eq!(read(&ext, "part:0").unwrap(), None);
}

#[test]
fn boot_sectors_read_through_zero_filled_sectors_are_errors() {
    // The primary reads as zeroes, so the reader would take the backup: the
    // choice rests on synthesized bytes and yields no parameters.
    let error = read(
        &session(fat32_volume(), Some(0), PartitionKind::Fat32),
        "part:0",
    )
    .expect_err("synthesized primary");
    assert_eq!(code_of(&error), Some(ErrorCode::CorruptData));

    let mut wiped = fat32_volume();
    wiped[..512].fill(0);
    wiped[6 * 512..7 * 512].fill(0);
    let error =
        read(&session(wiped, None, PartitionKind::Fat32), "part:0").expect_err("no valid copy");
    assert_eq!(code_of(&error), Some(ErrorCode::CorruptData));
}
