//! The decoded-chunk cache of a reader, shared by every thread reading
//! through it.
//!
//! - **One decode per chunk.** A thread that misses a chunk another thread is
//!   decoding waits for that decode instead of starting its own. With large
//!   chunks (EnCase "32768 sectors per chunk" is 16 MiB) a scan that shares
//!   one reader across its workers starts several of them in the same chunk
//!   at once, and each would otherwise decode it again.
//! - **Pages pushed out are decoded into again.** A finished decode that
//!   pushes the least recently used page out of the full cache keeps that
//!   page, when no reader holds it any more, for a decode that starts later
//!   ([`SPARE_PAGES`] at most). The buffers decodes read stored bytes into
//!   are lent the same way. A steady stream of misses then allocates no
//!   memory, however many threads run it; per-thread buffers would keep a
//!   large chunk's buffers on every thread that ever decoded one.
//! - **Grown while held.** A scan whose many workers share the reader works
//!   on more chunks at once than a few readers do. It raises the capacity
//!   while it runs ([`ChunkCache::hold_capacity`]); after the last hold the
//!   cache is back at its own capacity and frees the pages beyond it.
use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use lru::LruCache;

use super::Result;

/// Pages pushed out of the cache, and stored-bytes buffers, kept for the next
/// decodes. About one of each is in use at a time while decodes keep
/// finishing and starting; a few more cover decodes that start together.
const SPARE_PAGES: usize = 4;

/// Decoded chunks by chunk index, and the chunks being decoded right now.
pub(super) struct ChunkCache {
    state: Mutex<CacheState>,
    /// A decode ended, successfully or not.
    decoded: Condvar,
}

struct CacheState {
    pages: LruCache<usize, Arc<Vec<u8>>>,
    /// The capacity the cache was created with.
    capacity: NonZeroUsize,
    /// The capacity each hold asked for, one entry per hold.
    held: Vec<NonZeroUsize>,
    decoding: HashSet<usize>,
    spares: Vec<Vec<u8>>,
    /// Buffers for the stored bytes of a chunk, lent to each decode.
    stored: Vec<Vec<u8>>,
}

impl ChunkCache {
    /// A cache of at most `capacity` pages (at least one).
    pub(super) fn new(capacity: usize) -> Self {
        let capacity = NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN);
        Self {
            state: Mutex::new(CacheState {
                pages: LruCache::new(capacity),
                capacity,
                held: Vec::new(),
                decoding: HashSet::new(),
                spares: Vec::new(),
                stored: Vec::new(),
            }),
            decoded: Condvar::new(),
        }
    }

    /// The number of cached pages, unless another thread holds the cache.
    pub(super) fn try_len(&self) -> Option<usize> {
        self.state.try_lock().ok().map(|state| state.pages.len())
    }

    #[cfg(test)]
    fn spare_count(&self) -> usize {
        self.lock().spares.len()
    }

    /// Recover a poisoned lock rather than panic: the cache is still
    /// consistent, and a panic here would take down every concurrent reader.
    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Let the cache keep at least `capacity` pages until the returned hold
    /// is dropped. Overlapping holds keep the largest capacity any of them
    /// asked for; once the last one is dropped, the cache is back at its own
    /// capacity and the least recently used pages beyond it are freed.
    pub(super) fn hold_capacity(&self, capacity: usize) -> CacheHold<'_> {
        let capacity = NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN);
        let mut state = self.lock();
        state.held.push(capacity);
        let held = state.held_capacity();
        // Never below the current capacity, so no page is pushed out.
        state.pages.resize(held);
        CacheHold {
            cache: self,
            capacity,
        }
    }

    /// The page of `chunk_id`: from the cache, from the decode another thread
    /// is running, or from `decode`, whose page then enters the cache.
    /// `decode` gets a page an earlier decode pushed out of the cache, when
    /// there is one, to decode into, and a buffer to read the stored bytes
    /// into, which goes back to the cache afterwards. A failed decode caches
    /// nothing, and a thread that waited for it decodes the chunk itself.
    pub(super) fn get_or_decode(
        &self,
        chunk_id: usize,
        decode: impl FnOnce(Option<Vec<u8>>, &mut Vec<u8>) -> Result<Arc<Vec<u8>>>,
    ) -> Result<Arc<Vec<u8>>> {
        let mut state = self.lock();
        loop {
            if let Some(page) = state.pages.get(&chunk_id) {
                return Ok(Arc::clone(page));
            }
            if state.decoding.insert(chunk_id) {
                break;
            }
            state = self
                .decoded
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let spare = state.spares.pop();
        let mut stored = state.stored.pop().unwrap_or_default();
        drop(state);
        let decoding = Decoding {
            cache: self,
            chunk_id,
        };
        let decoded = decode(spare, &mut stored);
        let freed = {
            let mut state = self.lock();
            let freed_stored = if state.stored.len() < SPARE_PAGES {
                state.stored.push(stored);
                None
            } else {
                Some(stored)
            };
            let pushed_out = match &decoded {
                Ok(page) => state
                    .pages
                    .push(chunk_id, Arc::clone(page))
                    .and_then(|(_, page)| Arc::try_unwrap(page).ok()),
                Err(_) => None,
            };
            let freed_page = match pushed_out {
                Some(page) if state.spares.len() < SPARE_PAGES => {
                    state.spares.push(page);
                    None
                }
                other => other,
            };
            (freed_stored, freed_page)
        };
        drop(decoding);
        // Freed after the lock is released.
        drop(freed);
        decoded
    }
}

impl CacheState {
    /// The cache's own capacity, or the largest one a hold asked for.
    fn held_capacity(&self) -> NonZeroUsize {
        self.held
            .iter()
            .copied()
            .fold(self.capacity, NonZeroUsize::max)
    }
}

/// A raised capacity of the chunk cache, in effect until it is dropped (see
/// [`ChunkCache::hold_capacity`]).
#[must_use = "the cache shrinks back as soon as the hold is dropped"]
pub struct CacheHold<'c> {
    cache: &'c ChunkCache,
    capacity: NonZeroUsize,
}

impl std::fmt::Debug for CacheHold<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CacheHold")
            .field("capacity", &self.capacity)
            .finish_non_exhaustive()
    }
}

impl Drop for CacheHold<'_> {
    fn drop(&mut self) {
        let pushed_out = {
            let mut state = self.cache.lock();
            if let Some(position) = state.held.iter().position(|held| *held == self.capacity) {
                state.held.swap_remove(position);
            }
            let capacity = state.held_capacity();
            let mut pushed_out = Vec::new();
            while state.pages.len() > capacity.get() {
                match state.pages.pop_lru() {
                    Some((_, page)) => pushed_out.push(page),
                    None => break,
                }
            }
            state.pages.resize(capacity);
            pushed_out
        };
        // Freed after the lock is released.
        drop(pushed_out);
    }
}

/// A decode in progress. Ending it, however it ends, a panic included, lets
/// the threads waiting for the chunk look again.
struct Decoding<'c> {
    cache: &'c ChunkCache,
    chunk_id: usize,
}

impl Drop for Decoding<'_> {
    fn drop(&mut self) {
        self.cache.lock().decoding.remove(&self.chunk_id);
        self.cache.decoded.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    use super::{ChunkCache, SPARE_PAGES};
    use crate::error::EwfError;

    fn page(fill: u8) -> Arc<Vec<u8>> {
        Arc::new(vec![fill; 8])
    }

    /// Decode `chunk` into the spare page when there is one, and report the
    /// spare page's contents.
    fn decode_into_spare(cache: &ChunkCache, chunk: usize) -> Option<Vec<u8>> {
        let mut seen = None;
        cache
            .get_or_decode(chunk, |spare, _stored| {
                seen = spare.clone();
                let mut reused = spare.unwrap_or_else(|| vec![0; 8]);
                reused.fill(chunk as u8);
                Ok(Arc::new(reused))
            })
            .unwrap();
        seen
    }

    #[test]
    fn threads_missing_one_chunk_decode_it_once() {
        let cache = ChunkCache::new(4);
        let decodes = AtomicUsize::new(0);
        let start = Barrier::new(8);
        let pages: Vec<Arc<Vec<u8>>> = thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        cache
                            .get_or_decode(3, |_, _| {
                                decodes.fetch_add(1, Ordering::SeqCst);
                                // Long enough for every other thread to arrive.
                                thread::sleep(Duration::from_millis(50));
                                Ok(page(3))
                            })
                            .unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        });
        assert_eq!(decodes.load(Ordering::SeqCst), 1);
        assert!(pages.iter().all(|found| Arc::ptr_eq(found, &pages[0])));
    }

    #[test]
    fn a_page_pushed_out_is_decoded_into_next() {
        let cache = ChunkCache::new(2);
        assert_eq!(decode_into_spare(&cache, 0), None);
        assert_eq!(decode_into_spare(&cache, 1), None);
        // Touch chunk 0, so chunk 1 is the least recently used page.
        cache.get_or_decode(0, |_, _| unreachable!()).unwrap();
        // Chunk 2 pushes chunk 1 out; chunk 3 decodes into its page.
        assert_eq!(decode_into_spare(&cache, 2), None);
        assert_eq!(decode_into_spare(&cache, 3), Some(vec![1u8; 8]));
        assert_eq!(cache.try_len(), Some(2));
        // Chunk 3 pushed chunk 0 out: 2 and 3 are cached, 0 and 1 are not.
        cache.get_or_decode(2, |_, _| unreachable!()).unwrap();
        cache.get_or_decode(3, |_, _| unreachable!()).unwrap();
        assert_eq!(decode_into_spare(&cache, 1), Some(vec![0u8; 8]));
    }

    #[test]
    fn spare_pages_are_bounded() {
        let cache = ChunkCache::new(1);
        // Decodes that start together get no spare page. Each one that
        // finishes pushes the page before it out, and only SPARE_PAGES of
        // those are kept.
        let together = SPARE_PAGES + 3;
        let started = Barrier::new(together);
        thread::scope(|scope| {
            for chunk in 0..together {
                let cache = &cache;
                let started = &started;
                scope.spawn(move || {
                    cache
                        .get_or_decode(chunk, |spare, _stored| {
                            assert!(spare.is_none());
                            started.wait();
                            // Finish one at a time, so that no reader still
                            // holds the page a decode pushes out.
                            thread::sleep(Duration::from_millis(30 * chunk as u64));
                            Ok(page(chunk as u8))
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(cache.spare_count(), SPARE_PAGES);
        assert_eq!(cache.try_len(), Some(1));
        // The next decode takes one, and its own push keeps another.
        assert!(decode_into_spare(&cache, 100).is_some());
        assert_eq!(cache.spare_count(), SPARE_PAGES);
    }

    #[test]
    fn stored_buffers_are_lent_and_returned() {
        let cache = ChunkCache::new(4);
        cache
            .get_or_decode(0, |_, stored| {
                assert_eq!(stored.capacity(), 0);
                stored.resize(4096, 1);
                Ok(page(0))
            })
            .unwrap();
        // A failed decode returns its buffer too.
        let failed = cache.get_or_decode(1, |_, stored| {
            assert!(stored.capacity() >= 4096);
            Err(EwfError::Parse("bad chunk".into()))
        });
        assert!(failed.is_err());
        cache
            .get_or_decode(2, |_, stored| {
                assert!(stored.capacity() >= 4096);
                Ok(page(2))
            })
            .unwrap();
    }

    #[test]
    fn a_page_still_held_is_not_kept() {
        let cache = ChunkCache::new(1);
        let held = cache.get_or_decode(0, |_, _| Ok(page(0))).unwrap();
        // Chunk 1 pushes chunk 0 out, but its page is still held.
        assert_eq!(decode_into_spare(&cache, 1), None);
        assert_eq!(cache.spare_count(), 0);
        // Chunk 2 pushes chunk 1 out, which nobody holds.
        assert_eq!(decode_into_spare(&cache, 2), None);
        assert_eq!(decode_into_spare(&cache, 3), Some(vec![1u8; 8]));
        assert_eq!(*held, vec![0u8; 8]);
    }

    #[test]
    fn a_failed_decode_caches_nothing_and_wakes_the_waiters() {
        let cache = ChunkCache::new(4);
        let started = Barrier::new(2);
        let failed = thread::scope(|scope| {
            let failing = scope.spawn(|| {
                cache.get_or_decode(7, |_, _| {
                    started.wait();
                    thread::sleep(Duration::from_millis(50));
                    Err(EwfError::Parse("bad chunk".into()))
                })
            });
            let waiting = scope.spawn(|| {
                started.wait();
                cache.get_or_decode(7, |_, _| Ok(page(7)))
            });
            (failing.join().unwrap(), waiting.join().unwrap())
        });
        assert!(failed.0.is_err());
        assert_eq!(*failed.1.unwrap(), vec![7u8; 8]);
    }

    #[test]
    fn a_hold_grows_the_cache_until_dropped() {
        let cache = ChunkCache::new(2);
        let hold = cache.hold_capacity(4);
        for chunk in 0..4 {
            assert_eq!(decode_into_spare(&cache, chunk), None);
        }
        // Every page stayed: nothing is decoded again.
        for chunk in 0..4 {
            cache.get_or_decode(chunk, |_, _| unreachable!()).unwrap();
        }
        drop(hold);
        // Back at two pages: the two most recently used stay, and the pages
        // beyond them are freed, not kept for later decodes.
        assert_eq!(cache.try_len(), Some(2));
        assert_eq!(cache.spare_count(), 0);
        cache.get_or_decode(2, |_, _| unreachable!()).unwrap();
        cache.get_or_decode(3, |_, _| unreachable!()).unwrap();
    }

    #[test]
    fn overlapping_holds_keep_the_largest_capacity() {
        let cache = ChunkCache::new(2);
        let fill = |chunks: std::ops::Range<usize>| {
            for chunk in chunks {
                cache
                    .get_or_decode(chunk, |_, _| Ok(page(chunk as u8)))
                    .unwrap();
            }
        };
        // A hold below the cache's own capacity changes nothing.
        let below = cache.hold_capacity(1);
        let large = cache.hold_capacity(6);
        let small = cache.hold_capacity(4);
        fill(0..6);
        assert_eq!(cache.try_len(), Some(6));
        drop(large);
        assert_eq!(cache.try_len(), Some(4));
        drop(small);
        assert_eq!(cache.try_len(), Some(2));
        drop(below);
        fill(6..9);
        assert_eq!(cache.try_len(), Some(2));
    }
}
