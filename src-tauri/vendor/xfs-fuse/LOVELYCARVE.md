# LovelyCarve integration

xfuse source audited at KhaledEmaraDev/xfuse 2ea4e250db00d3f0f845499c8a83f85b9a77b7f8 (BSD-2-Clause).

Portable read-only fork with no FUSE server or Unix ABI. Includes upstream v1 inode link-count/attribute support and real-time flags/superblock parsing. Preserves explicit invalid-inode errors, portable FileAttr, per-volume source and guarded panic conversion. A real-time inode is rejected because the host API has no independent real-time device source; it must never read those addresses from the data device. The upstream service-level file cache and FUSE methods are not part of this fork.

Upstream audit and verification commands: [../UPSTREAM.md](../UPSTREAM.md).


2026-10-13: compared libyal/libfsxfs at cf474697de8a32f7eba4122e469b2ecd818054c6.
Local independently written Rust modules add checked geometry/open, versions 1–5,
legacy and CRC directory reads, extent plans, binary/namespaced/remote attributes
with payload extents, exact data/range reads, metadata UUID, signed nanosecond
and BIGTIME values, optional birth time and device identifiers. Bmap inode fork
pointers follow fork capacity instead of inherited alignment guesses. Directory
and data caches are bounded and volume-local. Raw path bytes remain lossless.

No libfsxfs C code or corpus is copied or linked. BSD-2-Clause remains the
vendored crate license. Synthetic test data is generated locally; see test_data.

Performance patches for whole-volume walks: CRC32C comes from the `crc32c` crate
(the CPU instruction where there is one; `crc` built its 256-entry table on every
check and stays a dev-dependency as the tests' independent reference); the
directory cache evicts the least recently used directory instead of the oldest,
so path lookups keep the directories above their target; `read_directory` lists
a directory without caching it; name validation borrows the names; an inode is
read into a stack buffer.
Reading a volume's metadata ahead of a walk: `inobt.rs` walks each allocation
group's AGI and inode B+tree (`Volume::group_inode_chunks`, V4 `IABT` and V5
`IAB3` with CRC, owner, block address and UUID checks) and lists its inode
chunks in inode order with the free mask and, for sparse chunks, the holes; it
fails on keys out of order, a block reached twice, a pointer outside the group
or counts that disagree with the masks. `listing.rs` (`listing_extents`) gives,
from an inode's bytes alone, the extents that listing a directory or reading a
symbolic link reads. The superblock keeps `sb_sectsize` and the sparse-inode
feature for them. Browsing and reading do not depend on either.
Full 82-function mapping, host integration and unverified real-image/oracle limits:
[docs/formats/XFS.md](../../../docs/formats/XFS.md).
