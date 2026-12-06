use super::*;
use crate::core::catalog::snapshot::volume_snapshot::browsable_volume_keys;
use crate::core::evidence::partitions::lvm2::test_support;
use crate::core::filesystem::tree::fs_tree::children_for_image;
use std::io::Write;

fn evidence(bytes: &[u8]) -> (tempfile::NamedTempFile, Arc<EvidenceSession>) {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(bytes).unwrap();
    let image = Arc::new(EvidenceSession::open(file.path()).unwrap());
    (file, image)
}

/// `(number, root node id, role, title, container)` of every volume.
fn rows(table: &VolumeTable) -> Vec<(u32, String, VolumeRole, Option<String>, Option<u32>)> {
    table
        .volumes()
        .iter()
        .map(|volume| {
            (
                volume.number,
                volume.node.id.clone(),
                volume.role,
                volume.title.clone(),
                volume.container,
            )
        })
        .collect()
}

#[test]
fn volume_names_read_every_spelling_and_node_ids_name_their_volume() {
    for (name, number) in [
        ("p0", Some(0)),
        ("p12", Some(12)),
        ("P3", Some(3)),
        ("分区3", Some(3)),
        ("分区 3", Some(3)),
        ("p", None),
        ("p3x", None),
        ("part:3", None),
        ("3", None),
        ("q3", None),
    ] {
        assert_eq!(volume_number(name), number, "{name}");
    }
    assert_eq!(volume_name(3), "p3");
    assert_eq!(volume_label(3, Some("ubuntu-lv")), "分区 3 ubuntu-lv");
    assert_eq!(volume_label(0, Some(" ")), "分区 0");
    for (node_id, key) in [
        ("ext4:lvm:2:0:131093", Some("lvm:2:0")),
        ("btrfs:lvm:2:1:256:7", Some("lvm:2:1")),
        ("lvm:2:0", Some("lvm:2:0")),
        ("ntfs:part:0:42", Some("part:0")),
        ("unalloc:part:3:0x0:0x10", Some("part:3")),
        ("unalloc:lvm:2:0x47fd00000:0x28400000", Some("part:2")),
        ("sysfile:part:1:0x0:0x200", Some("part:1")),
        ("unsupported:4", Some("part:4")),
        ("apfs:part:2:0:", Some("apfs:part:2:0:")),
        ("apfs:part:2:0:2f55736572", Some("apfs:part:2:0:")),
        ("apfs:part:2:1@5:2f61", Some("apfs:part:2:1@5:")),
        ("diskgap:0x0:0x100000", None),
        ("host-docker:", None),
        ("folder:2f61", None),
    ] {
        assert_eq!(volume_key_of_node(node_id).as_deref(), key, "{node_id}");
    }
}

#[test]
fn logical_volumes_number_after_the_partitions_beside_them_at_the_root() {
    let (_file, image) = evidence(&test_support::image(&test_support::text(), 1, false));
    let table = volume_table(&image);
    assert_eq!(
        rows(&table),
        [
            (
                0,
                "part:0".to_owned(),
                VolumeRole::Partition,
                Some("vg".to_owned()),
                None
            ),
            (
                1,
                "lvm:0:0".to_owned(),
                VolumeRole::LogicalVolume,
                Some("root".to_owned()),
                Some(0)
            ),
        ]
    );
    let container = table.by_name("p0").unwrap();
    assert!(container.is_container());
    assert!(!container.indexed());
    assert_eq!(
        table
            .held_by(0)
            .map(|volume| volume.name().to_owned())
            .collect::<Vec<_>>(),
        ["p1"]
    );
    // A logical volume without a file system lists as a leaf.
    let raw = table.by_key("lvm:0:0").unwrap();
    assert!(!raw.browsable() && !raw.indexed());
    assert_eq!(
        table
            .holding("unalloc:lvm:0:0x12000:0xa000")
            .unwrap()
            .number,
        0
    );
    let root: Vec<String> = children_for_image(&image, "")
        .unwrap()
        .into_iter()
        .map(|node| node.name)
        .collect();
    assert_eq!(&root[..2], ["p0", "p1"]);
}

#[test]
fn contained_volumes_keep_their_numbers_and_the_case_gets_them_once() {
    let bytes = test_support::image(&test_support::text(), 1, false);
    let (_first, image) = evidence(&bytes);
    volume_table(&image);
    assert_eq!(
        image.take_unsaved_volume_numbers(),
        Some(BTreeMap::from([("lvm:0:0".to_owned(), 1)]))
    );
    assert_eq!(image.take_unsaved_volume_numbers(), None);
    // A failed save leaves them to be saved again.
    image.mark_volume_numbers_unsaved();
    assert!(image.take_unsaved_volume_numbers().is_some());

    // Another session of the case names the volume as the case saved it.
    let (_second, reopened) = evidence(&bytes);
    reopened.seed_volume_numbers(BTreeMap::from([("lvm:0:0".to_owned(), 7)]));
    let table = volume_table(&reopened);
    assert_eq!(table.by_key("lvm:0:0").unwrap().name(), "p7");
    assert!(table.by_name("p1").is_none());
    assert_eq!(reopened.take_unsaved_volume_numbers(), None);
    // A saved number a partition has is given again.
    let (_third, clashing) = evidence(&bytes);
    clashing.seed_volume_numbers(BTreeMap::from([("lvm:0:0".to_owned(), 0)]));
    assert_eq!(
        volume_table(&clashing).by_key("lvm:0:0").unwrap().name(),
        "p1"
    );
}

#[test]
fn each_logical_volume_with_a_file_system_has_its_own_index_and_the_group_none() {
    use crate::core::filesystem::volumes::btrfs::test_support as btrfs;
    let (_file, image) = evidence(&test_support::fragmented(&btrfs::image()));
    assert_eq!(browsable_volume_keys(&image), vec!["lvm:0:0"]);
    let table = volume_table(&image);
    let volume = table.by_key("lvm:0:0").unwrap();
    assert!(volume.browsable() && volume.indexed());
    assert_eq!(volume.filesystem(), "btrfs");
    assert_eq!(volume.label(), "分区 1 root");
}
