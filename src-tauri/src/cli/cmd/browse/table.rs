//! `volumes`: every volume of each evidence item side by side, as the volume
//! table numbers them, with what it holds, where it lies and what a system
//! mounts it as; and what a listing of the evidence root or of a container
//! adds to its entries.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::{
    cli::{
        addressing::{mounts_of, systems},
        exec::Exec,
        render,
        unreadable::{self, Unreadable},
        volume_names::VolumeNames,
        CliError, Output,
    },
    core::{
        analysis::identify::systems::DetectedSystem,
        casework::case::SnapshotInfo,
        common::ids::ImageId,
        evidence::partitions::PartitionKind,
        filesystem::{
            fs_all::ROOT_VOLUME_KEY,
            volume_identity,
            volume_table::{is_logical, TableVolume, VolumeRole, VolumeTable},
        },
    },
};

use super::{index_state, VolumesArgs};

fn operation(name: &'static str) -> impl Fn(crate::app::error::AppError) -> CliError {
    move |error| crate::cli::command_error(error).in_operation(name)
}

/// Every volume of each evidence item, with file system, mounts, encryption
/// and index state.
pub async fn volumes(exec: &Exec, args: VolumesArgs) -> Result<Output, CliError> {
    let evidence = match &args.alias {
        Some(alias) => vec![exec.resolve(alias.trim_start_matches('/')).await?],
        None => {
            let mut loaded = Vec::new();
            for item in exec.evidence().await? {
                loaded.push(exec.resolve(&item.alias).await?);
            }
            loaded
        }
    };
    let indexes = crate::commands::casework::case_snapshot::snapshot_list(exec.state())
        .await
        .map_err(operation("snapshot_list"))?;
    let mut rows = Vec::new();
    for item in &evidence {
        let image = exec.image(&item.image_id).await?;
        let index_of = |volume_key: &str| {
            indexes.iter().find(|index| {
                index.snapshot.image_id == item.image_id.as_str()
                    && index.snapshot.volume_key == volume_key
            })
        };
        let table = exec.volume_table(&item.image_id).await?;
        let names = VolumeNames::of_table(&table);
        if is_logical(&image) {
            let info =
                crate::commands::evidence::image::image_info(exec.state(), item.image_id.clone())
                    .await
                    .map_err(operation("image_info"))?;
            let mut row = json!({
                "path": format!("/{}", item.alias),
                "evidence": item.alias,
                "name": item.alias,
                "kind": serde_json::to_value(info.source_format)?,
                "size": info.size_bytes,
                "index": index_of(ROOT_VOLUME_KEY).map(index_state),
                "indexFiles": index_of(ROOT_VOLUME_KEY).map(|index| index.snapshot.entry_count),
                "id": ROOT_VOLUME_KEY,
            });
            add_unreadable(&mut row, &item.alias, &names, index_of(ROOT_VOLUME_KEY));
            rows.push(row);
            continue;
        }
        let systems = systems(exec, &item.image_id).await;
        let encryption = encryption(exec, &item.image_id, &table).await?;
        let identities = identities(&image, &table).await;
        for volume in table.volumes() {
            let address = |volume: &TableVolume| format!("/{}/{}", item.alias, volume.name());
            let index = index_of(&volume.volume_key);
            let identity = identities.get(&volume.number);
            let mut row = json!({
                "path": address(volume),
                "evidence": item.alias,
                "name": volume.name(),
                "kind": volume.filesystem(),
                // A snapshot shares its volume's blocks: it has no size of its own.
                "size": (volume.size > 0).then_some(volume.size),
                "title": volume.title,
                "label": identity.and_then(|identity| identity.label.clone()),
                "uuid": identity.and_then(|identity| identity.uuid.clone()),
                "mounts": mounts_of(&systems, &volume.volume_key),
                "in": volume.container.and_then(|number| table.by_number(number)).map(address),
                "encryption": encryption.get(&volume.number).cloned().unwrap_or(Value::Null),
                "index": if volume.indexed() { index.map(index_state) } else { None },
                "indexFiles": index.map(|index| index.snapshot.entry_count),
                "memberOf": volume.member_of.and_then(|number| table.by_number(number)).map(address),
                "id": volume.volume_key,
            });
            if volume.is_container() {
                row["holds"] = json!(table
                    .held_by(volume.number)
                    .map(address)
                    .collect::<Vec<_>>());
            }
            add_unreadable(&mut row, &item.alias, &names, index);
            rows.push(row);
        }
    }
    Ok(Output::json(json!({ "items": rows })))
}

fn add_unreadable(row: &mut Value, alias: &str, names: &VolumeNames, index: Option<&SnapshotInfo>) {
    if let Some(index) = index {
        let mut missing = Unreadable::default();
        missing.add_indexed(alias, names, &index.snapshot.unreadable);
        missing.insert_into(row);
    }
}

/// The encryption of each volume that has one, by number: an encrypted
/// partition locked or unlocked, an APFS volume of its container.
async fn encryption(
    exec: &Exec,
    image_id: &ImageId,
    table: &VolumeTable,
) -> Result<HashMap<u32, Value>, CliError> {
    let info = crate::commands::evidence::image::image_info(exec.state(), image_id.clone())
        .await
        .map_err(operation("image_info"))?;
    let mut found = HashMap::new();
    for volume in table.volumes() {
        let Some(partition_id) = volume
            .volume_key
            .strip_prefix("part:")
            .and_then(|id| id.parse::<u8>().ok())
        else {
            continue;
        };
        if volume.role != VolumeRole::Partition {
            continue;
        }
        let unlocked = info
            .unlocked_partitions
            .iter()
            .find(|partition| partition.id == partition_id);
        if let Some(unlocked) = unlocked {
            found.insert(
                volume.number,
                json!({"scheme": serde_json::to_value(unlocked.scheme)?, "state": "unlocked"}),
            );
            continue;
        }
        if matches!(
            volume.kind,
            PartitionKind::Bitlocker | PartitionKind::Luks | PartitionKind::Filevault
        ) {
            found.insert(
                volume.number,
                json!({"scheme": volume.filesystem(), "state": "locked"}),
            );
        }
        if volume.kind == PartitionKind::ApfsContainer {
            let inventory = crate::commands::evidence::encrypted_volume::apfs_inspect(
                exec.state(),
                image_id.clone(),
                partition_id,
            )
            .await;
            let Ok(inventory) = inventory else {
                continue;
            };
            for held in table
                .held_by(volume.number)
                .filter(|held| held.role == VolumeRole::ApfsVolume)
            {
                let index = held
                    .volume_key
                    .split(':')
                    .nth(3)
                    .and_then(|index| index.parse::<usize>().ok());
                if let Some(encrypted) = inventory
                    .iter()
                    .find(|entry| Some(entry.index) == index && entry.encrypted)
                {
                    let state = if encrypted.unlocked {
                        "unlocked"
                    } else {
                        "locked"
                    };
                    found.insert(held.number, json!({"scheme": "apfs", "state": state}));
                }
            }
        }
    }
    Ok(found)
}

/// The label and UUID each file system records, by volume number: what a
/// mount table's `LABEL=` and `UUID=` name.
async fn identities(
    image: &Arc<crate::core::filesystem::evidence_session::EvidenceSession>,
    table: &VolumeTable,
) -> HashMap<u32, volume_identity::VolumeIdentity> {
    let image = Arc::clone(image);
    let volumes: Vec<(u32, String, PartitionKind, u64)> = table
        .volumes()
        .iter()
        .filter(|volume| {
            volume.browsable()
                && matches!(
                    volume.role,
                    VolumeRole::Partition | VolumeRole::LogicalVolume
                )
        })
        .map(|volume| {
            (
                volume.number,
                volume.volume_key.clone(),
                volume.kind,
                volume.offset,
            )
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        volumes
            .into_iter()
            .map(|(number, key, kind, offset)| {
                let reader = image.filesystem_session(&key);
                (number, volume_identity::read_identity(reader, kind, offset))
            })
            .filter(|(_, identity)| identity.uuid.is_some() || identity.label.is_some())
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// What the entries of the evidence root, or of a container's listing, add:
/// each volume's title and file system, and the volumes a container holds.
pub async fn annotate_listing(
    exec: &Exec,
    image_id: &ImageId,
    alias: &str,
    parent_id: &str,
    items: &mut [Value],
) -> Result<Value, CliError> {
    let table = exec.volume_table(image_id).await?;
    let address = |volume: &TableVolume| format!("/{alias}/{}", volume.name());
    if parent_id.is_empty() {
        for item in items.iter_mut() {
            let Some(volume) = item["id"].as_str().and_then(|id| table.by_key(id)) else {
                continue;
            };
            item["title"] = json!(volume.title);
            item["filesystem"] = json!(volume.filesystem());
            if let Some(container) = volume.container.and_then(|number| table.by_number(number)) {
                item["in"] = json!(address(container));
            }
        }
        return Ok(Value::Null);
    }
    match table.by_key(parent_id) {
        Some(container) if container.is_container() => Ok(json!(table
            .held_by(container.number)
            .map(address)
            .collect::<Vec<_>>())),
        _ => Ok(Value::Null),
    }
}

/// The volume a system mounts at the empty directory `location` lists, when
/// one does: `/boot` of the system volume reads empty, its files are on the
/// volume mounted there.
pub async fn mounted_here(
    exec: &Exec,
    image_id: &ImageId,
    alias: &str,
    location: &[(String, String)],
) -> Option<String> {
    let ((_, root_id), below) = location.split_first()?;
    if below.is_empty() {
        return None;
    }
    let table = exec.volume_table(image_id).await.ok()?;
    let volume = table.by_key(root_id)?;
    let point: Vec<&str> = below.iter().map(|(name, _)| name.as_str()).collect();
    let point = point.join("/");
    let systems: Arc<Vec<DetectedSystem>> = systems(exec, image_id).await;
    for system in systems.iter() {
        let rooted_here = system.mounts.iter().any(|mount| {
            mount.path.is_empty() && mount.root == volume.volume_key && mount.node_path.is_empty()
        });
        if !rooted_here {
            continue;
        }
        if let Some(mount) = system.mounts.iter().find(|mount| mount.path == point) {
            let mounted = table.by_key(&mount.root)?;
            let mut address = format!("/{alias}/{}", mounted.name());
            if !mount.node_path.is_empty() {
                address.push('/');
                address.push_str(mount.node_path.trim_matches('/'));
            }
            return Some(address);
        }
    }
    None
}

pub fn render_volumes(value: &Value) -> String {
    let items: Vec<Value> = value["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let mut row = item.clone();
                    row["size"] = json!(item["size"].as_u64().map(render::human_size));
                    row["mounts"] = match item["mounts"].as_array() {
                        Some(mounts) if !mounts.is_empty() => json!(mounts
                            .iter()
                            .map(render::cell)
                            .collect::<Vec<_>>()
                            .join(" ")),
                        _ => Value::Null,
                    };
                    row["encryption"] = match item["encryption"].as_object() {
                        Some(encryption) => json!(format!(
                            "{} {}",
                            render::cell(&encryption["scheme"]),
                            if encryption["state"] == "locked" {
                                "已锁定"
                            } else {
                                "已解锁"
                            }
                        )),
                        None => Value::Null,
                    };
                    if let Some(volume) = item["memberOf"].as_str() {
                        row["index"] = json!(format!("成员设备 → {volume}"));
                    }
                    row
                })
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        return "（没有卷）\n".to_owned();
    }
    let mut out = render::table(
        &items,
        &[
            ("卷", "path"),
            ("类型", "kind"),
            ("大小", "size"),
            ("挂载", "mounts"),
            ("名称", "title"),
            ("位于", "in"),
            ("加密", "encryption"),
            ("索引", "index"),
        ],
    );
    out.push_str(&unreadable::render_rows(&items));
    out
}
