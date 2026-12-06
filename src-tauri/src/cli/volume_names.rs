//! The names volumes go by in addresses (`p<N>`), for results that carry
//! volume keys: index rows, unindexed volumes, analysis record sources. The
//! live volume table names the volumes of open evidence; the numbers the case
//! keeps name those of evidence that is not open, so a result read straight
//! from the case files prints the same addresses.

use std::collections::BTreeMap;
use std::path::Path;

use crate::app::workflows::evidence::volumes::{saved_number, saved_numbers};
use crate::core::common::ids::ImageId;
use crate::core::filesystem::fs_all::ROOT_VOLUME_KEY;
use crate::core::filesystem::volume_table::{volume_name, VolumeTable};

use super::exec::Exec;

/// The numbers of one evidence item's volumes, by volume key and root id.
#[derive(Clone, Debug, Default)]
pub struct VolumeNames {
    numbers: BTreeMap<String, u32>,
}

impl VolumeNames {
    /// The volumes of a live table.
    pub fn of_table(table: &VolumeTable) -> Self {
        let mut numbers = BTreeMap::new();
        for volume in table.volumes() {
            numbers.insert(volume.volume_key.clone(), volume.number);
            numbers.insert(volume.node.id.clone(), volume.number);
        }
        Self { numbers }
    }

    /// The volumes as the case in `case_dir` numbers them, for evidence that
    /// is not open.
    pub fn saved(case_dir: &Path, image_id: &str) -> Self {
        Self {
            numbers: saved_numbers(case_dir, image_id),
        }
    }

    /// The names of an evidence item's volumes: from its table when it is
    /// open, else from the active case.
    pub async fn of_evidence(exec: &Exec, image_id: &ImageId) -> Self {
        if exec.state.images.lock().await.contains_key(image_id) {
            if let Ok(table) = exec.volume_table(image_id).await {
                return Self::of_table(&table);
            }
        }
        match exec.case_dir().await {
            Some(case_dir) => {
                let image_id = image_id.to_string();
                tokio::task::spawn_blocking(move || Self::saved(Path::new(&case_dir), &image_id))
                    .await
                    .unwrap_or_default()
            }
            None => Self::default(),
        }
    }

    /// `p<N>` of the volume `key` (a volume key or a root node id), when it
    /// is known.
    pub fn name(&self, key: &str) -> Option<String> {
        self.numbers
            .get(key)
            .copied()
            .or_else(|| saved_number(&BTreeMap::new(), key))
            .map(volume_name)
    }

    /// The address of volume `key` in evidence `alias`: `/<alias>/p<N>`; the
    /// evidence itself for the one volume of a logical source; `None` when
    /// no name is known.
    pub fn volume_address(&self, alias: &str, key: &str) -> Option<String> {
        if key == ROOT_VOLUME_KEY {
            return Some(format!("/{alias}"));
        }
        self.name(key).map(|name| format!("/{alias}/{name}"))
    }

    /// [`Self::volume_address`], or the volume's root by ID when no name is
    /// known.
    pub fn address(&self, alias: &str, key: &str) -> String {
        self.volume_address(alias, key)
            .unwrap_or_else(|| format!("/{alias}/@{key}"))
    }

    /// The address of `path` (`/…`, as indexes record it) in volume `key`. A
    /// logical source's paths start with its root entry's name, which is
    /// the evidence itself.
    pub fn path_address(&self, alias: &str, key: &str, path: &str) -> String {
        if key == ROOT_VOLUME_KEY {
            let below = path
                .trim_start_matches('/')
                .split_once('/')
                .map_or("", |(_, rest)| rest);
            return if below.is_empty() {
                format!("/{alias}")
            } else {
                format!("/{alias}/{below}")
            };
        }
        format!("{}{path}", self.address(alias, key))
    }
}

/// The path of an index or walk row as its directory lists it: the row's path
/// with the last component replaced by the row's name where the two differ.
/// An NTFS named stream is recorded as `/dir/file:stream` and listed in `dir`
/// as `file:stream (数据流)`; only the listed name resolves.
pub fn listed_path<'a>(path: &'a str, name: &str) -> std::borrow::Cow<'a, str> {
    match path.rsplit_once('/') {
        Some((parent, last))
            if !last.is_empty() && !name.is_empty() && last != name && !name.contains('/') =>
        {
            std::borrow::Cow::Owned(format!("{parent}/{name}"))
        }
        _ => std::borrow::Cow::Borrowed(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_addressed_by_the_name_their_directory_lists() {
        assert_eq!(listed_path("/Docs/a.txt", "a.txt"), "/Docs/a.txt");
        assert_eq!(
            listed_path("/Docs/Report.pdf:secret", "Report.pdf:secret (数据流)"),
            "/Docs/Report.pdf:secret (数据流)"
        );
        assert_eq!(listed_path("", "p0"), "");
        assert_eq!(listed_path("/", "p0"), "/");
    }

    #[test]
    fn partitions_are_named_by_id_and_contained_volumes_by_saved_number() {
        let names = VolumeNames {
            numbers: BTreeMap::from([("lvm:2:0".to_owned(), 3)]),
        };
        assert_eq!(names.address("srv", "part:1"), "/srv/p1");
        assert_eq!(names.address("srv", "unsupported:0"), "/srv/p0");
        assert_eq!(names.address("srv", "lvm:2:0"), "/srv/p3");
        assert_eq!(names.address("srv", "lvm:2:1"), "/srv/@lvm:2:1");
        assert_eq!(names.address("docs", "root"), "/docs");
        assert_eq!(
            names.path_address("srv", "lvm:2:0", "/etc/fstab"),
            "/srv/p3/etc/fstab"
        );
        assert_eq!(
            names.path_address("docs", "root", "/formats/NTFS.md"),
            "/docs/NTFS.md"
        );
        assert_eq!(names.path_address("docs", "root", "/formats"), "/docs");
    }
}
