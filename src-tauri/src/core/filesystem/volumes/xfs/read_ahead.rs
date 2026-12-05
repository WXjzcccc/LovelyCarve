//! Where the inodes of an XFS volume lie in the image, and what a walk reads
//! for them besides themselves: what reading a walk of the volume ahead of it
//! needs to know.
use std::ops::Range;

use anyhow::{anyhow, Result};
use xfs_fuse::{listing_extents, InodeChunk, Sb};

use super::XfsVolume;
use crate::core::common::error::Failure;
use crate::core::evidence::image::DiskImage;
use crate::core::evidence::partitions::lvm2::layout::LinearLayout;
use crate::core::filesystem::tree::fs_tree::FsDataRun;
use crate::core::filesystem::volumes::lvm::{physical_runs, read_backing_into};

/// Inodes in one chunk, the unit the inode B+trees record.
const INODES_PER_CHUNK: u64 = 64;

/// The inodes in use of one allocation group, as its inode B+tree lists them.
#[derive(Debug, Clone)]
pub struct InodeSpans {
    sb: Sb,
    base_offset: u64,
    layout: Option<LinearLayout>,
    /// The chunks with inodes in use, each with the volume bytes from the
    /// first of them to the last.
    chunks: Vec<(InodeChunk, Range<u64>)>,
}

impl XfsVolume {
    /// The allocation groups of the volume.
    pub fn allocation_groups(&self) -> Result<u32> {
        self.with_volume(|volume| Ok(volume.superblock().sb_agcount))
    }

    /// The inodes in use of allocation group `group`. Fails when the group's
    /// inode B+tree does not check out.
    pub fn inode_spans(&self, group: u32) -> Result<InodeSpans> {
        let (sb, chunks) = self.with_volume(|volume| {
            let chunks = volume
                .group_inode_chunks(group)
                .map_err(|errno| anyhow!("XFS inode B+tree of group {group}: errno {errno}"))?;
            Ok((*volume.superblock(), chunks))
        })?;
        let inode_size = sb.inode_size() as u64;
        let mut spans = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            let in_use = chunk.in_use();
            if in_use == 0 {
                continue;
            }
            let first = u64::from(in_use.trailing_zeros());
            let end = INODES_PER_CHUNK - u64::from(in_use.leading_zeros());
            let start = chunk
                .offset
                .checked_add(first * inode_size)
                .ok_or_else(overflow)?;
            spans.push((chunk, start..start + (end - first) * inode_size));
        }
        Ok(InodeSpans {
            sb,
            base_offset: self.base_offset,
            layout: self.layout.clone(),
            chunks: spans,
        })
    }
}

impl InodeSpans {
    /// The chunks with inodes in use.
    pub fn len(&self) -> usize {
        self.chunks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// The bytes of the image that hold the inodes in use of chunk `index`,
    /// from the first of them to the last.
    pub fn image_ranges(&self, index: usize) -> Result<Vec<Range<u64>>> {
        let Some((_, span)) = self.chunks.get(index) else {
            return Ok(Vec::new());
        };
        self.image_ranges_of(vec![(span.start, span.end - span.start)])
    }

    /// The bytes of the image that a walk reads for the inodes in use of
    /// chunk `index` besides the inodes themselves: the data blocks of its
    /// directories and the blocks of its symbolic links, where their inodes
    /// list them ([`listing_extents`]). Reads the inodes from `image`.
    pub fn listing_ranges(&self, image: &DiskImage, index: usize) -> Result<Vec<Range<u64>>> {
        let Some((chunk, span)) = self.chunks.get(index) else {
            return Ok(Vec::new());
        };
        let inode_size = self.sb.inode_size();
        let mut inodes = vec![0; usize::try_from(span.end - span.start)?];
        let offset = self
            .base_offset
            .checked_add(span.start)
            .ok_or_else(overflow)?;
        let read = read_backing_into(image, self.layout.as_ref(), offset, &mut inodes)?;
        anyhow::ensure!(read == inodes.len(), "XFS inodes short read at {offset}");
        let in_use = chunk.in_use();
        let mut extents = Vec::new();
        for slot in 0..INODES_PER_CHUNK {
            if in_use & (1 << slot) == 0 {
                continue;
            }
            let at = usize::try_from(chunk.offset + slot * inode_size as u64 - span.start)?;
            let raw = inodes
                .get(at..at + inode_size)
                .ok_or_else(|| anyhow!("XFS inode outside its chunk"))?;
            extents.extend(
                listing_extents(&self.sb, raw)
                    .into_iter()
                    .map(|extent| (extent.physical_offset, extent.length)),
            );
        }
        self.image_ranges_of(extents)
    }

    /// Volume `(offset, length)` ranges as ranges of the image, through the
    /// logical volume's layout.
    fn image_ranges_of(&self, ranges: Vec<(u64, u64)>) -> Result<Vec<Range<u64>>> {
        let runs = ranges
            .into_iter()
            .map(|(offset, length)| {
                Ok(FsDataRun {
                    logical_offset: 0,
                    physical_offset: self.base_offset.checked_add(offset).ok_or_else(overflow)?,
                    length,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        physical_runs(self.layout.as_ref(), runs)?
            .into_iter()
            .map(|run| {
                let end = run
                    .physical_offset
                    .checked_add(run.length)
                    .ok_or_else(overflow)?;
                Ok(run.physical_offset..end)
            })
            .collect()
    }
}

fn overflow() -> anyhow::Error {
    anyhow!(Failure::corrupt("XFS inode offset overflow"))
}
