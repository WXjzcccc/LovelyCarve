//! The text form of `evidence show`: the evidence with its logical sector
//! size, its partition table, then its acquisition metadata.
use serde_json::{Map, Value};

use crate::cli::{output, render};

/// Sources read as files and directories rather than addressed in sectors.
const LOGICAL_FORMATS: [&str; 6] = ["folder", "tar", "zip", "sevenz", "ad1", "docker"];
/// Sources whose partitions are addressed in bytes.
const BYTE_ADDRESSED_FORMATS: [&str; 3] = ["firmware", "xiaomi_firmware", "android_backup"];

/// EWF acquisition metadata in the order examiners read it.
const ACQUISITION: [(&str, &str); 17] = [
    ("案件编号", "caseNumber"),
    ("证据编号", "evidenceNumber"),
    ("检验人", "examinerName"),
    ("采集时间", "acquiryDate"),
    ("设备型号", "model"),
    ("序列号", "serialNumber"),
    ("描述", "description"),
    ("备注", "notes"),
    ("采集格式", "format"),
    ("介质类型", "mediaType"),
    ("压缩方式", "compression"),
    ("分段数", "segmentCount"),
    ("系统时间", "systemDate"),
    ("采集系统", "acquiryOperatingSystem"),
    ("采集软件版本", "acquirySoftwareVersion"),
    ("存储的 MD5", "storedMd5"),
    ("存储的 SHA1", "storedSha1"),
];

/// Where an image read from other evidence or an archive comes from, shown
/// as an outline below the rest.
const ORIGINS: [(&str, &str); 4] = [
    ("光盘", "opticalDisc"),
    ("iOS 备份", "iosBackup"),
    ("卷影副本", "shadowCopy"),
    ("检材内的镜像", "nested"),
];

pub fn render(value: &Value) -> String {
    let mut out = render::fields(&facts(value), "");
    let partitions = value["partitions"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if !partitions.is_empty() {
        out.push('\n');
        out.push_str(&partition_table(value, partitions));
    }
    let acquisition = acquisition(&value["ewf"]);
    if !acquisition.is_empty() {
        out.push_str(&format!("\n{}\n", output::bold("采集信息")));
        out.push_str(&render::fields(&acquisition, "  "));
    }
    for (label, key) in ORIGINS {
        if value[key].is_object() {
            let mut origin = Map::new();
            origin.insert(label.to_owned(), value[key].clone());
            out.push('\n');
            out.push_str(&render::outline(&Value::Object(origin)));
        }
    }
    out
}

fn facts(value: &Value) -> Vec<(&'static str, String)> {
    let format = value["sourceFormat"].as_str().unwrap_or_default();
    let index_only = value["indexOnly"] == true;
    let logical = LOGICAL_FORMATS.contains(&format) || value["iosBackup"].is_object();
    let mut rows = vec![
        ("检材", render::cell(&value["address"])),
        ("检材路径", render::cell(&value["path"])),
        ("格式", render::cell(&value["sourceFormat"])),
    ];
    if let Some(size) = value["sizeBytes"].as_u64() {
        rows.push(("逻辑大小", bytes(size)));
    }
    if let Some(on_disk) = value["onDiskBytes"]
        .as_u64()
        .filter(|on_disk| value["sizeBytes"] != *on_disk)
    {
        rows.push(("实际占用", bytes(on_disk)));
    }
    if let Some(sector_size) = value["sectorSize"]
        .as_u64()
        .filter(|size| *size > 0 && !logical && !index_only)
    {
        let label = if value["opticalDisc"].is_object() || BYTE_ADDRESSED_FORMATS.contains(&format)
        {
            "寻址单位"
        } else {
            "逻辑扇区大小"
        };
        rows.push((label, format!("{sector_size} 字节")));
    }
    for (label, key) in [("分区表", "tableScheme"), ("磁盘标识", "diskId")] {
        if !value[key].is_null() {
            rows.push((label, render::cell(&value[key])));
        }
    }
    if !logical && !index_only {
        rows.push(("分区数", render::cell(&value["partitionCount"])));
    }
    if value["rawReadMode"] == "force" {
        rows.push(("RAW 读取模式", "force".to_owned()));
    }
    if index_only {
        rows.push(("离线索引", "源镜像不可用".to_owned()));
    }
    rows.push(("案件", render::cell(&value["inCase"])));
    rows.push(("ID", render::cell(&value["id"])));
    rows
}

fn bytes(count: u64) -> String {
    if count < 1024 {
        format!("{count} 字节")
    } else {
        format!("{count} 字节（{}）", render::human_size(count))
    }
}

/// One row per partition with its first and last sector; the unlock, member
/// and GUID columns only where a partition has them.
fn partition_table(value: &Value, partitions: &[Value]) -> String {
    let sector_size = value["sectorSize"].as_u64().unwrap_or(0);
    let in_bytes = sector_size == 1;
    let unlocked: Vec<(u64, String)> = value["unlockedPartitions"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| Some((item["id"].as_u64()?, render::cell(&item["scheme"]))))
                .collect()
        })
        .unwrap_or_default();
    let members = partitions
        .iter()
        .any(|partition| !partition["memberOf"].is_null());
    let guids = partitions
        .iter()
        .any(|partition| !partition["uniqueGuid"].is_null());
    let mut header: Vec<String> = [
        "分区",
        "类型",
        if in_bytes {
            "起始字节"
        } else {
            "起始扇区"
        },
        if in_bytes {
            "结束字节"
        } else {
            "结束扇区"
        },
        if in_bytes { "字节数" } else { "扇区数" },
        "大小",
        "名称",
    ]
    .map(str::to_owned)
    .into();
    for (shown, title) in [
        (!unlocked.is_empty(), "解锁"),
        (members, "成员"),
        (guids, "GUID"),
    ] {
        if shown {
            header.push(title.to_owned());
        }
    }
    let rows = partitions
        .iter()
        .map(|partition| {
            let start = partition["startLba"].as_u64();
            let length = partition["lengthLba"].as_u64();
            let mut row = vec![
                render::cell(&partition["id"]),
                render::cell(&partition["kind"]),
                render::cell(&partition["startLba"]),
                match (start, length) {
                    (Some(start), Some(length)) if length > 0 => {
                        start.saturating_add(length - 1).to_string()
                    }
                    _ => "-".to_owned(),
                },
                render::cell(&partition["lengthLba"]),
                match length {
                    Some(length) if sector_size > 0 => {
                        render::human_size(length.saturating_mul(sector_size))
                    }
                    _ => "-".to_owned(),
                },
                render::cell(&partition["label"]),
            ];
            if !unlocked.is_empty() {
                let id = partition["id"].as_u64();
                row.push(
                    unlocked
                        .iter()
                        .find(|(number, _)| Some(*number) == id)
                        .map_or_else(|| "-".to_owned(), |(_, scheme)| scheme.clone()),
                );
            }
            if members {
                row.push(
                    partition["memberOf"]
                        .as_u64()
                        .map_or_else(|| "-".to_owned(), |primary| format!("分区 {primary}")),
                );
            }
            if guids {
                row.push(render::cell(&partition["uniqueGuid"]));
            }
            row
        })
        .collect();
    render::table_rows(header, rows)
}

fn acquisition(ewf: &Value) -> Vec<(&'static str, String)> {
    ACQUISITION
        .iter()
        .filter_map(|(label, key)| {
            let field = &ewf[*key];
            if field.is_null() || *field == "" {
                return None;
            }
            let shown = match *key {
                "acquiryDate" | "systemDate" => date(field, &ewf[format!("{key}Parsed")]),
                _ => render::cell(field),
            };
            Some((*label, shown))
        })
        .collect()
}

/// A header date read in the time basis it was recorded in.
fn date(raw: &Value, parsed: &Value) -> String {
    let display = parsed["display"].as_str().map(output::sanitize);
    match (display, parsed["timeBasis"].as_str()) {
        (Some(display), Some("local")) => format!("{display}（采集机本地时间，时区未记录）"),
        (Some(display), Some("unix")) => format!("{display}（Unix 时间，按 UTC 显示）"),
        _ => render::cell(raw),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn evidence_reads_with_its_sector_size_and_partition_table() {
        let value = json!({
            "address": "/usb", "alias": "usb", "path": "D:\\evidence\\usb.img", "sourceFormat": "raw",
            "sizeBytes": 69_206_016u64, "onDiskBytes": 69_206_016u64, "sectorSize": 512,
            "tableScheme": "gpt", "diskId": "08E565A5-6517-46FE-BAA5-65133E86DD5A",
            "partitionCount": 1, "inCase": false, "indexOnly": false, "rawReadMode": "strict",
            "id": "image-1", "ewf": null, "unlockedPartitions": [],
            "partitions": [{"id": 0, "kind": "fat32", "startLba": 2048, "lengthLba": 131_072,
                "label": "Basic data partition", "uniqueGuid": "AEEBB211-756C-4905-9149-8C932576E092"}],
        });
        assert_eq!(
            render(&value),
            "检材          /usb\n\
             检材路径      D:\\evidence\\usb.img\n\
             格式          raw\n\
             逻辑大小      69206016 字节（66.0 MiB）\n\
             逻辑扇区大小  512 字节\n\
             分区表        gpt\n\
             磁盘标识      08E565A5-6517-46FE-BAA5-65133E86DD5A\n\
             分区数        1\n\
             案件          否\n\
             ID            image-1\n\
             \n\
             分区  类型   起始扇区  结束扇区  扇区数  大小      名称                  GUID\n\
             0     fat32  2048      133119    131072  64.0 MiB  Basic data partition  AEEBB211-756C-4905-9149-8C932576E092\n"
        );
    }

    #[test]
    fn acquisition_metadata_and_unlocked_partitions_have_their_labels() {
        let value = json!({
            "address": "/disk", "path": "D:\\evidence\\disk.E01", "sourceFormat": "ewf",
            "sizeBytes": 512, "onDiskBytes": 200, "sectorSize": 512, "tableScheme": "mbr",
            "diskId": null, "partitionCount": 1, "inCase": true, "indexOnly": false, "id": "image-2",
            "unlockedPartitions": [{"id": 1, "scheme": "bitlocker"}],
            "partitions": [{"id": 1, "kind": "ntfs", "startLba": 0, "lengthLba": 1, "label": null,
                "uniqueGuid": null}],
            "ewf": {"caseNumber": "2026-01", "examinerName": "", "acquiryDate": "2026 1 2 3 4 5",
                "acquiryDateParsed": {"display": "2026-01-02 03:04:05", "timeBasis": "local"},
                "segmentCount": 2, "storedMd5": "abc"},
        });
        assert_eq!(
            render(&value),
            "检材          /disk\n\
             检材路径      D:\\evidence\\disk.E01\n\
             格式          ewf\n\
             逻辑大小      512 字节\n\
             实际占用      200 字节\n\
             逻辑扇区大小  512 字节\n\
             分区表        mbr\n\
             分区数        1\n\
             案件          是\n\
             ID            image-2\n\
             \n\
             分区  类型  起始扇区  结束扇区  扇区数  大小   名称  解锁\n\
             1     ntfs  0         0         1       512 B  -     bitlocker\n\
             \n采集信息\n\
             \x20 案件编号    2026-01\n\
             \x20 采集时间    2026-01-02 03:04:05（采集机本地时间，时区未记录）\n\
             \x20 分段数      2\n\
             \x20 存储的 MD5  abc\n"
        );
    }

    #[test]
    fn logical_sources_have_no_sector_size_or_partition_count() {
        let value = json!({
            "address": "/home", "path": "D:\\evidence\\home", "sourceFormat": "folder",
            "sizeBytes": 0, "sectorSize": 512, "partitionCount": 0, "partitions": [],
            "inCase": false, "indexOnly": false, "id": "image-3",
        });
        assert_eq!(
            render(&value),
            "检材      /home\n\
             检材路径  D:\\evidence\\home\n\
             格式      folder\n\
             逻辑大小  0 字节\n\
             案件      否\n\
             ID        image-3\n"
        );
    }
}
