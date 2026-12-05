//! The inode B+trees: where the inodes of a volume are allocated.
//!
//! The AGI of every allocation group names the root of a B+tree whose records
//! are inode chunks, 64 inodes allocated together (a sparse chunk leaves out
//! groups of four of them). Inode numbers grow with their position on disk, so
//! the chunks come out in the order they lie on the volume: a caller can read
//! every inode in disk order instead of the order a directory walk comes to them.
use std::collections::HashSet;
use std::io::{BufRead, Seek, SeekFrom};

use super::{
    checked::*,
    compat::EIO,
    definitions::{
        XfsAgblock, XfsAgnumber, XfsIno, XFS_AGI_MAGIC, XFS_IBT_CRC_MAGIC, XFS_IBT_MAGIC,
    },
    sb::Sb,
};

const INODES_PER_CHUNK: u32 = 64;
/// Inodes that one bit of a sparse chunk's hole mask stands for.
const INODES_PER_HOLE_BIT: u32 = 4;
/// More levels than any allocation group needs: the kernel allows fewer for
/// every geometry, so a deeper tree is corrupt.
const MAX_LEVELS: u32 = 16;
const AGI_VERSION: u32 = 1;
const AGI_UUID_OFFSET: usize = 296;
const AGI_CRC_OFFSET: usize = 312;
const BLOCK_HEADER: usize = 16;
const CRC_BLOCK_HEADER: usize = 56;
const BLOCK_CRC_OFFSET: usize = 52;
const RECORD_BYTES: usize = 16;
/// A node holds a 4-byte key and a 4-byte block pointer for each child.
const NODE_ENTRY_BYTES: usize = 8;

/// Inodes allocated together: one record of an inode B+tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InodeChunk {
    /// Number of the chunk's first inode.
    pub first_inode: XfsIno,
    /// Byte offset of the first inode in the volume. The 64 inodes of a chunk
    /// lie one after the other from there.
    pub offset: u64,
    /// The inodes of the chunk that are allocated, bit `n` standing for
    /// `first_inode + n`: all of them unless the chunk is sparse.
    pub allocated: u64,
    /// The inodes that are free; a sparse chunk's holes count as free.
    pub free: u64,
}

impl InodeChunk {
    /// The allocated inodes that are in use.
    pub fn in_use(&self) -> u64 {
        self.allocated & !self.free
    }
}

/// The inode chunks of allocation group `group`, in inode order, as its inode
/// B+tree lists them (see [`super::volume::Volume::group_inode_chunks`]).
pub(crate) fn group_chunks<R: BufRead + Seek>(
    reader: &mut R,
    sb: &Sb,
    group: XfsAgnumber,
) -> Result<Vec<InodeChunk>, i32> {
    let group_blocks = group_length(sb, group)?;
    let group_start = u64::from(group)
        .checked_mul(u64::from(sb.sb_agblocks))
        .ok_or(EIO)?;
    let block_size = sb.sb_blocksize as usize;
    let sector_size = usize::from(sb.sb_sectsize);
    let byte_of_block = |block: XfsAgblock| -> Result<u64, i32> {
        group_start
            .checked_add(u64::from(block))
            .and_then(|block| block.checked_mul(u64::from(sb.sb_blocksize)))
            .ok_or(EIO)
    };
    // The AGI is the group's third sector. The free list in the fourth is the
    // last header: tree blocks lie after the block that holds it.
    let headers_end = (4 * sector_size).div_ceil(block_size) as u64;
    let agi = read_at(
        reader,
        byte_of_block(0)? + 2 * sector_size as u64,
        sector_size,
    )?;
    let root = u32be(&agi, 20)?;
    let levels = u32be(&agi, 24)?;
    if u32be(&agi, 0)? != XFS_AGI_MAGIC
        || u32be(&agi, 4)? != AGI_VERSION
        || u32be(&agi, 8)? != group
        || u32be(&agi, 12)? != group_blocks
        || !(1..=MAX_LEVELS).contains(&levels)
    {
        return Err(EIO);
    }
    if sb.version() == 5 {
        crc(&agi, AGI_CRC_OFFSET)?;
        if bytes(&agi, AGI_UUID_OFFSET, 16)? != sb.metadata_uuid.as_bytes() {
            return Err(EIO);
        }
    }
    let in_group = |block: XfsAgblock| u64::from(block) >= headers_end && block < group_blocks;
    if !in_group(root) {
        return Err(EIO);
    }

    let (magic, header) = if sb.version() == 5 {
        (XFS_IBT_CRC_MAGIC, CRC_BLOCK_HEADER)
    } else {
        (XFS_IBT_MAGIC, BLOCK_HEADER)
    };
    let group_inode_bits = u32::from(sb.sb_agblklog) + u32::from(sb.sb_inopblog);
    let mut chunks: Vec<InodeChunk> = Vec::new();
    // Blocks still to read, the next one last: the block, its level and the
    // key its parent has for it (its lowest inode), `None` for the root.
    let mut pending = vec![(root, levels - 1, None::<u32>)];
    let mut visited = HashSet::new();
    while let Some((block, level, lower)) = pending.pop() {
        if !visited.insert(block) {
            return Err(EIO);
        }
        let offset = byte_of_block(block)?;
        let raw = read_at(reader, offset, block_size)?;
        if u32be(&raw, 0)? != magic || u32::from(u16be(&raw, 4)?) != level {
            return Err(EIO);
        }
        if sb.version() == 5 {
            crc(&raw, BLOCK_CRC_OFFSET)?;
            if u64be(&raw, 16)? != offset / 512
                || bytes(&raw, 32, 16)? != sb.metadata_uuid.as_bytes()
                || u32be(&raw, 48)? != group
            {
                return Err(EIO);
            }
        }
        let count = usize::from(u16be(&raw, 6)?);
        let entry_bytes = if level == 0 {
            RECORD_BYTES
        } else {
            NODE_ENTRY_BYTES
        };
        let capacity = (block_size - header) / entry_bytes;
        // Only the root of a group without inodes is an empty block.
        if count > capacity || (count == 0 && (lower.is_some() || level > 0)) {
            return Err(EIO);
        }
        if level == 0 {
            for index in 0..count {
                let record = header + index * RECORD_BYTES;
                let start = u32be(&raw, record)?;
                let (allocated, allocated_count, free_count) = if sb.has_sparse_inodes() {
                    let holes = u16be(&raw, record + 4)?;
                    let counts = bytes(&raw, record + 6, 2)?;
                    (
                        allocated_mask(holes),
                        u32::from(counts[0]),
                        u32::from(counts[1]),
                    )
                } else {
                    (u64::MAX, INODES_PER_CHUNK, u32be(&raw, record + 4)?)
                };
                let free = u64be(&raw, record + 8)?;
                let last = start.checked_add(INODES_PER_CHUNK - 1).ok_or(EIO)?;
                let first_inode = (u64::from(group) << group_inode_bits) | u64::from(start);
                if (index == 0 && lower.is_some_and(|lower| lower != start))
                    || chunks
                        .last()
                        .is_some_and(|previous| previous.first_inode >= first_inode)
                    || allocated.count_ones() != allocated_count
                    || (free & allocated).count_ones() != free_count
                    || last >> sb.sb_inopblog >= group_blocks
                {
                    return Err(EIO);
                }
                // Its last inode has to lie in the volume as well.
                sb.inode_offset(
                    first_inode
                        .checked_add(u64::from(INODES_PER_CHUNK - 1))
                        .ok_or(EIO)?,
                )?;
                chunks.push(InodeChunk {
                    first_inode,
                    offset: sb.inode_offset(first_inode)?,
                    allocated,
                    free,
                });
            }
        } else {
            let mut children = Vec::with_capacity(count);
            let mut previous_key = None;
            for index in 0..count {
                let key = u32be(&raw, header + index * 4)?;
                let child = u32be(&raw, header + capacity * 4 + index * 4)?;
                if previous_key.is_some_and(|previous| previous >= key)
                    || (index == 0 && lower.is_some_and(|lower| lower != key))
                    || !in_group(child)
                {
                    return Err(EIO);
                }
                previous_key = Some(key);
                children.push((child, level - 1, Some(key)));
            }
            pending.extend(children.into_iter().rev());
        }
    }
    Ok(chunks)
}

/// Blocks in allocation group `group`: every group but the last is full.
fn group_length(sb: &Sb, group: XfsAgnumber) -> Result<XfsAgblock, i32> {
    if group >= sb.sb_agcount {
        return Err(EIO);
    }
    let start = u64::from(group) * u64::from(sb.sb_agblocks);
    let length = sb.sb_dblocks.checked_sub(start).ok_or(EIO)?;
    XfsAgblock::try_from(length.min(u64::from(sb.sb_agblocks))).map_err(|_| EIO)
}

/// The inodes of a sparse chunk that are allocated: every bit set in the hole
/// mask stands for four inodes that are not.
fn allocated_mask(holes: u16) -> u64 {
    (0..16)
        .filter(|bit| holes & (1 << bit) == 0)
        .fold(0, |allocated, bit| {
            allocated | (0xf << (bit * INODES_PER_HOLE_BIT))
        })
}

fn read_at<R: BufRead + Seek>(reader: &mut R, offset: u64, length: usize) -> Result<Vec<u8>, i32> {
    reader.seek(SeekFrom::Start(offset)).map_err(|_| EIO)?;
    let mut raw = vec![0; length];
    reader.read_exact(&mut raw).map_err(|_| EIO)?;
    Ok(raw)
}
