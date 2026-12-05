//! Reading the metadata of XFS volumes ahead of a walk, in image order.
//!
//! A walk reads an XFS inode for every entry it lists and the data blocks of
//! every directory, in the order of the directories. In an E01 with large
//! chunks each read that misses the located cache decompresses a whole chunk,
//! and that order comes back to a chunk long after the reader dropped it. The
//! inode B+trees say where the inodes in use lie and the directory inodes where
//! their blocks lie; reading both first, in image order
//! ([`DiskImage::read_ahead`]), decompresses about every chunk once and leaves
//! the bytes in the located cache. The walk reads and returns the same as
//! without it.

use std::sync::atomic::{AtomicUsize, Ordering};

use parking_lot::Mutex;

use super::*;
use crate::core::evidence::image::{find_partition, DiskImage, ReadAheadItem};
use crate::core::filesystem::volumes::lvm::LvmVolume;
use crate::core::filesystem::volumes::xfs::{open_xfs_source, InodeSpans, XfsSource};

/// Most threads that read ahead at once. They do nothing but decompress
/// chunks, each its own: 16 decompress the chunks of a 16 MiB-chunk E01 about
/// a fifth faster than 8, where listing threads gain nothing past 8.
const MAX_READERS: usize = 16;

/// Reads the inodes in use of the XFS volumes that a walk of `volume_key`
/// lists into the image's located cache, each chunk of them followed by the
/// blocks of its directories and symbolic links, where that saves decoding.
/// Nothing it meets stops the walk: an allocation group whose inode B+tree
/// does not check out is left out.
pub(super) fn read_metadata_ahead(
    image: &Arc<EvidenceSession>,
    volume_key: &str,
    cancel: &CancellationToken,
) {
    let disk = image.disk_image();
    if !disk.reads_ahead() {
        return;
    }
    let started = std::time::Instant::now();
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_READERS);
    let groups = inode_spans(disk, &xfs_volumes(image, volume_key), threads, cancel);
    let items: Vec<ReadAheadItem<(usize, usize)>> = groups
        .iter()
        .enumerate()
        .flat_map(|(group, spans)| {
            (0..spans.len()).filter_map(move |chunk| match spans.image_ranges(chunk) {
                Ok(ranges) => Some(ReadAheadItem {
                    ranges,
                    then: (group, chunk),
                }),
                Err(error) => {
                    tracing::debug!("snapshot: an inode chunk is not read ahead: {error:#}");
                    None
                }
            })
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let follow = |&(group, chunk): &(usize, usize)| {
        let Some(spans) = groups.get(group) else {
            return Vec::new();
        };
        spans.listing_ranges(disk, chunk).unwrap_or_else(|error| {
            tracing::debug!(
                "snapshot: what inode chunk {chunk} lists is not read ahead: {error:#}"
            );
            Vec::new()
        })
    };
    let outcome = disk.read_ahead(&items, &follow, threads, cancel);
    tracing::debug!(
        "snapshot: metadata of {volume_key} read ahead: {outcome:?} in {:?}",
        started.elapsed()
    );
}

/// The inodes in use of every allocation group of `sources`, the groups read
/// on up to `threads` threads, each opening the volumes it reads. Cancelling
/// `cancel` stops it between groups.
fn inode_spans(
    disk: &Arc<DiskImage>,
    sources: &[XfsSource],
    threads: usize,
    cancel: &CancellationToken,
) -> Vec<InodeSpans> {
    let mut groups = Vec::new();
    for &source in sources {
        match open_xfs_source(disk, source).and_then(|volume| volume.allocation_groups()) {
            Ok(count) => groups.extend((0..count).map(|group| (source, group))),
            Err(error) => {
                tracing::debug!("snapshot: inodes of {source:?} not read ahead: {error:#}");
            }
        }
    }
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::with_capacity(groups.len()));
    let read = || {
        let mut opened = None;
        while let Some(&(source, group)) = groups
            .get(next.fetch_add(1, Ordering::Relaxed))
            .filter(|_| !cancel.is_cancelled())
        {
            let volume = match opened.take() {
                Some((opened_source, volume)) if opened_source == source => volume,
                _ => match open_xfs_source(disk, source) {
                    Ok(volume) => volume,
                    Err(error) => {
                        tracing::debug!("snapshot: inodes of {source:?} not read ahead: {error:#}");
                        continue;
                    }
                },
            };
            match volume.inode_spans(group) {
                Ok(spans) => found.lock().push(spans),
                Err(error) => {
                    tracing::debug!("snapshot: inodes of {source:?} not read ahead: {error:#}");
                }
            }
            opened = Some((source, volume));
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads.min(groups.len()) {
            let started = std::thread::Builder::new()
                .name("inode-trees".into())
                .spawn_scoped(scope, read);
            if let Err(error) = started {
                tracing::warn!("a thread that reads inode trees did not start: {error}");
                break;
            }
        }
        read();
    });
    found.into_inner()
}

/// The XFS volumes a walk of `volume_key` lists: the partition itself, or the
/// logical volumes of an LVM partition.
fn xfs_volumes(image: &Arc<EvidenceSession>, volume_key: &str) -> Vec<XfsSource> {
    let Some(partition) = volume_key
        .strip_prefix("part:")
        .and_then(|number| find_partition(image, number).ok())
    else {
        return Vec::new();
    };
    match partition.kind {
        PartitionKind::Xfs => vec![XfsSource::Partition(partition.id)],
        PartitionKind::Lvm => match LvmVolume::open(image, partition) {
            Ok(lvm) => lvm
                .logical_volumes
                .iter()
                .filter(|volume| volume.kind == PartitionKind::Xfs)
                .map(|volume| XfsSource::Lvm {
                    part_id: partition.id,
                    lv_index: volume.index,
                })
                .collect(),
            Err(error) => {
                tracing::debug!(
                    "snapshot: logical volumes of {volume_key} not read ahead: {error:#}"
                );
                Vec::new()
            }
        },
        _ => Vec::new(),
    }
}
