//! What `stat` adds at a volume's root: the partition table entry the volume
//! lies in, and the parameters of the boot sector its reader uses.
use serde_json::{json, Value};

use crate::{
    cli::{exec::Exec, render, CliError},
    core::common::ids::{ImageId, VolumeKey},
};

/// Adds `partition` (with the `sectorSize` its sector numbers count) and
/// `bootSector` to the `stat` result of the root of `volume`. A boot sector
/// that cannot be read is reported in `bootSectorError` instead.
pub async fn describe(
    exec: &Exec,
    image_id: &ImageId,
    volume: &str,
    value: &mut Value,
) -> Result<(), CliError> {
    if let Some(number) = super::super::crypto::partition_number(volume) {
        let info = crate::commands::evidence::image::image_info(exec.state(), image_id.clone())
            .await
            .map_err(super::operation("image_info"))?;
        let info = serde_json::to_value(crate::cli::wire::Camel(info))?;
        let partition = info["partitions"].as_array().and_then(|partitions| {
            partitions
                .iter()
                .find(|partition| partition["id"] == number)
        });
        if let Some(partition) = partition {
            let mut partition = partition.clone();
            partition["sectorSize"] = info["sectorSize"].clone();
            value["partition"] = partition;
        }
    }
    match crate::commands::filesystem::filesystem_volume::fs_boot_sector(
        exec.state(),
        image_id.clone(),
        VolumeKey::new(volume),
    )
    .await
    {
        Ok(Some(boot)) => value["bootSector"] = serde_json::to_value(boot)?,
        Ok(None) => {}
        Err(error) => {
            value["bootSectorError"] = json!({"code": error.code, "message": error.message});
        }
    }
    Ok(())
}

/// How a boot sector field reads.
#[derive(Clone, Copy)]
enum Shown {
    Plain,
    Bytes,
    Hex2,
    Hex4,
    Percent,
}

/// The boot sector fields of every filesystem in reading order; each result
/// holds those of its own filesystem. Sector numbers count from the volume's
/// first sector.
const BOOT_FIELDS: &[(&str, &str, Shown)] = &[
    ("文件系统", "filesystem", Shown::Plain),
    ("OEM 名称", "oemName", Shown::Plain),
    ("每扇区字节数", "bytesPerSector", Shown::Plain),
    ("每簇扇区数", "sectorsPerCluster", Shown::Plain),
    ("簇大小", "clusterSize", Shown::Bytes),
    ("保留扇区数", "reservedSectors", Shown::Plain),
    ("FAT 表数量", "fatCount", Shown::Plain),
    ("FAT 起始扇区（卷内）", "fatOffset", Shown::Plain),
    ("每 FAT 表扇区数", "sectorsPerFat", Shown::Plain),
    ("根目录项数", "rootEntryCount", Shown::Plain),
    ("总扇区数", "totalSectors", Shown::Plain),
    ("隐藏扇区数", "hiddenSectors", Shown::Plain),
    ("分区偏移扇区", "partitionOffset", Shown::Plain),
    ("介质描述符", "mediaDescriptor", Shown::Hex2),
    ("根目录起始簇号", "rootDirectoryCluster", Shown::Plain),
    (
        "根目录起始扇区（卷内）",
        "rootDirectorySector",
        Shown::Plain,
    ),
    ("数据区起始扇区（卷内）", "dataStartSector", Shown::Plain),
    ("簇堆起始扇区（卷内）", "clusterHeapOffset", Shown::Plain),
    ("簇数", "clusterCount", Shown::Plain),
    ("FSInfo 扇区号", "fsInfoSector", Shown::Plain),
    ("备份引导扇区号", "backupBootSector", Shown::Plain),
    ("$MFT 起始簇号", "mftCluster", Shown::Plain),
    ("$MFTMirr 起始簇号", "mftMirrorCluster", Shown::Plain),
    ("文件记录大小", "fileRecordSize", Shown::Bytes),
    ("索引记录大小", "indexRecordSize", Shown::Bytes),
    ("卷序列号", "volumeSerial", Shown::Plain),
    ("卷标", "volumeLabel", Shown::Plain),
    ("文件系统类型", "fileSystemType", Shown::Plain),
    ("文件系统版本", "revision", Shown::Plain),
    ("卷标志", "volumeFlags", Shown::Hex4),
    ("已用百分比", "percentInUse", Shown::Percent),
];

/// The `分区` and `引导扇区` blocks of a volume root's `stat`; empty for other
/// paths.
pub fn render(value: &Value) -> String {
    let heading = |title: &str| format!("\n{}\n", crate::cli::output::bold(title));
    let mut out = String::new();
    if value["partition"].is_object() {
        out.push_str(&heading("分区"));
        out.push_str(&render::fields(&partition_rows(&value["partition"]), "  "));
    }
    let boot = &value["bootSector"];
    let error = &value["bootSectorError"];
    if boot.is_object() || error.is_object() {
        out.push_str(&heading("引导扇区"));
        let mut rows = Vec::new();
        if error.is_object() {
            rows.push((
                "错误",
                format!(
                    "[{}] {}",
                    render::cell(&error["code"]),
                    render::cell(&error["message"])
                ),
            ));
        } else {
            rows.push(("来源", copy(boot)));
            for (label, key, shown) in BOOT_FIELDS {
                if let Some(text) = field(&boot[*key], *shown) {
                    rows.push((*label, text));
                }
            }
        }
        out.push_str(&render::fields(&rows, "  "));
    }
    out
}

fn partition_rows(partition: &Value) -> Vec<(&'static str, String)> {
    // Byte-addressed sources (firmware, CUE sheets) count bytes, not sectors.
    let in_bytes = partition["sectorSize"] == 1;
    let start = partition["startLba"].as_u64();
    let length = partition["lengthLba"].as_u64();
    let mut rows = vec![
        ("分区号", render::cell(&partition["id"])),
        ("类型", render::cell(&partition["kind"])),
        (
            if in_bytes {
                "起始字节"
            } else {
                "起始扇区"
            },
            render::cell(&partition["startLba"]),
        ),
        (
            if in_bytes {
                "结束字节"
            } else {
                "结束扇区"
            },
            match (start, length) {
                (Some(start), Some(length)) if length > 0 => {
                    start.saturating_add(length - 1).to_string()
                }
                _ => "-".to_owned(),
            },
        ),
        (
            if in_bytes { "字节数" } else { "扇区数" },
            render::cell(&partition["lengthLba"]),
        ),
    ];
    if !partition["label"].is_null() {
        rows.push(("名称", render::cell(&partition["label"])));
    }
    if !partition["uniqueGuid"].is_null() {
        rows.push(("GUID", render::cell(&partition["uniqueGuid"])));
    }
    rows
}

fn copy(boot: &Value) -> String {
    match boot["copy"].as_str() {
        Some("primary") => "主引导扇区".to_owned(),
        Some("backup") => format!("备份引导扇区（卷内扇区 {}）", render::cell(&boot["sector"])),
        Some("reconstructed") => "重建（没有有效的引导扇区副本）".to_owned(),
        _ => render::cell(&boot["copy"]),
    }
}

fn field(value: &Value, shown: Shown) -> Option<String> {
    if value.is_null() {
        return None;
    }
    Some(match (shown, value.as_u64()) {
        (Shown::Bytes, Some(bytes)) => format!("{bytes} 字节"),
        (Shown::Hex2, Some(byte)) => format!("0x{byte:02X}"),
        (Shown::Hex4, Some(word)) => format!("0x{word:04X}"),
        (Shown::Percent, Some(percent)) => format!("{percent}%"),
        _ => render::cell(value),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_roots_show_their_partition_and_boot_sector() {
        let value = json!({
            "partition": {"id": 0, "kind": "fat32", "startLba": 2048, "lengthLba": 131072,
                "label": "Basic data partition", "uniqueGuid": "AEEBB211-756C-4905-9149-8C932576E092",
                "sectorSize": 512},
            "bootSector": {"copy": "backup", "sector": 6, "filesystem": "fat32", "oemName": "MSDOS5.0",
                "bytesPerSector": 512, "sectorsPerCluster": 1, "clusterSize": 512, "reservedSectors": 38,
                "fatCount": 2, "sectorsPerFat": 1009, "rootEntryCount": null, "totalSectors": 131072,
                "hiddenSectors": 2048, "mediaDescriptor": 248, "rootDirectoryCluster": 2,
                "rootDirectorySector": 2056, "dataStartSector": 2056, "clusterCount": 129016,
                "fsInfoSector": 1, "backupBootSector": 6, "volumeSerial": "736B-429D",
                "volumeLabel": null, "fileSystemType": "FAT32"},
        });
        assert_eq!(
            render(&value),
            "\n分区\n\
             \x20 分区号    0\n\
             \x20 类型      fat32\n\
             \x20 起始扇区  2048\n\
             \x20 结束扇区  133119\n\
             \x20 扇区数    131072\n\
             \x20 名称      Basic data partition\n\
             \x20 GUID      AEEBB211-756C-4905-9149-8C932576E092\n\
             \n引导扇区\n\
             \x20 来源                    备份引导扇区（卷内扇区 6）\n\
             \x20 文件系统                fat32\n\
             \x20 OEM 名称                MSDOS5.0\n\
             \x20 每扇区字节数            512\n\
             \x20 每簇扇区数              1\n\
             \x20 簇大小                  512 字节\n\
             \x20 保留扇区数              38\n\
             \x20 FAT 表数量              2\n\
             \x20 每 FAT 表扇区数         1009\n\
             \x20 总扇区数                131072\n\
             \x20 隐藏扇区数              2048\n\
             \x20 介质描述符              0xF8\n\
             \x20 根目录起始簇号          2\n\
             \x20 根目录起始扇区（卷内）  2056\n\
             \x20 数据区起始扇区（卷内）  2056\n\
             \x20 簇数                    129016\n\
             \x20 FSInfo 扇区号           1\n\
             \x20 备份引导扇区号          6\n\
             \x20 卷序列号                736B-429D\n\
             \x20 文件系统类型            FAT32\n"
        );
        assert_eq!(
            render(&json!({"bootSectorError": {"code": "corruptData", "message": "bad"}})),
            "\n引导扇区\n  错误  [corruptData] bad\n"
        );
        assert_eq!(render(&json!({"path": "/ev/part:0/a"})), "");
    }
}
