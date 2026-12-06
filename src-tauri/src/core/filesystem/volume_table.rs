//! The volume table: every volume of an evidence item under one number.
//!
//! Each entry of the partition table is a volume, numbered as its partition
//! (`part:N` is volume `N`, counted from 0), and so is each volume a
//! container holds: an LVM logical volume, an APFS volume or an APFS
//! snapshot. Those are numbered after every table entry, container by
//! container, in the order the session first sees them. The evidence root
//! lists all of them side by side as `p<N>`, so a container is never a level
//! of a path: the root file system of an LVM install is `p3`, not a directory
//! below the partition that holds the volume group.
//!
//! A number never changes while the session lives. A volume that appears
//! later, once an encrypted partition is unlocked, takes the next free
//! number. The numbers of contained volumes are kept with the session and can
//! be seeded from a case and taken back to be saved there
//! ([`EvidenceSession::seed_volume_numbers`],
//! [`EvidenceSession::take_unsaved_volume_numbers`]), so every process that
//! opens the case names a volume the same way.
//!
//! Node ids and volume keys do not change: the table only decides where a
//! volume is listed and what it is called.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;

use crate::core::evidence::partitions::{Partition, PartitionKind};
use crate::core::filesystem::evidence_session::EvidenceSession;
use crate::core::filesystem::tree::fs_tree::{FsNode, NodeKind};
use crate::core::filesystem::volumes::lvm::LvmVolume;

/// What a volume is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VolumeRole {
    /// An entry of the partition table, or the whole device without one.
    Partition,
    /// An LVM logical volume.
    LogicalVolume,
    /// An APFS volume.
    ApfsVolume,
    /// A snapshot of an APFS volume.
    ApfsSnapshot,
}

/// One volume of the table.
#[derive(Clone, Debug)]
pub struct TableVolume {
    /// `N` of `p<N>`.
    pub number: u32,
    pub role: VolumeRole,
    /// The volume's root entry as the evidence root lists it, named `p<N>`.
    /// A volume without a file system to browse lists as a leaf.
    pub node: FsNode,
    /// The key its index, records and tasks use: `part:N` for a partition,
    /// also one listed as `unsupported:N`; the root node's id otherwise.
    pub volume_key: String,
    /// The file system or container it holds as it reads now (an unlocked
    /// partition reads as its plaintext). An APFS volume or snapshot has its
    /// container's kind.
    pub kind: PartitionKind,
    /// Where its bytes start in the evidence: the partition's offset, the
    /// first segment of a logical volume, the container of an APFS volume.
    pub offset: u64,
    pub size: u64,
    /// The name its own metadata gives it: the partition table's label, the
    /// volume group, logical volume or APFS volume name.
    pub title: Option<String>,
    /// The number of the volume that holds it.
    pub container: Option<u32>,
    /// A member device of a multi-device file system: the number of the
    /// volume that opens the file system.
    pub member_of: Option<u32>,
    /// An encrypted APFS volume whose key has not been given: listed, but it
    /// is read and indexed only once it is unlocked.
    pub locked: bool,
}

impl TableVolume {
    /// `p<N>`, the name addresses and listings give it.
    pub fn name(&self) -> &str {
        &self.node.name
    }

    /// Whether its root can be listed.
    pub fn browsable(&self) -> bool {
        self.node.kind == NodeKind::Dir
    }

    /// Whether it holds volumes of its own: a volume group or an APFS
    /// container.
    pub fn is_container(&self) -> bool {
        self.role == VolumeRole::Partition
            && matches!(self.kind, PartitionKind::Lvm | PartitionKind::ApfsContainer)
    }

    /// Whether the volume gets an index of its own: a browsable volume with
    /// a file system. Containers have none (their volumes are indexed one by
    /// one), nor do snapshots and member devices.
    pub fn indexed(&self) -> bool {
        if self.member_of.is_some() || self.locked || !self.browsable() {
            return false;
        }
        match self.role {
            VolumeRole::Partition => holds_files(self.kind),
            VolumeRole::LogicalVolume | VolumeRole::ApfsVolume => true,
            VolumeRole::ApfsSnapshot => false,
        }
    }

    /// How people read its name: `分区 N`, then its title.
    pub fn label(&self) -> String {
        volume_label(self.number, self.title.as_deref())
    }

    /// The file system as results show it: `apfs` for an APFS volume or
    /// snapshot, the partition kind's name otherwise.
    pub fn filesystem(&self) -> String {
        match self.role {
            VolumeRole::ApfsVolume | VolumeRole::ApfsSnapshot => "apfs".to_owned(),
            VolumeRole::Partition | VolumeRole::LogicalVolume => kind_name(self.kind),
        }
    }
}

/// The serialized name of a partition kind (`ext4`, `lvm`, `apfscontainer`).
pub fn kind_name(kind: PartitionKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Whether a partition of this kind, if it is not encrypted, holds files of
/// its own. Containers do not: their volumes do.
pub(crate) fn holds_files(kind: PartitionKind) -> bool {
    matches!(
        kind,
        PartitionKind::Ext4
            | PartitionKind::Btrfs
            | PartitionKind::Fat32
            | PartitionKind::Fat12
            | PartitionKind::Fat16
            | PartitionKind::ExFat
            | PartitionKind::Cdfs
            | PartitionKind::Squashfs
            | PartitionKind::Cramfs
            | PartitionKind::Ubifs
            | PartitionKind::Jffs2
            | PartitionKind::Yaffs2
            | PartitionKind::Yaffs1
            | PartitionKind::Erofs
            | PartitionKind::F2fs
            | PartitionKind::Qnx4
            | PartitionKind::Qnx6
            | PartitionKind::QnxEtfs
            | PartitionKind::QnxEfs
            | PartitionKind::Udf
            | PartitionKind::Hfs
            | PartitionKind::Mfs
            | PartitionKind::Littlefs
            | PartitionKind::Spiffs
            | PartitionKind::Hammer
            | PartitionKind::Hammer2
            | PartitionKind::Jfs
            | PartitionKind::Reiserfs
            | PartitionKind::Reiser4
            | PartitionKind::Amiga
            | PartitionKind::Befs
            | PartitionKind::Gfs1
            | PartitionKind::Gfs2
            | PartitionKind::Ocfs1
            | PartitionKind::Ocfs2
            | PartitionKind::Nilfs2
            | PartitionKind::Bcachefs
            | PartitionKind::Vmfs
            | PartitionKind::Hpfs
            | PartitionKind::Vxfs
            | PartitionKind::AixJfs
            | PartitionKind::UnixwareBfs
            | PartitionKind::Xdvdfs
            | PartitionKind::Fatx
            | PartitionKind::Minix
            | PartitionKind::Minifs
            | PartitionKind::Romfs
            | PartitionKind::Ubi
            | PartitionKind::HfsPlus
            | PartitionKind::HfsX
            | PartitionKind::Ntfs
            | PartitionKind::Refs
            | PartitionKind::Ufs
            | PartitionKind::Xfs
            | PartitionKind::Zfs
    )
}

/// Whether the evidence is a logical source (a folder, an archive, an AD1
/// image or a Docker image): one root entry and no volumes. A session
/// restored from its indexes while the source is missing tells by the root
/// entry it was restored with.
pub fn is_logical(image: &EvidenceSession) -> bool {
    // A logical source has one index, under the volume key `root`.
    if let Some(roots) = image.indexed_roots() {
        return roots.iter().any(|root| {
            root.id == crate::core::filesystem::fs_all::ROOT_VOLUME_KEY || is_logical_root(&root.id)
        });
    }
    image.docker.is_some()
        || image.folder.is_some()
        || image.tar.is_some()
        || image.zip.is_some()
        || image.sevenz.is_some()
        || image.ad1.is_some()
}

/// Whether `id` is the single root entry of a logical source. Its paths
/// start below it: addresses write `/<alias>/a.txt`, not a level for the root.
pub fn is_logical_root(id: &str) -> bool {
    matches!(
        id,
        "folder:" | "tar:" | "zip:" | "sevenz:" | "ad1:" | "docker:"
    )
}

/// The volumes of one evidence item, by number.
#[derive(Clone, Debug, Default)]
pub struct VolumeTable {
    volumes: Vec<TableVolume>,
}

impl VolumeTable {
    pub fn volumes(&self) -> &[TableVolume] {
        &self.volumes
    }

    pub fn by_number(&self, number: u32) -> Option<&TableVolume> {
        self.volumes.iter().find(|volume| volume.number == number)
    }

    /// The volume a node id or volume key names: `part:N` also finds the
    /// partition listed as `unsupported:N`, and the other way round.
    pub fn by_key(&self, key: &str) -> Option<&TableVolume> {
        let partition = key
            .strip_prefix("unsupported:")
            .map(|id| format!("part:{id}"));
        self.volumes.iter().find(|volume| {
            volume.node.id == key
                || volume.volume_key == key
                || partition.as_deref() == Some(volume.volume_key.as_str())
        })
    }

    /// The volume `p<N>` (or `P<N>`) names.
    pub fn by_name(&self, name: &str) -> Option<&TableVolume> {
        volume_number(name).and_then(|number| self.by_number(number))
    }

    /// The volumes `number` holds.
    pub fn held_by(&self, number: u32) -> impl Iterator<Item = &TableVolume> {
        self.volumes
            .iter()
            .filter(move |volume| volume.container == Some(number))
    }

    /// The volume whose tree holds `node_id`: the one whose key the id
    /// carries, the innermost first (a logical volume before the partition
    /// that holds its volume group).
    pub fn holding(&self, node_id: &str) -> Option<&TableVolume> {
        if let Some(volume) = self.by_key(node_id) {
            return Some(volume);
        }
        let key = volume_key_of_node(node_id)?;
        self.by_key(&key)
    }
}

/// `N` of a volume name `p<N>`, also written `P<N>`, `分区N` or `分区 N`.
pub fn volume_number(name: &str) -> Option<u32> {
    let digits = name
        .strip_prefix('p')
        .or_else(|| name.strip_prefix('P'))
        .or_else(|| name.strip_prefix("分区").map(str::trim_start))?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The name of volume `number`.
pub fn volume_name(number: u32) -> String {
    format!("p{number}")
}

/// How people read the name of volume `number`: `分区 N`, then its title
/// after a space.
pub fn volume_label(number: u32, title: Option<&str>) -> String {
    match title.filter(|title| !title.trim().is_empty()) {
        Some(title) => format!("分区 {number} {title}"),
        None => format!("分区 {number}"),
    }
}

/// The volumes (not the snapshots) of the APFS container whose root is
/// `container_id`, as the table lists them.
pub fn apfs_volumes_of(image: &Arc<EvidenceSession>, container_id: &str) -> Vec<TableVolume> {
    let table = volume_table(image);
    let Some(container) = table.by_key(container_id) else {
        return Vec::new();
    };
    table
        .held_by(container.number)
        .filter(|volume| volume.role == VolumeRole::ApfsVolume && volume.browsable())
        .cloned()
        .collect()
}

/// The volume key a node id carries, as far as its form tells: `lvm:N:M`
/// for a node in a logical volume, `apfs:part:N:I:` for one in an APFS volume
/// or snapshot, `part:N` for one in a partition. `None` for nodes outside any
/// volume (partition gaps, the Docker group).
pub fn volume_key_of_node(node_id: &str) -> Option<String> {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if let Some(rest) = node_id.strip_prefix("apfs:part:") {
        let mut fields = rest.splitn(3, ':');
        let (Some(partition), Some(volume)) = (fields.next(), fields.next()) else {
            return None;
        };
        return number(partition).then(|| format!("apfs:part:{partition}:{volume}:"));
    }
    let fields: Vec<&str> = node_id.split(':').collect();
    // The free space of a volume group belongs to the partition that holds it.
    if let ["unalloc", "lvm", partition, ..] = fields.as_slice() {
        return number(partition).then(|| format!("part:{partition}"));
    }
    for (index, field) in fields.iter().enumerate() {
        match *field {
            "lvm" => {
                if let (Some(partition), Some(volume)) =
                    (fields.get(index + 1), fields.get(index + 2))
                {
                    if number(partition) && number(volume) {
                        return Some(format!("lvm:{partition}:{volume}"));
                    }
                }
            }
            "part" | "unsupported" => {
                if let Some(partition) = fields.get(index + 1) {
                    if number(partition) {
                        return Some(format!("part:{partition}"));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// What the session keeps of its volumes: the table last built, and the
/// numbers it gave the volumes containers hold, by root node id.
#[derive(Debug, Default)]
pub(crate) struct VolumeState {
    table: Option<Arc<VolumeTable>>,
    numbers: BTreeMap<String, u32>,
    /// Numbers given since they were last taken to be saved.
    unsaved: bool,
}

impl EvidenceSession {
    /// Numbers the volumes containers hold as a case saved them, by root
    /// node id. Numbers already given in this session stay; a saved number
    /// another volume already has is left out.
    pub fn seed_volume_numbers(&self, saved: BTreeMap<String, u32>) {
        let mut state = self.volumes.lock();
        for (node_id, number) in saved {
            if state.numbers.contains_key(&node_id) || state.numbers.values().any(|n| *n == number)
            {
                continue;
            }
            state.numbers.insert(node_id, number);
        }
        state.table = None;
    }

    /// The numbers of the volumes containers hold, when some were given
    /// since the last call; the caller saves them.
    pub fn take_unsaved_volume_numbers(&self) -> Option<BTreeMap<String, u32>> {
        let mut state = self.volumes.lock();
        if !state.unsaved {
            return None;
        }
        state.unsaved = false;
        Some(state.numbers.clone())
    }

    /// The numbers taken last could not be saved: the next call of
    /// [`Self::take_unsaved_volume_numbers`] returns them again.
    pub fn mark_volume_numbers_unsaved(&self) {
        self.volumes.lock().unsaved = true;
    }

    /// Builds the table again when it is next asked for: a volume was
    /// unlocked, or an APFS volume key arrived or was revoked.
    pub(crate) fn invalidate_volume_table(&self) {
        self.volumes.lock().table = None;
    }
}

/// The volume table of `image`, built once and again after an unlock.
pub fn volume_table(image: &Arc<EvidenceSession>) -> Arc<VolumeTable> {
    if let Some(table) = image.volumes.lock().table.clone() {
        return table;
    }
    let found = discover(image);
    let mut state = image.volumes.lock();
    if let Some(table) = state.table.clone() {
        return table;
    }
    let table = Arc::new(numbered(&mut state, found));
    state.table = Some(Arc::clone(&table));
    table
}

/// Volumes found before the ones containers hold are numbered.
struct Found {
    /// The partition table's entries, numbered after their partition.
    partitions: Vec<TableVolume>,
    /// The volumes containers hold, in the order they number in, with
    /// `number` still 0.
    contained: Vec<TableVolume>,
}

/// Gives every contained volume its number: the one it already has, else the
/// next free one.
fn numbered(state: &mut VolumeState, found: Found) -> VolumeTable {
    let Found {
        partitions,
        contained,
    } = found;
    let mut taken: Vec<u32> = partitions.iter().map(|volume| volume.number).collect();
    // A saved number a partition now has is given again.
    state.numbers.retain(|_, number| !taken.contains(number));
    taken.extend(state.numbers.values().copied());
    let mut next = taken.iter().copied().max().map_or(0, |last| last + 1);
    let mut volumes = partitions;
    for mut volume in contained {
        let number = match state.numbers.get(&volume.node.id) {
            Some(number) => *number,
            None => {
                let number = next;
                next += 1;
                state.numbers.insert(volume.node.id.clone(), number);
                state.unsaved = true;
                number
            }
        };
        volume.number = number;
        volume.node.name = volume_name(number);
        volumes.push(volume);
    }
    // A contained volume's container is a partition, numbered already.
    volumes.sort_by_key(|volume| volume.number);
    VolumeTable { volumes }
}

fn discover(image: &Arc<EvidenceSession>) -> Found {
    if let Some(roots) = image.indexed_roots() {
        return offline(roots);
    }
    if is_logical(image) {
        return Found {
            partitions: Vec::new(),
            contained: Vec::new(),
        };
    }
    let sector = image.sector_size as u64;
    let mut partitions_listed: Vec<Partition> = image.info().partitions;
    partitions_listed.sort_by_key(|partition| partition.id);
    let mut partitions = Vec::new();
    let mut contained = Vec::new();
    for partition in &partitions_listed {
        let number = u32::from(partition.id);
        let mut node = crate::core::filesystem::tree::fs_tree::partition_node(image, partition);
        node.name = volume_name(number);
        node.parent_id = None;
        let mut title = partition.label.clone();
        if partition.opens_volume() {
            match partition.kind {
                PartitionKind::Lvm => {
                    if let Some((group, volumes)) = logical_volumes(image, partition, number) {
                        title = Some(group);
                        contained.extend(volumes);
                    }
                }
                PartitionKind::ApfsContainer => {
                    contained.extend(apfs_volumes(image, partition, number));
                }
                _ => {}
            }
        }
        partitions.push(TableVolume {
            number,
            role: VolumeRole::Partition,
            volume_key: format!("part:{}", partition.id),
            kind: partition.kind,
            offset: partition.start_lba.saturating_mul(sector),
            size: node.size,
            title: title.filter(|title| !title.trim().is_empty()),
            container: None,
            member_of: partition.member_of.map(u32::from),
            locked: false,
            node,
        });
    }
    Found {
        partitions,
        contained,
    }
}

/// The volume group's name and the logical volumes of an LVM partition.
fn logical_volumes(
    image: &Arc<EvidenceSession>,
    partition: &Partition,
    container: u32,
) -> Option<(String, Vec<TableVolume>)> {
    let reader = image.filesystem_session(&format!("part:{}", partition.id));
    let partition = reader
        .partitions
        .iter()
        .find(|candidate| candidate.id == partition.id)
        .unwrap_or(partition);
    let lvm = match LvmVolume::open(reader, partition) {
        Ok(lvm) => lvm,
        Err(error) => {
            tracing::warn!(
                "volume table: logical volumes of part:{} unavailable: {error:#}",
                partition.id
            );
            return None;
        }
    };
    let nodes = match lvm.logical_volume_nodes() {
        Ok(nodes) => nodes,
        Err(error) => {
            tracing::warn!(
                "volume table: logical volumes of part:{} unavailable: {error:#}",
                partition.id
            );
            return None;
        }
    };
    let volumes = nodes
        .into_iter()
        .zip(&lvm.logical_volumes)
        .map(|(mut node, volume)| {
            node.parent_id = None;
            TableVolume {
                number: 0,
                role: VolumeRole::LogicalVolume,
                volume_key: node.id.clone(),
                kind: volume.kind,
                offset: volume.absolute_offset,
                size: volume.size_bytes,
                title: Some(volume.name.clone()),
                container: Some(container),
                member_of: None,
                locked: false,
                node,
            }
        })
        .collect();
    Some((lvm.metadata.name.clone(), volumes))
}

/// The volumes of an APFS container and the snapshots that can be read.
fn apfs_volumes(
    image: &Arc<EvidenceSession>,
    partition: &Partition,
    container: u32,
) -> Vec<TableVolume> {
    let listed =
        match crate::core::filesystem::volumes::apfs::apfs_contained_volumes(image, partition) {
            Ok(listed) => listed,
            Err(error) => {
                tracing::warn!(
                    "volume table: APFS volumes of part:{} unavailable: {error:#}",
                    partition.id
                );
                return Vec::new();
            }
        };
    let offset = partition.start_lba.saturating_mul(image.sector_size as u64);
    // Every volume before the snapshots of any.
    let (volumes, snapshots): (Vec<_>, Vec<_>) =
        listed.into_iter().partition(|listed| !listed.snapshot);
    volumes
        .into_iter()
        .chain(snapshots)
        .map(|listed| {
            let mut node = listed.node;
            node.parent_id = None;
            TableVolume {
                number: 0,
                role: if listed.snapshot {
                    VolumeRole::ApfsSnapshot
                } else {
                    VolumeRole::ApfsVolume
                },
                volume_key: node.id.clone(),
                kind: PartitionKind::ApfsContainer,
                offset,
                size: listed.size,
                title: Some(listed.name).filter(|name| !name.trim().is_empty()),
                container: Some(container),
                member_of: None,
                locked: listed.locked,
                node,
            }
        })
        .collect()
}

/// The table of an offline session, from the roots its indexes were restored
/// with, each already named `p<N>`.
fn offline(roots: &[FsNode]) -> Found {
    let mut partitions = Vec::new();
    for root in roots {
        let Some(number) = volume_number(&root.name) else {
            continue;
        };
        let role = if root.id.starts_with("lvm:") {
            VolumeRole::LogicalVolume
        } else if root.id.starts_with("apfs:") {
            VolumeRole::ApfsVolume
        } else {
            VolumeRole::Partition
        };
        partitions.push(TableVolume {
            number,
            role,
            node: root.clone(),
            volume_key: root.id.clone(),
            kind: PartitionKind::Unknown,
            offset: 0,
            size: root.size,
            title: None,
            container: None,
            member_of: None,
            locked: false,
        });
    }
    Found {
        partitions,
        contained: Vec::new(),
    }
}

#[cfg(test)]
#[path = "volume_table_tests.rs"]
mod tests;
