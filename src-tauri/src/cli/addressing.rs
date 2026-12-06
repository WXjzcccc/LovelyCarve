//! Addresses that do not resolve, said so they can be put right in one step:
//! what the volume segment meant when it is not a volume's name (an old
//! `part:N`, a logical volume's name, a volume group), what a container or an
//! unreadable volume holds instead, the names a directory holds close to a
//! missing one, the other volumes that hold the same path, and the volume a
//! system mounts where the path went into a mount point.
//!
//! Each hint is in the message for people and in `details` for scripts:
//! `parent` and `missing`, then `suggested`, `similar`, `elsewhere`,
//! `mounted`, `holds` and `volumes` where they apply.

use std::sync::Arc;

use serde_json::{json, Value};

use super::{
    browsing::LastLink,
    exec::Exec,
    workspace::{cli_path, Evidence},
    CliError,
};
use crate::core::{
    analysis::identify::systems::DetectedSystem,
    common::ids::ImageId,
    evidence::partitions::PartitionKind,
    filesystem::volume_table::{
        is_logical_root, kind_name, volume_number, TableVolume, VolumeRole, VolumeTable,
    },
};

/// Most names close to a missing one that a hint lists.
const MAX_SIMILAR: usize = 10;
/// Most entries of a directory compared with a missing name.
const MAX_COMPARED: usize = 5_000;
/// Most volumes tried for the same path.
const MAX_VOLUMES_TRIED: usize = 32;

/// `error`, a lookup of `path` (below the alias) that failed, with what puts
/// it right. Other errors come back as they are.
pub(super) async fn explain(
    exec: &Exec,
    evidence: &Evidence,
    path: &str,
    error: CliError,
) -> CliError {
    let details = error.details.clone().unwrap_or_default();
    let (Some(missing), Some(parent)) = (details["missing"].as_str(), details["parent"].as_array())
    else {
        return below_unbrowsable(exec, evidence, path, error).await;
    };
    let missing = missing.to_owned();
    let parent: Vec<(String, String)> = parent
        .iter()
        .filter_map(|pair| Some((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned())))
        .collect();
    let alias = evidence.alias.as_str();
    let image_id = &evidence.image_id;
    let parent_address = cli_path(alias, &parent);
    let table = exec.volume_table(image_id).await.ok();
    let mut hint = Hint::new(&parent_address, &missing);
    // The root entry's ID of a folder or an archive, written as a level.
    if parent.len() == 1 && is_logical_root(&parent[0].1) && is_logical_root(&missing) {
        hint.logical_root(alias, &missing, path);
        return hint.into_error(error);
    }
    match (&table, parent.first()) {
        // The volume segment.
        (Some(table), None) if !table.volumes().is_empty() => {
            let systems = systems(exec, image_id).await;
            hint.volume_segment(alias, table, &systems, &missing);
            if hint.lines.is_empty() {
                let requested = requested_path(&parent, &missing, path);
                for found in elsewhere(exec, evidence, table, None, &requested, &systems).await {
                    hint.elsewhere(found);
                }
            }
            hint.volumes(alias, table, &systems);
        }
        (Some(table), Some((_, root_id))) => match table.by_key(root_id) {
            Some(volume) if parent.len() == 1 && volume.is_container() => {
                hint.container(alias, table, volume);
            }
            Some(volume) if parent.len() == 1 && !volume.browsable() => {
                hint.unbrowsable(alias, table, volume);
            }
            volume => {
                hint.similar(similar_names(exec, image_id, &parent, &missing).await);
                let requested = requested_path(&parent, &missing, path);
                let systems = systems(exec, image_id).await;
                if let Some(volume) = volume {
                    if let Some(mounted) =
                        mounted(exec, evidence, table, volume, &requested, &systems).await
                    {
                        hint.mounted(mounted);
                    }
                }
                for found in elsewhere(exec, evidence, table, volume, &requested, &systems).await {
                    hint.elsewhere(found);
                }
            }
        },
        // A logical source, or evidence without volumes.
        (_, Some(_)) => hint.similar(similar_names(exec, image_id, &parent, &missing).await),
        (_, None) => {}
    }
    hint.into_error(error)
}

/// A lookup that failed below a volume with nothing to list (a member device
/// of a multi-device file system, a locked or unknown volume): what the
/// volume is and where to go instead. Other errors come back as they are.
async fn below_unbrowsable(
    exec: &Exec,
    evidence: &Evidence,
    path: &str,
    error: CliError,
) -> CliError {
    let mut components = path
        .split('/')
        .filter(|component| !component.is_empty() && *component != ".");
    let (Some(segment), Some(missing)) = (components.next(), components.next()) else {
        return error;
    };
    let Ok(table) = exec.volume_table(&evidence.image_id).await else {
        return error;
    };
    let Some(volume) = table
        .by_name(segment)
        .filter(|volume| volume.locked || !volume.browsable())
    else {
        return error;
    };
    let alias = evidence.alias.as_str();
    let mut hint = Hint::new(&format!("/{alias}/{}", volume.name()), missing);
    hint.unbrowsable(alias, &table, volume);
    hint.into_error(error)
}

/// `/<alias>/@<node id>` that names no node: an ID followed by a path is
/// written as the path of the node it names.
pub(super) async fn explain_node(
    exec: &Exec,
    evidence: &Evidence,
    node_id: &str,
    error: CliError,
) -> CliError {
    let Some((id, rest)) = node_id.split_once('/') else {
        return error;
    };
    let Ok(location) = super::navigation::locate_node(exec, &evidence.image_id, id).await else {
        return error;
    };
    let address = format!("{}/{rest}", cli_path(&evidence.alias, &location));
    let mut error = error;
    error.message = format!(
        "@ 后面只能是节点 ID，不能再接路径；按路径写 {address}，或单独写 /{}/@{id}",
        evidence.alias
    );
    error.details = Some(json!({"nodeId": id, "address": address}));
    error
}

/// What an error says beside its own message.
struct Hint {
    message: String,
    lines: Vec<String>,
    details: serde_json::Map<String, Value>,
}

impl Hint {
    fn new(parent: &str, missing: &str) -> Self {
        let mut details = serde_json::Map::new();
        details.insert("parent".into(), json!(parent));
        details.insert("missing".into(), json!(missing));
        Self {
            message: format!("{parent} 下找不到「{missing}」"),
            lines: Vec::new(),
            details,
        }
    }

    /// The volume segment names no volume: what it meant.
    fn volume_segment(
        &mut self,
        alias: &str,
        table: &VolumeTable,
        systems: &[DetectedSystem],
        segment: &str,
    ) {
        let address = |volume: &TableVolume| format!("/{alias}/{}", volume.name());
        // An ID: the old way of writing a volume, or of a gap.
        if let Some(volume) = table.by_key(segment) {
            self.lines.push(format!(
                "{segment} 是节点 ID，不是名称：这个卷现在写 {}",
                address(volume)
            ));
            self.details
                .insert("suggested".into(), json!([address(volume)]));
            return;
        }
        if volume_number(segment).is_some() {
            self.lines.push(format!("没有卷 {segment}"));
            return;
        }
        // A name its metadata gives it: a logical volume, an APFS volume, a
        // volume group, a partition label.
        let named: Vec<&TableVolume> = table
            .volumes()
            .iter()
            .filter(|volume| {
                volume
                    .title
                    .as_deref()
                    .is_some_and(|title| title.eq_ignore_ascii_case(segment))
            })
            .collect();
        if !named.is_empty() {
            for volume in &named {
                let held: Vec<String> = table
                    .held_by(volume.number)
                    .map(|held| {
                        format!(
                            "{}（{}）",
                            address(held),
                            held.title.as_deref().unwrap_or("-")
                        )
                    })
                    .collect();
                if volume.is_container() && !held.is_empty() {
                    self.lines.push(format!(
                        "{} {segment} 在 {}，其中的卷是 {}；路径从卷写起，不写卷组",
                        role_noun(volume),
                        address(volume),
                        held.join("、")
                    ));
                } else {
                    self.lines.push(format!(
                        "{} {segment} 是 {}",
                        role_noun(volume),
                        address(volume)
                    ));
                }
            }
            self.details.insert(
                "suggested".into(),
                json!(named
                    .iter()
                    .map(|volume| address(volume))
                    .collect::<Vec<_>>()),
            );
            return;
        }
        // A device-mapper name: `<vg>-<lv>` with `-` inside a name doubled.
        if let Some((group, volume)) = mapper_name(segment) {
            if let Some(found) = table.volumes().iter().find(|candidate| {
                candidate.role == VolumeRole::LogicalVolume
                    && candidate.title.as_deref() == Some(volume.as_str())
                    && candidate
                        .container
                        .and_then(|number| table.by_number(number))
                        .and_then(|container| container.title.as_deref())
                        == Some(group.as_str())
            }) {
                self.lines.push(format!(
                    "设备 {segment} 是逻辑卷 {group}/{volume}，写作 {}",
                    address(found)
                ));
                self.details
                    .insert("suggested".into(), json!([address(found)]));
                return;
            }
        }
        if segment == "dev" {
            self.lines
                .push("设备路径不是地址：地址从卷写起，卷见下".to_owned());
            return;
        }
        // A drive letter a Windows system gives a volume.
        if segment.len() == 2 && segment.ends_with(':') {
            for system in systems {
                for mount in &system.mounts {
                    if mount.path.eq_ignore_ascii_case(segment) {
                        if let Some(volume) = table.by_key(&mount.root) {
                            self.lines.push(format!(
                                "{segment} 是 {} 的盘符，写作 {}",
                                system.product,
                                address(volume)
                            ));
                            self.details
                                .insert("suggested".into(), json!([address(volume)]));
                            return;
                        }
                    }
                }
            }
        }
    }

    /// `/<alias>/folder:/a.txt`: a folder or an archive has no volume level.
    fn logical_root(&mut self, alias: &str, segment: &str, path: &str) {
        let below: Vec<&str> = path
            .split('/')
            .filter(|component| !component.is_empty() && *component != ".")
            .skip(1)
            .collect();
        let address = format!("/{alias}/{}", below.join("/"));
        let address = address.trim_end_matches('/').to_owned();
        self.lines.push(format!(
            "{segment} 是根条目的 ID：目录与归档检材没有卷这一层，写作 {address}"
        ));
        self.details.insert("suggested".into(), json!([address]));
    }

    fn container(&mut self, alias: &str, table: &VolumeTable, container: &TableVolume) {
        let held: Vec<String> = table
            .held_by(container.number)
            .map(|volume| format!("/{alias}/{}", volume.name()))
            .collect();
        let what = match container.kind {
            PartitionKind::Lvm => "LVM 物理卷",
            _ => "APFS 容器",
        };
        if held.is_empty() {
            self.lines.push(format!(
                "{} 是 {what}，没有读出其中的卷，只列出未分配区段",
                container.name()
            ));
        } else {
            self.lines.push(format!(
                "{} 是 {what}，只列出未分配区段；其中的卷是 {}",
                container.name(),
                held.join("、")
            ));
        }
        self.details.insert("holds".into(), json!(held));
    }

    fn unbrowsable(&mut self, alias: &str, table: &VolumeTable, volume: &TableVolume) {
        let address = format!("/{alias}/{}", volume.name());
        let kind = kind_name(volume.kind);
        let line =
            if let Some(primary) = volume.member_of.and_then(|number| table.by_number(number)) {
                format!(
                    "{} 是多设备文件系统的成员设备，文件系统从 /{alias}/{} 浏览",
                    volume.name(),
                    primary.name()
                )
            } else if volume.locked {
                format!("{} 是加密的 APFS 卷，先 unlock {address}", volume.name())
            } else if matches!(
                volume.kind,
                PartitionKind::Bitlocker | PartitionKind::Luks | PartitionKind::Filevault
            ) {
                format!("{} 已加密（{kind}），先 unlock {address}", volume.name())
            } else {
                format!("{} 没有可浏览的文件系统（{kind}）", volume.name())
            };
        self.lines.push(line);
    }

    fn similar(&mut self, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        self.lines.push(format!("相近的名称：{}", names.join("、")));
        self.details.insert("similar".into(), json!(names));
    }

    fn elsewhere(&mut self, address: String) {
        self.lines.push(format!("{address} 存在"));
        let list = self.details.entry("elsewhere").or_insert_with(|| json!([]));
        if let Some(list) = list.as_array_mut() {
            list.push(json!(address));
        }
    }

    fn mounted(&mut self, mounted: Mounted) {
        self.lines.push(format!(
            "{} 是 {} 的挂载点，试 {}",
            mounted.point, mounted.volume, mounted.address
        ));
        self.details
            .insert("mounted".into(), json!(mounted.address));
    }

    /// The table, so the next address can name a volume that exists.
    fn volumes(&mut self, alias: &str, table: &VolumeTable, systems: &[DetectedSystem]) {
        let mut shown = Vec::new();
        let mut listed = Vec::new();
        for volume in table.volumes() {
            let mounts = mounts_of(systems, &volume.volume_key);
            let mut words = vec![volume.filesystem()];
            words.extend(mounts.iter().cloned());
            words.extend(volume.title.clone());
            shown.push(format!("{}（{}）", volume.name(), words.join("，")));
            listed.push(json!({
                "path": format!("/{alias}/{}", volume.name()),
                "kind": volume.filesystem(),
                "title": volume.title,
                "mounts": mounts,
            }));
        }
        self.lines.push(format!("卷：{}", shown.join("、")));
        self.details.insert("volumes".into(), json!(listed));
    }

    fn into_error(self, mut error: CliError) -> CliError {
        let mut message = self.message;
        for line in &self.lines {
            message.push('；');
            message.push_str(line);
        }
        if self.lines.is_empty() {
            message.push_str(&format!(
                "；用 ls {} 查看名称",
                self.details["parent"].as_str().unwrap_or("/")
            ));
        }
        error.message = message;
        error.details = Some(Value::Object(self.details));
        error
    }
}

/// How a volume's role reads before its name.
fn role_noun(volume: &TableVolume) -> &'static str {
    match volume.role {
        VolumeRole::LogicalVolume => "逻辑卷",
        VolumeRole::ApfsVolume => "APFS 卷",
        VolumeRole::ApfsSnapshot => "APFS 快照",
        VolumeRole::Partition if volume.kind == PartitionKind::Lvm => "卷组",
        VolumeRole::Partition => "分区",
    }
}

/// `(vg, lv)` of a device-mapper name such as `ubuntu--vg-ubuntu--lv`.
fn mapper_name(name: &str) -> Option<(String, String)> {
    let bytes = name.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'-' {
            if bytes.get(index + 1) == Some(&b'-') {
                index += 2;
                continue;
            }
            let (group, volume) = (&name[..index], &name[index + 1..]);
            if group.is_empty() || volume.is_empty() {
                return None;
            }
            return Some((group.replace("--", "-"), volume.replace("--", "-")));
        }
        index += 1;
    }
    None
}

/// The systems identified on the evidence, with their mounts.
pub(super) async fn systems(exec: &Exec, image_id: &ImageId) -> Arc<Vec<DetectedSystem>> {
    let Ok(image) = exec.image(image_id).await else {
        return Arc::default();
    };
    let targets = Arc::clone(&exec.state.targets);
    tokio::task::spawn_blocking(move || targets.systems(&image))
        .await
        .unwrap_or_default()
}

/// Where systems mount `volume_key`: `/`, `/boot`, `C:`.
pub(super) fn mounts_of(systems: &[DetectedSystem], volume_key: &str) -> Vec<String> {
    let mut mounts = Vec::new();
    for system in systems {
        for mount in &system.mounts {
            if mount.root != volume_key || !mount.node_path.is_empty() {
                continue;
            }
            let shown = if mount.path.ends_with(':') {
                mount.path.clone()
            } else {
                format!("/{}", mount.path)
            };
            if !mounts.contains(&shown) {
                mounts.push(shown);
            }
        }
    }
    mounts
}

/// The components a lookup asked for inside its volume (after the volume
/// segment), when the path says them plainly: no `..` and the missing name at
/// the place the parent puts it.
fn requested_path(parent: &[(String, String)], missing: &str, path: &str) -> Vec<String> {
    let components: Vec<&str> = path
        .split('/')
        .filter(|component| !component.is_empty() && *component != ".")
        .collect();
    if components.contains(&"..") || components.get(parent.len()) != Some(&missing) {
        return Vec::new();
    }
    // A root miss keeps its first component: it may be a directory of a volume.
    let skip = usize::from(!parent.is_empty());
    components[skip..]
        .iter()
        .map(|component| (*component).to_owned())
        .collect()
}

/// The names of the directory `parent` closest to `missing`.
async fn similar_names(
    exec: &Exec,
    image_id: &ImageId,
    parent: &[(String, String)],
    missing: &str,
) -> Vec<String> {
    let parent_id = parent.last().map_or_else(String::new, |(_, id)| id.clone());
    let mut names = Vec::new();
    let mut cursor = None;
    loop {
        let Ok(page) = exec.page(image_id, parent_id.clone(), cursor, 500).await else {
            break;
        };
        names.extend(page.items.into_iter().map(|node| node.name));
        cursor = page.next_cursor;
        if cursor.is_none() || names.len() >= MAX_COMPARED {
            break;
        }
    }
    closest(&names, missing)
}

/// The names close to `wanted`: the same once case is ignored, one starting
/// with the other, or at most two edits apart; closest first.
fn closest(names: &[String], wanted: &str) -> Vec<String> {
    let wanted_lower = wanted.to_lowercase();
    let mut scored: Vec<(usize, &String)> = names
        .iter()
        .filter_map(|name| {
            let lower = name.to_lowercase();
            let score = if lower == wanted_lower {
                0
            } else if lower.starts_with(&wanted_lower) || wanted_lower.starts_with(&lower) {
                1
            } else {
                let distance = edit_distance(&lower, &wanted_lower);
                if distance > 2 {
                    return None;
                }
                1 + distance
            };
            Some((score, name))
        })
        .collect();
    scored.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(right.1)));
    scored.dedup_by(|left, right| left.1 == right.1);
    scored
        .into_iter()
        .take(MAX_SIMILAR)
        .map(|(_, name)| name.clone())
        .collect()
}

fn edit_distance(left: &str, right: &str) -> usize {
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    for (row, left_char) in left.chars().enumerate() {
        let mut current = vec![row + 1];
        for (column, right_char) in right.iter().enumerate() {
            let substitution = previous[column] + usize::from(left_char != *right_char);
            current.push(
                substitution
                    .min(previous[column + 1] + 1)
                    .min(current[column] + 1),
            );
        }
        previous = current;
    }
    previous[right.len()]
}

/// The addresses of `requested` on the browsable volumes other than `tried`.
async fn elsewhere(
    exec: &Exec,
    evidence: &Evidence,
    table: &VolumeTable,
    tried: Option<&TableVolume>,
    requested: &[String],
    systems: &[DetectedSystem],
) -> Vec<String> {
    if requested.is_empty() {
        return Vec::new();
    }
    let rest = requested.join("/");
    let mut found = Vec::new();
    for volume in table
        .volumes()
        .iter()
        .filter(|volume| {
            volume.browsable() && tried.is_none_or(|tried| tried.number != volume.number)
        })
        .take(MAX_VOLUMES_TRIED)
    {
        let path = format!("/{}/{rest}", volume.name());
        if exec
            .locate(&evidence.image_id, &path, LastLink::Keep)
            .await
            .is_ok()
        {
            found.push(format!("/{}{path}", evidence.alias));
        }
    }
    // A path a system reads through a mount point lies on the mounted volume.
    if tried.is_none() {
        for system in systems {
            if let Some(mounted) = through_mounts(exec, evidence, table, system, requested).await {
                if !found.contains(&mounted.address) {
                    found.push(mounted.address);
                }
            }
        }
    }
    found
}

/// A path that went into a system's mount point: the point, the volume
/// mounted there and the address the path has on it.
struct Mounted {
    point: String,
    volume: String,
    address: String,
}

/// `requested` inside `volume`, the root of a system that mounts another
/// volume at a directory the path goes through: its address on that volume.
async fn mounted(
    exec: &Exec,
    evidence: &Evidence,
    table: &VolumeTable,
    volume: &TableVolume,
    requested: &[String],
    systems: &[DetectedSystem],
) -> Option<Mounted> {
    for system in systems.iter().filter(|system| {
        system.mounts.iter().any(|mount| {
            mount.path.is_empty() && mount.root == volume.volume_key && mount.node_path.is_empty()
        })
    }) {
        if let Some(mounted) = through_mounts(exec, evidence, table, system, requested).await {
            return Some(mounted);
        }
    }
    None
}

/// The deepest mount of `system` that `requested` (a path from the system's
/// `/`) goes through, and the address the rest has on the mounted volume when
/// it exists there.
async fn through_mounts(
    exec: &Exec,
    evidence: &Evidence,
    table: &VolumeTable,
    system: &DetectedSystem,
    requested: &[String],
) -> Option<Mounted> {
    let mut mounts: Vec<_> = system
        .mounts
        .iter()
        .filter(|mount| !mount.path.is_empty() && !mount.path.ends_with(':'))
        .collect();
    mounts.sort_by_key(|mount| std::cmp::Reverse(mount.path.split('/').count()));
    for mount in mounts {
        let point: Vec<&str> = mount
            .path
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        if requested.len() <= point.len()
            || !point
                .iter()
                .zip(requested)
                .all(|(part, component)| *part == component)
        {
            continue;
        }
        let volume = table.by_key(&mount.root)?;
        let mut path = format!("/{}", volume.name());
        if !mount.node_path.is_empty() {
            path.push('/');
            path.push_str(mount.node_path.trim_matches('/'));
        }
        for component in &requested[point.len()..] {
            path.push('/');
            path.push_str(component);
        }
        if exec
            .locate(&evidence.image_id, &path, LastLink::Keep)
            .await
            .is_ok()
        {
            return Some(Mounted {
                point: format!("/{}", mount.path),
                volume: format!("/{}/{}", evidence.alias, volume.name()),
                address: format!("/{}{path}", evidence.alias),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_names_come_closest_first() {
        let names: Vec<String> = ["fstab", "fstab.d", "hosts", "FSTAB.bak", "fsck"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert_eq!(closest(&names, "fstb"), ["fstab", "fsck"]);
        assert_eq!(closest(&names, "FSTAB"), ["fstab", "FSTAB.bak", "fstab.d"]);
        assert!(closest(&names, "passwd").is_empty());
    }

    #[test]
    fn mapper_names_split_at_the_single_dash() {
        assert_eq!(
            mapper_name("ubuntu--vg-ubuntu--lv"),
            Some(("ubuntu-vg".into(), "ubuntu-lv".into()))
        );
        assert_eq!(mapper_name("vg0-root"), Some(("vg0".into(), "root".into())));
        assert_eq!(mapper_name("no--dash"), None);
        assert_eq!(mapper_name("-x"), None);
    }

    #[test]
    fn requested_paths_start_inside_the_volume() {
        let volume = [("p3".to_owned(), "lvm:2:0".to_owned())];
        let etc = [
            ("p3".to_owned(), "lvm:2:0".to_owned()),
            ("etc".to_owned(), "e".to_owned()),
        ];
        assert_eq!(
            requested_path(&etc, "fstb", "/p3/etc/fstb"),
            ["etc", "fstb"]
        );
        assert_eq!(
            requested_path(&volume, "boot", "/p3/boot/grub/grub.cfg"),
            ["boot", "grub", "grub.cfg"]
        );
        assert_eq!(requested_path(&[], "etc", "/etc/fstab"), ["etc", "fstab"]);
        assert!(requested_path(&etc, "fstb", "/p3/x/../etc/fstb").is_empty());
    }
}
