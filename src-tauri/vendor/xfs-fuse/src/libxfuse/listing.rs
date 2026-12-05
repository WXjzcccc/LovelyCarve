//! What a walk of the tree reads for an inode besides the inode itself, from
//! the inode's bytes alone: the data blocks of a directory and the blocks of
//! a symbolic link, where the inode lists their extents.
use super::{
    bmbt_rec::BmbtRec,
    checked::*,
    compat::{S_IFDIR, S_IFLNK, S_IFMT},
    definitions::XFS_DINODE_MAGIC,
    sb::Sb,
    utils::decode,
    volume::Extent,
};

/// The data fork format that lists the extents in the inode.
const FORMAT_EXTENTS: u8 = 2;
/// Inode flag (`di_flags2`) for extent counts of 64 bits.
const NREXT64: u64 = 1 << 4;
const RECORD_BYTES: usize = 16;

/// The extents that listing directory `raw`, or reading the target of
/// symbolic link `raw`, reads, as the inode's data fork lists them: the data
/// blocks of a directory (not its leaf and free index blocks), every block of
/// a symbolic link. `raw` is the inode as it lies on disk.
///
/// Nothing for other inodes, nor for one whose data lies in the inode or whose
/// data fork is a B+tree (its blocks have to be read first). Nothing in `raw`
/// is trusted, and it is not checksummed: what does not make sense, such as a
/// record that does not fit the volume, ends with nothing.
pub fn listing_extents(sb: &Sb, raw: &[u8]) -> Vec<Extent> {
    listed(sb, raw).unwrap_or_default()
}

fn listed(sb: &Sb, raw: &[u8]) -> Option<Vec<Extent>> {
    if raw.len() != sb.inode_size() || u16be(raw, 0).ok()? != XFS_DINODE_MAGIC {
        return None;
    }
    let kind = u32::from(u16be(raw, 2).ok()?) & S_IFMT;
    let directory = kind == S_IFDIR;
    if !directory && kind != S_IFLNK {
        return None;
    }
    let version = *raw.get(4)?;
    let core: usize = match version {
        1 | 2 => 100,
        3 => 176,
        _ => return None,
    };
    if *raw.get(5)? != FORMAT_EXTENTS {
        return None;
    }
    let count = if version == 3 && u64be(raw, 120).ok()? & NREXT64 != 0 {
        u64be(raw, 24).ok()?
    } else {
        u64::from(u32be(raw, 76).ok()?)
    };
    // The attribute fork, if any, starts `di_forkoff` 8-byte words into the
    // literal area; the data fork ends there.
    let fork_end = match *raw.get(82)? {
        0 => raw.len(),
        words => core.checked_add(usize::from(words) * 8)?,
    };
    let records = raw.get(core..fork_end)?;
    if count > (records.len() / RECORD_BYTES) as u64 {
        return None;
    }
    let block_size = u64::from(sb.sb_blocksize);
    // A directory's leaf and free index blocks lie from this offset on.
    let data_end = if directory {
        u64::from(sb.get_dir3_leaf_offset())
    } else {
        u64::MAX
    };
    let mut extents = Vec::new();
    for record in records.chunks_exact(RECORD_BYTES).take(count as usize) {
        let (record, _) = decode::<BmbtRec>(record).ok()?;
        if record.br_flag || record.br_startoff >= data_end {
            continue;
        }
        let blocks = record.br_blockcount.min(data_end - record.br_startoff);
        extents.push(Extent {
            logical_offset: record.br_startoff.checked_mul(block_size)?,
            physical_offset: sb.extent_offset(record.br_startblock, blocks).ok()?,
            length: blocks.checked_mul(block_size)?,
            unwritten: false,
        });
    }
    Some(extents)
}
