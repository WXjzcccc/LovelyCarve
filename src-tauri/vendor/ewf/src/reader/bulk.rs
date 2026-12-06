//! Ordered bulk reads. Each worker decodes into its own output span; no
//! full-image allocation and no changes to checksum or length validation.
//!
//! A worker fetches the stored bytes of consecutive chunks that lie back to back
//! in one segment with a single positioned read, then decodes every full chunk
//! straight into the caller's buffer. A partial first or last chunk is decoded
//! whole: through a scratch page when the chunk is small next to the read, or
//! else into a page the reader keeps for the next bulk read (see
//! [`PartialChunk`]), where small reads find it too. Bulk reads never use the
//! reader's chunk LRU.
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lru::LruCache;
use rayon::prelude::*;

use super::{EwfError, EwfReader, Result};
use crate::chunk_decode::{decode_stored, stored_len, with_run};
use crate::sections::Chunk;

/// Reads of at least this many bytes are bulk reads; shorter reads are
/// served from the chunk cache that every thread reading through one reader
/// shares.
pub const BULK_READ_BYTES: usize = 1024 * 1024;

/// Upper bound on one coalesced read of stored chunk bytes (and its buffer),
/// unless a single chunk is larger.
const MAX_RUN_BYTES: u64 = 2 * 1024 * 1024;

/// A partly covered chunk is kept when it is more than this many times
/// smaller than the read: decoding it again for the next read would then cost
/// more than a sixteenth of the read's own work. Chunks of 64 KiB and less are
/// never kept, as a bulk read is at least 1 MiB.
const KEEP_PARTIAL_RATIO: u64 = 16;

/// Pages of partly covered chunks a reader keeps: the chunk a read ends in
/// and one more, for a read that starts in an earlier chunk again.
const KEPT_PAGES: NonZeroUsize = match NonZeroUsize::new(2) {
    Some(count) => count,
    None => NonZeroUsize::MIN,
};

/// Bulk reads in progress in this process, over all readers.
static BULK_READS: AtomicUsize = AtomicUsize::new(0);

/// One bulk read in progress, counted until it is dropped.
struct BulkRead {
    /// Bulk reads in progress when this one started, itself included.
    concurrent: usize,
}

impl BulkRead {
    fn start() -> Self {
        Self {
            concurrent: BULK_READS.fetch_add(1, Ordering::Relaxed) + 1,
        }
    }
}

impl Drop for BulkRead {
    fn drop(&mut self) {
        BULK_READS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Counts as one bulk read in progress until the returned guard is dropped.
/// Tests hold as many as the pool has threads to make bulk reads decode on
/// the calling thread.
#[doc(hidden)]
#[must_use]
pub fn hold_bulk_read() -> impl Drop {
    BulkRead::start()
}

/// What a bulk read does with a chunk it covers only in part.
///
/// A sequential scan in reads that are smaller than a chunk, or not aligned
/// to chunks, starts each read in the chunk the previous one ended in. With
/// 32 KiB chunks, decoding that chunk again costs little; with 16 MiB chunks
/// (EnCase "32768 sectors per chunk") read 4 MiB at a time, every chunk was
/// decoded four times.
#[derive(Clone, Copy)]
enum PartialChunk {
    /// Decode the chunk for this read alone.
    Decode,
    /// Take the chunk's page from the reader's [`KeptPages`], or decode the
    /// chunk and keep its page.
    Keep,
}

/// Decoded pages of large chunks that bulk reads covered only in part, most
/// recently used first. A page holds what an earlier bulk read decoded from
/// the source and validated; a chunk whose decode failed is never kept, so
/// every read that covers it fails the same way. Small reads take a page from
/// here instead of decoding the chunk again ([`EwfReader::peek_kept_page`]);
/// bulk reads never take one from the chunk LRU.
pub(super) struct KeptPages(Mutex<LruCache<usize, Arc<Vec<u8>>>>);

impl Default for KeptPages {
    fn default() -> Self {
        Self(Mutex::new(LruCache::new(KEPT_PAGES)))
    }
}

/// A lookup in [`KeptPages`].
enum Kept {
    /// The chunk's decoded page.
    Page(Arc<Vec<u8>>),
    /// Not kept. Carries the page this lookup evicted to make room, for the
    /// decode to reuse, when no other read still holds it.
    Missing(Option<Vec<u8>>),
}

impl KeptPages {
    fn lookup(&self, chunk_id: usize) -> Kept {
        let mut pages = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(page) = pages.get(&chunk_id) {
            return Kept::Page(Arc::clone(page));
        }
        if pages.len() < pages.cap().get() {
            return Kept::Missing(None);
        }
        Kept::Missing(
            pages
                .pop_lru()
                .and_then(|(_, page)| Arc::try_unwrap(page).ok()),
        )
    }

    fn insert(&self, chunk_id: usize, page: Arc<Vec<u8>>) {
        let displaced = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(chunk_id, page);
        // Free a displaced page after the lock is released.
        drop(displaced);
    }
}

impl EwfReader {
    pub(super) fn read_bulk_at(&self, buffer: &mut [u8], offset: u64) -> Result<usize> {
        let count = self
            .total_size
            .saturating_sub(offset)
            .min(buffer.len() as u64) as usize;
        if count == 0 {
            return Ok(0);
        }
        let chunk_size = self.page_len()?;
        let partial_chunk =
            if self.chunk_size.saturating_mul(KEEP_PARTIAL_RATIO) > buffer.len() as u64 {
                PartialChunk::Keep
            } else {
                PartialChunk::Decode
            };
        let first_id = usize::try_from(offset / self.chunk_size)
            .map_err(|_| EwfError::Parse("EWF chunk index exceeds address space".into()))?;
        let within_chunk = (offset % self.chunk_size) as usize;
        let mut body = &mut buffer[..count];
        let mut body_first = first_id;
        if within_chunk != 0 {
            let head_len = count.min(chunk_size - within_chunk);
            let (head, rest) = body.split_at_mut(head_len);
            let range = within_chunk..within_chunk + head_len;
            match partial_chunk {
                PartialChunk::Decode => {
                    head.copy_from_slice(&self.decompress_chunk(first_id)?[range]);
                }
                PartialChunk::Keep => head.copy_from_slice(&self.kept_page(first_id)?[range]),
            }
            body = rest;
            body_first += 1;
        }
        if body.is_empty() {
            return Ok(count);
        }
        // Up to four coarse jobs keep I/O/decode overlapping without
        // scheduling one Rayon job per 32 KiB chunk or occupying every core in
        // the desktop. Bulk reads running at the same time share the pool:
        // each gets fewer jobs, and once they outnumber what the pool can
        // serve (a scan with a reader per core) each decodes on its own
        // thread, where handing spans to a busy pool only adds waiting.
        let bulk = BulkRead::start();
        let workers = (rayon::current_num_threads() / bulk.concurrent).clamp(1, 4);
        if workers == 1 {
            self.decode_span(body_first, body, partial_chunk)?;
            return Ok(count);
        }
        let job_chunks = body.len().div_ceil(workers).div_ceil(chunk_size).max(1);
        body.par_chunks_mut(job_chunks * chunk_size)
            .enumerate()
            .try_for_each(|(index, destination)| {
                self.decode_span(body_first + index * job_chunks, destination, partial_chunk)
            })?;
        Ok(count)
    }

    /// Decode the consecutive chunks from `first` that fill `destination`,
    /// which starts on a chunk boundary.
    fn decode_span(
        &self,
        first: usize,
        destination: &mut [u8],
        partial_chunk: PartialChunk,
    ) -> Result<()> {
        with_run(|stored| self.decode_span_with(first, destination, partial_chunk, stored))
    }

    /// [`Self::decode_span`] with the buffer for the stored bytes of a run.
    fn decode_span_with(
        &self,
        first: usize,
        destination: &mut [u8],
        partial_chunk: PartialChunk,
        stored: &mut Vec<u8>,
    ) -> Result<()> {
        let chunk_size = self.page_len()?;
        // A partly covered last chunk that may be kept is not fetched with
        // the run: its page may be kept already.
        let whole = match partial_chunk {
            PartialChunk::Decode => destination.len(),
            PartialChunk::Keep => destination.len() - destination.len() % chunk_size,
        };
        let (destination, kept) = destination.split_at_mut(whole);
        let chunks = self.chunks.get_range(
            first,
            destination.len().div_ceil(chunk_size),
            &self.segments,
        )?;
        let mut partial = Vec::new();
        let mut start = 0;
        while start < chunks.len() {
            let end = self.run_end(&chunks, start)?;
            let run_offset = chunks[start].offset();
            let last = &chunks[end - 1];
            let run_len =
                (last.offset() - run_offset) as usize + stored_len(last, self.chunk_size)?;
            if stored.len() < run_len {
                stored.resize(run_len, 0);
            }
            let read = self
                .segment_of(&chunks[start], first + start)?
                .read_at(&mut stored[..run_len], run_offset)?;
            for (index, chunk) in chunks.iter().enumerate().take(end).skip(start) {
                // A short read ends at the segment's end: a chunk sees only the
                // bytes its own positioned read would have returned.
                let relative = (chunk.offset() - run_offset) as usize;
                let length = stored_len(chunk, self.chunk_size)?;
                let bytes = &stored[relative.min(read)..(relative + length).min(read)];
                let required = self.required_len(first + index);
                let page_end = ((index + 1) * chunk_size).min(destination.len());
                let target = &mut destination[index * chunk_size..page_end];
                if target.len() == chunk_size {
                    decode_stored(bytes, chunk, self.compression_method, required, target)?;
                } else {
                    partial.resize(chunk_size, 0);
                    decode_stored(
                        bytes,
                        chunk,
                        self.compression_method,
                        required,
                        &mut partial,
                    )?;
                    target.copy_from_slice(&partial[..target.len()]);
                }
            }
            start = end;
        }
        if !kept.is_empty() {
            kept.copy_from_slice(&self.kept_page(first + chunks.len())?[..kept.len()]);
        }
        Ok(())
    }

    /// The page of chunk `chunk_id` from the kept pages, or else the chunk
    /// decoded now (with its own positioned read) and kept.
    fn kept_page(&self, chunk_id: usize) -> Result<Arc<Vec<u8>>> {
        let recycled = match self.kept_pages.lookup(chunk_id) {
            Kept::Page(page) => return Ok(page),
            Kept::Missing(recycled) => recycled,
        };
        let page_len = self.page_len()?;
        let mut page = recycled.unwrap_or_else(|| vec![0; page_len]);
        page.resize(page_len, 0);
        self.decode_chunk_into(chunk_id, &mut page)?;
        let page = Arc::new(page);
        self.kept_pages.insert(chunk_id, Arc::clone(&page));
        Ok(page)
    }

    /// The page a bulk read kept for chunk `chunk_id`, for a small read that
    /// would otherwise decode the chunk again. Leaves the order of the kept
    /// pages alone, so small reads do not decide which page the next bulk read
    /// replaces. Chunks no larger than a sixteenth of a bulk read are never
    /// kept, and small reads of them do not look.
    pub(super) fn peek_kept_page(&self, chunk_id: usize) -> Option<Arc<Vec<u8>>> {
        if self.chunk_size.saturating_mul(KEEP_PARTIAL_RATIO) <= BULK_READ_BYTES as u64 {
            return None;
        }
        self.kept_pages
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .peek(&chunk_id)
            .map(Arc::clone)
    }

    /// End (exclusive) of the run of chunks from `start` that one read can
    /// fetch: same segment, each stored directly after the previous one, and
    /// at most [`MAX_RUN_BYTES`] in total unless the first chunk alone is larger.
    fn run_end(&self, chunks: &[Chunk], start: usize) -> Result<usize> {
        let first = &chunks[start];
        let mut stored_end = first.offset() + stored_len(first, self.chunk_size)? as u64;
        let mut end = start + 1;
        while let Some(next) = chunks.get(end) {
            let next_end = next.offset() + stored_len(next, self.chunk_size)? as u64;
            if next.segment_idx() != first.segment_idx()
                || next.offset() != stored_end
                || next_end - first.offset() > MAX_RUN_BYTES
            {
                break;
            }
            stored_end = next_end;
            end += 1;
        }
        Ok(end)
    }
}
